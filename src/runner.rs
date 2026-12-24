use crate::config::Config as AppConfig;
use crate::model::{BuildTool, Jdk, LaunchConfig, Maven, Project, RunState};
use crate::scan::project::{MavenReactor, find_maven_reactor};
use anyhow::{Context, Result};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

pub type LogBuf = Arc<Mutex<VecDeque<String>>>;

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct PollResult {
    pub changed: bool,
    pub pid_updates: Vec<(u32, u32)>,
}

struct PendingStep {
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    jdk_home: PathBuf,
    jdk_name: String,
    jdk_version: String,
    maven_home: Option<PathBuf>,
}

pub struct Managed {
    pub id: String,
    pub label: String,
    pub pid: u32,
    pub state: RunState,
    pub project_path: PathBuf,
    pub started_at: String,
    pub logs: LogBuf,
    started_flag: Arc<AtomicBool>,
    active_readers: Arc<AtomicUsize>,
    exited_at: Option<Instant>,
    next_step: Option<PendingStep>,
    child: Child,
}

impl Managed {
    /// True while the Maven reactor dependency pre-build stage is still running.
    pub fn is_building(&self) -> bool {
        self.next_step.is_some()
    }
}

#[derive(Default)]
pub struct Runner {
    pub managed: HashMap<String, Managed>,
    capacity: usize,
}

impl Runner {
    pub fn new(capacity: usize) -> Self {
        Self {
            managed: HashMap::new(),
            capacity,
        }
    }

    pub fn launch(
        &mut self,
        project: &Project,
        cfg: &LaunchConfig,
        jdk: &Jdk,
        maven: Option<&Maven>,
        app_cfg: &AppConfig,
    ) -> Result<String> {
        let id = format!("{}::{}", project.path.display(), cfg.name);
        if let Some(m) = self.managed.get(&id) {
            if m.state == RunState::Running || m.state == RunState::Starting {
                anyhow::bail!("already running: {}", m.label);
            }
            self.managed.remove(&id);
        }

        let cwd = cfg
            .module_dir
            .clone()
            .unwrap_or_else(|| project.path.clone());
        let (mut run_program, run_args) = build_invocation(project, cfg, maven, app_cfg);
        let reactor = (project.build == BuildTool::Maven && app_cfg.build_reactor_deps)
            .then(|| find_maven_reactor(&cwd))
            .flatten();

        let logs: LogBuf = Arc::new(Mutex::new(VecDeque::with_capacity(self.capacity.min(4096))));
        let started_flag = Arc::new(AtomicBool::new(false));
        let active_readers = Arc::new(AtomicUsize::new(0));
        let maven_home = maven.map(|m| m.home.clone());

        let (child, next_step) = if let Some(reactor) = reactor {
            let (build_program, build_args) =
                build_reactor_invocation(&reactor, &run_program, maven, app_cfg);
            // If Step 2 only had a bare `mvn` fallback while the reactor root ships a wrapper,
            // reuse the same wrapper for Step 2 as well.
            if maven.is_none() && run_program.components().count() == 1 {
                run_program = build_program.clone();
            }
            push_line(
                &logs,
                self.capacity,
                format!(
                    "[pre-build] compiling reactor dependencies for {}",
                    reactor.module_rel
                ),
            );
            push_line(
                &logs,
                self.capacity,
                format!("$ {} {}", build_program.display(), build_args.join(" ")),
            );
            push_line(
                &logs,
                self.capacity,
                format!(
                    "  JDK {} ({}) | cwd {}",
                    jdk.name,
                    jdk.version,
                    reactor.root.display()
                ),
            );
            let child = spawn_process(
                &SpawnTarget {
                    program: &build_program,
                    args: &build_args,
                    cwd: &reactor.root,
                    jdk_home: &jdk.home,
                    maven_home: maven_home.as_deref(),
                },
                &logs,
                &started_flag,
                &active_readers,
                self.capacity,
                false,
            )?;
            let next = PendingStep {
                program: run_program,
                args: run_args,
                cwd,
                jdk_home: jdk.home.clone(),
                jdk_name: jdk.name.clone(),
                jdk_version: jdk.version.clone(),
                maven_home,
            };
            (child, Some(next))
        } else {
            push_line(
                &logs,
                self.capacity,
                format!("$ {} {}", run_program.display(), run_args.join(" ")),
            );
            push_line(
                &logs,
                self.capacity,
                format!(
                    "  JDK {} ({}) | cwd {}",
                    jdk.name,
                    jdk.version,
                    cwd.display()
                ),
            );
            let child = spawn_process(
                &SpawnTarget {
                    program: &run_program,
                    args: &run_args,
                    cwd: &cwd,
                    jdk_home: &jdk.home,
                    maven_home: maven_home.as_deref(),
                },
                &logs,
                &started_flag,
                &active_readers,
                self.capacity,
                true,
            )?;
            (child, None)
        };

        let pid = child.id();
        let label = format!("{} / {}", project.name, cfg.name);
        self.managed.insert(
            id.clone(),
            Managed {
                id: id.clone(),
                label,
                pid,
                state: RunState::Starting,
                project_path: project.path.clone(),
                started_at: chrono::Local::now().format("%H:%M:%S").to_string(),
                logs,
                started_flag,
                active_readers,
                exited_at: None,
                next_step,
                child,
            },
        );
        Ok(id)
    }

    /// Refresh states from the OS, advance two-stage reactor builds, and detect
    /// the "Started ..." marker in the log stream.
    pub fn poll(&mut self) -> PollResult {
        let mut res = PollResult::default();
        for m in self.managed.values_mut() {
            if matches!(m.state, RunState::Exited | RunState::Failed) {
                continue;
            }
            if let Ok(Some(status)) = m.child.try_wait() {
                // Allow stdout/stderr reader threads a brief window to flush final
                // lines before transitioning to the next stage or marking exited.
                let exited_at = *m.exited_at.get_or_insert_with(Instant::now);
                let readers_done = m.active_readers.load(Ordering::Acquire) == 0;
                if !readers_done && exited_at.elapsed() < Duration::from_millis(300) {
                    continue;
                }
                if let Some(step) = m.next_step.take() {
                    if !status.success() {
                        m.state = RunState::Failed;
                        res.changed = true;
                        push_line(
                            &m.logs,
                            self.capacity,
                            format!("[pre-build failed: {status}]"),
                        );
                        continue;
                    }
                    push_line(
                        &m.logs,
                        self.capacity,
                        "[pre-build succeeded] starting application...".into(),
                    );
                    push_line(
                        &m.logs,
                        self.capacity,
                        format!("$ {} {}", step.program.display(), step.args.join(" ")),
                    );
                    push_line(
                        &m.logs,
                        self.capacity,
                        format!(
                            "  JDK {} ({}) | cwd {}",
                            step.jdk_name,
                            step.jdk_version,
                            step.cwd.display()
                        ),
                    );
                    m.started_flag.store(false, Ordering::Relaxed);
                    match spawn_process(
                        &SpawnTarget {
                            program: &step.program,
                            args: &step.args,
                            cwd: &step.cwd,
                            jdk_home: &step.jdk_home,
                            maven_home: step.maven_home.as_deref(),
                        },
                        &m.logs,
                        &m.started_flag,
                        &m.active_readers,
                        self.capacity,
                        true,
                    ) {
                        Ok(child) => {
                            let old_pid = m.pid;
                            let new_pid = child.id();
                            m.pid = new_pid;
                            m.child = child;
                            m.exited_at = None;
                            res.changed = true;
                            if old_pid != new_pid {
                                res.pid_updates.push((old_pid, new_pid));
                            }
                        }
                        Err(e) => {
                            m.state = RunState::Failed;
                            res.changed = true;
                            push_line(&m.logs, self.capacity, format!("[launch failed: {e:#}]"));
                        }
                    }
                    continue;
                }
                m.state = if status.success() {
                    RunState::Exited
                } else {
                    RunState::Failed
                };
                res.changed = true;
                push_line(
                    &m.logs,
                    self.capacity,
                    format!("[process exited: {status}]"),
                );
                continue;
            }
            if m.next_step.is_none()
                && m.state != RunState::Running
                && m.started_flag.load(Ordering::Relaxed)
            {
                m.state = RunState::Running;
                res.changed = true;
            }
        }
        res
    }

    pub fn stop(&mut self, id: &str) -> Result<()> {
        let Some(mut m) = self.managed.remove(id) else {
            anyhow::bail!("no managed process: {id}");
        };
        // Already gone: taskkill rejects a dead pid, and "stop failed" would be
        // a lie for a process that exited on its own.
        if matches!(m.child.try_wait(), Ok(Some(_))) {
            return Ok(());
        }
        push_line(&m.logs, self.capacity, "[stop requested]".into());
        kill_tree(m.pid)?;
        let _ = m.child.wait();
        Ok(())
    }

    /// Stop a process that was started outside this TUI (e.g. from IDEA).
    pub fn stop_external(pid: u32) -> Result<()> {
        kill_tree(pid)
    }

    /// Leave processes running when the TUI detaches. Reader threads keep the
    /// stdout/stderr pipes alive, so dropping `Child` does not break the subprocess.
    pub fn detach_all(&mut self) {
        self.managed.clear();
    }

    pub fn find_by_pid(&self, pid: u32) -> Option<&Managed> {
        self.managed.values().find(|m| m.pid == pid)
    }

    pub fn find_by_project(&self, path: &Path) -> Option<&Managed> {
        self.managed
            .values()
            .filter(|m| m.project_path == path)
            .max_by_key(|m| matches!(m.state, RunState::Starting | RunState::Running))
    }

    /// Cheap line count for cursor/scroll math (avoids cloning the buffer).
    pub fn log_len(&self, id: &str) -> usize {
        self.managed
            .get(id)
            .map(|m| m.logs.lock().map(|l| l.len()).unwrap_or(0))
            .unwrap_or(0)
    }

    pub fn logs_for(&self, id: &str) -> Vec<String> {
        self.managed
            .get(id)
            .map(|m| {
                m.logs
                    .lock()
                    .map(|l| l.iter().cloned().collect())
                    .unwrap_or_default()
            })
            .unwrap_or_default()
    }

    /// Clear all buffered log lines for a managed process (IDEA-style Clear All).
    pub fn clear_logs(&self, id: &str) {
        if let Some(m) = self.managed.get(id)
            && let Ok(mut guard) = m.logs.lock()
        {
            guard.clear();
        }
    }

    /// Append a blank separator line to a managed log buffer (IDEA-style Enter).
    pub fn push_blank_line(&self, id: &str) {
        if let Some(m) = self.managed.get(id)
            && let Ok(mut guard) = m.logs.lock()
        {
            while guard.len() >= self.capacity.max(1) {
                guard.pop_front();
            }
            guard.push_back(String::new());
        }
    }
}

pub(crate) fn build_invocation(
    project: &Project,
    cfg: &LaunchConfig,
    maven: Option<&Maven>,
    app_cfg: &AppConfig,
) -> (PathBuf, Vec<String>) {
    let program = match project.build {
        crate::model::BuildTool::Gradle => {
            if project.has_wrapper {
                if cfg!(windows) {
                    project.path.join("gradlew.bat")
                } else {
                    project.path.join("gradlew")
                }
            } else if cfg!(windows) {
                PathBuf::from("gradle.bat")
            } else {
                PathBuf::from("gradle")
            }
        }
        crate::model::BuildTool::Maven => {
            let use_wrapper = project.has_wrapper && cfg.origin == "auto";
            if use_wrapper {
                if cfg!(windows) {
                    project.path.join("mvnw.cmd")
                } else {
                    project.path.join("mvnw")
                }
            } else if let Some(m) = maven {
                m.executable.clone()
            } else if project.has_wrapper {
                if cfg!(windows) {
                    project.path.join("mvnw.cmd")
                } else {
                    project.path.join("mvnw")
                }
            } else if cfg!(windows) {
                PathBuf::from("mvn.cmd")
            } else {
                PathBuf::from("mvn")
            }
        }
    };

    let mut args: Vec<String> = Vec::new();
    match project.build {
        crate::model::BuildTool::Maven => {
            args.push("spring-boot:run".into());
            if cfg.origin != "auto" {
                if let Some(main) = &cfg.main_class {
                    args.push(format!("-Dspring-boot.run.main-class={main}"));
                }
                if !cfg.active_profiles.is_empty() {
                    args.push(format!(
                        "-Dspring-boot.run.profiles={}",
                        cfg.active_profiles
                    ));
                }
                if !cfg.vm_options.is_empty() {
                    args.push(format!("-Dspring-boot.run.jvmArguments={}", cfg.vm_options));
                }
                if !cfg.program_args.is_empty() {
                    args.push(format!("-Dspring-boot.run.arguments={}", cfg.program_args));
                }
            }
        }
        crate::model::BuildTool::Gradle => {
            args.push("bootRun".into());
            if let Some(main) = &cfg.main_class {
                args.push(format!("-PmainClass={main}"));
            }
        }
    }
    args.extend(app_cfg.extra_args.iter().cloned());
    (program, args)
}

struct SpawnTarget<'a> {
    program: &'a Path,
    args: &'a [String],
    cwd: &'a Path,
    jdk_home: &'a Path,
    maven_home: Option<&'a Path>,
}

fn spawn_process(
    target: &SpawnTarget<'_>,
    logs: &LogBuf,
    started_flag: &Arc<AtomicBool>,
    active_readers: &Arc<AtomicUsize>,
    capacity: usize,
    detect_started: bool,
) -> Result<Child> {
    let mut command = wrap_command(target.program, target.cwd);
    command
        .args(target.args)
        .current_dir(target.cwd)
        .env("JAVA_HOME", target.jdk_home)
        .env("PATH", prepend_path(&target.jdk_home.join("bin")))
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(m) = target.maven_home {
        command.env("MAVEN_HOME", m).env("M2_HOME", m);
    }
    #[cfg(unix)]
    command.process_group(0);

    let mut child = command.spawn().with_context(|| {
        format!(
            "failed to launch {} {}",
            target.program.display(),
            target.args.join(" ")
        )
    })?;

    if let Some(out) = child.stdout.take() {
        active_readers.fetch_add(1, Ordering::AcqRel);
        spawn_reader(
            out,
            logs.clone(),
            started_flag.clone(),
            active_readers.clone(),
            capacity,
            false,
            detect_started,
        );
    }
    if let Some(err) = child.stderr.take() {
        active_readers.fetch_add(1, Ordering::AcqRel);
        spawn_reader(
            err,
            logs.clone(),
            started_flag.clone(),
            active_readers.clone(),
            capacity,
            true,
            detect_started,
        );
    }
    Ok(child)
}

/// Build the pre-launch Maven reactor invocation that compiles and installs
/// upstream dependencies of the target module without repackaging fat jars.
pub(crate) fn build_reactor_invocation(
    reactor: &MavenReactor,
    run_program: &Path,
    maven: Option<&Maven>,
    app_cfg: &AppConfig,
) -> (PathBuf, Vec<String>) {
    let program = if maven.is_none() && run_program.components().count() == 1 {
        let wrapper = if cfg!(windows) {
            reactor.root.join("mvnw.cmd")
        } else {
            reactor.root.join("mvnw")
        };
        if wrapper.is_file() {
            wrapper
        } else {
            run_program.to_path_buf()
        }
    } else {
        run_program.to_path_buf()
    };

    let mut args = vec![
        "-B".to_string(),
        "-pl".to_string(),
        reactor.module_rel.clone(),
        "-am".to_string(),
        "-DskipTests".to_string(),
        "-Dspring-boot.repackage.skip=true".to_string(),
    ];

    // Forward safe Maven build flags from extra_args (settings, offline, local repo, profiles).
    let mut explicit_profiles: Vec<String> = Vec::new();
    let extra = &app_cfg.extra_args;
    let mut i = 0;
    while i < extra.len() {
        let a = &extra[i];
        match a.as_str() {
            "-s" | "--settings" | "-gs" | "--global-settings" | "-T" | "--threads" => {
                if let Some(next) = extra.get(i + 1) {
                    args.push(a.clone());
                    args.push(next.clone());
                    i += 2;
                    continue;
                }
            }
            "-P" | "--activate-profiles" => {
                if let Some(next) = extra.get(i + 1) {
                    push_profiles(&mut explicit_profiles, next);
                    i += 2;
                    continue;
                }
            }
            "-B" | "--batch-mode" => {}
            "-o" | "--offline" | "-U" | "--update-snapshots" | "-q" | "--quiet" | "-e"
            | "--errors" | "-X" | "--debug" => {
                args.push(a.clone());
            }
            _ => {
                if let Some(p) = a
                    .strip_prefix("--activate-profiles=")
                    .or_else(|| a.strip_prefix("-P").filter(|s| !s.is_empty()))
                {
                    push_profiles(&mut explicit_profiles, p);
                } else if a.starts_with("--settings=")
                    || a.starts_with("--global-settings=")
                    || a.starts_with("--threads=")
                    || (a.starts_with("-s") && a.len() > 2)
                    || (a.starts_with("-gs") && a.len() > 3)
                    || (a.starts_with("-T") && a.len() > 2)
                    || (a.starts_with("-D") && !a.starts_with("-Dspring-boot.run."))
                {
                    args.push(a.clone());
                }
            }
        }
        i += 1;
    }

    // Passing ANY `-P` in Maven disables `<activeByDefault>true</activeByDefault>` profiles.
    // Only emit `-P` when the user already passed `-P` (so required default profiles stay active)
    // or when a required profile is not activeByDefault.
    if !explicit_profiles.is_empty() {
        for (pid, _) in &reactor.required_profiles {
            let already = explicit_profiles.iter().any(|p| {
                let clean = p.trim_start_matches(['!', '-']);
                clean == pid
            });
            if !already {
                explicit_profiles.push(pid.clone());
            }
        }
        args.push("-P".to_string());
        args.push(explicit_profiles.join(","));
    } else {
        let needed: Vec<String> = reactor
            .required_profiles
            .iter()
            .filter(|(_, is_default)| !*is_default)
            .map(|(pid, _)| pid.clone())
            .collect();
        if !needed.is_empty() {
            args.push("-P".to_string());
            args.push(needed.join(","));
        }
    }

    args.push("install".to_string());
    (program, args)
}

fn push_profiles(out: &mut Vec<String>, raw: &str) {
    for part in raw.split(',') {
        let p = part.trim();
        if !p.is_empty() && !out.iter().any(|x| x == p) {
            out.push(p.to_string());
        }
    }
}

/// Windows cannot CreateProcess a .cmd directly; wrap it with cmd.exe /C.
/// Other platforms (including Unix wrapper scripts) execute the program as-is.
fn wrap_command(program: &Path, cwd: &Path) -> Command {
    #[cfg(windows)]
    {
        let ext = program
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext == "cmd" || ext == "bat" {
            let mut c = Command::new("cmd.exe");
            c.arg("/C").arg(program);
            c.current_dir(cwd);
            return c;
        }
    }
    let _ = cwd;
    Command::new(program)
}

fn prepend_path(bin: &Path) -> String {
    let old = std::env::var("PATH").unwrap_or_default();
    let sep = if cfg!(windows) { ";" } else { ":" };
    format!("{}{sep}{old}", bin.display())
}

fn push_line(buf: &LogBuf, cap: usize, line: String) {
    if let Ok(mut guard) = buf.lock() {
        while guard.len() >= cap.max(1) {
            guard.pop_front();
        }
        let stamp = chrono::Local::now().format("%H:%M:%S");
        guard.push_back(format!("[{stamp}] {line}"));
    }
}

struct ReaderGuard(Arc<AtomicUsize>);

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn spawn_reader<R: Read + Send + 'static>(
    reader: R,
    buf: LogBuf,
    started: Arc<AtomicBool>,
    active_readers: Arc<AtomicUsize>,
    cap: usize,
    is_err: bool,
    detect_started: bool,
) {
    std::thread::spawn(move || {
        let _guard = ReaderGuard(active_readers);
        for line in BufReader::new(reader).split(b'\n') {
            let Ok(bytes) = line else { break };
            // The buffer keeps the escape sequences: the pane turns SGR codes
            // into styles (ansi-to-tui) and flattens them only where plain text
            // is required, e.g. the clipboard or --launch diagnosis.
            let raw = String::from_utf8_lossy(&bytes)
                .trim_end_matches('\r')
                .to_string();
            let plain = plain_text(&raw);
            if plain.trim().is_empty() {
                continue;
            }
            let text = if is_err && !plain.starts_with('[') {
                format!("! {raw}")
            } else {
                raw
            };
            if detect_started {
                let lower = plain.to_lowercase();
                if lower.contains("started ")
                    && (lower.contains("seconds") || lower.contains(" in "))
                    || lower.contains("tomcat started on port")
                    || lower.contains("netty started")
                {
                    started.store(true, Ordering::Relaxed);
                }
            }
            push_line(&buf, cap, text);
        }
    });
}

/// Kill the whole process tree. `mvn.cmd` forks a java child, so killing only the
/// shell wrapper would leave the Spring Boot app alive.
fn kill_tree(pid: u32) -> Result<()> {
    #[cfg(windows)]
    {
        let status = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("running taskkill")?;
        if !status.success() {
            anyhow::bail!("taskkill failed for pid {pid}");
        }
    }
    #[cfg(unix)]
    {
        let out = Command::new("kill")
            .args(["-TERM", "--", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .context("sending SIGTERM to process group")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.trim();
            if err.is_empty() {
                anyhow::bail!("kill failed for process group {pid}");
            }
            anyhow::bail!("kill failed for process group {pid}: {err}");
        }
    }
    Ok(())
}

/// Flatten one log line to the text a terminal would have shown: SGR codes
/// carry styling for the pane, every other escape sequence is dropped.
/// Used wherever the raw buffer feeds a plain-text sink (clipboard, --launch
/// diagnosis); rendering goes through `ansi-to-tui` instead.
pub(crate) fn plain_text(line: &str) -> String {
    // Fast path: Maven and plain println output never carry escape sequences.
    if !line.contains('\u{1b}') {
        return line.to_owned();
    }
    use ansi_to_tui::IntoText as _;
    match line.as_bytes().into_text() {
        Ok(text) => text
            .lines
            .iter()
            .flat_map(|l| l.spans.iter())
            .map(|s| s.content.as_ref())
            .collect(),
        // Malformed input: better to show the raw line than to lose it.
        Err(_) => line.to_owned(),
    }
}
