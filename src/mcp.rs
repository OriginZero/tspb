use crate::app::{filter_lines_by_level, find_jdk_by_name, jdk_major, match_running_project_in};
use crate::config::{BuildMode, Config};
use crate::model::{
    Inventory, Jdk, LaunchConfig, LaunchOverride, LogLevelFilter, Origin, Project, RunState,
    RunningApp,
};
use crate::runner::{
    LaunchOptions, Managed, Runner, SessionRecord, default_manifest_path, extract_conflict_port,
    extract_diagnosis, load_live_detached_sessions, plain_text, session_matches_running_app,
};
use crate::scan;
use anyhow::Result;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SUPPORTED_PROTOCOL_VERSIONS: &[&str] =
    &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const DEFAULT_PROTOCOL_VERSION: &str = "2025-03-26";
const MAX_LOG_TAIL_LINES: usize = 500;
const MAX_LOG_PAYLOAD_BYTES: usize = 32 * 1024;

#[derive(Clone, Debug, Default)]
pub struct McpOptions {
    pub stop_on_exit: bool,
    pub default_profile: Option<String>,
}

pub struct McpServer {
    pub cfg: Config,
    pub inv: Inventory,
    pub runner: Runner,
    pub overrides: HashMap<PathBuf, LaunchOverride>,
    pub detached_sessions: Vec<SessionRecord>,
    pub manifest_path: PathBuf,
    pub stop_on_exit: bool,
    pub initialized: bool,
}

impl McpServer {
    pub fn new(mut cfg: Config, opts: McpOptions) -> Result<Self> {
        cfg.normalize();
        cfg.log_capacity = cfg.log_capacity.max(5_000);
        let inv = scan::collect(&cfg)?;
        let mut server = Self::with_inventory(cfg, inv, default_manifest_path(), opts);
        server.reload_detached_sessions();
        Ok(server)
    }

    pub fn with_inventory(
        mut cfg: Config,
        inv: Inventory,
        manifest_path: PathBuf,
        opts: McpOptions,
    ) -> Self {
        cfg.normalize();
        let mut overrides = HashMap::new();
        if let Some(prof) = opts
            .default_profile
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            for p in &inv.projects {
                overrides.insert(
                    p.path.clone(),
                    LaunchOverride {
                        profiles: prof.to_string(),
                        ..Default::default()
                    },
                );
            }
        }
        Self {
            runner: Runner::new(cfg.log_capacity),
            cfg,
            inv,
            overrides,
            detached_sessions: Vec::new(),
            manifest_path,
            stop_on_exit: opts.stop_on_exit,
            initialized: false,
        }
    }

    /// Run the MCP server over stdin/stdout (newline-delimited JSON-RPC 2.0).
    /// All diagnostic messages go strictly to stderr; stdout only ever receives valid JSON-RPC.
    pub fn run_stdio(&mut self) -> Result<()> {
        let stdin = std::io::stdin();
        let stdout = std::io::stdout();
        let mut out = stdout.lock();
        let reader = stdin.lock();

        for line in reader.lines() {
            let line = match line {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[tspb mcp] stdin read error: {e}");
                    break;
                }
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(reply) = self.handle_line(trimmed) {
                writeln!(out, "{reply}")?;
                out.flush()?;
            }
        }

        self.shutdown();
        Ok(())
    }

    pub fn shutdown(&mut self) {
        if self.stop_on_exit {
            let mut handles = Vec::new();
            for id in self.runner.managed.keys().cloned().collect::<Vec<_>>() {
                let extra_pid = self.matched_java_pid_for_managed(&id);
                if let Some(h) = self.runner.take_for_stop(&id) {
                    handles.push((h, extra_pid));
                }
            }
            std::thread::scope(|s| {
                for (h, extra_pid) in handles {
                    s.spawn(move || {
                        let _ = Runner::execute_stop_handle(h, extra_pid);
                    });
                }
            });
        } else {
            self.runner.detach_all_to(&self.manifest_path);
        }
    }

    /// Process a single newline-delimited JSON-RPC 2.0 message.
    /// Returns `None` for notifications (messages without an `id`).
    pub fn handle_line(&mut self, line: &str) -> Option<String> {
        let msg: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(json_rpc_error(
                    Value::Null,
                    -32700,
                    format!("Parse error: {e}"),
                ));
            }
        };

        let id = msg.get("id").cloned();
        let method = match msg.get("method").and_then(Value::as_str) {
            Some(m) => m,
            None => {
                // Ignore response frames or malformed notifications without id.
                return id.map(|req_id| {
                    json_rpc_error(req_id, -32600, "Invalid Request: missing method".into())
                });
            }
        };
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

        // JSON-RPC notifications carry no `id` and MUST NOT receive a response.
        let Some(req_id) = id else {
            if method == "notifications/initialized" {
                self.initialized = true;
            }
            return None;
        };

        let response = match method {
            "initialize" => self.handle_initialize(&params),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(self.handle_tools_list()),
            "tools/call" => self.handle_tools_call(&params),
            "resources/list" => Ok(self.handle_resources_list()),
            "resources/read" => self.handle_resources_read(&params),
            _ => Err((-32601, format!("Method not found: {method}"))),
        };

        Some(match response {
            Ok(result) => json_rpc_result(req_id, result),
            Err((code, message)) => json_rpc_error(req_id, code, message),
        })
    }

    fn handle_initialize(&mut self, params: &Value) -> std::result::Result<Value, (i32, String)> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_PROTOCOL_VERSION);
        let negotiated = if SUPPORTED_PROTOCOL_VERSIONS.contains(&requested) {
            requested
        } else {
            DEFAULT_PROTOCOL_VERSION
        };
        Ok(json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": { "listChanged": false },
                "resources": { "subscribe": false, "listChanged": false }
            },
            "serverInfo": {
                "name": "tspb",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": "tspb manages Spring Boot services in the current repository (auto-detected from cwd by default; pass optional `root` on any tool if targeting another repository path): call list_services first to discover launchable modules, profiles, and running PIDs; use start_service / restart_service / stop_service to control lifecycles; use get_logs to read filtered plain-text logs with stack traces."
        }))
    }

    fn handle_tools_list(&self) -> Value {
        json!({
            "tools": [
                {
                    "name": "list_services",
                    "description": "List all discovered Spring Boot services in the repository with current run state (RUN/BUILD/BOOT/FAIL/STOP), PID, listening ports, memory usage, available Spring profiles/YML configs, and detected toolchains.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path. Defaults to the current working directory (cwd); pass this only if targeting a different repository."
                            },
                            "running_only": {
                                "type": "boolean",
                                "description": "When true, return only currently running, starting, or failed services."
                            }
                        },
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": true,
                        "destructiveHint": false,
                        "idempotentHint": true,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "start_service",
                    "description": "Start a Spring Boot service using tspb's auto-detected JDK, Maven/Gradle wrapper, IDEA run configuration, and incremental Maven reactor pre-build. Optionally waits until the app prints 'Started ...' or fails with diagnosis.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path (defaults to cwd)."
                            },
                            "service": {
                                "type": "string",
                                "description": "Service module name, main class, or path substring (exact name wins)."
                            },
                            "profile": {
                                "type": "string",
                                "description": "Spring profile(s) to activate (e.g. 'dev' or 'dev,local')."
                            },
                            "yml": {
                                "type": "string",
                                "description": "Discovered YML config filename (e.g. 'application-prod.yml') or relative/absolute config path."
                            },
                            "port": {
                                "type": "integer",
                                "minimum": 1,
                                "maximum": 65535,
                                "description": "Temporary --server.port override."
                            },
                            "jdk": {
                                "type": "string",
                                "description": "Optional JDK name substring override."
                            },
                            "build_mode": {
                                "type": "string",
                                "enum": ["auto", "skip", "always"],
                                "description": "Build strategy: 'auto' (incremental on source change), 'skip' (fast launch), 'always' (full reactor rebuild)."
                            },
                            "eco": {
                                "type": "boolean",
                                "description": "Enable low-memory fast-boot JVM preset (-Xms64m -Xmx256m -XX:TieredStopAtLevel=1)."
                            },
                            "vm_options": {
                                "type": "string",
                                "description": "Additional JVM arguments (e.g. '-Xmx512m -Dfoo=bar')."
                            },
                            "extra_args": {
                                "type": "string",
                                "description": "Additional program arguments (e.g. '--debug')."
                            },
                            "kill_port_conflict": {
                                "type": "boolean",
                                "description": "If startup fails due to BindException / port already in use, automatically stop the conflicting process and retry once."
                            },
                            "wait_ready_seconds": {
                                "type": "integer",
                                "minimum": 0,
                                "maximum": 300,
                                "description": "Seconds to wait for startup completion or failure before returning (default 45; set 0 to return immediately after spawning)."
                            }
                        },
                        "required": ["service"],
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": false,
                        "destructiveHint": false,
                        "idempotentHint": false,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "restart_service",
                    "description": "Gracefully stop an existing instance of a Spring Boot service (managed by tspb or matched to the workspace) and relaunch it with optional new profile, YML, port, build_mode, or eco settings.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path (defaults to cwd)."
                            },
                            "service": {
                                "type": "string",
                                "description": "Service module name, main class, or path substring."
                            },
                            "profile": {
                                "type": "string",
                                "description": "Spring profile(s) to activate (e.g. 'dev' or 'dev,local')."
                            },
                            "yml": {
                                "type": "string",
                                "description": "Discovered YML config filename or custom config path."
                            },
                            "port": {
                                "type": "integer",
                                "minimum": 1,
                                "maximum": 65535,
                                "description": "Temporary --server.port override."
                            },
                            "jdk": {
                                "type": "string",
                                "description": "Optional JDK name substring override."
                            },
                            "build_mode": {
                                "type": "string",
                                "enum": ["auto", "skip", "always"],
                                "description": "Build strategy: 'auto' | 'skip' | 'always'."
                            },
                            "eco": {
                                "type": "boolean",
                                "description": "Enable low-memory fast-boot JVM preset."
                            },
                            "vm_options": {
                                "type": "string",
                                "description": "Additional JVM arguments."
                            },
                            "extra_args": {
                                "type": "string",
                                "description": "Additional program arguments."
                            },
                            "kill_port_conflict": {
                                "type": "boolean",
                                "description": "If relaunch hits a port conflict, stop the blocker and retry once."
                            },
                            "wait_ready_seconds": {
                                "type": "integer",
                                "minimum": 0,
                                "maximum": 300,
                                "description": "Seconds to wait for startup completion or failure (default 45; 0 returns immediately)."
                            }
                        },
                        "required": ["service"],
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": false,
                        "destructiveHint": false,
                        "idempotentHint": false,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "stop_service",
                    "description": "Gracefully stop a running Spring Boot service (or all tspb-managed services when all=true). Scoped to managed processes and Spring Boot JVMs belonging to the indexed repository.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path (defaults to cwd)."
                            },
                            "service": {
                                "type": "string",
                                "description": "Service module name, main class, or path substring to stop."
                            },
                            "all": {
                                "type": "boolean",
                                "description": "When true, stop every service managed by this tspb MCP session."
                            }
                        },
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": false,
                        "destructiveHint": true,
                        "idempotentHint": true,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "get_logs",
                    "description": "Read plain-text console or file logs for a Spring Boot service (ANSI codes stripped), with optional severity filtering (preserving stack traces), keyword search, and incremental pagination via since_line.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path (defaults to cwd)."
                            },
                            "service": {
                                "type": "string",
                                "description": "Service module name, main class, or path substring."
                            },
                            "level": {
                                "type": "string",
                                "enum": ["all", "warn", "error"],
                                "description": "Minimum severity filter (default 'all'; 'warn' and 'error' keep attached exception stack traces)."
                            },
                            "search": {
                                "type": "string",
                                "description": "Optional case-insensitive substring filter."
                            },
                            "tail": {
                                "type": "integer",
                                "minimum": 1,
                                "maximum": 500,
                                "description": "Maximum number of lines to return from the tail (default 100, max 500)."
                            },
                            "since_line": {
                                "type": "integer",
                                "minimum": 0,
                                "description": "0-indexed line offset from a previous get_logs `next_line` response for incremental reading."
                            }
                        },
                        "required": ["service"],
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": true,
                        "destructiveHint": false,
                        "idempotentHint": true,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "resolve_port_conflict",
                    "description": "Inspect a failed service's logs for BindException / port-in-use errors, terminate the occupying process, and optionally relaunch the service.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path (defaults to cwd)."
                            },
                            "service": {
                                "type": "string",
                                "description": "Service module name that failed with a port conflict."
                            },
                            "relaunch": {
                                "type": "boolean",
                                "description": "Whether to relaunch the service after freeing the port (default true)."
                            },
                            "wait_ready_seconds": {
                                "type": "integer",
                                "minimum": 0,
                                "maximum": 300,
                                "description": "Seconds to wait after relaunch (default 45)."
                            }
                        },
                        "required": ["service"],
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": false,
                        "destructiveHint": true,
                        "idempotentHint": false,
                        "openWorldHint": false
                    }
                },
                {
                    "name": "rescan_workspace",
                    "description": "Re-scan the repository for JDKs, Mavens, Spring Boot modules, IDEA run configurations, and running Java processes.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "root": {
                                "type": "string",
                                "description": "Optional repository directory path to switch to and scan (defaults to current root / cwd)."
                            }
                        },
                        "additionalProperties": false
                    },
                    "annotations": {
                        "readOnlyHint": true,
                        "destructiveHint": false,
                        "idempotentHint": true,
                        "openWorldHint": false
                    }
                }
            ]
        })
    }

    fn handle_tools_call(&mut self, params: &Value) -> std::result::Result<Value, (i32, String)> {
        let Some(name) = params.get("name").and_then(Value::as_str) else {
            return Err((-32602, "Invalid params: missing tool `name`".into()));
        };
        let args = params
            .get("arguments")
            .cloned()
            .unwrap_or_else(|| json!({}));

        let outcome = match self.ensure_root_from_args(&args) {
            Err(e) => Err(e),
            Ok(()) => match name {
                "list_services" => self.tool_list_services(&args),
                "start_service" => self.tool_start_or_restart(&args, false),
                "restart_service" => self.tool_start_or_restart(&args, true),
                "stop_service" => self.tool_stop_service(&args),
                "get_logs" => self.tool_get_logs(&args),
                "resolve_port_conflict" => self.tool_resolve_port_conflict(&args),
                "rescan_workspace" => self.tool_rescan_workspace(),
                _ => return Err((-32601, format!("Unknown tool: {name}"))),
            },
        };

        Ok(match outcome {
            Ok(payload) => tool_ok(payload),
            Err(err_msg) => tool_err(err_msg),
        })
    }

    fn handle_resources_list(&mut self) -> Value {
        self.runner.poll();
        let mut resources = vec![json!({
            "uri": "tspb://workspace",
            "name": "Spring Boot Workspace Inventory",
            "description": "JSON summary of indexed Spring Boot services, statuses, ports, and toolchains",
            "mimeType": "application/json"
        })];
        for p in &self.inv.projects {
            resources.push(json!({
                "uri": format!("tspb://services/{}/logs", p.name),
                "name": format!("{} logs", p.name),
                "description": format!("Recent plain-text logs for {}", p.name),
                "mimeType": "text/plain"
            }));
        }
        json!({ "resources": resources })
    }

    fn handle_resources_read(
        &mut self,
        params: &Value,
    ) -> std::result::Result<Value, (i32, String)> {
        let Some(uri) = params.get("uri").and_then(Value::as_str) else {
            return Err((-32602, "Invalid params: missing `uri`".into()));
        };
        if uri == "tspb://workspace" {
            let payload = self
                .tool_list_services(&json!({}))
                .unwrap_or_else(|e| json!({ "error": e }));
            let text = serde_json::to_string_pretty(&payload).unwrap_or_default();
            return Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": text
                }]
            }));
        }
        if let Some(rest) = uri.strip_prefix("tspb://services/")
            && let Some(svc_name) = rest.strip_suffix("/logs")
        {
            let text = match self.tool_get_logs(&json!({ "service": svc_name, "tail": 200 })) {
                Ok(v) => v
                    .get("lines")
                    .and_then(Value::as_array)
                    .map(|arr| {
                        arr.iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                    .unwrap_or_default(),
                Err(e) => format!("error: {e}"),
            };
            return Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "text/plain",
                    "text": text
                }]
            }));
        }
        Err((-32602, format!("Unknown resource URI: {uri}")))
    }

    // ---------------------------------------------------------------- tool implementations

    fn tool_list_services(&mut self, args: &Value) -> std::result::Result<Value, String> {
        let running_only = args
            .get("running_only")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        self.refresh_runtime_state();

        let mut services = Vec::new();
        for (pi, p) in self.inv.projects.iter().enumerate() {
            let managed = self.runner.find_by_project(&p.path);
            let ext = if managed.is_none() {
                self.find_external_running_for_project(pi)
            } else {
                None
            };
            let matched_sys = managed.and_then(|m| {
                self.inv
                    .running
                    .iter()
                    .find(|a| self.managed_matches_running(m, a))
            });

            let (state, building, pid, ports, memory_mb, managed_flag) = if let Some(m) = managed {
                let ports = matched_sys.map(|a| a.ports.clone()).unwrap_or_default();
                let mem = matched_sys.and_then(|a| a.memory_mb);
                (m.state, m.is_building(), Some(m.pid), ports, mem, true)
            } else if let Some(a) = ext {
                let is_detached = self
                    .detached_sessions
                    .iter()
                    .any(|s| session_matches_running_app(s, a));
                (
                    RunState::Running,
                    false,
                    Some(a.pid),
                    a.ports.clone(),
                    a.memory_mb,
                    is_detached,
                )
            } else {
                (RunState::Idle, false, None, Vec::new(), None, false)
            };

            if running_only
                && !matches!(
                    state,
                    RunState::Running | RunState::Starting | RunState::Failed
                )
            {
                continue;
            }

            let configs: Vec<String> = scan::project::discover_spring_configs(&p.path)
                .into_iter()
                .skip(1)
                .map(|c| c.label)
                .collect();
            let active_override = self
                .overrides
                .get(&p.path)
                .filter(|o| !o.is_empty())
                .map(LaunchOverride::summary);
            let status_label = if building { "BUILD" } else { state.marker() };
            let conflict_port = managed
                .filter(|m| m.state == RunState::Failed)
                .and_then(|m| extract_conflict_port(&self.runner.logs_for(&m.id)));

            services.push(json!({
                "name": p.name,
                "path": p.path.display().to_string(),
                "build_tool": p.build.label(),
                "main_class": p.main_class,
                "java_version": p.java_version,
                "state": status_label,
                "building": building,
                "pid": pid,
                "ports": ports,
                "memory_mb": memory_mb,
                "managed": managed_flag,
                "override": active_override,
                "available_configs": configs,
                "port_conflict": conflict_port,
            }));
        }

        Ok(json!({
            "scan_root": self.cfg.effective_root().display().to_string(),
            "build_mode": self.cfg.effective_build_mode().label(),
            "eco_mode": self.cfg.eco_mode,
            "jdks": self.inv.jdks.iter().map(|j| json!({
                "name": j.name,
                "version": j.version,
                "origin": j.origin.label()
            })).collect::<Vec<_>>(),
            "mavens": self.inv.mavens.iter().map(|m| json!({
                "name": m.name,
                "version": m.version,
                "origin": m.origin.label()
            })).collect::<Vec<_>>(),
            "services": services
        }))
    }

    fn tool_start_or_restart(
        &mut self,
        args: &Value,
        is_restart: bool,
    ) -> std::result::Result<Value, String> {
        let pattern = args
            .get("service")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required parameter `service`".to_string())?;

        self.refresh_runtime_state();
        let pi = self.resolve_project_index(pattern)?;
        let project = self.inv.projects[pi].clone();

        // Check existing running process for this service.
        let existing_managed = self
            .runner
            .find_by_project(&project.path)
            .map(|m| (m.id.clone(), m.pid, m.state));
        let existing_ext = self
            .find_external_running_for_project(pi)
            .map(|a| (a.pid, a.ports.clone()));

        if !is_restart {
            if let Some((_, pid, state)) = &existing_managed
                && matches!(state, RunState::Running | RunState::Starting)
            {
                let ports = self.ports_for_project(pi, Some(*pid));
                return Ok(json!({
                    "status": state.marker(),
                    "already_running": true,
                    "service": project.name,
                    "pid": pid,
                    "ports": ports,
                    "message": format!("{} is already {} (pid {pid}). Use restart_service to restart it.", project.name, state.marker())
                }));
            }
            if let Some((pid, ports)) = &existing_ext {
                return Ok(json!({
                    "status": "RUN",
                    "already_running": true,
                    "service": project.name,
                    "pid": pid,
                    "ports": ports,
                    "message": format!("{} is already running externally (pid {pid}). Use restart_service to stop and relaunch it.", project.name)
                }));
            }
        }

        // Stop any existing managed or workspace-matched external instance before starting.
        if let Some((id, _, _)) = existing_managed {
            let extra_pid = self.matched_java_pid_for_managed(&id);
            if let Some(handle) = self.runner.take_for_stop(&id) {
                let _ = Runner::execute_stop_handle(handle, extra_pid);
            }
        }
        if let Some((ext_pid, _)) = existing_ext {
            let _ = Runner::stop_external(ext_pid);
            std::thread::sleep(Duration::from_millis(150));
        }

        // Parse launch options & overrides.
        let ov = self.build_override_from_args(&project.path, args)?;
        if let Some(ref o) = ov {
            self.overrides.insert(project.path.clone(), o.clone());
        }
        let effective_ov = self.overrides.get(&project.path).cloned();

        let build_mode = match args.get("build_mode").and_then(Value::as_str) {
            Some(s) => BuildMode::parse(s)
                .ok_or_else(|| format!("invalid build_mode '{s}' (expected auto|skip|always)"))?,
            None => self.cfg.effective_build_mode(),
        };
        let eco_mode = args
            .get("eco")
            .and_then(Value::as_bool)
            .unwrap_or(self.cfg.eco_mode);
        let jdk_override = args
            .get("jdk")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let kill_port_conflict = args
            .get("kill_port_conflict")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let wait_secs = args
            .get("wait_ready_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(45)
            .min(300);

        let result = self.launch_and_wait(
            pi,
            effective_ov.as_ref(),
            jdk_override,
            build_mode,
            eco_mode,
            wait_secs,
        )?;

        // Optional automatic one-shot port-conflict recovery when explicitly requested.
        if kill_port_conflict
            && result.get("status").and_then(Value::as_str) == Some("FAIL")
            && let Some(conflict_pid) = result
                .get("port_conflict")
                .and_then(|c| c.get("blocker_pid"))
                .and_then(Value::as_u64)
                .map(|p| p as u32)
        {
            let _ = self.stop_pid_if_managed_or_external(conflict_pid);
            std::thread::sleep(Duration::from_millis(150));
            return self.launch_and_wait(
                pi,
                effective_ov.as_ref(),
                jdk_override,
                build_mode,
                eco_mode,
                wait_secs,
            );
        }

        Ok(result)
    }

    fn launch_and_wait(
        &mut self,
        pi: usize,
        override_cfg: Option<&LaunchOverride>,
        jdk_override: Option<&str>,
        build_mode: BuildMode,
        eco_mode: bool,
        wait_secs: u64,
    ) -> std::result::Result<Value, String> {
        if self.inv.jdks.is_empty() {
            return Err(
                "no JDK discovered in environment; run rescan_workspace or set preferred_jdk"
                    .into(),
            );
        }
        let project = self.inv.projects[pi].clone();
        let cfg = project
            .launch_configs
            .first()
            .cloned()
            .ok_or_else(|| format!("no launch configuration for {}", project.name))?;
        let jdk = self.resolve_jdk(&project, &cfg, jdk_override)?;
        let maven = self.resolve_maven();
        let opts = LaunchOptions {
            override_cfg,
            eco_mode,
            force_build: build_mode == BuildMode::Always,
            skip_build: build_mode == BuildMode::Skip,
        };

        let started = Instant::now();
        let id = self
            .runner
            .launch_with_options(&project, &cfg, &jdk, maven.as_ref(), &self.cfg, opts)
            .map_err(|e| format!("failed to launch {}: {e:#}", project.name))?;
        self.runner.record_live_session_to(&id, &self.manifest_path);

        if wait_secs > 0 {
            let deadline = Instant::now() + Duration::from_secs(wait_secs);
            while Instant::now() < deadline {
                let poll = self.runner.poll();
                if !poll.pid_updates.is_empty() {
                    self.runner.record_live_session_to(&id, &self.manifest_path);
                }
                let state = self
                    .runner
                    .managed
                    .get(&id)
                    .map(|m| m.state)
                    .unwrap_or(RunState::Exited);
                if matches!(
                    state,
                    RunState::Running | RunState::Failed | RunState::Exited
                ) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        } else {
            self.runner.poll();
        }

        // Refresh process list once after waiting so listening ports and RAM are accurate.
        if wait_secs > 0 {
            self.inv.running = scan::process::scan();
        }

        let m = self.runner.managed.get(&id);
        let state = m.map(|m| m.state).unwrap_or(RunState::Exited);
        let building = m.is_some_and(Managed::is_building);
        let pid = m.map(|m| m.pid);
        let ports = self.ports_for_project(pi, pid);
        let raw_logs = self.runner.logs_for(&id);
        let plain_logs: Vec<String> = raw_logs.iter().map(|l| plain_text(l)).collect();
        let tail_start = plain_logs.len().saturating_sub(25);
        let tail_logs = plain_logs[tail_start..].to_vec();

        let (diagnosis, port_conflict) = if state == RunState::Failed {
            let diag = extract_diagnosis(&raw_logs, 8);
            let conflict = extract_conflict_port(&raw_logs).map(|port| {
                let owner = scan::process::find_port_owner(port).or_else(|| {
                    self.inv
                        .running
                        .iter()
                        .find(|a| a.ports.contains(&port))
                        .map(|a| (a.pid, a.name.clone()))
                });
                match owner {
                    Some((blocker_pid, blocker_name)) => json!({
                        "port": port,
                        "blocker_pid": blocker_pid,
                        "blocker_name": blocker_name
                    }),
                    None => json!({ "port": port }),
                }
            });
            (Some(diag), conflict)
        } else {
            (None, None)
        };

        let status = if building { "BUILD" } else { state.marker() };
        Ok(json!({
            "status": status,
            "service": project.name,
            "pid": pid,
            "ports": ports,
            "jdk": format!("{} ({})", jdk.name, jdk.version),
            "build_mode": build_mode.label(),
            "eco_mode": eco_mode,
            "override": override_cfg.filter(|o| !o.is_empty()).map(LaunchOverride::summary),
            "elapsed_seconds": (started.elapsed().as_secs_f64() * 10.0).round() / 10.0,
            "diagnosis": diagnosis,
            "port_conflict": port_conflict,
            "tail_logs": tail_logs
        }))
    }

    fn tool_stop_service(&mut self, args: &Value) -> std::result::Result<Value, String> {
        let stop_all = args.get("all").and_then(Value::as_bool).unwrap_or(false);
        self.refresh_runtime_state();

        if stop_all {
            let mut stopped = Vec::new();
            let mut handles = Vec::new();
            for id in self.runner.managed.keys().cloned().collect::<Vec<_>>() {
                let label = self
                    .runner
                    .managed
                    .get(&id)
                    .map(|m| m.label.clone())
                    .unwrap_or_else(|| id.clone());
                let extra = self.matched_java_pid_for_managed(&id);
                if let Some(h) = self.runner.take_for_stop(&id) {
                    stopped.push(json!({ "label": label, "pid": h.pid() }));
                    handles.push((h, extra));
                }
            }
            std::thread::scope(|s| {
                for (h, extra) in handles {
                    s.spawn(move || {
                        let _ = Runner::execute_stop_handle(h, extra);
                    });
                }
            });
            return Ok(json!({
                "stopped_count": stopped.len(),
                "stopped": stopped
            }));
        }

        let pattern = args
            .get("service")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "specify `service` or set `all: true`".to_string())?;

        let pi = self.resolve_project_index(pattern)?;
        let project = &self.inv.projects[pi];

        if let Some(m) = self.runner.find_by_project(&project.path) {
            let id = m.id.clone();
            let pid = m.pid;
            let extra = self.matched_java_pid_for_managed(&id);
            let handle = self
                .runner
                .take_for_stop(&id)
                .ok_or_else(|| format!("failed to detach {}", project.name))?;
            Runner::execute_stop_handle(handle, extra)
                .map_err(|e| format!("failed to stop {} (pid {pid}): {e}", project.name))?;
            return Ok(json!({
                "status": "STOP",
                "service": project.name,
                "pid": pid,
                "managed": true
            }));
        }

        if let Some(ext) = self.find_external_running_for_project(pi).cloned() {
            Runner::stop_external(ext.pid).map_err(|e| {
                format!(
                    "failed to stop external {} (pid {}): {e}",
                    project.name, ext.pid
                )
            })?;
            return Ok(json!({
                "status": "STOP",
                "service": project.name,
                "pid": ext.pid,
                "managed": false
            }));
        }

        Ok(json!({
            "status": "STOP",
            "service": project.name,
            "message": format!("{} is not running", project.name)
        }))
    }

    fn tool_get_logs(&mut self, args: &Value) -> std::result::Result<Value, String> {
        let pattern = args
            .get("service")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required parameter `service`".to_string())?;

        self.refresh_runtime_state();
        let pi = self.resolve_project_index(pattern)?;
        let project = self.inv.projects[pi].clone();

        let (raw_lines, pid, source) = self.collect_service_logs(pi, &project)?;

        let level = match args
            .get("level")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .as_deref()
        {
            Some("warn" | "warn+") => LogLevelFilter::WarnPlus,
            Some("error" | "err") => LogLevelFilter::ErrorOnly,
            _ => LogLevelFilter::All,
        };
        let search = args
            .get("search")
            .and_then(Value::as_str)
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty());
        let tail = args
            .get("tail")
            .and_then(Value::as_u64)
            .map(|n| (n as usize).clamp(1, MAX_LOG_TAIL_LINES))
            .unwrap_or(100);
        let since_line = args
            .get("since_line")
            .and_then(Value::as_u64)
            .map(|n| n as usize);

        let level_filtered = filter_lines_by_level(raw_lines, level);
        let mut plain: Vec<String> = level_filtered.iter().map(|l| plain_text(l)).collect();
        if let Some(ref needle) = search {
            plain.retain(|l| l.to_lowercase().contains(needle));
        }

        let total_lines = plain.len();
        let slice: Vec<String> = if let Some(since) = since_line {
            let start = since.min(total_lines);
            let available = &plain[start..];
            if available.len() > tail {
                available[available.len() - tail..].to_vec()
            } else {
                available.to_vec()
            }
        } else {
            let start = total_lines.saturating_sub(tail);
            plain[start..].to_vec()
        };

        // Enforce a byte cap so huge stack traces never blow up an Agent's context window.
        let mut out_lines = Vec::new();
        let mut bytes = 0usize;
        let mut truncated = false;
        for line in slice.into_iter().rev() {
            let add = line.len() + 1;
            if bytes + add > MAX_LOG_PAYLOAD_BYTES && !out_lines.is_empty() {
                truncated = true;
                break;
            }
            bytes += add;
            out_lines.push(line);
        }
        out_lines.reverse();

        Ok(json!({
            "service": project.name,
            "pid": pid,
            "source": source,
            "level": level.label(),
            "total_lines": total_lines,
            "next_line": total_lines,
            "returned_lines": out_lines.len(),
            "truncated": truncated,
            "lines": out_lines
        }))
    }

    fn tool_resolve_port_conflict(&mut self, args: &Value) -> std::result::Result<Value, String> {
        let pattern = args
            .get("service")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "missing required parameter `service`".to_string())?;
        let relaunch = args
            .get("relaunch")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        let wait_secs = args
            .get("wait_ready_seconds")
            .and_then(Value::as_u64)
            .unwrap_or(45)
            .min(300);

        self.refresh_runtime_state();
        let pi = self.resolve_project_index(pattern)?;
        let project = self.inv.projects[pi].clone();
        let (raw_logs, _, _) = self.collect_service_logs(pi, &project)?;

        let port = extract_conflict_port(&raw_logs).ok_or_else(|| {
            format!(
                "no BindException / port conflict found in recent logs for {}",
                project.name
            )
        })?;
        let (blocker_pid, blocker_name) = scan::process::find_port_owner(port)
            .or_else(|| {
                self.inv
                    .running
                    .iter()
                    .find(|a| a.ports.contains(&port))
                    .map(|a| (a.pid, a.name.clone()))
            })
            .ok_or_else(|| {
                format!("port :{port} conflict detected, but no owning process is active")
            })?;

        self.stop_pid_if_managed_or_external(blocker_pid)?;
        std::thread::sleep(Duration::from_millis(150));

        if !relaunch {
            return Ok(json!({
                "resolved": true,
                "port": port,
                "killed_pid": blocker_pid,
                "killed_process": blocker_name,
                "relaunched": false
            }));
        }

        let ov = self.overrides.get(&project.path).cloned();
        let launch_res = self.launch_and_wait(
            pi,
            ov.as_ref(),
            None,
            self.cfg.effective_build_mode(),
            self.cfg.eco_mode,
            wait_secs,
        )?;
        Ok(json!({
            "resolved": true,
            "port": port,
            "killed_pid": blocker_pid,
            "killed_process": blocker_name,
            "relaunched": true,
            "launch": launch_res
        }))
    }

    fn tool_rescan_workspace(&mut self) -> std::result::Result<Value, String> {
        let inv = scan::collect(&self.cfg).map_err(|e| format!("rescan failed: {e:#}"))?;
        let summary = inv.summary();
        let services: Vec<String> = inv.projects.iter().map(|p| p.name.clone()).collect();
        self.inv = inv;
        self.reload_detached_sessions();
        Ok(json!({
            "summary": summary,
            "scan_root": self.cfg.effective_root().display().to_string(),
            "services": services
        }))
    }

    // ---------------------------------------------------------------- internal helpers

    /// Switch active scan root on demand when a tool call supplies `root`.
    /// No-ops if `root` is omitted or already matches the active repository root.
    fn ensure_root_from_args(&mut self, args: &Value) -> std::result::Result<(), String> {
        let Some(raw) = args
            .get("root")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            return Ok(());
        };
        let path = PathBuf::from(raw);
        if !path.is_dir() {
            return Err(format!("root directory does not exist: {raw}"));
        }
        let resolved = scan::project::locate_repo_root(&path);
        if self.cfg.effective_root() == resolved && !self.cfg.scan_roots.is_empty() {
            return Ok(());
        }
        self.cfg.scan_roots = vec![resolved];
        self.cfg.strict_roots = true;
        let inv = scan::collect(&self.cfg).map_err(|e| format!("scanning root '{raw}': {e:#}"))?;
        self.inv = inv;
        self.reload_detached_sessions();
        Ok(())
    }

    fn refresh_runtime_state(&mut self) {
        self.runner.poll();
        self.inv.running = scan::process::scan();
        self.reload_detached_sessions();
    }

    fn reload_detached_sessions(&mut self) {
        self.detached_sessions =
            load_live_detached_sessions(&self.manifest_path, &self.inv.running);
    }

    fn resolve_project_index(&self, pattern: &str) -> std::result::Result<usize, String> {
        if let Some(exact) = self
            .inv
            .projects
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(pattern))
        {
            return Ok(exact);
        }
        let needle = pattern.to_lowercase();
        let hits: Vec<usize> = self
            .inv
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| {
                p.name.to_lowercase().contains(&needle)
                    || p.main_class
                        .as_deref()
                        .is_some_and(|m| m.to_lowercase().contains(&needle))
                    || p.path.to_string_lossy().to_lowercase().contains(&needle)
            })
            .map(|(i, _)| i)
            .collect();
        match hits.len() {
            0 => {
                let available: Vec<&str> =
                    self.inv.projects.iter().map(|p| p.name.as_str()).collect();
                Err(format!(
                    "no Spring Boot service matches '{pattern}' (available: {})",
                    if available.is_empty() {
                        "none".into()
                    } else {
                        available.join(", ")
                    }
                ))
            }
            1 => Ok(hits[0]),
            _ => {
                let names: Vec<&str> = hits
                    .iter()
                    .map(|&i| self.inv.projects[i].name.as_str())
                    .collect();
                Err(format!(
                    "ambiguous service '{pattern}', matches: {}",
                    names.join(", ")
                ))
            }
        }
    }

    fn managed_matches_running(&self, m: &Managed, a: &RunningApp) -> bool {
        if a.pid == m.pid || a.ancestor_pids.contains(&m.pid) {
            return true;
        }
        if let Some(wd) = a.work_dir.as_deref() {
            return wd == m.project_path.as_path();
        }
        match_running_project_in(&self.inv.projects, a)
            .is_some_and(|pi| self.inv.projects[pi].path == m.project_path)
    }

    fn matched_java_pid_for_managed(&self, id: &str) -> Option<u32> {
        let m = self.runner.managed.get(id)?;
        self.inv
            .running
            .iter()
            .find_map(|a| self.managed_matches_running(m, a).then_some(a.pid))
    }

    fn find_external_running_for_project(&self, pi: usize) -> Option<&RunningApp> {
        self.inv.running.iter().find(|a| {
            self.runner.find_by_pid(a.pid).is_none()
                && !self.runner.managed.values().any(|m| {
                    matches!(m.state, RunState::Starting | RunState::Running)
                        && self.managed_matches_running(m, a)
                })
                && match_running_project_in(&self.inv.projects, a) == Some(pi)
        })
    }

    fn ports_for_project(&self, pi: usize, pid: Option<u32>) -> Vec<u16> {
        let project = &self.inv.projects[pi];
        if let Some(m) = self.runner.find_by_project(&project.path)
            && let Some(a) = self
                .inv
                .running
                .iter()
                .find(|a| self.managed_matches_running(m, a))
            && !a.ports.is_empty()
        {
            return a.ports.clone();
        }
        if let Some(pid) = pid
            && let Some(a) = self.inv.running.iter().find(|a| a.pid == pid)
            && !a.ports.is_empty()
        {
            return a.ports.clone();
        }
        self.overrides
            .get(&project.path)
            .and_then(|o| o.port)
            .into_iter()
            .collect()
    }

    fn collect_service_logs(
        &self,
        pi: usize,
        project: &Project,
    ) -> std::result::Result<(Vec<String>, Option<u32>, String), String> {
        if let Some(m) = self.runner.find_by_project(&project.path) {
            return Ok((
                self.runner.logs_for(&m.id),
                Some(m.pid),
                "managed".to_string(),
            ));
        }
        let ext = self.find_external_running_for_project(pi);
        if let Some(a) = ext
            && let Some(rec) = self
                .detached_sessions
                .iter()
                .find(|s| session_matches_running_app(s, a) && s.log_path.is_file())
        {
            let lines = scan::project::read_file_tail(&rec.log_path, self.cfg.log_capacity)
                .map_err(|e| format!("reading session log {}: {e}", rec.log_path.display()))?;
            return Ok((
                lines,
                Some(a.pid),
                format!("session:{}", rec.log_path.display()),
            ));
        }
        let log_file = scan::project::find_log_file(
            Some(&project.path),
            Some(&project.name),
            ext.map(|a| a.main_class.as_str())
                .or(project.main_class.as_deref()),
            ext.map(|a| a.name.as_str()).or(Some(project.name.as_str())),
            ext.and_then(|a| a.work_dir.as_deref()),
            ext.map(|a| a.cmdline.as_str()),
            &self.cfg.scan_roots,
        );
        if let Some(path) = log_file {
            let lines = scan::project::read_file_tail(&path, self.cfg.log_capacity)
                .map_err(|e| format!("reading log file {}: {e}", path.display()))?;
            return Ok((
                lines,
                ext.map(|a| a.pid),
                format!("file:{}", path.display()),
            ));
        }
        Err(format!(
            "no active log stream or log file found for {}; start it with start_service first",
            project.name
        ))
    }

    fn build_override_from_args(
        &self,
        project_dir: &Path,
        args: &Value,
    ) -> std::result::Result<Option<LaunchOverride>, String> {
        let profile_arg = args.get("profile").and_then(Value::as_str);
        let yml_arg = args.get("yml").and_then(Value::as_str);
        let port_arg = args
            .get("port")
            .and_then(Value::as_u64)
            .and_then(|p| u16::try_from(p).ok())
            .filter(|&p| p > 0);
        let vm_arg = args
            .get("vm_options")
            .and_then(Value::as_str)
            .map(str::trim);
        let extra_arg = args
            .get("extra_args")
            .and_then(Value::as_str)
            .map(str::trim);

        if profile_arg.is_none()
            && yml_arg.is_none()
            && port_arg.is_none()
            && vm_arg.is_none()
            && extra_arg.is_none()
        {
            return Ok(None);
        }

        let mut ov = self.overrides.get(project_dir).cloned().unwrap_or_default();
        if (profile_arg.is_some() || yml_arg.is_some())
            && let Some(resolved) =
                crate::resolve_cli_yml_override(project_dir, profile_arg, yml_arg)
                    .map_err(|e| e.to_string())?
        {
            if yml_arg.is_some() {
                ov.config_file = resolved.config_file;
            }
            if !resolved.profiles.is_empty() {
                ov.profiles = resolved.profiles;
            }
        }
        if let Some(p) = port_arg {
            ov.port = Some(p);
        }
        if let Some(vm) = vm_arg {
            ov.vm_options = vm.to_string();
        }
        if let Some(ea) = extra_arg {
            ov.extra_args = ea.to_string();
        }
        Ok((!ov.is_empty()).then_some(ov))
    }

    fn resolve_jdk(
        &self,
        project: &Project,
        cfg: &LaunchConfig,
        explicit: Option<&str>,
    ) -> std::result::Result<Jdk, String> {
        if let Some(wanted) = explicit {
            return find_jdk_by_name(&self.inv.jdks, wanted)
                .map(|(_, j)| j.clone())
                .ok_or_else(|| format!("no discovered JDK matches '{wanted}'"));
        }
        if let Some(pref) = self.cfg.preferred_jdk.as_deref()
            && let Some((_, j)) = find_jdk_by_name(&self.inv.jdks, pref)
        {
            return Ok(j.clone());
        }
        if let Some(jre) = cfg.jre_name.as_deref()
            && let Some((_, j)) = find_jdk_by_name(&self.inv.jdks, jre)
        {
            return Ok(j.clone());
        }
        if let Some(sdk) = project.idea_jdk_name.as_deref()
            && let Some((_, j)) = find_jdk_by_name(&self.inv.jdks, sdk)
        {
            return Ok(j.clone());
        }
        if let Some(want_ver) = project.java_version
            && let Some(j) = self
                .inv
                .jdks
                .iter()
                .find(|j| jdk_major(&j.version) == Some(want_ver))
        {
            return Ok(j.clone());
        }
        Ok(self.inv.jdks[0].clone())
    }

    fn resolve_maven(&self) -> Option<crate::model::Maven> {
        if let Some(pref) = self.cfg.preferred_maven.as_deref()
            && let Some(m) = self
                .inv
                .mavens
                .iter()
                .find(|m| m.name.to_lowercase().contains(&pref.to_lowercase()))
        {
            return Some(m.clone());
        }
        self.inv
            .mavens
            .iter()
            .find(|m| m.origin == Origin::Idea)
            .or_else(|| self.inv.mavens.first())
            .cloned()
    }

    fn stop_pid_if_managed_or_external(&mut self, pid: u32) -> std::result::Result<(), String> {
        if let Some(m) = self.runner.find_by_pid(pid) {
            let id = m.id.clone();
            let extra = self.matched_java_pid_for_managed(&id);
            if let Some(h) = self.runner.take_for_stop(&id) {
                Runner::execute_stop_handle(h, extra)
                    .map_err(|e| format!("failed to stop pid {pid}: {e}"))?;
            }
            return Ok(());
        }
        Runner::stop_external(pid).map_err(|e| format!("failed to kill pid {pid}: {e}"))
    }
}

fn json_rpc_result(id: Value, result: Value) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
    .to_string()
}

fn json_rpc_error(id: Value, code: i32, message: String) -> String {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
    .to_string()
}

fn tool_ok(payload: Value) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| payload.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn tool_err(message: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": message }],
        "isError": true
    })
}
