use crate::config::Config as AppConfig;
use crate::model::{
    BuildTool, Jdk, LaunchConfig, LaunchOverride, Maven, Project, RunState, RunningApp,
};
use crate::scan::project::{
    MavenReactor, ReactorSnapshot, find_maven_reactor, matching_maven_profiles,
    reactor_source_snapshot,
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

pub type LogBuf = Arc<Mutex<VecDeque<String>>>;
type StopSignal = Arc<(Mutex<bool>, Condvar)>;

static SESSION_SEQ: AtomicUsize = AtomicUsize::new(1);

#[derive(Default, Debug, Clone, PartialEq, Eq)]
pub struct PollResult {
    pub changed: bool,
    pub pid_updates: Vec<(u32, u32)>,
    pub newly_failed: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct LaunchOptions<'a> {
    pub override_cfg: Option<&'a LaunchOverride>,
    pub eco_mode: bool,
    pub force_build: bool,
    pub skip_build: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionRecord {
    pub id: String,
    pub label: String,
    pub pid: u32,
    pub project_path: PathBuf,
    pub started_at: String,
    pub log_path: PathBuf,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct SessionManifest {
    #[serde(default)]
    sessions: Vec<SessionRecord>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ReactorStampKey {
    root: PathBuf,
    module_rel: String,
    jdk_home: PathBuf,
    maven_home: Option<PathBuf>,
    maven_profiles: Vec<String>,
    extra_args: Vec<String>,
}

#[derive(Clone, Debug)]
struct ReactorBuildStamp {
    snapshot: ReactorSnapshot,
    build_started_at: SystemTime,
}

struct PendingStep {
    program: PathBuf,
    args: Vec<String>,
    cwd: PathBuf,
    jdk_home: PathBuf,
    jdk_name: String,
    jdk_version: String,
    maven_home: Option<PathBuf>,
    envs: Vec<(String, String)>,
    color_output: bool,
    gradle_jvm_opts: Option<String>,
    reactor_stamp: Option<(ReactorStampKey, ReactorBuildStamp)>,
}

pub struct Managed {
    pub id: String,
    pub label: String,
    pub pid: u32,
    pub state: RunState,
    pub project_path: PathBuf,
    pub started_at: String,
    pub logs: LogBuf,
    pub log_path: PathBuf,
    started_flag: Arc<AtomicBool>,
    active_readers: Arc<AtomicUsize>,
    tailer_stop: StopSignal,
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

pub struct Runner {
    pub managed: HashMap<String, Managed>,
    capacity: usize,
    dirty: Arc<AtomicBool>,
    /// Tracks successful reactor pre-builds keyed by reactor/module/toolchain/flags
    /// so unchanged upstream reactor trees skip redundant `mvn install` cycles.
    reactor_stamps: HashMap<ReactorStampKey, ReactorBuildStamp>,
}

impl Default for Runner {
    fn default() -> Self {
        Self::new(2000)
    }
}

pub struct LaunchJob {
    pub project: Project,
    pub cfg: LaunchConfig,
    pub jdk: Jdk,
    pub maven: Option<Maven>,
    pub app_cfg: AppConfig,
    pub override_cfg: Option<LaunchOverride>,
    pub eco_mode: bool,
    pub force_build: bool,
    pub skip_build: bool,
    capacity: usize,
    dirty: Arc<AtomicBool>,
    reactor_stamps: HashMap<ReactorStampKey, ReactorBuildStamp>,
}

pub struct StopHandle {
    managed: Managed,
    dirty: Arc<AtomicBool>,
}

impl StopHandle {
    pub fn pid(&self) -> u32 {
        self.managed.pid
    }
}

impl Runner {
    pub fn new(capacity: usize) -> Self {
        Self {
            managed: HashMap::new(),
            capacity,
            dirty: Arc::new(AtomicBool::new(false)),
            reactor_stamps: HashMap::new(),
        }
    }

    /// Returns true (and clears the flag) if any background reader or state transition
    /// modified log buffers since the last check.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn dirty_handle(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.dirty)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn build_launch_job(
        &self,
        project: Project,
        cfg: LaunchConfig,
        jdk: Jdk,
        maven: Option<Maven>,
        app_cfg: AppConfig,
        override_cfg: Option<LaunchOverride>,
        eco_mode: bool,
        force_build: bool,
        skip_build: bool,
    ) -> LaunchJob {
        LaunchJob {
            project,
            cfg,
            jdk,
            maven,
            app_cfg,
            override_cfg,
            eco_mode,
            force_build,
            skip_build,
            capacity: self.capacity,
            dirty: Arc::clone(&self.dirty),
            reactor_stamps: self.reactor_stamps.clone(),
        }
    }

    pub fn insert_managed(&mut self, managed: Managed) -> String {
        let id = managed.id.clone();
        if let Some(old) = self.managed.remove(&id) {
            signal_tailer_stop(&old.tailer_stop);
            let _ = std::fs::remove_file(&old.log_path);
        }
        self.dirty.store(true, Ordering::Release);
        self.managed.insert(id.clone(), managed);
        id
    }

    /// Execute the full launch preparation (reactor detection, source tree snapshot,
    /// Maven profile resolution, and subprocess spawn). Safe to run on a background thread.
    pub fn execute_launch_job(job: LaunchJob) -> Result<Managed> {
        let project = &job.project;
        let cfg = &job.cfg;
        let jdk = &job.jdk;
        let maven = job.maven.as_ref();
        let app_cfg = &job.app_cfg;
        let id = format!("{}::{}", project.path.display(), cfg.name);

        let configured_workdir = cfg.module_dir.clone().filter(|d| d.is_dir());
        let cwd = if project.build == BuildTool::Maven {
            match configured_workdir.as_ref() {
                Some(d) if d.join("pom.xml").is_file() && find_maven_reactor(d).is_some() => {
                    d.clone()
                }
                _ if project.path.join("pom.xml").is_file() => project.path.clone(),
                Some(d) => d.clone(),
                None => project.path.clone(),
            }
        } else {
            configured_workdir
                .clone()
                .unwrap_or_else(|| project.path.clone())
        };
        let requested_skip = job.skip_build && !job.force_build;
        let has_classes = !requested_skip || has_compiled_classes(project.build, &cwd);
        let effective_skip_build = requested_skip && has_classes;
        let no_build_fallback = requested_skip && !has_classes;
        let effective_opts = LaunchOptions {
            override_cfg: job.override_cfg.as_ref(),
            eco_mode: job.eco_mode,
            force_build: job.force_build,
            skip_build: effective_skip_build,
        };
        let inv = build_invocation_with_options(project, cfg, maven, app_cfg, &effective_opts);
        let mut run_program = inv.program;
        let mut run_args = inv.args;
        if project.build == BuildTool::Maven
            && let Some(ref wd) = configured_workdir
            && wd != &cwd
            && !run_args
                .iter()
                .any(|a| a.starts_with("-Dspring-boot.run.workingDirectory="))
        {
            run_args.push(format!(
                "-Dspring-boot.run.workingDirectory={}",
                wd.display()
            ));
        }
        let gradle_jvm_opts = inv.gradle_jvm_opts;

        let reactor = (project.build == BuildTool::Maven && app_cfg.build_reactor_deps)
            .then(|| find_maven_reactor(&cwd))
            .flatten();
        let active_profiles_str = effective_opts
            .override_cfg
            .map(|o| o.profiles.trim())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| cfg.active_profiles.trim());
        let maven_profiles = if project.build == BuildTool::Maven && !active_profiles_str.is_empty()
        {
            matching_maven_profiles(
                &cwd,
                reactor.as_ref().map(|r| r.root.as_path()),
                active_profiles_str,
            )
        } else {
            Vec::new()
        };

        let logs: LogBuf = Arc::new(Mutex::new(VecDeque::with_capacity(job.capacity.min(4096))));
        let started_flag = Arc::new(AtomicBool::new(false));
        let active_readers = Arc::new(AtomicUsize::new(0));
        let maven_home = maven.map(|m| m.home.clone());
        let log_path = allocate_session_log_path(&project.name)?;

        let mut skip_reactor = effective_skip_build;
        let mut reactor_snapshot_now: Option<ReactorSnapshot> = None;
        let stamp_key = reactor.as_ref().map(|r| ReactorStampKey {
            root: r.root.clone(),
            module_rel: r.module_rel.clone(),
            jdk_home: jdk.home.clone(),
            maven_home: maven_home.clone(),
            maven_profiles: maven_profiles.clone(),
            extra_args: app_cfg.extra_args.clone(),
        });
        if !effective_skip_build
            && let (Some(r), Some(key)) = (reactor.as_ref(), stamp_key.as_ref())
        {
            reactor_snapshot_now = reactor_source_snapshot(&r.root);
            if !job.force_build
                && let Some(stamp) = job.reactor_stamps.get(key)
                && let Some(ref cur) = reactor_snapshot_now
                && cur == &stamp.snapshot
                && cur.latest_mtime < stamp.build_started_at
            {
                skip_reactor = true;
            }
        }

        if no_build_fallback {
            push_line(
                &logs,
                job.capacity,
                "[no-build fallback] compiled classes not found, building before launch".into(),
                &job.dirty,
            );
        }

        let (child, tailer_stop, next_step) = if let Some(ref reactor) = reactor
            && !skip_reactor
        {
            let build_started_at = SystemTime::now();
            let (build_program, build_args) = build_reactor_invocation_with_profiles(
                reactor,
                &run_program,
                maven,
                app_cfg,
                &maven_profiles,
            );
            if maven.is_none() && run_program.components().count() == 1 {
                run_program = build_program.clone();
            }
            push_line(
                &logs,
                job.capacity,
                format!(
                    "[pre-build] compiling reactor dependencies for {}",
                    reactor.module_rel
                ),
                &job.dirty,
            );
            push_line(
                &logs,
                job.capacity,
                format!("$ {} {}", build_program.display(), build_args.join(" ")),
                &job.dirty,
            );
            push_line(
                &logs,
                job.capacity,
                format!(
                    "  JDK {} ({}) | cwd {}",
                    jdk.name,
                    jdk.version,
                    reactor.root.display()
                ),
                &job.dirty,
            );
            let (child, stop_sig) = spawn_process(
                &SpawnTarget {
                    program: &build_program,
                    args: &build_args,
                    cwd: &reactor.root,
                    jdk_home: &jdk.home,
                    maven_home: maven_home.as_deref(),
                    envs: &cfg.envs,
                    color_output: app_cfg.color_output,
                    gradle_jvm_opts: None,
                    log_path: &log_path,
                },
                &logs,
                &started_flag,
                &active_readers,
                &job.dirty,
                job.capacity,
                false,
            )?;
            let reactor_stamp = stamp_key.zip(reactor_snapshot_now).map(|(key, snapshot)| {
                (
                    key,
                    ReactorBuildStamp {
                        snapshot,
                        build_started_at,
                    },
                )
            });
            let next = PendingStep {
                program: run_program,
                args: run_args,
                cwd,
                jdk_home: jdk.home.clone(),
                jdk_name: jdk.name.clone(),
                jdk_version: jdk.version.clone(),
                maven_home,
                envs: cfg.envs.clone(),
                color_output: app_cfg.color_output,
                gradle_jvm_opts,
                reactor_stamp,
            };
            (child, stop_sig, Some(next))
        } else {
            if effective_skip_build {
                if let Some(ref r) = reactor {
                    let (build_program, _) =
                        build_reactor_invocation(r, &run_program, maven, app_cfg);
                    if maven.is_none() && run_program.components().count() == 1 {
                        run_program = build_program;
                    }
                }
                push_line(
                    &logs,
                    job.capacity,
                    "[no-build] skipping reactor pre-build and source compilation (press x -> Force Rebuild)"
                        .into(),
                    &job.dirty,
                );
            } else if skip_reactor {
                if let Some(ref r) = reactor {
                    let (build_program, _) =
                        build_reactor_invocation(r, &run_program, maven, app_cfg);
                    if maven.is_none() && run_program.components().count() == 1 {
                        run_program = build_program;
                    }
                }
                push_line(
                    &logs,
                    job.capacity,
                    "[pre-build skipped] reactor sources unchanged since last build (press x -> Force Rebuild)"
                        .into(),
                    &job.dirty,
                );
            }
            push_line(
                &logs,
                job.capacity,
                format!("$ {} {}", run_program.display(), run_args.join(" ")),
                &job.dirty,
            );
            push_line(
                &logs,
                job.capacity,
                format!(
                    "  JDK {} ({}) | cwd {}",
                    jdk.name,
                    jdk.version,
                    cwd.display()
                ),
                &job.dirty,
            );
            let (child, stop_sig) = spawn_process(
                &SpawnTarget {
                    program: &run_program,
                    args: &run_args,
                    cwd: &cwd,
                    jdk_home: &jdk.home,
                    maven_home: maven_home.as_deref(),
                    envs: &cfg.envs,
                    color_output: app_cfg.color_output,
                    gradle_jvm_opts: gradle_jvm_opts.as_deref(),
                    log_path: &log_path,
                },
                &logs,
                &started_flag,
                &active_readers,
                &job.dirty,
                job.capacity,
                true,
            )?;
            (child, stop_sig, None)
        };

        let pid = child.id();
        let label = format!("{} / {}", project.name, cfg.name);
        job.dirty.store(true, Ordering::Release);
        Ok(Managed {
            id,
            label,
            pid,
            state: RunState::Starting,
            project_path: project.path.clone(),
            started_at: chrono::Local::now().format("%H:%M:%S").to_string(),
            logs,
            log_path,
            started_flag,
            active_readers,
            tailer_stop,
            exited_at: None,
            next_step,
            child,
        })
    }

    #[cfg(test)]
    pub fn launch(
        &mut self,
        project: &Project,
        cfg: &LaunchConfig,
        jdk: &Jdk,
        maven: Option<&Maven>,
        app_cfg: &AppConfig,
    ) -> Result<String> {
        let build_mode = app_cfg.effective_build_mode();
        self.launch_with_options(
            project,
            cfg,
            jdk,
            maven,
            app_cfg,
            LaunchOptions {
                override_cfg: None,
                eco_mode: app_cfg.eco_mode,
                force_build: build_mode == crate::config::BuildMode::Always,
                skip_build: build_mode == crate::config::BuildMode::Skip,
            },
        )
    }

    pub fn launch_with_options(
        &mut self,
        project: &Project,
        cfg: &LaunchConfig,
        jdk: &Jdk,
        maven: Option<&Maven>,
        app_cfg: &AppConfig,
        opts: LaunchOptions<'_>,
    ) -> Result<String> {
        let id = format!("{}::{}", project.path.display(), cfg.name);
        if let Some(m) = self.managed.get(&id) {
            if m.state == RunState::Running || m.state == RunState::Starting {
                anyhow::bail!("already running: {}", m.label);
            }
            if let Some(old) = self.managed.remove(&id) {
                signal_tailer_stop(&old.tailer_stop);
                let _ = std::fs::remove_file(&old.log_path);
            }
        }
        let job = self.build_launch_job(
            project.clone(),
            cfg.clone(),
            jdk.clone(),
            maven.cloned(),
            app_cfg.clone(),
            opts.override_cfg.cloned(),
            opts.eco_mode,
            opts.force_build,
            opts.skip_build,
        );
        let managed = Self::execute_launch_job(job)?;
        Ok(self.insert_managed(managed))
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
                signal_tailer_stop(&m.tailer_stop);
                // Brief spin so fast exits drain final bytes without stalling a UI frame.
                let wait_start = Instant::now();
                while m.active_readers.load(Ordering::Acquire) > 0
                    && wait_start.elapsed() < Duration::from_millis(12)
                {
                    std::thread::sleep(Duration::from_millis(2));
                }
                let exited_at = *m.exited_at.get_or_insert_with(Instant::now);
                let readers_done = m.active_readers.load(Ordering::Acquire) == 0;
                if !readers_done && exited_at.elapsed() < Duration::from_millis(300) {
                    continue;
                }
                if let Some(step) = m.next_step.take() {
                    if !status.success() {
                        m.state = RunState::Failed;
                        res.changed = true;
                        res.newly_failed.push(m.id.clone());
                        push_line(
                            &m.logs,
                            self.capacity,
                            format!("[pre-build failed: {status}]"),
                            &self.dirty,
                        );
                        let _ = std::fs::remove_file(&m.log_path);
                        continue;
                    }
                    if let Some((key, stamp)) = step.reactor_stamp {
                        self.reactor_stamps.insert(key, stamp);
                    }
                    push_line(
                        &m.logs,
                        self.capacity,
                        "[pre-build succeeded] starting application...".into(),
                        &self.dirty,
                    );
                    push_line(
                        &m.logs,
                        self.capacity,
                        format!("$ {} {}", step.program.display(), step.args.join(" ")),
                        &self.dirty,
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
                        &self.dirty,
                    );
                    m.started_flag.store(false, Ordering::Relaxed);
                    match spawn_process(
                        &SpawnTarget {
                            program: &step.program,
                            args: &step.args,
                            cwd: &step.cwd,
                            jdk_home: &step.jdk_home,
                            maven_home: step.maven_home.as_deref(),
                            envs: &step.envs,
                            color_output: step.color_output,
                            gradle_jvm_opts: step.gradle_jvm_opts.as_deref(),
                            log_path: &m.log_path,
                        },
                        &m.logs,
                        &m.started_flag,
                        &m.active_readers,
                        &self.dirty,
                        self.capacity,
                        true,
                    ) {
                        Ok((child, stop_sig)) => {
                            let old_pid = m.pid;
                            let new_pid = child.id();
                            m.pid = new_pid;
                            m.child = child;
                            m.tailer_stop = stop_sig;
                            m.exited_at = None;
                            res.changed = true;
                            if old_pid != new_pid {
                                res.pid_updates.push((old_pid, new_pid));
                            }
                        }
                        Err(e) => {
                            m.state = RunState::Failed;
                            res.changed = true;
                            res.newly_failed.push(m.id.clone());
                            push_line(
                                &m.logs,
                                self.capacity,
                                format!("[launch failed: {e:#}]"),
                                &self.dirty,
                            );
                            let _ = std::fs::remove_file(&m.log_path);
                        }
                    }
                    continue;
                }
                if status.success() {
                    m.state = RunState::Exited;
                } else {
                    m.state = RunState::Failed;
                    res.newly_failed.push(m.id.clone());
                }
                res.changed = true;
                push_line(
                    &m.logs,
                    self.capacity,
                    format!("[process exited: {status}]"),
                    &self.dirty,
                );
                let _ = std::fs::remove_file(&m.log_path);
                continue;
            }
            if m.next_step.is_none()
                && m.state != RunState::Running
                && m.started_flag.load(Ordering::Relaxed)
            {
                m.state = RunState::Running;
                res.changed = true;
                self.dirty.store(true, Ordering::Release);
            }
        }
        res
    }

    /// Instantly detach a managed process from the runner map so termination can run
    /// on a background worker thread without blocking the TUI event loop.
    pub fn take_for_stop(&mut self, id: &str) -> Option<StopHandle> {
        let mut m = self.managed.remove(id)?;
        if !matches!(m.child.try_wait(), Ok(Some(_))) {
            push_line(
                &m.logs,
                self.capacity,
                "[stop requested]".into(),
                &self.dirty,
            );
        }
        self.dirty.store(true, Ordering::Release);
        Some(StopHandle {
            managed: m,
            dirty: Arc::clone(&self.dirty),
        })
    }

    /// Perform the blocking graceful-stop + cleanup for a detached `StopHandle`.
    /// Safe to execute on a background worker thread.
    pub fn execute_stop_handle(mut handle: StopHandle, extra_pid: Option<u32>) -> Result<()> {
        let pid = handle.managed.pid;
        let mut kill_res = Ok(());
        if !matches!(handle.managed.child.try_wait(), Ok(Some(_))) {
            kill_res = stop_child_gracefully(&mut handle.managed.child, pid);
        }
        if let Some(jpid) = extra_pid
            && jpid != pid
        {
            let _ = Self::stop_external(jpid);
        }
        signal_tailer_stop(&handle.managed.tailer_stop);
        let _ = std::fs::remove_file(&handle.managed.log_path);
        remove_session_record_by_pid(&default_manifest_path(), pid);
        handle.dirty.store(true, Ordering::Release);
        kill_res
    }

    pub fn stop(&mut self, id: &str) -> Result<()> {
        let Some(handle) = self.take_for_stop(id) else {
            anyhow::bail!("no managed process: {id}");
        };
        Self::execute_stop_handle(handle, None)
    }

    /// Stop a process that was started outside this TUI (e.g. from IDEA or detached).
    pub fn stop_external(pid: u32) -> Result<()> {
        let res = kill_tree_graceful_pid(pid);
        remove_session_record_by_pid(&default_manifest_path(), pid);
        res
    }

    /// Persist a single live managed process into `manifest_path` so concurrent
    /// `tspb` TUI / MCP clients can immediately discover and tail its live console log.
    pub fn record_live_session_to(&self, id: &str, manifest_path: &Path) {
        let Some(m) = self.managed.get(id) else {
            return;
        };
        if matches!(m.state, RunState::Starting | RunState::Running) && m.log_path.is_file() {
            persist_detached_records(
                manifest_path,
                vec![SessionRecord {
                    id: m.id.clone(),
                    label: m.label.clone(),
                    pid: m.pid,
                    project_path: m.project_path.clone(),
                    started_at: m.started_at.clone(),
                    log_path: m.log_path.clone(),
                }],
            );
        }
    }

    /// Leave processes running when the TUI detaches. Because child stdout/stderr
    /// write directly to session log files on disk (never anonymous pipes),
    /// exiting `tspb` never breaks the subprocess output stream, and the next
    /// `tspb` invocation re-attaches live logs from `sessions.toml`.
    pub fn detach_all(&mut self) {
        self.detach_all_to(&default_manifest_path());
    }

    pub fn detach_all_to(&mut self, manifest_path: &Path) {
        let mut live_records = Vec::new();
        for m in self.managed.values() {
            signal_tailer_stop(&m.tailer_stop);
            if matches!(m.state, RunState::Starting | RunState::Running) && m.log_path.is_file() {
                live_records.push(SessionRecord {
                    id: m.id.clone(),
                    label: m.label.clone(),
                    pid: m.pid,
                    project_path: m.project_path.clone(),
                    started_at: m.started_at.clone(),
                    log_path: m.log_path.clone(),
                });
            } else {
                let _ = std::fs::remove_file(&m.log_path);
            }
        }
        if !live_records.is_empty() {
            persist_detached_records(manifest_path, live_records);
        }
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
            self.dirty.store(true, Ordering::Release);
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
            self.dirty.store(true, Ordering::Release);
        }
    }
}

pub(crate) struct BuiltInvocation {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub gradle_jvm_opts: Option<String>,
}

#[cfg(test)]
pub(crate) fn build_invocation(
    project: &Project,
    cfg: &LaunchConfig,
    maven: Option<&Maven>,
    app_cfg: &AppConfig,
) -> (PathBuf, Vec<String>) {
    let build_mode = app_cfg.effective_build_mode();
    let built = build_invocation_with_options(
        project,
        cfg,
        maven,
        app_cfg,
        &LaunchOptions {
            override_cfg: None,
            eco_mode: app_cfg.eco_mode,
            force_build: build_mode == crate::config::BuildMode::Always,
            skip_build: build_mode == crate::config::BuildMode::Skip,
        },
    );
    (built.program, built.args)
}

pub(crate) fn build_invocation_with_options(
    project: &Project,
    cfg: &LaunchConfig,
    maven: Option<&Maven>,
    app_cfg: &AppConfig,
    opts: &LaunchOptions<'_>,
) -> BuiltInvocation {
    let program = match project.build {
        BuildTool::Gradle => {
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
        BuildTool::Maven => {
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

    let ov = opts.override_cfg;
    let ov_profiles = ov.map(|o| o.profiles.trim()).filter(|s| !s.is_empty());
    let ov_config_file = ov.and_then(|o| o.config_file.as_deref());
    let profiles = ov_profiles.unwrap_or_else(|| cfg.active_profiles.trim());

    let mut vm_tokens: Vec<String> = Vec::new();
    if !cfg.vm_options.trim().is_empty() {
        let mut strip_prefixes: Vec<&str> = Vec::new();
        if ov_profiles.is_some() {
            strip_prefixes.push("-Dspring.profiles.active=");
        }
        if ov_config_file.is_some() {
            strip_prefixes.push("-Dspring.config.additional-location=");
            strip_prefixes.push("-Dspring.config.location=");
        }
        let base_vm = if strip_prefixes.is_empty() {
            cfg.vm_options.trim().to_string()
        } else {
            strip_flag_tokens(&cfg.vm_options, &strip_prefixes)
        };
        if !base_vm.is_empty() {
            vm_tokens.push(base_vm);
        }
    }
    if let Some(o) = ov
        && !o.vm_options.trim().is_empty()
    {
        vm_tokens.push(o.vm_options.trim().to_string());
    }
    // Mirror IntelliJ IDEA's active profile / config location injection via JVM
    // system properties as well, so Spring Cloud `bootstrap.yml`, Nacos, Logback,
    // and main classes that omit forwarding `args` all receive the switched config.
    if !profiles.is_empty() {
        let joined_vm = vm_tokens.join(" ").to_lowercase();
        if !joined_vm.contains("-dspring.profiles.active=") {
            vm_tokens.push(format!("-Dspring.profiles.active={profiles}"));
        }
    }
    if let Some(cfg_path) = ov_config_file {
        let joined_vm = vm_tokens.join(" ").to_lowercase();
        if !joined_vm.contains("-dspring.config.additional-location=") {
            vm_tokens.push(format_spring_config_arg(
                "-Dspring.config.additional-location",
                cfg_path,
                &project.path,
            ));
        }
    }
    if opts.eco_mode || app_cfg.eco_mode {
        let joined_vm = vm_tokens.join(" ");
        if !joined_vm.contains("-Xmx") && !joined_vm.contains("MaxRAMPercentage") {
            vm_tokens.push("-Xms64m -Xmx256m".into());
        }
        if !joined_vm.contains("TieredStopAtLevel") {
            vm_tokens.push("-XX:TieredStopAtLevel=1".into());
        }
        if !joined_vm.contains("MaxMetaspaceSize") {
            vm_tokens.push("-XX:MaxMetaspaceSize=192m".into());
        }
        if !joined_vm.contains("spring.jmx.enabled") {
            vm_tokens.push("-Dspring.jmx.enabled=false".into());
        }
    }
    let effective_vm = vm_tokens.join(" ");

    let mut arg_tokens: Vec<String> = Vec::new();
    if !cfg.program_args.trim().is_empty() {
        let mut strip_prefixes: Vec<&str> = Vec::new();
        if ov_profiles.is_some() {
            strip_prefixes.push("--spring.profiles.active=");
        }
        if ov_config_file.is_some() {
            strip_prefixes.push("--spring.config.additional-location=");
            strip_prefixes.push("--spring.config.location=");
        }
        let base_args = if strip_prefixes.is_empty() {
            cfg.program_args.trim().to_string()
        } else {
            strip_flag_tokens(&cfg.program_args, &strip_prefixes)
        };
        if !base_args.is_empty() {
            arg_tokens.push(base_args);
        }
    }
    if let Some(o) = ov {
        if let Some(cfg_path) = o.config_file.as_deref() {
            arg_tokens.push(format_spring_config_arg(
                "--spring.config.additional-location",
                cfg_path,
                &project.path,
            ));
        }
        if let Some(port) = o.port {
            arg_tokens.push(format!("--server.port={port}"));
        }
        if !o.extra_args.trim().is_empty() {
            arg_tokens.push(o.extra_args.trim().to_string());
        }
    }
    let effective_program_args = arg_tokens.join(" ");

    let mut args: Vec<String> = Vec::new();
    let mut gradle_jvm_opts = None;
    let mut merged_maven_profiles: Vec<String> = Vec::new();

    match project.build {
        BuildTool::Maven => {
            args.push("spring-boot:run".into());
            if !profiles.is_empty() {
                let reactor_info = find_maven_reactor(&project.path);
                let matched = matching_maven_profiles(
                    &project.path,
                    reactor_info.as_ref().map(|r| r.root.as_path()),
                    profiles,
                );
                if !matched.is_empty() {
                    for p in matched {
                        push_profiles(&mut merged_maven_profiles, &p);
                    }
                    if let Some(ref r) = reactor_info {
                        for (pid, _) in &r.required_profiles {
                            let already = merged_maven_profiles
                                .iter()
                                .any(|p| p.trim_start_matches(['!', '-']) == pid);
                            if !already {
                                merged_maven_profiles.push(pid.clone());
                            }
                        }
                    }
                }
            }
            if opts.skip_build && !opts.force_build {
                for flag in ["-Dmaven.main.skip=true", "-Dmaven.test.skip=true"] {
                    let key = flag.split('=').next().unwrap_or(flag);
                    if !app_cfg.extra_args.iter().any(|a| a.starts_with(key)) {
                        args.push(flag.into());
                    }
                }
            }
            if cfg.origin != "auto"
                && let Some(main) = &cfg.main_class
            {
                args.push(format!("-Dspring-boot.run.main-class={main}"));
            }
            if !profiles.is_empty() {
                args.push(format!("-Dspring-boot.run.profiles={profiles}"));
            }
            if !effective_vm.is_empty() {
                args.push(format!("-Dspring-boot.run.jvmArguments={effective_vm}"));
            }
            if !effective_program_args.is_empty() {
                args.push(format!(
                    "-Dspring-boot.run.arguments={effective_program_args}"
                ));
            }
        }
        BuildTool::Gradle => {
            args.push("bootRun".into());
            if opts.skip_build && !opts.force_build {
                for task in [
                    "compileJava",
                    "compileKotlin",
                    "compileTestJava",
                    "compileTestKotlin",
                ] {
                    if !gradle_excludes_task(&app_cfg.extra_args, task) {
                        args.push("-x".into());
                        args.push(task.into());
                    }
                }
            }
            if let Some(main) = &cfg.main_class {
                args.push(format!("-PmainClass={main}"));
            }
            let mut gradle_boot_args = Vec::new();
            if !profiles.is_empty() {
                gradle_boot_args.push(format!("--spring.profiles.active={profiles}"));
            }
            if !effective_program_args.is_empty() {
                gradle_boot_args.push(effective_program_args);
            }
            if !gradle_boot_args.is_empty() {
                args.push(format!("--args={}", gradle_boot_args.join(" ")));
            }
            if !effective_vm.is_empty() {
                gradle_jvm_opts = Some(effective_vm);
            }
        }
    }
    let mut i = 0;
    while i < app_cfg.extra_args.len() {
        let extra = &app_cfg.extra_args[i];
        let lower = extra.to_lowercase();
        if project.build == BuildTool::Maven && !merged_maven_profiles.is_empty() {
            if matches!(extra.as_str(), "-P" | "--activate-profiles") {
                if let Some(next) = app_cfg.extra_args.get(i + 1) {
                    push_profiles(&mut merged_maven_profiles, next);
                    i += 2;
                    continue;
                }
            } else if let Some(p) = extra
                .strip_prefix("--activate-profiles=")
                .or_else(|| extra.strip_prefix("-P").filter(|s| !s.is_empty()))
            {
                push_profiles(&mut merged_maven_profiles, p);
                i += 1;
                continue;
            }
        }
        if ov_profiles.is_some()
            && (lower.starts_with("-dspring-boot.run.profiles=")
                || lower.starts_with("--spring.profiles.active=")
                || lower.starts_with("-dspring.profiles.active="))
        {
            i += 1;
            continue;
        }
        if ov_config_file.is_some()
            && (lower.starts_with("--spring.config.additional-location=")
                || lower.starts_with("--spring.config.location=")
                || lower.starts_with("-dspring.config.additional-location=")
                || lower.starts_with("-dspring.config.location="))
        {
            i += 1;
            continue;
        }
        args.push(extra.clone());
        i += 1;
    }
    if project.build == BuildTool::Maven && !merged_maven_profiles.is_empty() {
        args.push("-P".into());
        args.push(merged_maven_profiles.join(","));
    }
    BuiltInvocation {
        program,
        args,
        gradle_jvm_opts,
    }
}

fn format_spring_config_arg(flag_name: &str, config_file: &Path, project_dir: &Path) -> String {
    let resolved = if config_file.is_relative() {
        project_dir.join(config_file)
    } else {
        config_file.to_path_buf()
    };
    let normalized = resolved.to_string_lossy().replace('\\', "/");
    let flag = format!("{flag_name}=file:{normalized}");
    if flag.chars().any(char::is_whitespace) {
        format!("\"{}\"", flag.replace('"', "\\\""))
    } else {
        flag
    }
}

fn strip_flag_tokens(raw: &str, prefixes: &[&str]) -> String {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    for ch in raw.chars() {
        match quote {
            Some(q) if ch == q => {
                quote = None;
                cur.push(ch);
            }
            Some(_) => cur.push(ch),
            None if ch == '"' || ch == '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            None if ch.is_whitespace() => {
                if !cur.is_empty() {
                    tokens.push(std::mem::take(&mut cur));
                }
            }
            None => cur.push(ch),
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    let lower_prefixes: Vec<String> = prefixes.iter().map(|p| p.to_lowercase()).collect();
    tokens
        .into_iter()
        .filter(|tok| {
            let unquoted = tok.trim_matches(['"', '\'']).to_lowercase();
            !lower_prefixes.iter().any(|p| unquoted.starts_with(p))
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn gradle_excludes_task(extra_args: &[String], task: &str) -> bool {
    let mut i = 0;
    while i < extra_args.len() {
        let a = &extra_args[i];
        if (a == "-x" || a == "--exclude-task")
            && extra_args.get(i + 1).is_some_and(|next| next == task)
        {
            return true;
        }
        i += 1;
    }
    false
}

/// Returns true when the module already has compiled bytecode on disk so a
/// no-build launch can proceed without failing immediately with ClassNotFoundException.
pub(crate) fn has_compiled_classes(build: BuildTool, module_dir: &Path) -> bool {
    match build {
        BuildTool::Maven => dir_has_entries(&module_dir.join("target").join("classes")),
        BuildTool::Gradle => ["java", "kotlin", "groovy", "scala"].iter().any(|lang| {
            dir_has_entries(
                &module_dir
                    .join("build")
                    .join("classes")
                    .join(lang)
                    .join("main"),
            )
        }),
    }
}

fn dir_has_entries(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut it| it.next().is_some())
}

struct SpawnTarget<'a> {
    program: &'a Path,
    args: &'a [String],
    cwd: &'a Path,
    jdk_home: &'a Path,
    maven_home: Option<&'a Path>,
    envs: &'a [(String, String)],
    color_output: bool,
    gradle_jvm_opts: Option<&'a str>,
    log_path: &'a Path,
}

fn spawn_process(
    target: &SpawnTarget<'_>,
    logs: &LogBuf,
    started_flag: &Arc<AtomicBool>,
    active_readers: &Arc<AtomicUsize>,
    dirty: &Arc<AtomicBool>,
    capacity: usize,
    detect_started: bool,
) -> Result<(Child, StopSignal)> {
    let start_offset = std::fs::metadata(target.log_path)
        .map(|m| m.len())
        .unwrap_or(0);
    let out_file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(target.log_path)
        .with_context(|| format!("opening session log {}", target.log_path.display()))?;
    let err_file = out_file
        .try_clone()
        .context("cloning session log descriptor")?;
    let mut reader_file = std::fs::File::open(target.log_path)
        .with_context(|| format!("opening session log reader {}", target.log_path.display()))?;
    let _ = reader_file.seek(SeekFrom::Start(start_offset));

    let mut command = wrap_command(target.program, target.args, target.cwd);
    command
        .current_dir(target.cwd)
        .env("JAVA_HOME", target.jdk_home)
        .env("PATH", prepend_path(&target.jdk_home.join("bin")))
        .env_remove("JAVA_TOOL_OPTIONS")
        .env_remove("_JAVA_OPTIONS")
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));
    if let Some(m) = target.maven_home {
        command.env("MAVEN_HOME", m).env("M2_HOME", m);
    }
    if target.color_output
        && !target
            .envs
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("SPRING_OUTPUT_ANSI_ENABLED"))
    {
        command.env("SPRING_OUTPUT_ANSI_ENABLED", "ALWAYS");
    }
    if let Some(jvm_opts) = target.gradle_jvm_opts {
        command.env("JDK_JAVA_OPTIONS", jvm_opts);
    }
    for (k, v) in target.envs {
        if !k.trim().is_empty() {
            command.env(k, v);
        }
    }
    #[cfg(unix)]
    command.process_group(0);

    let child = command.spawn().with_context(|| {
        format!(
            "failed to launch {} {}",
            target.program.display(),
            target.args.join(" ")
        )
    })?;

    let stop_sig: StopSignal = Arc::new((Mutex::new(false), Condvar::new()));
    active_readers.fetch_add(1, Ordering::AcqRel);
    spawn_file_tailer(
        reader_file,
        logs.clone(),
        started_flag.clone(),
        active_readers.clone(),
        stop_sig.clone(),
        dirty.clone(),
        capacity,
        detect_started,
    );
    Ok((child, stop_sig))
}

fn signal_tailer_stop(sig: &StopSignal) {
    let mut guard = match sig.0.lock() {
        Ok(g) => g,
        Err(p) => p.into_inner(),
    };
    *guard = true;
    sig.1.notify_all();
}

#[allow(clippy::too_many_arguments)]
fn spawn_file_tailer(
    mut file: std::fs::File,
    buf: LogBuf,
    started: Arc<AtomicBool>,
    active_readers: Arc<AtomicUsize>,
    stop_signal: StopSignal,
    dirty: Arc<AtomicBool>,
    cap: usize,
    detect_started: bool,
) {
    std::thread::spawn(move || {
        let _guard = ReaderGuard(active_readers);
        let mut pending: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            loop {
                match file.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&chunk[..n]);
                        drain_pending_lines(
                            &mut pending,
                            false,
                            &buf,
                            &started,
                            &dirty,
                            cap,
                            detect_started,
                        );
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let guard = match stop_signal.0.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if *guard {
                drop(guard);
                while let Ok(n) = file.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    pending.extend_from_slice(&chunk[..n]);
                }
                drain_pending_lines(
                    &mut pending,
                    true,
                    &buf,
                    &started,
                    &dirty,
                    cap,
                    detect_started,
                );
                break;
            }
            let _ = stop_signal.1.wait_timeout(guard, Duration::from_millis(20));
        }
    });
}

fn drain_pending_lines(
    pending: &mut Vec<u8>,
    flush_tail: bool,
    buf: &LogBuf,
    started: &Arc<AtomicBool>,
    dirty: &Arc<AtomicBool>,
    cap: usize,
    detect_started: bool,
) {
    while let Some(pos) = pending.iter().position(|&b| b == b'\n') {
        let line_bytes: Vec<u8> = pending.drain(..=pos).collect();
        ingest_raw_line(
            &line_bytes[..line_bytes.len() - 1],
            buf,
            started,
            dirty,
            cap,
            detect_started,
        );
    }
    if flush_tail && !pending.is_empty() {
        let tail: Vec<u8> = std::mem::take(pending);
        ingest_raw_line(&tail, buf, started, dirty, cap, detect_started);
    }
}

fn ingest_raw_line(
    bytes: &[u8],
    buf: &LogBuf,
    started: &Arc<AtomicBool>,
    dirty: &Arc<AtomicBool>,
    cap: usize,
    detect_started: bool,
) {
    let trimmed = bytes.strip_suffix(b"\r").unwrap_or(bytes);
    let raw = decode_console_bytes(trimmed);
    let plain = plain_text(&raw);
    if plain.trim().is_empty() {
        return;
    }
    if detect_started {
        let lower = plain.to_lowercase();
        if (lower.contains("started ") && (lower.contains("seconds") || lower.contains(" in ")))
            || lower.contains("tomcat started on port")
            || lower.contains("netty started")
        {
            started.store(true, Ordering::Relaxed);
        }
    }
    push_line(buf, cap, raw, dirty);
}

/// Decode console or log bytes as UTF-8, falling back on Windows to GB18030 / system
/// ANSI code page so Chinese Windows Maven/javac/cmd output never turns into ``.
pub(crate) fn decode_console_bytes(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    #[cfg(windows)]
    {
        const CP_GB18030: u32 = 54936;
        const CP_ACP: u32 = 0;
        const MB_ERR_INVALID_CHARS: u32 = 0x0000_0008;
        for (cp, flags) in [(CP_GB18030, MB_ERR_INVALID_CHARS), (CP_ACP, 0)] {
            if let Some(decoded) = decode_win32_codepage(bytes, cp, flags) {
                return decoded;
            }
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(windows)]
fn decode_win32_codepage(bytes: &[u8], code_page: u32, flags: u32) -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MultiByteToWideChar(
            code_page: u32,
            dw_flags: u32,
            lp_multi_byte_str: *const u8,
            cb_multi_byte: i32,
            lp_wide_char_str: *mut u16,
            cch_wide_char: i32,
        ) -> i32;
    }

    if bytes.is_empty() {
        return Some(String::new());
    }
    let len = i32::try_from(bytes.len()).ok()?;
    let needed = unsafe {
        MultiByteToWideChar(
            code_page,
            flags,
            bytes.as_ptr(),
            len,
            std::ptr::null_mut(),
            0,
        )
    };
    if needed <= 0 {
        return None;
    }
    let mut wide = vec![0u16; needed as usize];
    let written = unsafe {
        MultiByteToWideChar(
            code_page,
            flags,
            bytes.as_ptr(),
            len,
            wide.as_mut_ptr(),
            needed,
        )
    };
    if written <= 0 {
        return None;
    }
    wide.truncate(written as usize);
    Some(String::from_utf16_lossy(&wide))
}

// ------------------------------------------------ detached session persistence

pub fn session_dir() -> PathBuf {
    std::env::temp_dir().join("tspb-sessions")
}

pub fn default_manifest_path() -> PathBuf {
    session_dir().join("sessions.toml")
}

fn allocate_session_log_path(project_name: &str) -> Result<PathBuf> {
    let dir = session_dir();
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("creating session directory {}", dir.display()))?;
    let slug: String = project_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(40)
        .collect();
    let seq = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(
        "tspb-{}-{}-{}.log",
        std::process::id(),
        seq,
        if slug.is_empty() { "app" } else { &slug }
    ));
    std::fs::File::create(&path)
        .with_context(|| format!("creating session log {}", path.display()))?;
    Ok(path)
}

fn read_manifest(manifest_path: &Path) -> SessionManifest {
    std::fs::read_to_string(manifest_path)
        .ok()
        .and_then(|raw| toml::from_str::<SessionManifest>(&raw).ok())
        .unwrap_or_default()
}

fn write_manifest(manifest_path: &Path, manifest: &SessionManifest) {
    if let Some(parent) = manifest_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if manifest.sessions.is_empty() {
        let _ = std::fs::remove_file(manifest_path);
        return;
    }
    if let Ok(serialized) = toml::to_string_pretty(manifest) {
        let tmp = manifest_path.with_extension("toml.tmp");
        if std::fs::write(&tmp, serialized).is_ok() {
            let _ = std::fs::rename(&tmp, manifest_path);
        }
    }
}

fn persist_detached_records(manifest_path: &Path, records: Vec<SessionRecord>) {
    let mut manifest = read_manifest(manifest_path);
    for rec in records {
        manifest
            .sessions
            .retain(|old| old.id != rec.id && old.pid != rec.pid);
        manifest.sessions.push(rec);
    }
    write_manifest(manifest_path, &manifest);
}

fn remove_session_record_by_pid(manifest_path: &Path, pid: u32) {
    if !manifest_path.is_file() {
        return;
    }
    let mut manifest = read_manifest(manifest_path);
    let before = manifest.sessions.len();
    manifest.sessions.retain(|s| {
        let matches = s.pid == pid;
        if matches {
            let _ = std::fs::remove_file(&s.log_path);
        }
        !matches
    });
    if manifest.sessions.len() != before {
        write_manifest(manifest_path, &manifest);
    }
}

/// Load detached sessions from `manifest_path`, prune entries whose OS processes are
/// no longer running (removing their stale log files), and return live records.
pub fn load_live_detached_sessions(
    manifest_path: &Path,
    running: &[RunningApp],
) -> Vec<SessionRecord> {
    if !manifest_path.is_file() {
        return Vec::new();
    }
    let manifest = read_manifest(manifest_path);
    let mut live = Vec::new();
    let mut changed = false;

    for rec in manifest.sessions {
        let still_alive =
            rec.log_path.is_file() && running.iter().any(|a| session_matches_running_app(&rec, a));
        if still_alive {
            live.push(rec);
        } else {
            changed = true;
            let _ = std::fs::remove_file(&rec.log_path);
        }
    }
    if changed {
        write_manifest(
            manifest_path,
            &SessionManifest {
                sessions: live.clone(),
            },
        );
    }
    live
}

pub fn session_matches_running_app(rec: &SessionRecord, app: &RunningApp) -> bool {
    if app.pid == rec.pid || app.ancestor_pids.contains(&rec.pid) {
        return true;
    }
    app.work_dir
        .as_deref()
        .is_some_and(|wd| wd == rec.project_path.as_path())
}

// ------------------------------------------------ Maven reactor pre-build

/// Build the pre-launch Maven reactor invocation that compiles and installs
/// upstream dependencies of the target module without repackaging fat jars.
pub(crate) fn build_reactor_invocation(
    reactor: &MavenReactor,
    run_program: &Path,
    maven: Option<&Maven>,
    app_cfg: &AppConfig,
) -> (PathBuf, Vec<String>) {
    build_reactor_invocation_with_profiles(reactor, run_program, maven, app_cfg, &[])
}

pub(crate) fn build_reactor_invocation_with_profiles(
    reactor: &MavenReactor,
    run_program: &Path,
    maven: Option<&Maven>,
    app_cfg: &AppConfig,
    maven_profiles: &[String],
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
    for p in maven_profiles {
        push_profiles(&mut explicit_profiles, p);
    }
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

/// Windows cannot CreateProcess a .cmd/.bat directly; wrap it with `cmd.exe /S /C`
/// and an extra outer quote pair via `raw_arg` so paths with spaces (e.g.
/// `C:\Program Files\...\mvn.cmd`) combined with quoted arguments containing spaces
/// (e.g. `-Dspring-boot.run.jvmArguments=...`) are never stripped mid-path by `cmd.exe`.
/// Other platforms (including Unix wrapper scripts) execute the program as-is.
fn wrap_command(program: &Path, args: &[String], cwd: &Path) -> Command {
    #[cfg(windows)]
    {
        let ext = program
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext == "cmd" || ext == "bat" {
            use std::os::windows::process::CommandExt;
            let mut c = Command::new("cmd.exe");
            c.arg("/S")
                .arg("/C")
                .raw_arg(windows_cmd_line(program, args));
            c.current_dir(cwd);
            return c;
        }
    }
    let _ = cwd;
    let mut c = Command::new(program);
    c.args(args);
    c
}

#[cfg(any(windows, test))]
pub(crate) fn windows_cmd_line(program: &Path, args: &[String]) -> String {
    let prog = program.to_string_lossy().replace('/', "\\");
    let mut inner = format!("\"{}\"", prog.trim_matches('"'));
    for arg in args {
        inner.push(' ');
        inner.push_str(&quote_cmd_arg(arg));
    }
    format!("\"{inner}\"")
}

#[cfg(any(windows, test))]
fn quote_cmd_arg(arg: &str) -> String {
    let needs_quotes = arg.is_empty()
        || arg.chars().any(|c| {
            matches!(
                c,
                ' ' | '\t' | '"' | '&' | '|' | '<' | '>' | '^' | '(' | ')'
            )
        });
    if !needs_quotes {
        return arg.to_string();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        match ch {
            '\\' => backslashes += 1,
            '"' => {
                out.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
                out.push(other);
            }
        }
    }
    out.extend(std::iter::repeat_n('\\', backslashes * 2));
    out.push('"');
    out
}

fn prepend_path(bin: &Path) -> String {
    let old = std::env::var("PATH").unwrap_or_default();
    let sep = if cfg!(windows) { ";" } else { ":" };
    format!("{}{sep}{old}", bin.display())
}

fn push_line(buf: &LogBuf, cap: usize, line: String, dirty: &Arc<AtomicBool>) {
    if let Ok(mut guard) = buf.lock() {
        while guard.len() >= cap.max(1) {
            guard.pop_front();
        }
        let stamp = chrono::Local::now().format("%H:%M:%S");
        guard.push_back(format!("[{stamp}] {line}"));
        dirty.store(true, Ordering::Release);
    }
}

struct ReaderGuard(Arc<AtomicUsize>);

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Two-phase graceful stop for a managed `Child`: request graceful termination first
/// so Spring Boot `@PreDestroy` and Nacos/Eureka deregistration hooks can run, then
/// escalate to force-kill if the process tree does not exit within the grace window,
/// never blocking indefinitely on a hung shutdown hook.
fn stop_child_gracefully(child: &mut Child, pid: u32) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let graceful = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if graceful.is_ok_and(|s| s.success()) {
            let deadline = Instant::now() + Duration::from_millis(800);
            while Instant::now() < deadline {
                if matches!(child.try_wait(), Ok(Some(_))) {
                    return Ok(());
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return Ok(());
        }
        let force = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("running taskkill")?;
        if !force.success() && !matches!(child.try_wait(), Ok(Some(_))) {
            anyhow::bail!("taskkill failed for pid {pid}");
        }
        let _ = child.wait();
        Ok(())
    }
    #[cfg(unix)]
    {
        let out = Command::new("kill")
            .args(["-TERM", "--", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .output()
            .context("sending SIGTERM to process group")?;
        if !out.status.success() && !matches!(child.try_wait(), Ok(Some(_))) {
            let err = String::from_utf8_lossy(&out.stderr);
            let err = err.trim();
            if err.is_empty() {
                anyhow::bail!("kill failed for process group {pid}");
            }
            anyhow::bail!("kill failed for process group {pid}: {err}");
        }
        let deadline = Instant::now() + Duration::from_millis(2000);
        while Instant::now() < deadline {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = Command::new("kill")
            .args(["-KILL", "--", &format!("-{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = child.wait();
        Ok(())
    }
}

fn kill_tree_graceful_pid(pid: u32) -> Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let graceful_ok = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if graceful_ok {
            std::thread::sleep(Duration::from_millis(250));
        }
        let status = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .context("running taskkill")?;
        if !status.success() && !graceful_ok {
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
            .or_else(|_| {
                Command::new("kill")
                    .args(["-TERM", &pid.to_string()])
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output()
            })
            .context("sending SIGTERM")?;
        if !out.status.success() {
            // Process may be an external JVM that is not a process-group leader; try plain PID.
            let plain = Command::new("kill")
                .args(["-TERM", &pid.to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .output()
                .context("sending SIGTERM to pid")?;
            if !plain.status.success() {
                let err = String::from_utf8_lossy(&plain.stderr);
                let err = err.trim();
                if err.is_empty() {
                    anyhow::bail!("kill failed for pid {pid}");
                }
                anyhow::bail!("kill failed for pid {pid}: {err}");
            }
        }
    }
    Ok(())
}

/// Extract the most likely root-cause diagnostic lines from a failed Spring Boot / Maven log.
pub fn extract_diagnosis(logs: &[String], max_lines: usize) -> Vec<String> {
    let causes = [
        "Caused by:",
        "APPLICATION FAILED TO START",
        "PortInUseException",
        "was already in use",
        "CommunicationsException",
        "Connection refused",
        "BindException",
        "init datasource error",
        "Error creating bean",
        "UnknownHostException",
    ];
    let plain: Vec<String> = logs.iter().map(|l| plain_text(l)).collect();
    let mut hints: Vec<String> = plain
        .iter()
        .filter(|l| causes.iter().any(|k| l.contains(k)) && !l.trim_start().starts_with("at "))
        .map(|l| l.trim().to_string())
        .collect();
    if hints.is_empty() {
        hints = plain
            .iter()
            .filter(|l| {
                l.contains("ERROR")
                    && !l.contains("[Help ")
                    && !l.contains("To see the full stack trace")
                    && !l.contains("Re-run Maven")
            })
            .map(|l| l.trim().to_string())
            .collect();
    }
    let start = hints.len().saturating_sub(max_lines);
    hints.drain(start..).collect()
}

/// Detect a TCP port bind conflict (`Port 8080 was already in use`, `BindException`,
/// `Address already in use`) from recent failure log lines.
pub(crate) fn extract_conflict_port(logs: &[String]) -> Option<u16> {
    for raw in logs.iter().rev().take(120) {
        let line = plain_text(raw);
        let lower = line.to_lowercase();
        // Spring Boot FailureAnalyzer: "Web server failed to start. Port 8080 was already in use."
        // or "Identify and stop the process that's listening on port 8080"
        if (lower.contains("already in use")
            || lower.contains("bindexception")
            || lower.contains("listening on port ")
            || lower.contains("failed to bind"))
            && let Some(p) = parse_port_after_keyword(&lower, "port ")
                .or_else(|| parse_port_after_keyword(&lower, "port:"))
                .or_else(|| parse_port_after_colon(&lower))
        {
            return Some(p);
        }
    }
    None
}

fn parse_port_after_keyword(lower: &str, kw: &str) -> Option<u16> {
    let mut rest = lower;
    while let Some(idx) = rest.find(kw) {
        let after = rest[idx + kw.len()..].trim_start();
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(port) = digits.parse::<u16>()
            && port > 0
        {
            return Some(port);
        }
        rest = &rest[idx + kw.len()..];
    }
    None
}

fn parse_port_after_colon(lower: &str) -> Option<u16> {
    // Match host:port patterns like `0.0.0.0:8080`, `[::]:8080`, `localhost:8080`, `/127.0.0.1:8080`,
    // ignoring `[HH:MM:SS]` timestamps at the start of log lines.
    let body = if lower.starts_with('[')
        && let Some(close) = lower.find(']')
    {
        &lower[close + 1..]
    } else {
        lower
    };
    for token in body.split_whitespace() {
        let clean = token.trim_matches(|c: char| {
            matches!(c, ',' | '.' | ';' | '(' | ')' | '\'' | '"' | '[' | ']')
        });
        if let Some((host, port_str)) = clean.rsplit_once(':')
            && !host.is_empty()
            && !host.chars().all(|c| c.is_ascii_digit())
            && let Ok(port) = port_str.parse::<u16>()
            && port >= 80
        {
            return Some(port);
        }
    }
    None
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
