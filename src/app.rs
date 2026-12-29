use crate::config::{BuildMode, Config};
use crate::event::Action;
use crate::model::*;
use crate::runner::{LaunchOptions, Managed, Runner, SessionRecord, StopHandle};
use crate::scan;
use anyhow::Result;
use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Services,
    Log,
}

impl Focus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Services => "SERVICES",
            Self::Log => "LIVE LOG",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LayoutMode {
    #[default]
    Stacked,
    Split,
}

impl LayoutMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Stacked => "Stacked",
            Self::Split => "Split",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::Stacked => Self::Split,
            Self::Split => Self::Stacked,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Filter,
    LogSearch,
    ProfilePicker,
    ConfigDrawer,
    ActionPalette,
    Help,
    ConfirmStop,
    ConfirmQuit,
    ConfirmKillPort,
    LogMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogMenuItem {
    ClearAll,
    InsertBlankLine,
    CopyLine,
    CopyAll,
    FollowTail,
    CycleLevel,
    SaveToFile,
}

impl LogMenuItem {
    pub const ALL: [Self; 7] = [
        Self::ClearAll,
        Self::InsertBlankLine,
        Self::CopyLine,
        Self::CopyAll,
        Self::FollowTail,
        Self::CycleLevel,
        Self::SaveToFile,
    ];

    pub fn label(self, has_selection: bool) -> &'static str {
        match self {
            Self::ClearAll => "Clear All",
            Self::InsertBlankLine => "Insert Blank Line",
            Self::CopyLine if has_selection => "Copy Selection",
            Self::CopyLine => "Copy Line",
            Self::CopyAll => "Copy All",
            Self::FollowTail => "Scroll to End",
            Self::CycleLevel => "Cycle Level Filter",
            Self::SaveToFile => "Save Log to File",
        }
    }

    pub fn shortcut(self) -> &'static str {
        match self {
            Self::ClearAll => "c",
            Self::InsertBlankLine => "Enter",
            Self::CopyLine => "y",
            Self::CopyAll => "Y",
            Self::FollowTail => "G",
            Self::CycleLevel => "L",
            Self::SaveToFile => "S",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct LogContextMenu {
    pub x: u16,
    pub y: u16,
    pub selected: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Hitboxes {
    pub tab_services: Rect,
    pub tab_running: Rect,
    pub list: Rect,
    pub log: Rect,
    pub log_menu: Rect,
}

#[derive(Clone, Debug)]
pub struct FileLogLine {
    pub seq: u64,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct FileLogState {
    pub pid: Option<u32>,
    pub path: PathBuf,
    pub last_read: Instant,
    pub last_len: u64,
    pub last_modified: Option<SystemTime>,
    pub ended_with_newline: bool,
    pub next_seq: u64,
    pub lines: VecDeque<FileLogLine>,
}

#[derive(Clone, Debug, Default)]
pub struct FileLogOverlay {
    pub cleared_before_seq: u64,
    pub blank_seqs: Vec<u64>,
}

#[derive(Clone, Debug)]
pub struct ProfilePickerState {
    pub project_idx: usize,
    pub project_name: String,
    pub items: Vec<SpringConfig>,
    pub selected: usize,
}

/// Unified Run Configuration Drawer (`c`), consolidating JDK, Maven, IDEA Run Config,
/// Profile/YML, Port, Build Mode, Eco Mode, VM Options, and Program Args into one screen.
#[derive(Clone, Debug)]
pub struct ConfigDraft {
    pub project_idx: usize,
    pub project_name: String,
    /// 0=profiles, 1=config_file, 2=port, 3=jdk, 4=maven, 5=idea_config, 6=build_mode, 7=eco, 8=vm, 9=args
    pub field: usize,
    pub profiles: String,
    pub config_file: String,
    pub port: String,
    /// `None` = Auto (resolved from IDEA run config / `.idea/misc.xml` / pom `<java.version>`).
    pub jdk_choice: Option<usize>,
    pub maven_idx: usize,
    pub config_idx: usize,
    pub build_mode: BuildMode,
    pub eco_mode: bool,
    pub vm_options: String,
    pub extra_args: String,
    pub discovered_profiles: Vec<String>,
    pub chip_cursor: usize,
}

impl ConfigDraft {
    pub const FIELD_COUNT: usize = 10;

    pub fn is_text_field(&self) -> bool {
        matches!(self.field, 0 | 1 | 2 | 8 | 9)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaletteActionKind {
    ResolvePortConflict,
    ForceRebuildLaunch,
    FastLaunch,
    OpenBrowser,
    ToggleEco,
    CycleBuildMode,
    ToggleLayout,
    SaveLog,
    InsertBlankLine,
    ClearLog,
    Rescan,
    ClearMarks,
    StopAllAndQuit,
}

#[derive(Clone, Debug)]
pub struct PaletteAction {
    pub kind: PaletteActionKind,
    pub title: String,
    pub desc: String,
    pub badge: &'static str,
    pub pinned: bool,
}

#[derive(Clone, Debug)]
pub struct PortConflict {
    pub project_idx: usize,
    pub project_name: String,
    pub port: u16,
    pub blocker_pid: u32,
    pub blocker_name: String,
}

#[derive(Clone, Debug)]
pub struct ActiveLogSnapshot {
    pub id: String,
    pub pid: Option<u32>,
    pub lines: Vec<String>,
    pub shared_counts: Option<(usize, usize)>,
}

pub type LogFileCache = RefCell<HashMap<(Option<usize>, Option<u32>), (Instant, Option<PathBuf>)>>;

enum LifecycleEvent {
    Launched {
        project_path: PathBuf,
        project_name: String,
        jdk_name: String,
        jdk_version: String,
        yml_tag: String,
        eco_mode: bool,
        force_build: bool,
        skip_build: bool,
        result: Result<Box<Managed>>,
    },
    Stopped {
        project_path: Option<PathBuf>,
        pid: u32,
        label: String,
        was_dead: bool,
        result: Result<()>,
    },
    BatchStopped {
        project_paths: Vec<PathBuf>,
        pids: Vec<u32>,
        stopped: usize,
    },
    PortConflictFound {
        conflict: Option<PortConflict>,
        port: u16,
    },
}

pub struct App {
    pub cfg: Config,
    pub inv: Inventory,
    pub runner: Runner,
    pub view: View,
    pub focus: Focus,
    pub layout: LayoutMode,
    pub mode: Mode,
    pub zoom: bool,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub filter: String,
    pub active_jdk: usize,
    pub jdk_pinned: bool,
    pub active_maven: usize,
    pub active_config: HashMap<String, usize>,
    pub eco_mode: bool,
    pub overrides: HashMap<PathBuf, LaunchOverride>,
    pub config_draft: Option<ConfigDraft>,
    pub profile_picker: Option<ProfilePickerState>,
    pub action_filter: String,
    pub action_selected: usize,
    pub marked_projects: HashSet<PathBuf>,
    pub detached_sessions: Vec<SessionRecord>,
    pub port_conflict: Option<PortConflict>,
    pub confirm_batch_pids: Vec<u32>,
    /// Per-project in-flight asynchronous lifecycle operations (Launch / Stop / Restart).
    pub busy_projects: HashMap<PathBuf, PendingOp>,
    /// External / managed PIDs currently being terminated in the background.
    pub busy_pids: HashSet<u32>,
    /// Per-project cooldown timestamps to debounce rapid double-taps (e.g. `r r`).
    pub lifecycle_cooldowns: HashMap<PathBuf, Instant>,
    /// Minimum interval between repeated lifecycle triggers on the same service.
    pub debounce_window: Duration,
    last_rescan_at: Option<Instant>,
    pub selected_log_id: Option<String>,
    pub selected_log_pid: Option<u32>,
    pub file_logs: HashMap<String, FileLogState>,
    pub file_log_overlays: HashMap<(String, Option<u32>), FileLogOverlay>,
    log_file_cache: LogFileCache,
    pub log_follow: bool,
    pub log_scroll: usize,
    /// Absolute index of the yank/scroll cursor inside the active log buffer.
    pub log_cursor: usize,
    pub log_search: String,
    pub log_level_filter: LogLevelFilter,
    /// The stream and pid the LOG pane showed last tick; a change resets scroll/follow.
    pub shown_log_id: Option<String>,
    pub shown_log_pid: Option<u32>,
    /// `v` anchors a visual line selection; `y` yanks anchor..cursor.
    pub visual_anchor: Option<usize>,
    /// Last yanked text (also the fallback when no OS clipboard is reachable).
    pub clipboard: Option<String>,
    /// Number of visible log lines, written by the renderer each frame.
    pub log_view_height: usize,
    /// Maps each visual row inside the LOG pane content area to a raw log line index.
    pub log_line_rows: Vec<usize>,
    /// Right-click IDEA-style context menu state for the LOG pane.
    pub log_menu: Option<LogContextMenu>,
    /// Current scroll offset of the Services list widget, written by the renderer.
    pub list_scroll_offset: usize,
    pub message: String,
    pub scan_root: PathBuf,
    pub confirm_pid: Option<u32>,
    pub quit_stop: bool,
    pub should_quit: bool,
    pub hitboxes: Hitboxes,
    pub last_proc_refresh: Instant,
    proc_scan_rx: Option<std::sync::mpsc::Receiver<Vec<RunningApp>>>,
    rescan_rx: Option<std::sync::mpsc::Receiver<Result<Inventory>>>,
    lifecycle_tx: std::sync::mpsc::Sender<LifecycleEvent>,
    lifecycle_rx: std::sync::mpsc::Receiver<LifecycleEvent>,
}

impl App {
    /// Wrap an inventory collected by the startup progress worker in UI state.
    pub fn from_inventory(cfg: Config, inv: Inventory) -> Self {
        let mut app = Self::with_inventory(cfg, inv);
        app.reattach_sessions_from(&crate::runner::default_manifest_path());
        let dir = app
            .scan_root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| app.scan_root.to_string_lossy().into_owned());
        app.message = if app.inv.projects.is_empty() && app.inv.running.is_empty() {
            format!("no Spring Boot app in {dir} · try --root DIR")
        } else {
            format!(
                "{} service(s) ready · j/k move · Enter start · Tab log · x actions · ? help",
                app.rows.len()
            )
        };
        app
    }

    pub fn reattach_sessions_from(&mut self, manifest_path: &Path) {
        self.detached_sessions =
            crate::runner::load_live_detached_sessions(manifest_path, &self.inv.running);
        if !self.detached_sessions.is_empty() {
            self.log_file_cache.borrow_mut().clear();
            self.rebuild_rows();
        }
    }

    /// Build UI state from a pre-built inventory (immediately focused on Services).
    pub fn with_inventory(mut cfg: Config, inv: Inventory) -> Self {
        cfg.normalize();
        let eco_mode = cfg.eco_mode;
        let (lifecycle_tx, lifecycle_rx) = std::sync::mpsc::channel();
        let mut app = Self {
            runner: Runner::new(cfg.log_capacity),
            inv,
            view: View::Services,
            focus: Focus::Services,
            layout: LayoutMode::Stacked,
            mode: Mode::Normal,
            zoom: false,
            rows: Vec::new(),
            selected: 0,
            filter: String::new(),
            active_jdk: 0,
            jdk_pinned: cfg.preferred_jdk.is_some(),
            active_maven: 0,
            active_config: HashMap::new(),
            eco_mode,
            overrides: HashMap::new(),
            config_draft: None,
            profile_picker: None,
            action_filter: String::new(),
            action_selected: 0,
            marked_projects: HashSet::new(),
            detached_sessions: Vec::new(),
            port_conflict: None,
            confirm_batch_pids: Vec::new(),
            busy_projects: HashMap::new(),
            busy_pids: HashSet::new(),
            lifecycle_cooldowns: HashMap::new(),
            debounce_window: Duration::from_millis(800),
            last_rescan_at: None,
            selected_log_id: None,
            selected_log_pid: None,
            file_logs: HashMap::new(),
            file_log_overlays: HashMap::new(),
            log_file_cache: RefCell::new(HashMap::new()),
            log_follow: true,
            log_scroll: 0,
            log_cursor: 0,
            log_search: String::new(),
            log_level_filter: LogLevelFilter::All,
            shown_log_id: None,
            shown_log_pid: None,
            visual_anchor: None,
            clipboard: None,
            log_view_height: 10,
            log_line_rows: Vec::new(),
            log_menu: None,
            list_scroll_offset: 0,
            message: String::new(),
            scan_root: cfg.effective_root(),
            confirm_pid: None,
            quit_stop: false,
            should_quit: false,
            hitboxes: Hitboxes::default(),
            last_proc_refresh: Instant::now(),
            proc_scan_rx: None,
            rescan_rx: None,
            lifecycle_tx,
            lifecycle_rx,
            cfg,
        };
        app.pick_default_tools();
        app.rebuild_rows();
        app.sync_log_target();
        app
    }

    pub fn is_editing(&self) -> bool {
        matches!(
            self.mode,
            Mode::Filter | Mode::LogSearch | Mode::ActionPalette | Mode::ConfigDrawer
        )
    }

    pub fn is_rescanning(&self) -> bool {
        self.rescan_rx.is_some()
    }

    pub fn has_pending_ops(&self) -> bool {
        !self.busy_projects.is_empty() || !self.busy_pids.is_empty()
    }

    pub fn total_running_memory_mb(&self) -> u64 {
        self.inv.running.iter().filter_map(|a| a.memory_mb).sum()
    }

    pub fn is_row_marked(&self, row: &Row) -> bool {
        match row.kind {
            RowKind::App {
                project: Some(pi), ..
            } => self
                .inv
                .projects
                .get(pi)
                .is_some_and(|p| self.marked_projects.contains(&p.path)),
            _ => false,
        }
    }

    fn pick_default_tools(&mut self) {
        if let Some(pref) = self.cfg.preferred_jdk.as_ref() {
            if let Some((i, _)) = find_jdk_by_name(&self.inv.jdks, pref) {
                self.active_jdk = i;
            }
        } else if let Some(i) = self
            .inv
            .projects
            .iter()
            .filter_map(|p| p.idea_jdk_name.as_deref())
            .find_map(|name| find_jdk_by_name(&self.inv.jdks, name).map(|(i, _)| i))
        {
            self.active_jdk = i;
        } else {
            let want = self
                .inv
                .projects
                .iter()
                .filter_map(|p| p.java_version)
                .max();
            self.active_jdk = want
                .and_then(|w| {
                    self.inv
                        .jdks
                        .iter()
                        .position(|j| jdk_major(&j.version) == Some(w))
                })
                .or_else(|| {
                    self.inv
                        .jdks
                        .iter()
                        .position(|j| jdk_major(&j.version).is_some_and(|v| v >= 17))
                })
                .unwrap_or(0);
        }
        if let Some(pref) = self.cfg.preferred_maven.as_ref() {
            if let Some(i) = self
                .inv
                .mavens
                .iter()
                .position(|m| m.name.to_lowercase().contains(&pref.to_lowercase()))
            {
                self.active_maven = i;
            }
        } else if let Some(i) = self
            .inv
            .mavens
            .iter()
            .position(|m| m.origin == Origin::Idea)
        {
            self.active_maven = i;
        }
    }

    // ---------------------------------------------------------------- unified rows

    fn match_running_project(&self, app: &RunningApp) -> Option<usize> {
        if let Some(wd) = app.work_dir.as_deref()
            && let Some(pi) = self.inv.projects.iter().position(|p| p.path == wd)
        {
            return Some(pi);
        }
        let main_class = app.main_class.as_str();
        let short = main_class.rsplit('.').next().unwrap_or(main_class);
        let cmd_norm = app.cmdline.replace('\\', "/").to_lowercase();
        let matches_main = |p: &Project| {
            p.main_class.as_deref() == Some(main_class)
                || p.launch_configs.iter().any(|c| {
                    c.main_class
                        .as_deref()
                        .is_some_and(|m| m == main_class || m.rsplit('.').next() == Some(short))
                })
        };

        let candidates: Vec<usize> = self
            .inv
            .projects
            .iter()
            .enumerate()
            .filter(|(_, p)| matches_main(p))
            .map(|(i, _)| i)
            .collect();

        if candidates.len() > 1 {
            if let Some(&pi) = candidates.iter().find(|&&i| {
                let p_norm = self.inv.projects[i]
                    .path
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_lowercase();
                !p_norm.is_empty() && cmd_norm.contains(&p_norm)
            }) {
                return Some(pi);
            }
            if let Some(&pi) = candidates.iter().find(|&&i| {
                let p = &self.inv.projects[i];
                p.launch_configs.iter().any(|c| {
                    c.main_class.as_deref() == Some(main_class)
                        && c.idea_module
                            .as_deref()
                            .is_some_and(|m| m.eq_ignore_ascii_case(&p.name))
                })
            }) {
                return Some(pi);
            }
        }
        if let Some(&first) = candidates.first() {
            return Some(first);
        }
        self.inv
            .projects
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&app.name))
    }

    fn managed_matches_running(&self, m: &crate::runner::Managed, a: &RunningApp) -> bool {
        if a.pid == m.pid || a.ancestor_pids.contains(&m.pid) {
            return true;
        }
        if let Some(wd) = a.work_dir.as_deref() {
            return wd == m.project_path.as_path();
        }
        self.match_running_project(a)
            .is_some_and(|pi| self.inv.projects[pi].path == m.project_path)
    }

    fn is_deduped_running_app(&self, a: &RunningApp) -> bool {
        if self.runner.find_by_pid(a.pid).is_some() {
            return true;
        }
        self.runner.managed.values().any(|m| {
            matches!(m.state, RunState::Starting | RunState::Running)
                && self.managed_matches_running(m, a)
        })
    }

    fn profile_badge_for_project(&self, pi: usize) -> (String, bool) {
        let Some(proj) = self.inv.projects.get(pi) else {
            return ("default".into(), false);
        };
        if let Some(ov) = self.overrides.get(&proj.path) {
            if let Some(ref cfg_file) = ov.config_file {
                let short = cfg_file
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| cfg_file.display().to_string());
                if !ov.profiles.trim().is_empty() {
                    return (format!("{short} ({})", ov.profiles.trim()), true);
                }
                return (short, true);
            }
            if !ov.profiles.trim().is_empty() {
                return (ov.profiles.trim().to_string(), true);
            }
        }
        if let Some(cfg) = self.config_of(pi)
            && !cfg.active_profiles.trim().is_empty()
        {
            return (cfg.active_profiles.trim().to_string(), false);
        }
        ("default".into(), false)
    }

    /// Build a unified, deduplicated Services list (live/failed services first, then idle projects).
    /// Each Spring Boot module appears once with its live runtime state, profile, port, and RAM.
    fn build_all_service_rows(&self) -> Vec<Row> {
        let mut live_rows: Vec<Row> = Vec::new();
        let mut idle_rows: Vec<Row> = Vec::new();
        let mut represented_projects: HashSet<usize> = HashSet::new();

        // 1. Managed processes started by this TUI (freshest state, including failed/building).
        let mut managed_list: Vec<_> = self.runner.managed.values().collect();
        managed_list.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.pid.cmp(&b.pid)));
        for m in managed_list {
            let pi = self
                .inv
                .projects
                .iter()
                .position(|p| p.path == m.project_path);
            if let Some(i) = pi {
                represented_projects.insert(i);
            }
            let matched_sys = self
                .inv
                .running
                .iter()
                .find(|a| self.managed_matches_running(m, a));
            let ov_port = pi
                .and_then(|i| self.overrides.get(&self.inv.projects[i].path))
                .and_then(|o| o.port);
            let mut ports = matched_sys.map(|a| a.ports.clone()).unwrap_or_default();
            let port_overridden = ports.is_empty() && ov_port.is_some();
            if ports.is_empty()
                && let Some(p) = ov_port
            {
                ports.push(p);
            }
            let (profile, profile_overridden) = pi
                .map(|i| self.profile_badge_for_project(i))
                .unwrap_or_else(|| ("default".into(), false));
            let port_conflict = self
                .port_conflict
                .as_ref()
                .is_some_and(|c| Some(c.project_idx) == pi && m.state == RunState::Failed);
            let label = pi
                .map(|i| self.inv.projects[i].name.clone())
                .unwrap_or_else(|| m.label.clone());
            let pending_op =
                pi.and_then(|i| self.busy_projects.get(&self.inv.projects[i].path).copied());
            live_rows.push(Row {
                kind: RowKind::App {
                    project: pi,
                    pid: Some(m.pid),
                },
                label,
                origin: Origin::Idea,
                state: m.state,
                building: m.is_building(),
                pending_op,
                profile,
                profile_overridden,
                ports,
                port_overridden,
                port_conflict,
                memory_mb: matched_sys.and_then(|a| a.memory_mb),
                managed: true,
                detail: format!("pid {} · started {}", m.pid, m.started_at),
            });
        }

        // 2. External or detached running Spring Boot JVMs not already represented by managed.
        for a in &self.inv.running {
            if self.is_deduped_running_app(a) {
                continue;
            }
            let pi = self.match_running_project(a);
            if let Some(i) = pi {
                represented_projects.insert(i);
            }
            let (profile, profile_overridden) = pi
                .map(|i| self.profile_badge_for_project(i))
                .unwrap_or_else(|| ("-".into(), false));
            let is_detached = self
                .detached_sessions
                .iter()
                .any(|s| crate::runner::session_matches_running_app(s, a));
            let label = pi
                .map(|i| self.inv.projects[i].name.clone())
                .unwrap_or_else(|| a.name.clone());
            let pending_op = if self.busy_pids.contains(&a.pid) {
                Some(PendingOp::Stopping)
            } else {
                pi.and_then(|i| self.busy_projects.get(&self.inv.projects[i].path).copied())
            };
            live_rows.push(Row {
                kind: RowKind::App {
                    project: pi,
                    pid: Some(a.pid),
                },
                label,
                origin: Origin::System,
                state: RunState::Running,
                building: false,
                pending_op,
                profile,
                profile_overridden,
                ports: a.ports.clone(),
                port_overridden: false,
                port_conflict: false,
                memory_mb: a.memory_mb,
                managed: is_detached,
                detail: if is_detached {
                    format!("pid {} · detached", a.pid)
                } else {
                    format!("pid {} · {}", a.pid, a.main_class)
                },
            });
        }

        // 3. Projects not currently in managed/running (busy ones stay pinned in live_rows!).
        for (i, p) in self.inv.projects.iter().enumerate() {
            if represented_projects.contains(&i) {
                continue;
            }
            let (profile, profile_overridden) = self.profile_badge_for_project(i);
            let ov_port = self.overrides.get(&p.path).and_then(|o| o.port);
            let ports = ov_port.into_iter().collect();
            let cfg_name = self
                .config_of(i)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "spring-boot:run".into());
            let pending_op = self.busy_projects.get(&p.path).copied();
            let row = Row {
                kind: RowKind::App {
                    project: Some(i),
                    pid: None,
                },
                label: p.name.clone(),
                origin: p.origin,
                state: if pending_op.is_some() {
                    RunState::Starting
                } else {
                    RunState::Idle
                },
                building: false,
                pending_op,
                profile,
                profile_overridden,
                ports,
                port_overridden: ov_port.is_some(),
                port_conflict: false,
                memory_mb: None,
                managed: true,
                detail: format!("{} · {}", p.build.label(), cfg_name),
            };
            if pending_op.is_some() {
                live_rows.push(row);
            } else {
                idle_rows.push(row);
            }
        }

        live_rows.extend(idle_rows);
        live_rows
    }

    pub fn rebuild_rows(&mut self) {
        let old_key = self.rows.get(self.selected).map(|r| self.row_key(r));
        let mut rows = self.build_all_service_rows();
        if self.view == View::Running {
            rows.retain(|r| {
                r.pending_op.is_some()
                    || matches!(
                        r.state,
                        RunState::Running | RunState::Starting | RunState::Failed
                    )
                    || matches!(r.kind, RowKind::App { pid: Some(_), .. })
            });
        }
        let needle = self.filter.trim().to_lowercase();
        if !needle.is_empty() {
            rows.retain(|r| r.search_text().to_lowercase().contains(&needle));
        }
        self.rows = rows;
        self.selected = old_key
            .and_then(|k| self.rows.iter().position(|r| self.row_key(r) == k))
            .unwrap_or(self.selected)
            .min(self.rows.len().saturating_sub(1));
    }

    pub fn current_row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    pub fn view_count(&self, view: View) -> usize {
        let all = self.build_all_service_rows();
        match view {
            View::Services => all.len(),
            View::Running => all
                .iter()
                .filter(|r| {
                    matches!(
                        r.state,
                        RunState::Running | RunState::Starting | RunState::Failed
                    ) || matches!(r.kind, RowKind::App { pid: Some(_), .. })
                })
                .count(),
        }
    }

    // ---------------------------------------------------------------- toolchain helpers

    pub fn jdk_label(&self) -> String {
        self.inv
            .jdks
            .get(self.active_jdk)
            .map(|j| format!("{} ({})", j.name, j.version))
            .unwrap_or_else(|| "none".into())
    }

    pub fn maven_label(&self) -> String {
        self.inv
            .mavens
            .get(self.active_maven)
            .map(|m| format!("{} ({})", m.name, m.version))
            .unwrap_or_else(|| "PATH mvn".into())
    }

    pub fn resolved_jdk_label_for_selected(&self) -> String {
        if let Some(Row {
            kind: RowKind::App {
                project: Some(pi), ..
            },
            ..
        }) = self.current_row()
            && !self.inv.jdks.is_empty()
            && let Some(cfg) = self.config_of(*pi)
        {
            let j = self.resolve_jdk(&self.inv.projects[*pi], cfg);
            return if self.jdk_pinned {
                format!("{} (pinned)", j.name)
            } else {
                format!("{} (auto)", j.name)
            };
        }
        self.jdk_label()
    }

    fn config_key(&self, pi: usize) -> String {
        self.inv.projects[pi].path.display().to_string()
    }

    fn config_index(&self, pi: usize) -> usize {
        let key = self.config_key(pi);
        let len = self.inv.projects[pi].launch_configs.len().max(1);
        self.active_config
            .get(&key)
            .copied()
            .unwrap_or(0)
            .min(len - 1)
    }

    pub fn config_of(&self, pi: usize) -> Option<&LaunchConfig> {
        self.inv
            .projects
            .get(pi)?
            .launch_configs
            .get(self.config_index(pi))
    }

    pub fn current_config_label(&self) -> String {
        self.current_row()
            .and_then(|r| match r.kind {
                RowKind::App {
                    project: Some(pi), ..
                } => Some(pi),
                _ => None,
            })
            .and_then(|pi| self.config_of(pi).map(|c| c.name.clone()))
            .unwrap_or_else(|| "-".into())
    }

    pub fn is_spring_config_active(&self, pi: usize, cfg: &SpringConfig) -> bool {
        let Some(proj) = self.inv.projects.get(pi) else {
            return false;
        };
        let ov = self.overrides.get(&proj.path);
        let ov_prof = ov.map(|o| o.profiles.trim()).unwrap_or("");
        let ov_file = ov.and_then(|o| o.config_file.as_deref());
        match &cfg.kind {
            SpringConfigKind::Default => ov_prof.is_empty() && ov_file.is_none(),
            SpringConfigKind::Profile(p) => ov_file.is_none() && ov_prof.eq_ignore_ascii_case(p),
            SpringConfigKind::ConfigFile { path, .. } => ov_file.is_some_and(|f| {
                f == path.as_path()
                    || f.to_string_lossy()
                        .replace('\\', "/")
                        .eq_ignore_ascii_case(&path.to_string_lossy().replace('\\', "/"))
            }),
        }
    }

    /// Preview the effective launch command for the Unified Config Drawer.
    pub fn preview_config_draft(&self, draft: &ConfigDraft) -> String {
        let Some(proj) = self.inv.projects.get(draft.project_idx) else {
            return String::new();
        };
        let mut parts = Vec::new();
        if proj.build == BuildTool::Maven {
            if draft.build_mode == BuildMode::Always {
                parts.push(format!("mvn -pl {} -am install &&", proj.name));
            }
            parts.push("mvn spring-boot:run".into());
            if draft.build_mode == BuildMode::Skip {
                parts.push("-Dmaven.main.skip=true".into());
            }
        } else {
            parts.push("gradle bootRun".into());
            if draft.build_mode == BuildMode::Skip {
                parts.push("-x compileJava".into());
            }
        }
        if !draft.profiles.trim().is_empty() {
            parts.push(format!(
                "-Dspring.profiles.active={}",
                draft.profiles.trim()
            ));
        }
        if !draft.config_file.trim().is_empty() {
            parts.push(format!(
                "--spring.config.additional-location=file:{}",
                draft.config_file.trim()
            ));
        }
        if !draft.port.trim().is_empty() {
            parts.push(format!("--server.port={}", draft.port.trim()));
        }
        if draft.eco_mode {
            parts.push("-Xms64m -Xmx256m -XX:TieredStopAtLevel=1".into());
        }
        if !draft.vm_options.trim().is_empty() {
            parts.push(draft.vm_options.trim().to_string());
        }
        if !draft.extra_args.trim().is_empty() {
            parts.push(draft.extra_args.trim().to_string());
        }
        parts.join(" ")
    }

    // ---------------------------------------------------------------- log streams

    pub fn find_log_file_for_row(&self, row: &Row) -> Option<PathBuf> {
        let RowKind::App { project, pid } = row.kind;
        let key = (project, pid);
        if let Some((checked_at, cached)) = self.log_file_cache.borrow().get(&key)
            && checked_at.elapsed() < Duration::from_secs(2)
        {
            return cached.clone();
        }
        let running_app = pid.and_then(|p| self.inv.running.iter().find(|a| a.pid == p));
        if let Some(a) = running_app
            && let Some(rec) = self
                .detached_sessions
                .iter()
                .find(|s| crate::runner::session_matches_running_app(s, a) && s.log_path.is_file())
        {
            let found = Some(rec.log_path.clone());
            self.log_file_cache
                .borrow_mut()
                .insert(key, (Instant::now(), found.clone()));
            return found;
        }
        let project_obj = project.and_then(|pi| self.inv.projects.get(pi));

        let project_path = project_obj.map(|p| p.path.as_path());
        let project_name = project_obj.map(|p| p.name.as_str());
        let main_class = running_app
            .map(|a| a.main_class.as_str())
            .or_else(|| project_obj.and_then(|p| p.main_class.as_deref()));
        let app_name = running_app
            .map(|a| a.name.as_str())
            .or_else(|| project_obj.map(|p| p.name.as_str()));
        let work_dir = running_app.and_then(|a| a.work_dir.as_deref());
        let cmdline = running_app.map(|a| a.cmdline.as_str());

        let found = crate::scan::project::find_log_file(
            project_path,
            project_name,
            main_class,
            app_name,
            work_dir,
            cmdline,
            &self.cfg.scan_roots,
        );
        self.log_file_cache
            .borrow_mut()
            .insert(key, (Instant::now(), found.clone()));
        found
    }

    pub fn current_log_id(&self) -> Option<String> {
        let row = self.current_row();
        let row_has_pid = matches!(
            row.map(|r| &r.kind),
            Some(RowKind::App { pid: Some(_), .. })
        );
        let from_row = row.and_then(|row| {
            let RowKind::App { project, pid } = row.kind;
            if let Some(pid) = pid {
                if let Some(m) = self.runner.find_by_pid(pid) {
                    return Some(m.id.clone());
                }
                return self
                    .find_log_file_for_row(row)
                    .map(|p| format!("file://{}", p.display()));
            }
            if let Some(pi) = project
                && let Some(m) = self.runner.find_by_project(&self.inv.projects[pi].path)
            {
                return Some(m.id.clone());
            }
            None
        });
        if row_has_pid {
            return from_row;
        }
        from_row.or_else(|| {
            self.selected_log_id.clone().filter(|id| {
                self.runner.managed.contains_key(id)
                    || (id.starts_with("file://") && self.is_live_file_log(id))
            })
        })
    }

    fn active_log_pid(&self) -> Option<u32> {
        match self.current_row().map(|r| &r.kind) {
            Some(RowKind::App { pid: Some(p), .. }) => Some(*p),
            _ => self.selected_log_pid,
        }
    }

    fn shared_file_peers(&self, id: &str) -> Vec<SharedPeer> {
        let Some(target) = id.strip_prefix("file://") else {
            return Vec::new();
        };
        let target_path = Path::new(target);
        let mut peers = Vec::new();
        let mut seen_pids = Vec::new();
        for r in &self.rows {
            let RowKind::App {
                project,
                pid: Some(pid),
            } = r.kind
            else {
                continue;
            };
            if self.runner.find_by_pid(pid).is_some() || seen_pids.contains(&pid) {
                continue;
            }
            if self
                .find_log_file_for_row(r)
                .is_none_or(|p| p != target_path)
            {
                continue;
            }
            seen_pids.push(pid);
            let running_app = self.inv.running.iter().find(|a| a.pid == pid);
            let proj = project.and_then(|pi| self.inv.projects.get(pi));
            let ports = running_app.map(|a| a.ports.clone()).unwrap_or_default();
            let main_short = running_app
                .map(|a| a.main_class.as_str())
                .or_else(|| proj.and_then(|p| p.main_class.as_deref()))
                .and_then(|mc| mc.rsplit('.').next())
                .map(str::to_string);
            let mut names = Vec::new();
            if let Some(p) = proj {
                names.push(p.name.to_lowercase());
                if let Some(app_name) = crate::scan::project::spring_app_name(&p.path)
                    && !names.contains(&app_name)
                {
                    names.push(app_name);
                }
            }
            if let Some(a) = running_app {
                let low = a.name.to_lowercase();
                if !names.contains(&low)
                    && main_short.as_deref().map(str::to_lowercase).as_deref() != Some(low.as_str())
                {
                    names.push(low);
                }
            }
            peers.push(SharedPeer {
                pid,
                ports,
                main_short,
                names,
            });
        }
        peers
    }

    fn is_live_file_log(&self, id: &str) -> bool {
        if self.inv.running.is_empty() {
            return false;
        }
        match self.file_logs.get(id).and_then(|s| s.pid) {
            Some(pid) => self.inv.running.iter().any(|a| a.pid == pid),
            None => false,
        }
    }

    fn read_raw_file_entries(&self, id: &str) -> Option<Vec<FileLogLine>> {
        let path_str = id.strip_prefix("file://")?;
        let cleared_before = self
            .file_log_overlays
            .get(&(id.to_string(), self.active_log_pid()))
            .map_or(0, |o| o.cleared_before_seq);
        if let Some(state) = self.file_logs.get(id) {
            return Some(
                state
                    .lines
                    .iter()
                    .filter(|l| l.seq >= cleared_before)
                    .cloned()
                    .collect(),
            );
        }
        let max_lines = self.cfg.log_capacity.max(2000);
        let tail = crate::scan::project::read_file_tail(Path::new(path_str), max_lines)
            .unwrap_or_default();
        Some(
            tail.into_iter()
                .enumerate()
                .filter(|(i, _)| (*i as u64) >= cleared_before)
                .map(|(i, text)| FileLogLine {
                    seq: i as u64,
                    text,
                })
                .collect(),
        )
    }

    fn filter_shared_entries(&self, id: &str, raw: &[FileLogLine]) -> Option<Vec<FileLogLine>> {
        let peers = self.shared_file_peers(id);
        if peers.len() < 2 {
            return None;
        }
        let target_pid = self.active_log_pid()?;
        let target_idx = peers.iter().position(|p| p.pid == target_pid)?;
        let matchers = build_shared_matchers(&peers);
        let mut out = Vec::new();
        let mut active_owner: Option<u32> = None;

        for entry in raw {
            let timestamped = starts_with_log_timestamp(&entry.text);
            if !timestamped {
                if active_owner == Some(target_pid) {
                    out.push(entry.clone());
                }
                continue;
            }
            active_owner = classify_shared_line(&entry.text, target_idx, &matchers);
            if active_owner == Some(target_pid) {
                out.push(entry.clone());
            }
        }
        Some(out)
    }

    fn file_blank_seqs(&self, id: &str) -> &[u64] {
        self.file_log_overlays
            .get(&(id.to_string(), self.active_log_pid()))
            .map(|o| o.blank_seqs.as_slice())
            .unwrap_or(&[])
    }

    fn merge_file_blanks(&self, id: &str, entries: Vec<FileLogLine>) -> Vec<String> {
        let blanks = self.file_blank_seqs(id);
        if blanks.is_empty() {
            return entries.into_iter().map(|e| e.text).collect();
        }
        let mut out = Vec::with_capacity(entries.len() + blanks.len());
        let mut bi = 0;
        for entry in entries {
            while bi < blanks.len() && blanks[bi] <= entry.seq {
                out.push(String::new());
                bi += 1;
            }
            out.push(entry.text);
        }
        while bi < blanks.len() {
            out.push(String::new());
            bi += 1;
        }
        out
    }

    #[cfg(test)]
    pub fn shared_log_counts(&self, id: &str) -> Option<(usize, usize)> {
        let raw = self.read_raw_file_entries(id)?;
        let filtered = self.filter_shared_entries(id, &raw)?;
        let blanks = self.file_blank_seqs(id).len();
        Some((filtered.len() + blanks, raw.len() + blanks))
    }

    fn raw_logs_for(&self, id: &str) -> (Vec<String>, Option<(usize, usize)>) {
        if let Some(raw) = self.read_raw_file_entries(id) {
            let blanks = self.file_blank_seqs(id).len();
            if let Some(filtered) = self.filter_shared_entries(id, &raw) {
                let counts = Some((filtered.len() + blanks, raw.len() + blanks));
                return (self.merge_file_blanks(id, filtered), counts);
            }
            return (self.merge_file_blanks(id, raw), None);
        }
        (self.runner.logs_for(id), None)
    }

    pub fn logs_for(&self, id: &str) -> Vec<String> {
        let (lines, _) = self.raw_logs_for(id);
        filter_lines_by_level(lines, self.log_level_filter)
    }

    pub fn log_len_of(&self, id: &str) -> usize {
        if self.log_level_filter != LogLevelFilter::All {
            return self.logs_for(id).len();
        }
        if let Some(raw) = self.read_raw_file_entries(id) {
            let count = self
                .filter_shared_entries(id, &raw)
                .map_or(raw.len(), |f| f.len());
            return count + self.file_blank_seqs(id).len();
        }
        self.runner.log_len(id)
    }

    pub fn active_log_snapshot(&self) -> Option<ActiveLogSnapshot> {
        let id = self.current_log_id()?;
        let pid = if id.starts_with("file://") {
            self.current_row()
                .and_then(|r| match r.kind {
                    RowKind::App { pid: Some(p), .. } => Some(p),
                    _ => None,
                })
                .or(self.selected_log_pid)
        } else {
            self.runner.managed.get(&id).map(|m| m.pid)
        };
        let (raw_lines, shared_counts) = self.raw_logs_for(&id);
        let lines = filter_lines_by_level(raw_lines, self.log_level_filter);
        Some(ActiveLogSnapshot {
            id,
            pid,
            lines,
            shared_counts,
        })
    }

    // ---------------------------------------------------------------- context action palette

    pub fn palette_actions(&self) -> Vec<PaletteAction> {
        let mut items = Vec::new();
        let svc_name = self
            .current_row()
            .map(|r| r.label.clone())
            .unwrap_or_else(|| "service".into());

        // Pin port-conflict resolver right at the top when active!
        if let Some(c) = &self.port_conflict {
            items.push(PaletteAction {
                kind: PaletteActionKind::ResolvePortConflict,
                title: format!(
                    "Kill port :{} ({}, pid {}) & Retry {}",
                    c.port, c.blocker_name, c.blocker_pid, c.project_name
                ),
                desc: "Detected PortInUseException — kill blocker and relaunch immediately".into(),
                badge: "FIX",
                pinned: true,
            });
        }

        items.push(PaletteAction {
            kind: PaletteActionKind::ForceRebuildLaunch,
            title: format!("Force Rebuild & Launch ({svc_name})"),
            desc: "Run full Maven reactor install + compile before starting".into(),
            badge: "BUILD",
            pinned: false,
        });
        items.push(PaletteAction {
            kind: PaletteActionKind::FastLaunch,
            title: format!("Fast Launch — Skip Compile ({svc_name})"),
            desc: "Skip compilation once (auto-falls back if classes are missing)".into(),
            badge: "FAST",
            pinned: false,
        });
        if let Some(port) = self.selected_service_port() {
            items.push(PaletteAction {
                kind: PaletteActionKind::OpenBrowser,
                title: format!("Open in Browser (http://localhost:{port})"),
                desc: "Launch default web browser at the service listening port".into(),
                badge: "WEB",
                pinned: false,
            });
        }
        items.push(PaletteAction {
            kind: PaletteActionKind::ToggleEco,
            title: format!(
                "{} JVM Eco Mode (-Xmx256m, C1 fast startup)",
                if self.eco_mode { "Disable" } else { "Enable" }
            ),
            desc: "Low-memory JVM preset for running multiple microservices locally".into(),
            badge: if self.eco_mode { "ON" } else { "OFF" },
            pinned: false,
        });
        let cur_build = self.cfg.effective_build_mode();
        items.push(PaletteAction {
            kind: PaletteActionKind::CycleBuildMode,
            title: format!(
                "Cycle Build Mode (now: {} -> {})",
                cur_build.label(),
                cur_build.next().label()
            ),
            desc: "Switch default launch build strategy: auto | skip | always".into(),
            badge: "BUILD",
            pinned: false,
        });
        items.push(PaletteAction {
            kind: PaletteActionKind::ToggleLayout,
            title: format!(
                "Toggle Layout (now: {} -> {})",
                self.layout.label(),
                self.layout.toggle().label()
            ),
            desc: "Switch between top/bottom Stacked and side-by-side Split panes".into(),
            badge: "VIEW",
            pinned: false,
        });
        items.push(PaletteAction {
            kind: PaletteActionKind::SaveLog,
            title: format!("Export Current Log ({svc_name}.log)"),
            desc: "Save active log stream as plain text to temp tspb-logs/ directory".into(),
            badge: "LOG",
            pinned: false,
        });
        items.push(PaletteAction {
            kind: PaletteActionKind::InsertBlankLine,
            title: "Insert Blank Separator Line in Log".into(),
            desc: "Append an empty line at the tail of the active log stream".into(),
            badge: "LOG",
            pinned: false,
        });
        items.push(PaletteAction {
            kind: PaletteActionKind::ClearLog,
            title: "Clear Current Log".into(),
            desc: "Clear buffered lines in the active log pane".into(),
            badge: "LOG",
            pinned: false,
        });
        items.push(PaletteAction {
            kind: PaletteActionKind::Rescan,
            title: "Rescan Repository & Toolchains".into(),
            desc: "Asynchronously rediscover JDKs, Mavens, Spring modules, and processes".into(),
            badge: "SCAN",
            pinned: false,
        });
        if !self.marked_projects.is_empty() {
            items.push(PaletteAction {
                kind: PaletteActionKind::ClearMarks,
                title: format!("Clear All Marked Services ({})", self.marked_projects.len()),
                desc: "Remove multi-select checkmarks".into(),
                badge: "MARK",
                pinned: false,
            });
        }
        items.push(PaletteAction {
            kind: PaletteActionKind::StopAllAndQuit,
            title: "Stop All Managed Services & Quit (Q)".into(),
            desc: "Terminate every process launched by tspb and exit".into(),
            badge: "QUIT",
            pinned: false,
        });

        let needle = self.action_filter.trim().to_lowercase();
        if needle.is_empty() {
            items
        } else {
            items
                .into_iter()
                .filter(|a| {
                    a.title.to_lowercase().contains(&needle)
                        || a.desc.to_lowercase().contains(&needle)
                        || a.badge.to_lowercase().contains(&needle)
                })
                .collect()
        }
    }

    // ---------------------------------------------------------------- main action dispatch

    pub fn handle(&mut self, action: Action) {
        if action == Action::Ignored {
            return;
        }
        match self.mode {
            Mode::Normal => self.handle_normal(action),
            Mode::Filter => self.handle_filter(action),
            Mode::LogSearch => self.handle_log_search(action),
            Mode::ProfilePicker => self.handle_profile_picker(action),
            Mode::ConfigDrawer => self.handle_config_drawer(action),
            Mode::ActionPalette => self.handle_action_palette(action),
            Mode::Help => self.handle_help(action),
            Mode::ConfirmStop | Mode::ConfirmQuit | Mode::ConfirmKillPort => {
                self.handle_confirm(action)
            }
            Mode::LogMenu => self.handle_log_menu(action),
        }
    }

    fn handle_normal(&mut self, action: Action) {
        // ---- Global actions (consistent everywhere) ----
        match action {
            Action::None | Action::Ignored => return,
            Action::Quit(stop) => {
                if stop && !self.runner.managed.is_empty() {
                    self.quit_stop = true;
                    self.mode = Mode::ConfirmQuit;
                } else {
                    self.should_quit = true;
                }
                return;
            }
            Action::SwitchPane | Action::Tab | Action::BackTab => {
                self.switch_focus();
                return;
            }
            Action::ViewTab(idx) => {
                if let Some(&v) = View::ALL.get(idx) {
                    self.set_view(v);
                }
                return;
            }
            Action::Zoom => {
                self.zoom = !self.zoom;
                self.message = if self.zoom {
                    format!("{} full screen · press z to restore", self.focus.label())
                } else {
                    "split view restored".into()
                };
                return;
            }
            Action::Help => {
                self.mode = Mode::Help;
                return;
            }
            Action::Palette => {
                self.open_action_palette();
                return;
            }
            Action::Mouse(m) => {
                self.handle_mouse(m);
                return;
            }
            _ => {}
        }

        // ---- Pane-specific intuitive actions ----
        match self.focus {
            Focus::Services => self.handle_services_action(action),
            Focus::Log => self.handle_log_action(action),
        }
    }

    fn switch_focus(&mut self) {
        self.visual_anchor = None;
        self.focus = match self.focus {
            Focus::Services => {
                if self.log_follow {
                    self.log_cursor = self.log_len().saturating_sub(1);
                }
                self.sync_log_view();
                Focus::Log
            }
            Focus::Log => Focus::Services,
        };
    }

    fn handle_services_action(&mut self, action: Action) {
        match action {
            Action::Move(d) => {
                let next = clamp_move(self.selected, d, self.rows.len());
                self.select_row(next);
            }
            Action::MoveHorizontal(d) => {
                let cur = View::ALL.iter().position(|v| *v == self.view).unwrap_or(0) as i32;
                let n = View::ALL.len() as i32;
                let next = (cur + d).rem_euclid(n) as usize;
                self.set_view(View::ALL[next]);
            }
            Action::PageDown => {
                let next = clamp_move(self.selected, 10, self.rows.len());
                self.select_row(next);
            }
            Action::PageUp => {
                let next = clamp_move(self.selected, -10, self.rows.len());
                self.select_row(next);
            }
            Action::Home => self.select_row(0),
            Action::End => self.select_row(self.rows.len().saturating_sub(1)),
            Action::Enter => self.primary_action(),
            Action::Stop => self.stop_selected(),
            Action::Restart => self.restart_selected(),
            Action::ProfilePicker => self.open_profile_picker(),
            Action::ConfigOrClear => self.open_config_drawer(),
            Action::ToggleMark => self.toggle_mark_selected(),
            Action::Search => {
                self.mode = Mode::Filter;
                self.filter.clear();
            }
            Action::Backspace if !self.filter.is_empty() => {
                self.filter.pop();
                self.rebuild_rows();
            }
            Action::Esc => {
                self.filter.clear();
                self.marked_projects.clear();
                self.zoom = false;
                self.message.clear();
                self.rebuild_rows();
            }
            Action::ClearLog => self.clear_log(),
            Action::SaveLog => self.save_log_to_file(),
            Action::CycleLogLevel => self.cycle_log_level(),
            _ => {}
        }
    }

    fn handle_log_action(&mut self, action: Action) {
        match action {
            Action::Move(d) => self.log_step(d),
            Action::MoveHorizontal(d) => self.log_page(d),
            Action::PageDown => self.log_page(1),
            Action::PageUp => self.log_page(-1),
            Action::Home => self.log_jump(0, false),
            Action::End => {
                let last = self.log_len().saturating_sub(1);
                self.log_jump(last, true);
            }
            Action::Enter => self.insert_log_blank_line(),
            Action::Search => {
                self.mode = Mode::LogSearch;
                self.log_search.clear();
            }
            Action::SearchNext => self.step_log_search(1),
            Action::SearchPrev => self.step_log_search(-1),
            Action::CycleLogLevel => self.cycle_log_level(),
            Action::NextError => self.step_log_error(1),
            Action::PrevError => self.step_log_error(-1),
            Action::Visual => self.toggle_visual(),
            Action::CopyLine => self.copy_log(false),
            Action::CopyAll => self.copy_log(true),
            Action::ConfigOrClear | Action::ClearLog => self.clear_log(),
            Action::SaveLog => self.save_log_to_file(),
            Action::Stop => self.stop_selected(),
            Action::Restart => self.restart_selected(),
            Action::ProfilePicker => self.open_profile_picker(),
            Action::Esc => {
                if self.visual_anchor.is_some() {
                    self.visual_anchor = None;
                    self.message = "visual selection cancelled".into();
                } else if !self.log_search.is_empty() {
                    self.log_search.clear();
                    self.message = "log search cleared".into();
                } else {
                    self.focus = Focus::Services;
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- modal handlers

    fn handle_filter(&mut self, action: Action) {
        match action {
            Action::Char(c) => {
                self.filter.push(c);
                self.rebuild_rows();
            }
            Action::Backspace => {
                self.filter.pop();
                self.rebuild_rows();
            }
            Action::ClearInput => {
                self.filter.clear();
                self.rebuild_rows();
            }
            Action::Move(d) => {
                let next = clamp_move(self.selected, d, self.rows.len());
                self.select_row(next);
            }
            Action::Enter => {
                self.mode = Mode::Normal;
            }
            Action::Esc => {
                self.filter.clear();
                self.rebuild_rows();
                self.mode = Mode::Normal;
            }
            _ => {}
        }
    }

    fn handle_log_search(&mut self, action: Action) {
        match action {
            Action::Char(c) => {
                self.log_search.push(c);
                self.jump_to_latest_log_match();
            }
            Action::Backspace => {
                self.log_search.pop();
                if !self.log_search.is_empty() {
                    self.jump_to_latest_log_match();
                }
            }
            Action::ClearInput => {
                self.log_search.clear();
            }
            Action::Enter => {
                self.mode = Mode::Normal;
                if !self.log_search.is_empty() {
                    let hits = self.log_search_matches().len();
                    self.message = format!(
                        "search '{}': {} match(es) · n/N next/prev",
                        self.log_search, hits
                    );
                }
            }
            Action::Esc => {
                self.log_search.clear();
                self.mode = Mode::Normal;
            }
            _ => {}
        }
    }

    fn open_profile_picker(&mut self) {
        let Some(pi) = self.current_row().and_then(|r| match r.kind {
            RowKind::App {
                project: Some(i), ..
            } => Some(i),
            _ => None,
        }) else {
            self.message = "select a project service first to switch profile/yml".into();
            return;
        };
        let proj = &self.inv.projects[pi];
        let items = crate::scan::project::discover_spring_configs(&proj.path);
        let selected = items
            .iter()
            .position(|c| self.is_spring_config_active(pi, c))
            .unwrap_or(0);
        self.profile_picker = Some(ProfilePickerState {
            project_idx: pi,
            project_name: proj.name.clone(),
            items,
            selected,
        });
        self.mode = Mode::ProfilePicker;
    }

    pub fn apply_spring_config(&mut self, pi: usize, chosen: &SpringConfig) {
        let Some(proj) = self.inv.projects.get(pi) else {
            return;
        };
        let mut ov = self.overrides.get(&proj.path).cloned().unwrap_or_default();
        match &chosen.kind {
            SpringConfigKind::Default => {
                ov.profiles.clear();
                ov.config_file = None;
            }
            SpringConfigKind::Profile(p) => {
                ov.profiles = p.clone();
                ov.config_file = None;
            }
            SpringConfigKind::ConfigFile { path, profile } => {
                ov.config_file = Some(path.clone());
                ov.profiles = profile.clone().unwrap_or_default();
            }
        }
        let proj_name = proj.name.clone();
        if ov.is_empty() {
            self.overrides.remove(&proj.path);
            self.message = format!("profile for {proj_name} -> {} (default)", chosen.label);
        } else {
            self.overrides.insert(proj.path.clone(), ov);
            self.message = format!(
                "profile for {proj_name} -> {} · press r to restart",
                chosen.label
            );
        }
        self.rebuild_rows();
    }

    fn launch_after_profile_pick(&mut self, pi: usize) {
        if let Some(Row {
            kind: RowKind::App { pid: Some(pid), .. },
            ..
        }) = self.current_row()
            && self.runner.find_by_pid(*pid).is_none()
        {
            self.message = "profile saved · external process must be stopped first (s)".into();
            return;
        }
        let mode = self.cfg.effective_build_mode();
        self.request_launch_async(pi, mode == BuildMode::Always, mode == BuildMode::Skip, true);
    }

    fn handle_profile_picker(&mut self, action: Action) {
        let Some(mut picker) = self.profile_picker.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let n = picker.items.len();
        match action {
            Action::Move(d) => {
                picker.selected = clamp_move(picker.selected, d, n);
                self.profile_picker = Some(picker);
            }
            Action::PageDown => {
                picker.selected = clamp_move(picker.selected, 8, n);
                self.profile_picker = Some(picker);
            }
            Action::PageUp => {
                picker.selected = clamp_move(picker.selected, -8, n);
                self.profile_picker = Some(picker);
            }
            Action::Home => {
                picker.selected = 0;
                self.profile_picker = Some(picker);
            }
            Action::End => {
                picker.selected = n.saturating_sub(1);
                self.profile_picker = Some(picker);
            }
            Action::Enter => {
                if let Some(chosen) = picker.items.get(picker.selected) {
                    self.apply_spring_config(picker.project_idx, chosen);
                }
                self.mode = Mode::Normal;
            }
            Action::Restart => {
                let pi = picker.project_idx;
                if let Some(chosen) = picker.items.get(picker.selected) {
                    self.apply_spring_config(pi, chosen);
                }
                self.mode = Mode::Normal;
                self.launch_after_profile_pick(pi);
            }
            Action::ConfigOrClear => {
                self.mode = Mode::Normal;
                self.open_config_drawer();
            }
            Action::Esc => {
                self.mode = Mode::Normal;
            }
            _ => {
                self.profile_picker = Some(picker);
            }
        }
    }

    fn open_config_drawer(&mut self) {
        let Some(pi) = self.current_row().and_then(|r| match r.kind {
            RowKind::App {
                project: Some(i), ..
            } => Some(i),
            _ => None,
        }) else {
            self.message = "select a project service first to edit run configuration".into();
            return;
        };
        let proj = &self.inv.projects[pi];
        let existing = self.overrides.get(&proj.path).cloned().unwrap_or_default();
        let discovered_profiles = crate::scan::project::discover_spring_profiles(&proj.path);
        let config_file = existing
            .config_file
            .as_ref()
            .map(|p| {
                p.strip_prefix(&proj.path)
                    .unwrap_or(p)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .unwrap_or_default();
        self.config_draft = Some(ConfigDraft {
            project_idx: pi,
            project_name: proj.name.clone(),
            field: 0,
            profiles: existing.profiles,
            config_file,
            port: existing.port.map(|p| p.to_string()).unwrap_or_default(),
            jdk_choice: self.jdk_pinned.then_some(self.active_jdk),
            maven_idx: self.active_maven,
            config_idx: self.config_index(pi),
            build_mode: self.cfg.effective_build_mode(),
            eco_mode: self.eco_mode,
            vm_options: existing.vm_options,
            extra_args: existing.extra_args,
            discovered_profiles,
            chip_cursor: 0,
        });
        self.mode = Mode::ConfigDrawer;
    }

    fn cycle_config_selector(&mut self, draft: &mut ConfigDraft, dir: i32) {
        match draft.field {
            0 if !draft.discovered_profiles.is_empty() => {
                let len = draft.discovered_profiles.len() as i32;
                let next = (draft.chip_cursor as i32 + dir).rem_euclid(len) as usize;
                draft.chip_cursor = next;
                let chosen = &draft.discovered_profiles[next];
                toggle_csv_token(&mut draft.profiles, chosen);
            }
            3 if !self.inv.jdks.is_empty() => {
                // Cycles: None (Auto) -> 0 -> 1 -> ... -> n-1 -> None
                let n = self.inv.jdks.len();
                let total = (n + 1) as i32;
                let cur = draft.jdk_choice.map(|i| i as i32 + 1).unwrap_or(0);
                let next = (cur + dir).rem_euclid(total);
                draft.jdk_choice = if next == 0 {
                    None
                } else {
                    Some((next - 1) as usize)
                };
            }
            4 if !self.inv.mavens.is_empty() => {
                let len = self.inv.mavens.len() as i32;
                draft.maven_idx = (draft.maven_idx as i32 + dir).rem_euclid(len) as usize;
            }
            5 => {
                let n = self
                    .inv
                    .projects
                    .get(draft.project_idx)
                    .map(|p| p.launch_configs.len())
                    .unwrap_or(0);
                if n > 1 {
                    draft.config_idx =
                        (draft.config_idx as i32 + dir).rem_euclid(n as i32) as usize;
                }
            }
            6 => {
                draft.build_mode = if dir >= 0 {
                    draft.build_mode.next()
                } else {
                    draft.build_mode.prev()
                };
            }
            7 => {
                draft.eco_mode = !draft.eco_mode;
            }
            _ => {}
        }
    }

    fn handle_config_drawer(&mut self, action: Action) {
        let Some(mut draft) = self.config_draft.take() else {
            self.mode = Mode::Normal;
            return;
        };
        match action {
            Action::Tab | Action::Move(1) => {
                draft.field = (draft.field + 1) % ConfigDraft::FIELD_COUNT;
                self.config_draft = Some(draft);
            }
            Action::BackTab | Action::Move(-1) => {
                draft.field =
                    (draft.field + ConfigDraft::FIELD_COUNT - 1) % ConfigDraft::FIELD_COUNT;
                self.config_draft = Some(draft);
            }
            Action::MoveHorizontal(d) => {
                self.cycle_config_selector(&mut draft, d);
                self.config_draft = Some(draft);
            }
            Action::Char(' ') if !draft.is_text_field() => {
                self.cycle_config_selector(&mut draft, 1);
                self.config_draft = Some(draft);
            }
            Action::Char(c) => {
                match draft.field {
                    0 => draft.profiles.push(c),
                    1 => draft.config_file.push(c),
                    2 if c.is_ascii_digit() && draft.port.len() < 5 => {
                        draft.port.push(c);
                    }
                    8 => draft.vm_options.push(c),
                    9 => draft.extra_args.push(c),
                    _ => {}
                }
                self.config_draft = Some(draft);
            }
            Action::Backspace => {
                match draft.field {
                    0 => {
                        draft.profiles.pop();
                    }
                    1 => {
                        draft.config_file.pop();
                    }
                    2 => {
                        draft.port.pop();
                    }
                    8 => {
                        draft.vm_options.pop();
                    }
                    9 => {
                        draft.extra_args.pop();
                    }
                    3 => draft.jdk_choice = None,
                    6 => draft.build_mode = BuildMode::Auto,
                    7 => draft.eco_mode = false,
                    _ => {}
                }
                self.config_draft = Some(draft);
            }
            Action::ClearInput => {
                let cur_empty = match draft.field {
                    0 => draft.profiles.is_empty(),
                    1 => draft.config_file.is_empty(),
                    2 => draft.port.is_empty(),
                    8 => draft.vm_options.is_empty(),
                    9 => draft.extra_args.is_empty(),
                    _ => true,
                };
                if cur_empty {
                    draft.profiles.clear();
                    draft.config_file.clear();
                    draft.port.clear();
                    draft.jdk_choice = None;
                    draft.build_mode = BuildMode::Auto;
                    draft.eco_mode = false;
                    draft.vm_options.clear();
                    draft.extra_args.clear();
                } else {
                    match draft.field {
                        0 => draft.profiles.clear(),
                        1 => draft.config_file.clear(),
                        2 => draft.port.clear(),
                        8 => draft.vm_options.clear(),
                        9 => draft.extra_args.clear(),
                        _ => {}
                    }
                }
                self.config_draft = Some(draft);
            }
            Action::Enter => {
                let port = draft.port.trim().parse::<u16>().ok().filter(|&p| p > 0);
                let cfg_raw = draft.config_file.trim();
                let config_file = if cfg_raw.is_empty() {
                    None
                } else {
                    let raw_path = PathBuf::from(cfg_raw);
                    if let Some(proj) = self.inv.projects.get(draft.project_idx)
                        && raw_path.is_relative()
                    {
                        let joined = proj.path.join(&raw_path);
                        if joined.is_file() {
                            Some(joined)
                        } else {
                            Some(raw_path)
                        }
                    } else {
                        Some(raw_path)
                    }
                };
                let ov = LaunchOverride {
                    profiles: draft.profiles.trim().to_string(),
                    config_file,
                    port,
                    vm_options: draft.vm_options.trim().to_string(),
                    extra_args: draft.extra_args.trim().to_string(),
                };
                match draft.jdk_choice {
                    Some(idx) if idx < self.inv.jdks.len() => {
                        self.active_jdk = idx;
                        self.jdk_pinned = true;
                    }
                    _ => {
                        self.jdk_pinned = false;
                    }
                }
                if draft.maven_idx < self.inv.mavens.len() {
                    self.active_maven = draft.maven_idx;
                }
                self.cfg.set_build_mode(draft.build_mode);
                self.eco_mode = draft.eco_mode;
                self.cfg.eco_mode = draft.eco_mode;

                if let Some(proj) = self.inv.projects.get(draft.project_idx) {
                    let proj_path = proj.path.clone();
                    let proj_name = proj.name.clone();
                    let key = self.config_key(draft.project_idx);
                    self.active_config.insert(key, draft.config_idx);
                    if ov.is_empty() {
                        self.overrides.remove(&proj_path);
                    } else {
                        self.overrides.insert(proj_path, ov);
                    }
                    self.message = format!(
                        "saved config for {proj_name} (build={}{})",
                        draft.build_mode.label(),
                        if self.eco_mode { ", ECO" } else { "" }
                    );
                }
                self.mode = Mode::Normal;
                self.rebuild_rows();
            }
            Action::Esc => {
                self.mode = Mode::Normal;
            }
            _ => {
                self.config_draft = Some(draft);
            }
        }
    }

    fn open_action_palette(&mut self) {
        // Proactively scan failed selected row for port conflict so FIX is pinned immediately.
        if self.port_conflict.is_none()
            && let Some(row) = self.current_row()
            && let RowKind::App {
                project: Some(pi),
                pid: Some(pid),
            } = row.kind
            && let Some(m) = self.runner.find_by_pid(pid)
            && m.state == RunState::Failed
        {
            let id = m.id.clone();
            self.detect_port_conflict_for(&id, Some(pi));
        }
        self.action_filter.clear();
        self.action_selected = 0;
        self.mode = Mode::ActionPalette;
    }

    fn execute_palette_action(&mut self, kind: PaletteActionKind) {
        match kind {
            PaletteActionKind::ResolvePortConflict => self.open_port_conflict_resolver(),
            PaletteActionKind::ForceRebuildLaunch => self.force_build_selected(),
            PaletteActionKind::FastLaunch => self.fast_launch_selected(),
            PaletteActionKind::OpenBrowser => self.open_browser_selected(),
            PaletteActionKind::ToggleEco => {
                self.eco_mode = !self.eco_mode;
                self.cfg.eco_mode = self.eco_mode;
                self.message = format!(
                    "JVM Eco mode {} (-Xms64m -Xmx256m -XX:TieredStopAtLevel=1)",
                    if self.eco_mode { "ON" } else { "OFF" }
                );
            }
            PaletteActionKind::CycleBuildMode => {
                let next = self.cfg.effective_build_mode().next();
                self.cfg.set_build_mode(next);
                self.message = format!("build mode -> {}", next.description());
            }
            PaletteActionKind::ToggleLayout => {
                self.layout = self.layout.toggle();
                self.zoom = false;
                self.message = format!("layout -> {}", self.layout.label());
            }
            PaletteActionKind::SaveLog => self.save_log_to_file(),
            PaletteActionKind::InsertBlankLine => self.insert_log_blank_line(),
            PaletteActionKind::ClearLog => self.clear_log(),
            PaletteActionKind::Rescan => self.request_rescan(),
            PaletteActionKind::ClearMarks => {
                self.marked_projects.clear();
                self.message = "cleared all marked services".into();
            }
            PaletteActionKind::StopAllAndQuit => {
                if !self.runner.managed.is_empty() {
                    self.quit_stop = true;
                    self.mode = Mode::ConfirmQuit;
                } else {
                    self.should_quit = true;
                }
            }
        }
    }

    fn handle_action_palette(&mut self, action: Action) {
        let items = self.palette_actions();
        let n = items.len();
        match action {
            Action::Char(c) => {
                self.action_filter.push(c);
                self.action_selected = 0;
            }
            Action::Backspace => {
                self.action_filter.pop();
                self.action_selected = 0;
            }
            Action::ClearInput => {
                self.action_filter.clear();
                self.action_selected = 0;
            }
            Action::Move(d) => {
                self.action_selected = clamp_move(self.action_selected, d, n);
            }
            Action::Tab if n > 0 => {
                self.action_selected = (self.action_selected + 1) % n;
            }
            Action::BackTab if n > 0 => {
                self.action_selected = (self.action_selected + n - 1) % n;
            }
            Action::Enter => {
                self.mode = Mode::Normal;
                if let Some(chosen) = items.get(self.action_selected) {
                    self.execute_palette_action(chosen.kind);
                }
            }
            Action::Esc => {
                self.mode = Mode::Normal;
            }
            _ => {}
        }
    }

    fn handle_help(&mut self, action: Action) {
        match action {
            Action::Enter | Action::Esc | Action::Help => self.mode = Mode::Normal,
            Action::Quit(_) => self.should_quit = true,
            _ => {}
        }
    }

    fn handle_confirm(&mut self, action: Action) {
        let confirm = matches!(action, Action::Enter);
        let cancel = matches!(action, Action::Esc);
        if !confirm && !cancel {
            return;
        }
        let prev_mode = self.mode;
        self.mode = Mode::Normal;
        if !confirm {
            self.confirm_pid = None;
            self.confirm_batch_pids.clear();
            return;
        }
        if prev_mode == Mode::ConfirmKillPort {
            if let Some(conflict) = self.port_conflict.take() {
                self.request_kill_port_and_relaunch_async(conflict);
            }
            return;
        }
        if prev_mode == Mode::ConfirmStop {
            if !self.confirm_batch_pids.is_empty() {
                let pids = std::mem::take(&mut self.confirm_batch_pids);
                self.request_batch_stop_async(pids);
                return;
            }
            if let Some(pid) = self.confirm_pid.take() {
                if let Some(m) = self.runner.find_by_pid(pid) {
                    let id = m.id.clone();
                    self.request_stop_managed_async(&id, false);
                } else {
                    let proj_path = self
                        .inv
                        .running
                        .iter()
                        .find(|a| a.pid == pid)
                        .and_then(|a| self.match_running_project(a))
                        .map(|pi| self.inv.projects[pi].path.clone());
                    self.request_stop_external_async(pid, proj_path);
                }
            }
        } else {
            // Stop all managed processes in parallel before leaving so exit stays fast.
            let mut handles: Vec<(StopHandle, Option<u32>)> = Vec::new();
            for id in self.runner.managed.keys().cloned().collect::<Vec<_>>() {
                let extra_pid = self.matched_java_pid_for_managed(&id);
                if let Some(handle) = self.runner.take_for_stop(&id) {
                    handles.push((handle, extra_pid));
                }
            }
            std::thread::scope(|s| {
                for (handle, extra_pid) in handles {
                    s.spawn(move || {
                        let _ = Runner::execute_stop_handle(handle, extra_pid);
                    });
                }
            });
            self.should_quit = true;
        }
    }

    fn close_log_menu(&mut self) {
        self.log_menu = None;
        if self.mode == Mode::LogMenu {
            self.mode = Mode::Normal;
        }
    }

    fn execute_log_menu_item(&mut self, item: LogMenuItem) {
        self.close_log_menu();
        match item {
            LogMenuItem::ClearAll => self.clear_log(),
            LogMenuItem::InsertBlankLine => self.insert_log_blank_line(),
            LogMenuItem::CopyLine => self.copy_log(false),
            LogMenuItem::CopyAll => self.copy_log(true),
            LogMenuItem::FollowTail => {
                let last = self.log_len().saturating_sub(1);
                self.log_jump(last, true);
            }
            LogMenuItem::CycleLevel => self.cycle_log_level(),
            LogMenuItem::SaveToFile => self.save_log_to_file(),
        }
    }

    fn handle_log_menu(&mut self, action: Action) {
        match action {
            Action::Move(d) => {
                if let Some(menu) = &mut self.log_menu {
                    menu.selected = clamp_move(menu.selected, d, LogMenuItem::ALL.len());
                }
            }
            Action::Enter => {
                let item = self
                    .log_menu
                    .and_then(|m| LogMenuItem::ALL.get(m.selected).copied())
                    .unwrap_or(LogMenuItem::ClearAll);
                self.execute_log_menu_item(item);
            }
            Action::Esc => self.close_log_menu(),
            Action::ConfigOrClear | Action::ClearLog => {
                self.execute_log_menu_item(LogMenuItem::ClearAll);
            }
            Action::CopyLine => self.execute_log_menu_item(LogMenuItem::CopyLine),
            Action::CopyAll => self.execute_log_menu_item(LogMenuItem::CopyAll),
            Action::End => self.execute_log_menu_item(LogMenuItem::FollowTail),
            Action::CycleLogLevel => self.execute_log_menu_item(LogMenuItem::CycleLevel),
            Action::SaveLog => self.execute_log_menu_item(LogMenuItem::SaveToFile),
            Action::Mouse(m) => {
                let (x, y) = (m.column, m.row);
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => {
                        let rect = self.hitboxes.log_menu;
                        if in_rect(rect, x, y) {
                            if y > rect.y && y + 1 < rect.y + rect.height {
                                let idx = (y - rect.y - 1) as usize;
                                if let Some(&item) = LogMenuItem::ALL.get(idx) {
                                    self.execute_log_menu_item(item);
                                }
                            }
                        } else {
                            self.close_log_menu();
                        }
                    }
                    MouseEventKind::Down(MouseButton::Right) => {
                        if in_rect(self.hitboxes.log, x, y) {
                            self.log_menu = Some(LogContextMenu { x, y, selected: 0 });
                        } else {
                            self.close_log_menu();
                        }
                    }
                    MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                        let d = if m.kind == MouseEventKind::ScrollUp {
                            -1
                        } else {
                            1
                        };
                        if let Some(menu) = &mut self.log_menu {
                            menu.selected = clamp_move(menu.selected, d, LogMenuItem::ALL.len());
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    // ---------------------------------------------------------------- log cursor

    fn log_len(&self) -> usize {
        self.current_log_id()
            .map(|id| self.log_len_of(&id))
            .unwrap_or(0)
    }

    fn log_jump(&mut self, line: usize, follow: bool) {
        self.log_follow = follow;
        self.log_cursor = line.min(self.log_len().saturating_sub(1));
        self.sync_log_view();
    }

    fn log_step(&mut self, d: i32) {
        let total = self.log_len();
        if total == 0 {
            self.message = "no log lines yet · press Enter on a service to start it".into();
            return;
        }
        let cur = self.log_cursor.min(total - 1) as i64;
        let next = (cur + d as i64).clamp(0, total as i64 - 1) as usize;
        self.log_cursor = next;
        self.log_follow = d > 0 && self.visual_anchor.is_none() && next + 1 == total;
        self.sync_log_view();
    }

    fn insert_log_blank_line(&mut self) {
        let Some(id) = self.current_log_id() else {
            self.message = "no active log stream".into();
            return;
        };
        if id.starts_with("file://") {
            self.ensure_file_log_loaded(&id);
            let next_seq = self.file_logs.get(&id).map_or(0, |s| s.next_seq);
            let key = (id, self.active_log_pid());
            self.file_log_overlays
                .entry(key)
                .or_default()
                .blank_seqs
                .push(next_seq);
        } else {
            self.runner.push_blank_line(&id);
        }
        self.visual_anchor = None;
        self.log_follow = true;
        self.sync_log_view();
    }

    pub fn clear_log(&mut self) {
        let Some(id) = self.current_log_id() else {
            self.message = "no active log stream".into();
            return;
        };
        if id.starts_with("file://") {
            self.ensure_file_log_loaded(&id);
            let next_seq = self.file_logs.get(&id).map_or(0, |s| s.next_seq);
            let key = (id, self.active_log_pid());
            let overlay = self.file_log_overlays.entry(key).or_default();
            overlay.cleared_before_seq = next_seq;
            overlay.blank_seqs.clear();
        } else {
            self.runner.clear_logs(&id);
        }
        self.visual_anchor = None;
        self.log_follow = true;
        self.log_scroll = 0;
        self.log_cursor = 0;
        self.message = "log cleared".into();
    }

    fn log_page(&mut self, d: i32) {
        let step = self.log_view_height.max(1) as i32;
        self.log_step(d * step);
    }

    pub fn log_search_matches(&self) -> Vec<usize> {
        let needle = self.log_search.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let Some(id) = self.current_log_id() else {
            return Vec::new();
        };
        self.logs_for(&id)
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                crate::runner::plain_text(l)
                    .to_lowercase()
                    .contains(&needle)
                    .then_some(i)
            })
            .collect()
    }

    fn jump_to_latest_log_match(&mut self) {
        let hits = self.log_search_matches();
        if let Some(&last_hit) = hits.last() {
            self.log_follow = false;
            self.log_cursor = last_hit;
            self.sync_log_view();
        }
    }

    fn step_log_search(&mut self, dir: i32) {
        if self.log_search.trim().is_empty() {
            self.message = "no active log search · press / inside LIVE LOG".into();
            return;
        }
        let hits = self.log_search_matches();
        if hits.is_empty() {
            self.message = format!("no log lines match '{}'", self.log_search);
            return;
        }
        let next_pos = if dir >= 0 {
            hits.iter()
                .position(|&idx| idx > self.log_cursor)
                .unwrap_or(0)
        } else {
            hits.iter()
                .rposition(|&idx| idx < self.log_cursor)
                .unwrap_or(hits.len() - 1)
        };
        self.log_follow = false;
        self.log_cursor = hits[next_pos];
        self.sync_log_view();
        self.message = format!(
            "match {}/{} for '{}'",
            next_pos + 1,
            hits.len(),
            self.log_search
        );
    }

    fn cycle_log_level(&mut self) {
        self.log_level_filter = self.log_level_filter.next();
        self.visual_anchor = None;
        let total = self.log_len();
        if self.log_follow || self.log_cursor >= total {
            self.log_cursor = total.saturating_sub(1);
        }
        self.sync_log_view();
        self.message = format!(
            "log level filter -> {} ({} line(s))",
            self.log_level_filter.label(),
            total
        );
    }

    fn step_log_error(&mut self, dir: i32) {
        let Some(id) = self.current_log_id() else {
            self.message = "no active log stream".into();
            return;
        };
        let lines = self.logs_for(&id);
        let hits: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| is_error_header_line(&crate::runner::plain_text(l)).then_some(i))
            .collect();
        if hits.is_empty() {
            self.message = "no error or exception lines in active stream".into();
            return;
        }
        let next_pos = if dir >= 0 {
            hits.iter()
                .position(|&idx| idx > self.log_cursor)
                .unwrap_or(0)
        } else {
            hits.iter()
                .rposition(|&idx| idx < self.log_cursor)
                .unwrap_or(hits.len() - 1)
        };
        self.log_follow = false;
        self.log_cursor = hits[next_pos];
        self.sync_log_view();
        self.message = format!(
            "error {}/{} (line {})",
            next_pos + 1,
            hits.len(),
            hits[next_pos] + 1
        );
    }

    pub fn save_log_to_file(&mut self) {
        let Some(id) = self.current_log_id() else {
            self.message = "no active log stream to save".into();
            return;
        };
        let lines: Vec<String> = self
            .logs_for(&id)
            .iter()
            .map(|l| crate::runner::plain_text(l))
            .collect();
        if lines.is_empty() {
            self.message = "log is empty".into();
            return;
        }
        let label = self
            .current_row()
            .map(|r| r.label.as_str())
            .unwrap_or("spring-boot");
        let slug: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .take(36)
            .collect();
        let dir = std::env::temp_dir().join("tspb-logs");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            self.message = format!("save failed: {e}");
            return;
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!(
            "{}-{stamp}.log",
            if slug.is_empty() { "app" } else { &slug }
        ));
        match std::fs::write(&path, lines.join("\n")) {
            Ok(()) => {
                self.message = format!("saved {} lines to {}", lines.len(), path.display());
            }
            Err(e) => {
                self.message = format!("save failed: {e}");
            }
        }
    }

    fn sync_log_view(&mut self) {
        let total = self.log_len();
        let height = self.log_view_height.max(1);
        if total == 0 {
            self.log_scroll = 0;
            self.log_cursor = 0;
            return;
        }
        if self.log_follow {
            self.log_scroll = total.saturating_sub(height);
            self.log_cursor = total - 1;
            return;
        }
        self.log_cursor = self.log_cursor.min(total - 1);
        if self.log_cursor < self.log_scroll {
            self.log_scroll = self.log_cursor;
        } else if self.log_cursor >= self.log_scroll.saturating_add(height) {
            self.log_scroll = self.log_cursor + 1 - height;
        }
        self.log_scroll = self.log_scroll.min(total.saturating_sub(height));
    }

    fn toggle_visual(&mut self) {
        if self.visual_anchor.take().is_some() {
            self.message = "VISUAL off".into();
        } else {
            self.log_follow = false;
            self.visual_anchor = Some(self.log_cursor);
            self.message = "VISUAL · j/k extend · y copy · Esc cancel".into();
        }
    }

    pub fn log_selection(&self) -> Option<(usize, usize)> {
        self.visual_anchor
            .map(|a| (a.min(self.log_cursor), a.max(self.log_cursor)))
    }

    pub fn yank_text(&self, lines: &[String], all: bool) -> String {
        if lines.is_empty() {
            return String::new();
        }
        let last = lines.len() - 1;
        let (start, end) = if all {
            (0, last)
        } else if let Some((a, b)) = self.log_selection() {
            (a.min(last), b.min(last))
        } else {
            (self.log_cursor.min(last), self.log_cursor.min(last))
        };
        lines[start..=end].join("\n")
    }

    fn copy_log(&mut self, all: bool) {
        let Some(id) = self.current_log_id() else {
            self.message = "no log stream to copy · launch a service first".into();
            return;
        };
        let lines: Vec<String> = self
            .logs_for(&id)
            .iter()
            .map(|l| crate::runner::plain_text(l))
            .collect();
        if lines.is_empty() {
            self.message = "log is empty".into();
            return;
        }
        let text = self.yank_text(&lines, all);
        let count = text.lines().count().max(1);
        self.clipboard = Some(text.clone());
        self.visual_anchor = None;
        self.message = match crate::clipboard::set_text(&text) {
            Ok(()) => format!("copied {count} line(s) to clipboard"),
            Err(e) => match crate::clipboard::fallback_file(&text) {
                Ok(path) => format!("clipboard unavailable ({e}) · saved to {}", path.display()),
                Err(_) => format!("clipboard unavailable: {e}"),
            },
        };
    }

    // ---------------------------------------------------------------- selection & lifecycle

    fn select_row(&mut self, idx: usize) {
        self.selected = idx.min(self.rows.len().saturating_sub(1));
        self.sync_log_target();
    }

    fn set_view(&mut self, v: View) {
        self.view = v;
        self.selected = 0;
        self.rebuild_rows();
        self.sync_log_target();
    }

    fn primary_action(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        if let Some(op) = row.pending_op {
            self.message = format!("{} is currently {}…", row.label, op.label().to_lowercase());
            return;
        }
        let RowKind::App { project, pid } = row.kind;
        if !self.marked_projects.is_empty() {
            self.launch_marked_projects(false);
            return;
        }
        if matches!(row.state, RunState::Running | RunState::Starting)
            || (pid.is_some() && row.state != RunState::Failed && row.state != RunState::Exited)
        {
            self.selected_log_id = self.current_log_id();
            self.focus = Focus::Log;
            self.log_follow = true;
            self.sync_log_view();
            self.message = format!("focused {} log · Esc returns to Services", row.label);
            return;
        }
        match project {
            Some(pi) => {
                let mode = self.cfg.effective_build_mode();
                self.request_launch_async(
                    pi,
                    mode == BuildMode::Always,
                    mode == BuildMode::Skip,
                    false,
                );
            }
            None => self.message = "no project associated with this external process".into(),
        }
    }

    pub(crate) fn resolve_jdk(&self, project: &Project, cfg: &LaunchConfig) -> Jdk {
        if self.jdk_pinned {
            return self.inv.jdks[self.active_jdk].clone();
        }
        if let Some(jre) = cfg.jre_name.as_deref()
            && let Some((_, found)) = find_jdk_by_name(&self.inv.jdks, jre)
        {
            return found.clone();
        }
        if let Some(idea_sdk) = project.idea_jdk_name.as_deref()
            && let Some((_, found)) = find_jdk_by_name(&self.inv.jdks, idea_sdk)
        {
            return found.clone();
        }
        self.inv
            .jdks
            .iter()
            .find(|j| {
                project
                    .java_version
                    .is_some_and(|w| jdk_major(&j.version) == Some(w))
            })
            .cloned()
            .unwrap_or_else(|| self.inv.jdks[self.active_jdk].clone())
    }

    pub fn launch_project(&mut self, pi: usize) -> Result<String> {
        let mode = self.cfg.effective_build_mode();
        self.launch_project_with_mode(pi, mode == BuildMode::Always, mode == BuildMode::Skip)
    }

    pub fn launch_project_with_mode(
        &mut self,
        pi: usize,
        force_build: bool,
        skip_build: bool,
    ) -> Result<String> {
        if self.inv.jdks.is_empty() {
            anyhow::bail!("no JDK discovered · open Actions (x) to rescan or set preferred_jdk");
        }
        let project = self.inv.projects[pi].clone();
        let Some(cfg) = self.config_of(pi).cloned() else {
            anyhow::bail!("no launch configuration for {}", project.name);
        };
        let jdk = self.resolve_jdk(&project, &cfg);
        let maven = self.inv.mavens.get(self.active_maven).cloned();
        let override_cfg = self.overrides.get(&project.path).cloned();
        let opts = LaunchOptions {
            override_cfg: override_cfg.as_ref(),
            eco_mode: self.eco_mode,
            force_build,
            skip_build,
        };
        if self
            .port_conflict
            .as_ref()
            .is_some_and(|c| c.project_idx == pi)
        {
            self.port_conflict = None;
        }
        match self
            .runner
            .launch_with_options(&project, &cfg, &jdk, maven.as_ref(), &self.cfg, opts)
        {
            Ok(id) => {
                let is_building = self
                    .runner
                    .managed
                    .get(&id)
                    .is_some_and(|m| m.is_building());
                self.selected_log_id = Some(id.clone());
                self.selected_log_pid = self.runner.managed.get(&id).map(|m| m.pid);
                self.shown_log_id = Some(id.clone());
                self.shown_log_pid = self.selected_log_pid;
                self.log_follow = true;
                self.rebuild_rows();
                // Keep selection on the launched row so the user can immediately act or Tab to Log.
                if let Some(pos) = self.rows.iter().position(|r| {
                    matches!(r.kind, RowKind::App { pid: Some(p), .. } if Some(p) == self.selected_log_pid)
                }) {
                    self.selected = pos;
                }
                self.sync_log_view();
                let eco_tag = if self.eco_mode { " [ECO]" } else { "" };
                let build_tag = if skip_build && !force_build && !is_building {
                    " [FAST]"
                } else {
                    ""
                };
                let yml_tag = override_cfg
                    .as_ref()
                    .filter(|o| o.config_file.is_some() || !o.profiles.trim().is_empty())
                    .map(|o| format!(" [{}]", o.summary()))
                    .unwrap_or_default();
                self.message = if is_building {
                    format!(
                        "building {}{}{} with {} ({}) · live log below",
                        project.name, yml_tag, eco_tag, jdk.name, jdk.version
                    )
                } else {
                    format!(
                        "launched {}{}{}{} with {} ({}) · Tab focuses log",
                        project.name, yml_tag, eco_tag, build_tag, jdk.name, jdk.version
                    )
                };
                self.request_process_refresh();
                Ok(id)
            }
            Err(e) => {
                self.message = format!("launch failed: {e:#}");
                Err(e)
            }
        }
    }

    fn matched_java_pid_for_managed(&self, id: &str) -> Option<u32> {
        let m = self.runner.managed.get(id)?;
        self.inv
            .running
            .iter()
            .find_map(|a| self.managed_matches_running(m, a).then_some(a.pid))
    }

    #[cfg(test)]
    pub fn stop_managed(&mut self, id: &str) -> Result<()> {
        let matched_java_pid = self.matched_java_pid_for_managed(id);
        let res = self.runner.stop(id);
        if let Some(jpid) = matched_java_pid {
            let _ = Runner::stop_external(jpid);
        }
        res
    }

    fn check_launch_guard(&self, project_path: &Path, project_name: &str) -> Option<String> {
        if let Some(op) = self.busy_projects.get(project_path) {
            return Some(format!(
                "{project_name} is already {}…",
                op.label().to_lowercase()
            ));
        }
        if !self.debounce_window.is_zero()
            && let Some(last) = self.lifecycle_cooldowns.get(project_path)
            && last.elapsed() < self.debounce_window
        {
            return Some(format!(
                "debounced: {project_name} was just triggered, please wait"
            ));
        }
        None
    }

    /// Non-blocking launch / restart: detaches any existing process handle immediately,
    /// marks the service busy, applies per-service debounce, and runs graceful stop +
    /// reactor snapshot + subprocess spawn on a background worker thread.
    fn request_launch_async(
        &mut self,
        pi: usize,
        force_build: bool,
        skip_build: bool,
        stop_existing: bool,
    ) -> bool {
        let Some(project) = self.inv.projects.get(pi).cloned() else {
            return false;
        };
        if let Some(reason) = self.check_launch_guard(&project.path, &project.name) {
            self.message = reason;
            return false;
        }
        if self.inv.jdks.is_empty() {
            self.message =
                "no JDK discovered · open Actions (x) to rescan or set preferred_jdk".into();
            return false;
        }
        let Some(cfg) = self.config_of(pi).cloned() else {
            self.message = format!("no launch configuration for {}", project.name);
            return false;
        };
        let jdk = self.resolve_jdk(&project, &cfg);
        let maven = self.inv.mavens.get(self.active_maven).cloned();
        let override_cfg = self.overrides.get(&project.path).cloned();

        let existing_id = self
            .runner
            .find_by_project(&project.path)
            .map(|m| (m.id.clone(), m.state));
        let mut stop_handle: Option<(StopHandle, Option<u32>)> = None;
        let mut pending_op = PendingOp::Launching;
        if let Some((id, state)) = existing_id {
            let is_live = matches!(state, RunState::Starting | RunState::Running);
            if is_live && !stop_existing {
                self.message = format!("{} is already running · press r to restart", project.name);
                return false;
            }
            let extra_pid = self.matched_java_pid_for_managed(&id);
            if let Some(handle) = self.runner.take_for_stop(&id) {
                let old_pid = handle.pid();
                self.inv.running.retain(|a| a.pid != old_pid);
                if let Some(jpid) = extra_pid {
                    self.inv.running.retain(|a| a.pid != jpid);
                }
                stop_handle = Some((handle, extra_pid));
                if is_live {
                    pending_op = PendingOp::Restarting;
                }
            }
        }

        if self
            .port_conflict
            .as_ref()
            .is_some_and(|c| c.project_idx == pi)
        {
            self.port_conflict = None;
        }

        let job = self.runner.build_launch_job(
            project.clone(),
            cfg,
            jdk.clone(),
            maven,
            self.cfg.clone(),
            override_cfg.clone(),
            self.eco_mode,
            force_build,
            skip_build,
        );
        let yml_tag = override_cfg
            .as_ref()
            .filter(|o| o.config_file.is_some() || !o.profiles.trim().is_empty())
            .map(|o| format!(" [{}]", o.summary()))
            .unwrap_or_default();
        let eco_mode = self.eco_mode;

        self.busy_projects.insert(project.path.clone(), pending_op);
        self.lifecycle_cooldowns
            .insert(project.path.clone(), Instant::now());
        self.message = match pending_op {
            PendingOp::Restarting => format!("restarting {}{}…", project.name, yml_tag),
            _ => format!("launching {}{}…", project.name, yml_tag),
        };
        self.rebuild_rows();

        let tx = self.lifecycle_tx.clone();
        let dirty = self.runner.dirty_handle();
        let project_path = project.path;
        let project_name = project.name;
        let jdk_name = jdk.name;
        let jdk_version = jdk.version;
        let _ = std::thread::Builder::new()
            .name("tspb-lifecycle".into())
            .spawn(move || {
                if let Some((handle, extra_pid)) = stop_handle {
                    let _ = Runner::execute_stop_handle(handle, extra_pid);
                }
                let result = Runner::execute_launch_job(job).map(Box::new);
                let _ = tx.send(LifecycleEvent::Launched {
                    project_path,
                    project_name,
                    jdk_name,
                    jdk_version,
                    yml_tag,
                    eco_mode,
                    force_build,
                    skip_build,
                    result,
                });
                dirty.store(true, std::sync::atomic::Ordering::Release);
            });
        true
    }

    fn request_stop_managed_async(&mut self, id: &str, was_dead: bool) {
        let Some(m) = self.runner.managed.get(id) else {
            return;
        };
        let pid = m.pid;
        let project_path = m.project_path.clone();
        let label = m.label.clone();
        if self.busy_pids.contains(&pid) || self.busy_projects.contains_key(&project_path) {
            self.message = format!("{label} is already busy…");
            return;
        }
        let extra_pid = self.matched_java_pid_for_managed(id);
        let Some(handle) = self.runner.take_for_stop(id) else {
            return;
        };
        self.inv.running.retain(|a| a.pid != pid);
        if let Some(jpid) = extra_pid {
            self.inv.running.retain(|a| a.pid != jpid);
        }
        self.reset_log_stream();
        if was_dead {
            // Exited/failed entries need no OS kill; just clean up async & update UI immediately.
            let tx = self.lifecycle_tx.clone();
            let dirty = self.runner.dirty_handle();
            let _ = std::thread::Builder::new()
                .name("tspb-dismiss".into())
                .spawn(move || {
                    let result = Runner::execute_stop_handle(handle, extra_pid);
                    let _ = tx.send(LifecycleEvent::Stopped {
                        project_path: Some(project_path),
                        pid,
                        label,
                        was_dead: true,
                        result,
                    });
                    dirty.store(true, std::sync::atomic::Ordering::Release);
                });
            self.message = format!("dismissed {id}");
            self.rebuild_rows();
            return;
        }

        self.busy_pids.insert(pid);
        self.busy_projects
            .insert(project_path.clone(), PendingOp::Stopping);
        self.message = format!("stopping {label}…");
        self.rebuild_rows();

        let tx = self.lifecycle_tx.clone();
        let dirty = self.runner.dirty_handle();
        let _ = std::thread::Builder::new()
            .name("tspb-stop".into())
            .spawn(move || {
                let result = Runner::execute_stop_handle(handle, extra_pid);
                let _ = tx.send(LifecycleEvent::Stopped {
                    project_path: Some(project_path),
                    pid,
                    label,
                    was_dead: false,
                    result,
                });
                dirty.store(true, std::sync::atomic::Ordering::Release);
            });
    }

    fn request_stop_external_async(&mut self, pid: u32, project_path: Option<PathBuf>) {
        if self.busy_pids.contains(&pid) {
            self.message = format!("pid {pid} is already stopping…");
            return;
        }
        self.busy_pids.insert(pid);
        if let Some(ref p) = project_path {
            self.busy_projects.insert(p.clone(), PendingOp::Stopping);
        }
        self.message = format!("stopping pid {pid}…");
        self.rebuild_rows();

        let tx = self.lifecycle_tx.clone();
        let dirty = self.runner.dirty_handle();
        let _ = std::thread::Builder::new()
            .name("tspb-stop-ext".into())
            .spawn(move || {
                let result = Runner::stop_external(pid);
                let _ = tx.send(LifecycleEvent::Stopped {
                    project_path,
                    pid,
                    label: format!("pid {pid}"),
                    was_dead: false,
                    result,
                });
                dirty.store(true, std::sync::atomic::Ordering::Release);
            });
    }

    fn request_batch_stop_async(&mut self, pids: Vec<u32>) {
        let mut managed_handles: Vec<(StopHandle, Option<u32>)> = Vec::new();
        let mut ext_pids: Vec<u32> = Vec::new();
        let mut busy_paths: Vec<PathBuf> = Vec::new();
        let mut all_pids: Vec<u32> = Vec::new();

        for pid in pids {
            if self.busy_pids.contains(&pid) {
                continue;
            }
            self.busy_pids.insert(pid);
            all_pids.push(pid);
            if let Some(m) = self.runner.find_by_pid(pid) {
                let id = m.id.clone();
                let ppath = m.project_path.clone();
                let extra_pid = self.matched_java_pid_for_managed(&id);
                if let Some(handle) = self.runner.take_for_stop(&id) {
                    self.inv.running.retain(|a| a.pid != pid);
                    if let Some(jpid) = extra_pid {
                        self.inv.running.retain(|a| a.pid != jpid);
                    }
                    self.busy_projects
                        .insert(ppath.clone(), PendingOp::Stopping);
                    busy_paths.push(ppath);
                    managed_handles.push((handle, extra_pid));
                }
            } else {
                if let Some(pi) = self
                    .inv
                    .running
                    .iter()
                    .find(|a| a.pid == pid)
                    .and_then(|a| self.match_running_project(a))
                {
                    let ppath = self.inv.projects[pi].path.clone();
                    self.busy_projects
                        .insert(ppath.clone(), PendingOp::Stopping);
                    busy_paths.push(ppath);
                }
                ext_pids.push(pid);
            }
        }
        if all_pids.is_empty() {
            return;
        }
        self.reset_log_stream();
        self.message = format!("stopping {} service(s)…", all_pids.len());
        self.rebuild_rows();

        let tx = self.lifecycle_tx.clone();
        let dirty = self.runner.dirty_handle();
        let _ = std::thread::Builder::new()
            .name("tspb-batch-stop".into())
            .spawn(move || {
                let stopped = std::sync::atomic::AtomicUsize::new(0);
                std::thread::scope(|s| {
                    for (handle, extra_pid) in managed_handles {
                        let counter = &stopped;
                        s.spawn(move || {
                            if Runner::execute_stop_handle(handle, extra_pid).is_ok() {
                                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                        });
                    }
                    for pid in ext_pids {
                        let counter = &stopped;
                        s.spawn(move || {
                            if Runner::stop_external(pid).is_ok() {
                                counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                        });
                    }
                });
                let _ = tx.send(LifecycleEvent::BatchStopped {
                    project_paths: busy_paths,
                    pids: all_pids,
                    stopped: stopped.load(std::sync::atomic::Ordering::Relaxed),
                });
                dirty.store(true, std::sync::atomic::Ordering::Release);
            });
    }

    fn request_kill_port_and_relaunch_async(&mut self, conflict: PortConflict) {
        let Some(project) = self.inv.projects.get(conflict.project_idx).cloned() else {
            return;
        };
        if self.busy_projects.contains_key(&project.path) {
            self.message = format!("{} already has an operation in progress…", project.name);
            return;
        }
        if self.inv.jdks.is_empty() {
            self.message = "no JDK discovered".into();
            return;
        }
        let Some(cfg) = self.config_of(conflict.project_idx).cloned() else {
            return;
        };
        let jdk = self.resolve_jdk(&project, &cfg);
        let maven = self.inv.mavens.get(self.active_maven).cloned();
        let override_cfg = self.overrides.get(&project.path).cloned();
        let mode = self.cfg.effective_build_mode();
        let force_build = mode == BuildMode::Always;
        let skip_build = mode == BuildMode::Skip;

        // Clean up the failed managed entry for the target project (if any).
        if let Some(m) = self.runner.find_by_project(&project.path) {
            let id = m.id.clone();
            let _ = self.runner.take_for_stop(&id);
        }
        // Take blocker handle if blocker is managed by tspb.
        let blocker_managed = self.runner.find_by_pid(conflict.blocker_pid).map(|m| {
            let id = m.id.clone();
            let extra = self.matched_java_pid_for_managed(&id);
            (id, extra)
        });
        let blocker_handle = blocker_managed
            .and_then(|(id, extra)| self.runner.take_for_stop(&id).map(|h| (h, extra)));

        let job = self.runner.build_launch_job(
            project.clone(),
            cfg,
            jdk.clone(),
            maven,
            self.cfg.clone(),
            override_cfg.clone(),
            self.eco_mode,
            force_build,
            skip_build,
        );
        let yml_tag = override_cfg
            .as_ref()
            .filter(|o| o.config_file.is_some() || !o.profiles.trim().is_empty())
            .map(|o| format!(" [{}]", o.summary()))
            .unwrap_or_default();
        let eco_mode = self.eco_mode;

        self.busy_projects
            .insert(project.path.clone(), PendingOp::Restarting);
        self.busy_pids.insert(conflict.blocker_pid);
        self.lifecycle_cooldowns
            .insert(project.path.clone(), Instant::now());
        self.inv.running.retain(|a| a.pid != conflict.blocker_pid);
        self.message = format!(
            "killing pid {} on :{} & relaunching {}…",
            conflict.blocker_pid, conflict.port, project.name
        );
        self.rebuild_rows();

        let tx = self.lifecycle_tx.clone();
        let dirty = self.runner.dirty_handle();
        let blocker_pid = conflict.blocker_pid;
        let _ = std::thread::Builder::new()
            .name("tspb-port-fix".into())
            .spawn(move || {
                let kill_res = if let Some((handle, extra)) = blocker_handle {
                    Runner::execute_stop_handle(handle, extra)
                } else {
                    Runner::stop_external(blocker_pid)
                };
                let result = match kill_res {
                    Ok(()) => {
                        std::thread::sleep(Duration::from_millis(150));
                        Runner::execute_launch_job(job).map(Box::new)
                    }
                    Err(e) => Err(e),
                };
                let _ = tx.send(LifecycleEvent::Stopped {
                    project_path: None,
                    pid: blocker_pid,
                    label: format!("pid {blocker_pid}"),
                    was_dead: true,
                    result: Ok(()),
                });
                let _ = tx.send(LifecycleEvent::Launched {
                    project_path: project.path,
                    project_name: project.name,
                    jdk_name: jdk.name,
                    jdk_version: jdk.version,
                    yml_tag,
                    eco_mode,
                    force_build,
                    skip_build,
                    result,
                });
                dirty.store(true, std::sync::atomic::Ordering::Release);
            });
    }

    fn poll_lifecycle(&mut self) {
        let mut changed = false;
        while let Ok(ev) = self.lifecycle_rx.try_recv() {
            changed = true;
            match ev {
                LifecycleEvent::Launched {
                    project_path,
                    project_name,
                    jdk_name,
                    jdk_version,
                    yml_tag,
                    eco_mode,
                    force_build,
                    skip_build,
                    result,
                } => {
                    self.busy_projects.remove(&project_path);
                    match result {
                        Ok(managed) => {
                            self.lifecycle_cooldowns
                                .insert(project_path, Instant::now());
                            let managed = *managed;
                            let is_building = managed.is_building();
                            let pid = managed.pid;
                            let id = self.runner.insert_managed(managed);
                            #[cfg(not(test))]
                            self.runner.record_live_session_to(
                                &id,
                                &crate::runner::default_manifest_path(),
                            );
                            self.selected_log_id = Some(id.clone());
                            self.selected_log_pid = Some(pid);
                            self.shown_log_id = Some(id);
                            self.shown_log_pid = Some(pid);
                            self.log_follow = true;
                            self.rebuild_rows();
                            if let Some(pos) = self.rows.iter().position(
                                |r| matches!(r.kind, RowKind::App { pid: Some(p), .. } if p == pid),
                            ) {
                                self.selected = pos;
                            }
                            self.sync_log_view();
                            let eco_tag = if eco_mode { " [ECO]" } else { "" };
                            let build_tag = if skip_build && !force_build && !is_building {
                                " [FAST]"
                            } else {
                                ""
                            };
                            self.message = if is_building {
                                format!(
                                    "building {project_name}{yml_tag}{eco_tag} with {jdk_name} ({jdk_version}) · live log below"
                                )
                            } else {
                                format!(
                                    "launched {project_name}{yml_tag}{eco_tag}{build_tag} with {jdk_name} ({jdk_version}) · Tab focuses log"
                                )
                            };
                            self.request_process_refresh();
                        }
                        Err(e) => {
                            self.message = format!("launch failed: {e:#}");
                            self.rebuild_rows();
                        }
                    }
                }
                LifecycleEvent::Stopped {
                    project_path,
                    pid,
                    label,
                    was_dead,
                    result,
                } => {
                    self.busy_pids.remove(&pid);
                    if let Some(ref p) = project_path
                        && self.busy_projects.get(p) == Some(&PendingOp::Stopping)
                    {
                        self.busy_projects.remove(p);
                    }
                    self.file_logs.retain(|_, s| s.pid != Some(pid));
                    self.file_log_overlays.retain(|(_, p), _| *p != Some(pid));
                    self.inv.running.retain(|a| a.pid != pid);
                    if !was_dead {
                        match result {
                            Ok(()) => {
                                self.message = format!("stopped {label}");
                                self.request_process_refresh();
                            }
                            Err(e) => {
                                self.message = format!("stop failed: {e}");
                            }
                        }
                    }
                    self.rebuild_rows();
                }
                LifecycleEvent::BatchStopped {
                    project_paths,
                    pids,
                    stopped,
                } => {
                    for p in project_paths {
                        if self.busy_projects.get(&p) == Some(&PendingOp::Stopping) {
                            self.busy_projects.remove(&p);
                        }
                    }
                    for pid in pids {
                        self.busy_pids.remove(&pid);
                        self.file_logs.retain(|_, s| s.pid != Some(pid));
                        self.file_log_overlays.retain(|(_, p), _| *p != Some(pid));
                        self.inv.running.retain(|a| a.pid != pid);
                    }
                    self.message = format!("batch stopped {stopped} service(s)");
                    self.rebuild_rows();
                    self.request_process_refresh();
                }
                LifecycleEvent::PortConflictFound { conflict, port } => {
                    if let Some(c) = conflict {
                        self.message = format!(
                            "port :{} occupied by {} (pid {}) · press x -> Kill & Retry",
                            c.port, c.blocker_name, c.blocker_pid
                        );
                        self.port_conflict = Some(c);
                        self.rebuild_rows();
                    } else {
                        self.message = format!("launch failed: port :{port} is already in use");
                    }
                }
            }
        }
        if changed {
            self.sync_log_target();
        }
    }

    fn stop_selected(&mut self) {
        if !self.marked_projects.is_empty() {
            let mut pids = Vec::new();
            for (pi, p) in self.inv.projects.iter().enumerate() {
                if !self.marked_projects.contains(&p.path) {
                    continue;
                }
                if let Some(m) = self.runner.find_by_project(&p.path)
                    && matches!(m.state, RunState::Starting | RunState::Running)
                {
                    pids.push(m.pid);
                } else if let Some(a) = self
                    .inv
                    .running
                    .iter()
                    .find(|a| self.match_running_project(a) == Some(pi))
                    && !pids.contains(&a.pid)
                {
                    pids.push(a.pid);
                }
            }
            if !pids.is_empty() {
                self.confirm_batch_pids = pids;
                self.mode = Mode::ConfirmStop;
                return;
            }
        }
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        if let Some(op) = row.pending_op {
            self.message = format!("{} is currently {}…", row.label, op.label().to_lowercase());
            return;
        }
        let RowKind::App { pid, .. } = row.kind;
        let Some(pid) = pid else {
            self.message = "service is not running".into();
            return;
        };
        if let Some(m) = self.runner.find_by_pid(pid) {
            let id = m.id.clone();
            let was_dead = matches!(m.state, RunState::Failed | RunState::Exited);
            if !was_dead {
                self.confirm_pid = Some(pid);
                self.mode = Mode::ConfirmStop;
                return;
            }
            self.request_stop_managed_async(&id, true);
        } else {
            self.confirm_pid = Some(pid);
            self.mode = Mode::ConfirmStop;
        }
    }

    fn restart_selected(&mut self) {
        let mode = self.cfg.effective_build_mode();
        self.restart_or_build_selected(mode == BuildMode::Always, mode == BuildMode::Skip);
    }

    fn force_build_selected(&mut self) {
        self.restart_or_build_selected(true, false);
    }

    fn fast_launch_selected(&mut self) {
        self.restart_or_build_selected(false, true);
    }

    fn restart_or_build_selected(&mut self, force_build: bool, skip_build: bool) {
        if !self.marked_projects.is_empty() {
            self.launch_marked_projects_with_mode(force_build, skip_build);
            return;
        }
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        if let Some(op) = row.pending_op {
            self.message = format!("{} is already {}…", row.label, op.label().to_lowercase());
            return;
        }
        let RowKind::App {
            project: Some(pi),
            pid,
        } = row.kind
        else {
            self.message = "no project selected".into();
            return;
        };
        if let Some(pid) = pid
            && self.runner.find_by_pid(pid).is_none()
        {
            self.message = "externally started process · stop it first (s)".into();
            return;
        }
        self.request_launch_async(pi, force_build, skip_build, true);
    }

    fn toggle_mark_selected(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        let RowKind::App {
            project: Some(pi), ..
        } = row.kind
        else {
            self.message = "mark works on project services".into();
            return;
        };
        let path = self.inv.projects[pi].path.clone();
        if !self.marked_projects.remove(&path) {
            self.marked_projects.insert(path);
        }
        let count = self.marked_projects.len();
        if self.selected + 1 < self.rows.len() {
            self.select_row(self.selected + 1);
        }
        self.message = if count == 0 {
            "no services marked".into()
        } else {
            format!("{count} service(s) marked · Enter launch · r restart · s stop · Esc clear")
        };
    }

    fn launch_marked_projects(&mut self, force_build: bool) {
        let mode = self.cfg.effective_build_mode();
        self.launch_marked_projects_with_mode(
            force_build || mode == BuildMode::Always,
            !force_build && mode == BuildMode::Skip,
        );
    }

    fn launch_marked_projects_with_mode(&mut self, force_build: bool, skip_build: bool) {
        let targets: Vec<usize> = self
            .inv
            .projects
            .iter()
            .enumerate()
            .filter_map(|(i, p)| self.marked_projects.contains(&p.path).then_some(i))
            .collect();
        let mut queued = 0usize;
        for pi in targets {
            let path = self.inv.projects[pi].path.clone();
            let already_live = self
                .runner
                .find_by_project(&path)
                .is_some_and(|m| matches!(m.state, RunState::Starting | RunState::Running));
            if already_live && !force_build && !skip_build {
                continue;
            }
            if self.request_launch_async(pi, force_build, skip_build, already_live) {
                queued += 1;
            }
        }
        self.message = format!(
            "launching {queued} of {} marked service(s)…",
            self.marked_projects.len()
        );
    }

    fn selected_service_port(&self) -> Option<u16> {
        let row = self.current_row()?;
        if let Some(&port) = row.ports.first() {
            return Some(port);
        }
        let RowKind::App { project, pid } = row.kind;
        if let Some(p) = pid {
            if let Some(m) = self.runner.find_by_pid(p)
                && let Some(port) = self
                    .inv
                    .running
                    .iter()
                    .find(|a| self.managed_matches_running(m, a))
                    .and_then(|a| a.ports.first().copied())
            {
                return Some(port);
            }
            if let Some(port) = self
                .inv
                .running
                .iter()
                .find(|a| a.pid == p)
                .and_then(|a| a.ports.first().copied())
            {
                return Some(port);
            }
        }
        project
            .and_then(|pi| self.inv.projects.get(pi))
            .and_then(|proj| self.overrides.get(&proj.path))
            .and_then(|ov| ov.port)
    }

    fn open_browser_selected(&mut self) {
        let Some(port) = self.selected_service_port() else {
            self.message = "no listening port detected for the selected service".into();
            return;
        };
        let url = format!("http://localhost:{port}");
        match open_url_in_browser(&url) {
            Ok(()) => self.message = format!("opened {url} in default browser"),
            Err(e) => self.message = format!("failed to open {url}: {e}"),
        }
    }

    fn open_port_conflict_resolver(&mut self) {
        if self.port_conflict.is_none()
            && let Some(row) = self.current_row()
            && let RowKind::App {
                project: Some(pi),
                pid: Some(pid),
            } = row.kind
            && let Some(m) = self.runner.find_by_pid(pid)
        {
            let id = m.id.clone();
            self.detect_port_conflict_for(&id, Some(pi));
        }
        if self.port_conflict.is_some() {
            self.mode = Mode::ConfirmKillPort;
        } else {
            self.message = "no active port conflict detected".into();
        }
    }

    fn detect_port_conflict_for(&mut self, id: &str, project_hint: Option<usize>) {
        let logs = self.runner.logs_for(id);
        let Some(port) = crate::runner::extract_conflict_port(&logs) else {
            return;
        };
        let Some(project_idx) = project_hint.or_else(|| {
            let ppath = &self.runner.managed.get(id)?.project_path;
            self.inv.projects.iter().position(|p| &p.path == ppath)
        }) else {
            return;
        };
        let project_name = self.inv.projects[project_idx].name.clone();
        // Fast path: check already-scanned running apps in memory before spawning netstat/lsof.
        if let Some((blocker_pid, blocker_name)) = self
            .inv
            .running
            .iter()
            .find(|a| a.ports.contains(&port))
            .map(|a| (a.pid, a.name.clone()))
        {
            self.message = format!(
                "port :{port} occupied by {blocker_name} (pid {blocker_pid}) · press x -> Kill & Retry"
            );
            self.port_conflict = Some(PortConflict {
                project_idx,
                project_name,
                port,
                blocker_pid,
                blocker_name,
            });
            self.rebuild_rows();
            return;
        }
        // Slow path: probe OS socket table on a background thread so UI never stalls.
        let tx = self.lifecycle_tx.clone();
        let dirty = self.runner.dirty_handle();
        let _ = std::thread::Builder::new()
            .name("tspb-port-owner".into())
            .spawn(move || {
                let conflict =
                    scan::process::find_port_owner(port).map(|(blocker_pid, blocker_name)| {
                        PortConflict {
                            project_idx,
                            project_name,
                            port,
                            blocker_pid,
                            blocker_name,
                        }
                    });
                let _ = tx.send(LifecycleEvent::PortConflictFound { conflict, port });
                dirty.store(true, std::sync::atomic::Ordering::Release);
            });
    }

    pub fn request_rescan(&mut self) {
        if self.rescan_rx.is_some() {
            self.message = "rescan already in progress…".into();
            return;
        }
        if let Some(last) = self.last_rescan_at
            && last.elapsed() < Duration::from_millis(1500)
        {
            self.message = "debounced: workspace was just rescanned".into();
            return;
        }
        self.last_rescan_at = Some(Instant::now());
        let cfg = self.cfg.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let dirty = self.runner.dirty_handle();
        self.rescan_rx = Some(rx);
        self.message = "rescanning workspace in background…".into();
        if std::thread::Builder::new()
            .name("tspb-rescan".into())
            .spawn(move || {
                let _ = tx.send(scan::collect(&cfg));
                dirty.store(true, std::sync::atomic::Ordering::Release);
            })
            .is_err()
        {
            self.rescan_rx = None;
            self.refresh_all();
        }
    }

    fn poll_rescan(&mut self) {
        let Some(rx) = self.rescan_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(Ok(inv)) => {
                self.rescan_rx = None;
                self.log_file_cache.borrow_mut().clear();
                self.inv = inv;
                self.active_jdk = self.active_jdk.min(self.inv.jdks.len().saturating_sub(1));
                self.active_maven = self
                    .active_maven
                    .min(self.inv.mavens.len().saturating_sub(1));
                self.prune_stopped_file_logs();
                self.rebuild_rows();
                self.message = format!("rescanned: {}", self.inv.summary());
            }
            Ok(Err(e)) => {
                self.rescan_rx = None;
                self.message = format!("rescan failed: {e}");
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.rescan_rx = None;
            }
        }
    }

    pub fn refresh_all(&mut self) {
        self.log_file_cache.borrow_mut().clear();
        match scan::collect(&self.cfg) {
            Ok(inv) => {
                self.inv = inv;
                self.active_jdk = self.active_jdk.min(self.inv.jdks.len().saturating_sub(1));
                self.active_maven = self
                    .active_maven
                    .min(self.inv.mavens.len().saturating_sub(1));
                self.rebuild_rows();
                self.message = format!("rescanned: {}", self.inv.summary());
            }
            Err(e) => self.message = format!("rescan failed: {e}"),
        }
    }

    fn request_process_refresh(&mut self) {
        if self.proc_scan_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.proc_scan_rx = Some(rx);
        self.last_proc_refresh = Instant::now();
        let _ = std::thread::Builder::new()
            .name("tspb-proc-scan".into())
            .spawn(move || {
                let _ = tx.send(scan::process::scan());
            });
    }

    fn poll_process_refresh(&mut self) {
        let Some(rx) = self.proc_scan_rx.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Ok(running) => {
                self.proc_scan_rx = None;
                self.inv.running = running;
                self.detached_sessions.retain(|rec| {
                    rec.log_path.is_file()
                        && self
                            .inv
                            .running
                            .iter()
                            .any(|a| crate::runner::session_matches_running_app(rec, a))
                });
                self.log_file_cache.borrow_mut().clear();
                self.prune_stopped_file_logs();
                self.rebuild_rows();
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.proc_scan_rx = None;
            }
        }
    }

    fn reset_log_stream(&mut self) {
        self.selected_log_id = None;
        self.selected_log_pid = None;
        self.shown_log_id = None;
        self.shown_log_pid = None;
        self.visual_anchor = None;
        self.log_scroll = 0;
        self.log_cursor = 0;
    }

    fn prune_stopped_file_logs(&mut self) {
        self.file_logs.retain(|_, s| {
            s.pid
                .is_some_and(|p| self.inv.running.iter().any(|a| a.pid == p))
        });
        self.file_log_overlays
            .retain(|(_, pid), _| pid.is_none_or(|p| self.inv.running.iter().any(|a| a.pid == p)));
        if let Some(id) = self.selected_log_id.as_deref()
            && id.starts_with("file://")
            && !self.is_live_file_log(id)
        {
            self.reset_log_stream();
        }
    }

    fn ensure_file_log_loaded(&mut self, id: &str) {
        if !self.file_logs.contains_key(id) {
            self.load_or_update_file_log(id, true);
        }
    }

    fn poll_file_logs(&mut self) {
        let Some(id) = self.current_log_id() else {
            return;
        };
        self.load_or_update_file_log(&id, false);
    }

    fn load_or_update_file_log(&mut self, id: &str, force_now: bool) {
        let Some(path_str) = id.strip_prefix("file://") else {
            return;
        };
        let row_pid = self.current_row().and_then(|r| match r.kind {
            RowKind::App { pid, .. } => pid,
        });
        let now = Instant::now();
        let max_lines = self.cfg.log_capacity.max(2000);

        if let Some(state) = self.file_logs.get_mut(id) {
            if let Some(pid) = row_pid {
                state.pid = Some(pid);
            }
            if !force_now && state.last_read.elapsed() < Duration::from_millis(250) {
                return;
            }
            let meta = std::fs::metadata(&state.path).ok();
            let current_len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let current_mod = meta.and_then(|m| m.modified().ok());
            if current_len == state.last_len && current_mod == state.last_modified {
                state.last_read = now;
                return;
            }
            if current_len > state.last_len
                && current_len - state.last_len <= 2 * 1024 * 1024
                && let Ok(mut file) = std::fs::File::open(&state.path)
                && file.seek(SeekFrom::Start(state.last_len)).is_ok()
            {
                let mut buf = Vec::new();
                if file.read_to_end(&mut buf).is_ok() {
                    let mut slice = buf.as_slice();
                    if !state.ended_with_newline {
                        if let Some(rest) = slice.strip_prefix(b"\r\n") {
                            slice = rest;
                        } else if let Some(rest) = slice.strip_prefix(b"\n") {
                            slice = rest;
                        }
                    }
                    let text = crate::runner::decode_console_bytes(slice);
                    for line in text.lines() {
                        state.lines.push_back(FileLogLine {
                            seq: state.next_seq,
                            text: line.to_string(),
                        });
                        state.next_seq += 1;
                    }
                    while state.lines.len() > max_lines {
                        state.lines.pop_front();
                    }
                    state.ended_with_newline = buf.ends_with(b"\n");
                    state.last_len = current_len;
                    state.last_modified = current_mod;
                    state.last_read = now;
                    if let Some(min_seq) = state.lines.front().map(|l| l.seq) {
                        for ((oid, _), overlay) in &mut self.file_log_overlays {
                            if oid == id && min_seq > overlay.cleared_before_seq {
                                overlay.blank_seqs.retain(|&s| s >= min_seq);
                            }
                        }
                    }
                    return;
                }
            }

            if let Ok(lines) = crate::scan::project::read_file_tail(&state.path, max_lines) {
                let ended = file_ends_with_newline(&state.path, current_len);
                let mut entries = VecDeque::with_capacity(lines.len());
                for text in lines {
                    entries.push_back(FileLogLine {
                        seq: state.next_seq,
                        text,
                    });
                    state.next_seq += 1;
                }
                state.lines = entries;
                state.ended_with_newline = ended;
                state.last_len = current_len;
                state.last_modified = current_mod;
                state.last_read = now;
            }
            return;
        }

        let path = PathBuf::from(path_str);
        if let Ok(lines) = crate::scan::project::read_file_tail(&path, max_lines) {
            let meta = std::fs::metadata(&path).ok();
            let current_len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
            let current_mod = meta.and_then(|m| m.modified().ok());
            let ended = file_ends_with_newline(&path, current_len);
            let mut next_seq = 0u64;
            let mut entries = VecDeque::with_capacity(lines.len());
            for text in lines {
                entries.push_back(FileLogLine {
                    seq: next_seq,
                    text,
                });
                next_seq += 1;
            }
            self.file_logs.insert(
                id.to_string(),
                FileLogState {
                    pid: row_pid,
                    path,
                    last_read: now,
                    last_len: current_len,
                    last_modified: current_mod,
                    ended_with_newline: ended,
                    next_seq,
                    lines: entries,
                },
            );
        }
    }

    pub fn tick(&mut self) {
        self.poll_lifecycle();
        let poll = self.runner.poll();
        for (old_pid, new_pid) in poll.pid_updates {
            if self.confirm_pid == Some(old_pid) {
                self.confirm_pid = Some(new_pid);
            }
            if self.selected_log_pid == Some(old_pid) {
                self.selected_log_pid = Some(new_pid);
            }
            if self.shown_log_pid == Some(old_pid) {
                self.shown_log_pid = Some(new_pid);
            }
            for row in &mut self.rows {
                let RowKind::App {
                    pid: Some(ref mut p),
                    ..
                } = row.kind
                else {
                    continue;
                };
                if *p == old_pid {
                    *p = new_pid;
                }
            }
        }
        if poll.changed {
            self.rebuild_rows();
        }
        for failed_id in &poll.newly_failed {
            self.detect_port_conflict_for(failed_id, None);
        }
        self.poll_rescan();
        self.poll_file_logs();
        self.sync_log_target();
        if self.log_follow {
            self.sync_log_view();
        }
        self.poll_process_refresh();
        if self.last_proc_refresh.elapsed() >= Duration::from_secs(3) {
            self.request_process_refresh();
        }
    }

    fn sync_log_target(&mut self) {
        let id = self.current_log_id();
        let pid = if id.is_some() {
            self.active_log_pid()
        } else {
            None
        };
        if id == self.shown_log_id && pid == self.shown_log_pid {
            return;
        }
        self.shown_log_id = id.clone();
        self.shown_log_pid = pid;
        self.selected_log_id = id;
        self.selected_log_pid = pid;
        self.visual_anchor = None;
        self.log_follow = true;
        self.sync_log_view();
    }

    fn handle_mouse(&mut self, m: MouseEvent) {
        let (x, y) = (m.column, m.row);
        match m.kind {
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let d = if m.kind == MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                };
                if in_rect(self.hitboxes.log, x, y) {
                    self.focus = Focus::Log;
                    self.log_step(d);
                } else if in_rect(self.hitboxes.list, x, y) {
                    self.focus = Focus::Services;
                    let next = clamp_move(self.selected, d, self.rows.len());
                    self.select_row(next);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if in_rect(self.hitboxes.tab_services, x, y) {
                    self.set_view(View::Services);
                    self.focus = Focus::Services;
                } else if in_rect(self.hitboxes.tab_running, x, y) {
                    self.set_view(View::Running);
                    self.focus = Focus::Services;
                } else if in_rect(self.hitboxes.list, x, y) {
                    self.focus = Focus::Services;
                    // +1 for border, +1 for column header row
                    let first_row_y = self.hitboxes.list.y.saturating_add(2);
                    if y >= first_row_y && y + 1 < self.hitboxes.list.y + self.hitboxes.list.height
                    {
                        let idx = self.list_scroll_offset + (y - first_row_y) as usize;
                        if idx < self.rows.len() {
                            self.select_row(idx);
                        }
                    }
                } else if in_rect(self.hitboxes.log, x, y) {
                    self.focus = Focus::Log;
                    let rect = self.hitboxes.log;
                    if y > rect.y && y + 1 < rect.y + rect.height && !self.log_line_rows.is_empty()
                    {
                        let rel_y = (y - rect.y - 1) as usize;
                        let total = self.log_len();
                        if let Some(&line_idx) = self.log_line_rows.get(rel_y)
                            && line_idx + 1 < total
                        {
                            self.log_follow = false;
                            self.log_cursor = line_idx;
                            self.sync_log_view();
                        } else if total > 0 {
                            self.log_follow = true;
                            self.sync_log_view();
                        }
                    }
                }
            }
            MouseEventKind::Down(MouseButton::Right) if in_rect(self.hitboxes.log, x, y) => {
                self.focus = Focus::Log;
                self.log_menu = Some(LogContextMenu { x, y, selected: 0 });
                self.mode = Mode::LogMenu;
            }
            _ => {}
        }
    }

    fn row_key(&self, r: &Row) -> String {
        match r.kind {
            RowKind::App {
                project: Some(pi),
                pid,
            } => {
                if let Some(proj) = self.inv.projects.get(pi) {
                    if let Some(pid) = pid {
                        format!("APP::{}::{}", proj.path.display(), pid)
                    } else {
                        format!("APP::{}", proj.path.display())
                    }
                } else {
                    format!("APP::{}::{:?}", r.label, pid)
                }
            }
            RowKind::App { project: None, pid } => format!("EXT::{}::{:?}", r.label, pid),
        }
    }
}

/// Match a configured/IDEA JDK name against discovered JDKs.
pub(crate) fn find_jdk_by_name<'a>(jdks: &'a [Jdk], wanted: &str) -> Option<(usize, &'a Jdk)> {
    let w = wanted.trim();
    if w.is_empty() {
        return None;
    }
    if let Some(hit) = jdks.iter().enumerate().find(|(_, j)| {
        j.name.eq_ignore_ascii_case(w)
            || j.name
                .split(" (")
                .next()
                .is_some_and(|base| base.eq_ignore_ascii_case(w))
    }) {
        return Some(hit);
    }
    let w_lower = w.to_lowercase();
    jdks.iter()
        .enumerate()
        .find(|(_, j)| j.name.to_lowercase().contains(&w_lower))
}

pub(crate) fn match_running_project_in(projects: &[Project], app: &RunningApp) -> Option<usize> {
    if let Some(wd) = app.work_dir.as_deref()
        && let Some(pi) = projects.iter().position(|p| p.path == wd)
    {
        return Some(pi);
    }
    let main_class = app.main_class.as_str();
    let short = main_class.rsplit('.').next().unwrap_or(main_class);
    let cmd_norm = app.cmdline.replace('\\', "/").to_lowercase();
    let matches_main = |p: &Project| {
        p.main_class.as_deref() == Some(main_class)
            || p.launch_configs.iter().any(|c| {
                c.main_class
                    .as_deref()
                    .is_some_and(|m| m == main_class || m.rsplit('.').next() == Some(short))
            })
    };

    let candidates: Vec<usize> = projects
        .iter()
        .enumerate()
        .filter(|(_, p)| matches_main(p))
        .map(|(i, _)| i)
        .collect();

    if candidates.len() > 1 {
        if let Some(&pi) = candidates.iter().find(|&&i| {
            let p_norm = projects[i]
                .path
                .to_string_lossy()
                .replace('\\', "/")
                .to_lowercase();
            !p_norm.is_empty() && cmd_norm.contains(&p_norm)
        }) {
            return Some(pi);
        }
        if let Some(&pi) = candidates.iter().find(|&&i| {
            let p = &projects[i];
            p.launch_configs.iter().any(|c| {
                c.main_class.as_deref() == Some(main_class)
                    && c.idea_module
                        .as_deref()
                        .is_some_and(|m| m.eq_ignore_ascii_case(&p.name))
            })
        }) {
            return Some(pi);
        }
    }
    if let Some(&first) = candidates.first() {
        return Some(first);
    }
    projects
        .iter()
        .position(|p| p.name.eq_ignore_ascii_case(&app.name))
}

pub(crate) fn jdk_major(version: &str) -> Option<u32> {
    let mut parts = version.trim_matches('"').split('.');
    let mut major: u32 = parts.next()?.parse().ok()?;
    if major == 1 {
        let minor: String = parts
            .next()?
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        major = minor.parse().ok()?;
    }
    Some(major)
}

fn clamp_move(cur: usize, d: i32, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let n = len as i64;
    ((cur as i64 + d as i64).clamp(0, n - 1)) as usize
}

fn in_rect(r: Rect, x: u16, y: u16) -> bool {
    r.width > 0
        && r.height > 0
        && x >= r.x
        && x < r.x.saturating_add(r.width)
        && y >= r.y
        && y < r.y.saturating_add(r.height)
}

struct SharedPeer {
    pid: u32,
    ports: Vec<u16>,
    main_short: Option<String>,
    names: Vec<String>,
}

struct SharedMatcher {
    pid: u32,
    pid_str: String,
    ports: Vec<u16>,
    main_short: Option<String>,
    names: Vec<String>,
}

fn build_shared_matchers(peers: &[SharedPeer]) -> Vec<SharedMatcher> {
    peers
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let unique_ports = p
                .ports
                .iter()
                .copied()
                .filter(|port| {
                    peers
                        .iter()
                        .enumerate()
                        .all(|(j, o)| j == i || !o.ports.contains(port))
                })
                .collect();
            let unique_main = p
                .main_short
                .as_ref()
                .filter(|mc| {
                    peers
                        .iter()
                        .enumerate()
                        .all(|(j, o)| j == i || o.main_short.as_ref() != Some(*mc))
                })
                .cloned();
            let unique_names = p
                .names
                .iter()
                .filter(|n| {
                    n.len() >= 3
                        && peers.iter().enumerate().all(|(j, o)| {
                            j == i || !o.names.iter().any(|on| on == *n || on.contains(n.as_str()))
                        })
                })
                .cloned()
                .collect();
            SharedMatcher {
                pid: p.pid,
                pid_str: p.pid.to_string(),
                ports: unique_ports,
                main_short: unique_main,
                names: unique_names,
            }
        })
        .collect()
}

fn starts_with_log_timestamp(line: &str) -> bool {
    let b = line.as_bytes();
    let full_date = b.len() >= 19
        && b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-';
    let time_only = b.len() >= 8
        && b[0..2].iter().all(u8::is_ascii_digit)
        && b[2] == b':'
        && b[3..5].iter().all(u8::is_ascii_digit)
        && b[5] == b':';
    full_date || time_only
}

fn has_boundary_token(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.is_empty() {
        return false;
    }
    let hb = haystack_lower.as_bytes();
    let nlen = needle_lower.len();
    let is_word = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_';
    let mut start = 0;
    while let Some(rel) = haystack_lower[start..].find(needle_lower) {
        let idx = start + rel;
        let before_ok = idx == 0 || !is_word(hb[idx - 1]);
        let after = idx + nlen;
        let after_ok = after == hb.len() || !is_word(hb[after]);
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn match_port_markers(line: &str, lower: &str, port: u16) -> (bool, bool) {
    let p_str = port.to_string();
    let thread_dash = format!("-{p_str}-");
    let thread_end = format!("-{p_str}]");
    if line.contains(&thread_dash) || line.contains(&thread_end) {
        return (true, true);
    }
    let lb = lower.as_bytes();
    let plen = p_str.len();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(&p_str) {
        let idx = start + rel;
        let after = idx + plen;
        let after_ok = after == lb.len() || !lb[after].is_ascii_alphanumeric();
        if after_ok && idx > 0 {
            let prev = lb[idx - 1];
            let has_colon = prev == b':' && (idx < 2 || !lb[idx - 2].is_ascii_digit() || port > 59);
            let has_port_word = lower[..idx].ends_with("port ")
                || lower[..idx].ends_with("port:")
                || lower[..idx].ends_with("port=")
                || lower[..idx].ends_with("port(s): ");
            if has_colon || has_port_word {
                return (false, true);
            }
        }
        start = idx + 1;
    }
    (false, false)
}

fn match_pid_marker(line_lower: &str, pid_str: &str) -> bool {
    let lb = line_lower.as_bytes();
    let plen = pid_str.len();
    let mut start = 0;
    while let Some(rel) = line_lower[start..].find(pid_str) {
        let idx = start + rel;
        let after = idx + plen;
        let after_ok = after == lb.len() || !lb[after].is_ascii_alphanumeric();
        let before_ok = idx > 0 && {
            let prefix = &line_lower[..idx];
            prefix.ends_with("pid ") || prefix.ends_with("pid=") || prefix.ends_with('[')
        };
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

fn classify_shared_line(line: &str, target_idx: usize, matchers: &[SharedMatcher]) -> Option<u32> {
    let lower = line.to_lowercase();
    let mut body_hits: Vec<u32> = Vec::new();
    for m in matchers {
        let pid_hit = match_pid_marker(&lower, &m.pid_str);
        let main_hit = m
            .main_short
            .as_deref()
            .is_some_and(|mc| has_boundary_token(&lower, &mc.to_lowercase()));
        let mut thread_port_hit = false;
        let mut body_port_hit = false;
        for &port in &m.ports {
            let (tp, bp) = match_port_markers(line, &lower, port);
            thread_port_hit |= tp;
            body_port_hit |= bp;
        }
        if pid_hit || main_hit || thread_port_hit {
            return Some(m.pid);
        }
        let name_hit = m.names.iter().any(|n| has_boundary_token(&lower, n));
        if body_port_hit || name_hit {
            body_hits.push(m.pid);
        }
    }
    if body_hits.len() == 1 {
        return Some(body_hits[0]);
    }
    let target_pid = matchers[target_idx].pid;
    if body_hits.contains(&target_pid) && body_hits.len() > 1 {
        return Some(target_pid);
    }
    None
}

fn file_ends_with_newline(path: &Path, len: u64) -> bool {
    if len == 0 {
        return true;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return true;
    };
    if file.seek(SeekFrom::Start(len - 1)).is_err() {
        return true;
    }
    let mut byte = [0u8; 1];
    file.read_exact(&mut byte).is_ok_and(|()| byte[0] == b'\n')
}

fn toggle_csv_token(csv: &mut String, token: &str) {
    let mut items: Vec<String> = csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    if let Some(pos) = items.iter().position(|x| x.eq_ignore_ascii_case(token)) {
        items.remove(pos);
    } else {
        items.push(token.to_string());
    }
    *csv = items.join(",");
}

fn strip_runner_stamp(plain: &str) -> &str {
    let b = plain.as_bytes();
    if b.len() >= 11
        && b[0] == b'['
        && b[3] == b':'
        && b[6] == b':'
        && b[9] == b']'
        && b[10] == b' '
    {
        &plain[11..]
    } else {
        plain
    }
}

pub(crate) fn is_error_header_line(plain: &str) -> bool {
    let body = strip_runner_stamp(plain);
    let lower = body.to_lowercase();
    has_boundary_token(&lower, "error")
        || has_boundary_token(&lower, "fatal")
        || has_boundary_token(&lower, "severe")
        || lower.contains("exception")
        || lower.contains("caused by:")
        || lower.contains("application failed to start")
        || lower.contains("build failure")
        || lower.contains("[pre-build failed")
        || lower.contains("[launch failed")
}

fn is_warn_header_line(plain: &str) -> bool {
    let body = strip_runner_stamp(plain);
    let lower = body.to_lowercase();
    has_boundary_token(&lower, "warn") || has_boundary_token(&lower, "warning")
}

fn is_info_or_lower_header_line(plain: &str) -> bool {
    let body = strip_runner_stamp(plain);
    if body.starts_with("$ ")
        || body.starts_with("  JDK ")
        || body.starts_with("[pre-build]")
        || body.starts_with("[pre-build skipped]")
        || body.starts_with("[pre-build succeeded]")
        || body.starts_with("[no-build]")
        || body.starts_with("[no-build fallback]")
    {
        return true;
    }
    let lower = body.to_lowercase();
    has_boundary_token(&lower, "info")
        || has_boundary_token(&lower, "debug")
        || has_boundary_token(&lower, "trace")
}

fn is_stack_continuation_line(plain: &str) -> bool {
    let body = strip_runner_stamp(plain);
    if body.is_empty() {
        return false;
    }
    if body.starts_with('\t') || body.starts_with("  ") {
        return true;
    }
    let trimmed = body.trim_start();
    trimmed.starts_with("at ")
        || trimmed.starts_with("Caused by:")
        || trimmed.starts_with("Suppressed:")
        || trimmed.starts_with("... ")
}

pub(crate) fn filter_lines_by_level(lines: Vec<String>, level: LogLevelFilter) -> Vec<String> {
    if level == LogLevelFilter::All {
        return lines;
    }
    let mut out = Vec::new();
    let mut keep_continuation = false;
    for raw in lines {
        if raw.is_empty() {
            out.push(raw);
            continue;
        }
        let plain = crate::runner::plain_text(&raw);
        if is_error_header_line(&plain) {
            keep_continuation = true;
            out.push(raw);
        } else if is_warn_header_line(&plain) {
            keep_continuation = level == LogLevelFilter::WarnPlus;
            if keep_continuation {
                out.push(raw);
            }
        } else if is_info_or_lower_header_line(&plain) {
            keep_continuation = false;
        } else if keep_continuation
            && (is_stack_continuation_line(&plain)
                || !starts_with_log_timestamp(strip_runner_stamp(&plain)))
        {
            out.push(raw);
        } else {
            keep_continuation = false;
        }
    }
    out
}

fn open_url_in_browser(url: &str) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(url)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
}
