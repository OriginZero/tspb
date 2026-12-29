use crate::config::Config;
use crate::event::{Action, parse_prefix};
use crate::model::*;
use crate::runner::{LaunchOptions, Runner, SessionRecord};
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
    Sidebar,
    List,
    Log,
}

impl Focus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sidebar => "WORKSPACES",
            Self::List => "ITEMS",
            Self::Log => "LOG",
        }
    }
}

/// Vim-like two-layer input model.
///
/// * `Panes` (default): **no window is active**. h/j/k/l picks a window,
///   Enter enters it. No pane border or list row is highlighted as focused.
/// * `Content`: one window is active. h/j/k/l navigates *inside* that window,
///   Enter acts on the current item, Esc returns to `Panes`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    Panes,
    Content,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Filter,
    LogSearch,
    Help,
    Goto,
    JdkPicker,
    MavenPicker,
    ConfigPicker,
    YmlPicker,
    Override,
    ConfirmStop,
    ConfirmQuit,
    ConfirmKillPort,
    LogMenu,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StatusFilter {
    Working,
    Blocked,
    Idle,
    Done,
}

impl StatusFilter {
    pub fn from_key(c: char) -> Option<Self> {
        match c {
            'w' => Some(Self::Working),
            'b' => Some(Self::Blocked),
            'i' => Some(Self::Idle),
            'd' => Some(Self::Done),
            _ => None,
        }
    }
    pub fn matches(self, state: RunState) -> bool {
        match self {
            Self::Working => state == RunState::Starting,
            Self::Blocked => state == RunState::Failed,
            Self::Idle => matches!(state, RunState::Idle | RunState::Exited),
            Self::Done => state == RunState::Running,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Working => "WORKING",
            Self::Blocked => "BLOCKED",
            Self::Idle => "IDLE",
            Self::Done => "DONE",
        }
    }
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
            Self::ClearAll => "C",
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
    pub sidebar: Rect,
    pub list: Rect,
    pub detail: Rect,
    pub log: Rect,
    pub log_menu: Rect,
}

pub struct LineEntry {
    pub row: Option<usize>,
    pub group: String,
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
pub struct YmlPickerState {
    pub project_idx: usize,
    pub project_name: String,
    pub items: Vec<SpringConfig>,
    pub selected: usize,
}

#[derive(Clone, Debug)]
pub struct OverrideDraft {
    pub project_idx: usize,
    pub project_name: String,
    pub field: usize, // 0 = profiles, 1 = port, 2 = vm_options, 3 = extra_args, 4 = config_file
    pub profiles: String,
    pub port: String,
    pub vm_options: String,
    pub extra_args: String,
    pub config_file: String,
    pub discovered_profiles: Vec<String>,
    pub chip_cursor: usize,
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

pub struct App {
    pub cfg: Config,
    pub inv: Inventory,
    pub runner: Runner,
    pub view: View,
    pub focus: Focus,
    pub layer: Layer,
    /// The window highlighted while in the PANES layer. `None` on startup:
    /// literally nothing is selected until the first h/j/k/l.
    pub hover: Option<Focus>,
    pub mode: Mode,
    pub prefix_active: bool,
    pub prefix_char: char,
    pub show_sidebar: bool,
    pub show_log: bool,
    pub zoom: Option<Focus>,
    pub rows: Vec<Row>,
    pub selected: usize,
    pub sidebar_selected: usize,
    pub picker_selected: usize,
    pub filter: String,
    pub goto_filter: String,
    pub help_scroll: usize,
    pub status_filter: Option<StatusFilter>,
    pub active_jdk: usize,
    pub jdk_pinned: bool,
    pub active_maven: usize,
    pub active_config: HashMap<String, usize>,
    pub eco_mode: bool,
    pub overrides: HashMap<PathBuf, LaunchOverride>,
    pub override_draft: Option<OverrideDraft>,
    pub yml_picker: Option<YmlPickerState>,
    spring_configs_cache: RefCell<HashMap<PathBuf, Vec<SpringConfig>>>,
    pub marked_projects: HashSet<PathBuf>,
    pub detached_sessions: Vec<SessionRecord>,
    pub port_conflict: Option<PortConflict>,
    pub confirm_batch_pids: Vec<u32>,
    pub selected_log_id: Option<String>,
    pub selected_log_pid: Option<u32>,
    pub file_logs: HashMap<String, FileLogState>,
    pub file_log_overlays: HashMap<(String, Option<u32>), FileLogOverlay>,
    log_file_cache: LogFileCache,
    pub log_follow: bool,
    pub log_scroll: usize,
    /// Absolute index of the yank/scroll cursor inside the log ring buffer.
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
    /// Current scroll offset of the ITEMS list widget, written by the renderer.
    pub list_scroll_offset: usize,
    pub message: String,
    pub scan_root: std::path::PathBuf,
    pub confirm_pid: Option<u32>,
    pub quit_stop: bool,
    pub should_quit: bool,
    pub hitboxes: Hitboxes,
    pub last_proc_refresh: Instant,
    proc_scan_rx: Option<std::sync::mpsc::Receiver<Vec<RunningApp>>>,
    rescan_rx: Option<std::sync::mpsc::Receiver<Result<Inventory>>>,
}

impl App {
    /// Wrap an inventory that was collected elsewhere (e.g. by the startup
    /// progress worker) in UI state, including the first status line.
    pub fn from_inventory(cfg: Config, inv: Inventory) -> Self {
        let mut app = Self::with_inventory(cfg, inv);
        app.reattach_sessions_from(&crate::runner::default_manifest_path());
        let dir = app
            .scan_root
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| app.scan_root.to_string_lossy().into_owned());
        app.message = if app.inv.projects.is_empty() {
            format!("no Spring Boot app in {dir} - try --root DIR")
        } else {
            format!(
                "{} items · PANES: h/j/k/l pick window, Enter enter, ? help",
                app.inv.projects.len()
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

    /// Build UI state from a pre-built inventory. Keeps the state machine and
    /// renderer testable without a real filesystem scan.
    pub fn with_inventory(cfg: Config, inv: Inventory) -> Self {
        let eco_mode = cfg.eco_mode;
        let mut app = Self {
            runner: Runner::new(cfg.log_capacity),
            inv,
            view: View::All,
            focus: Focus::List,
            layer: Layer::Panes,
            hover: None,
            mode: Mode::Normal,
            prefix_active: false,
            prefix_char: parse_prefix(&cfg.prefix),
            show_sidebar: true,
            show_log: true,
            zoom: None,
            rows: Vec::new(),
            selected: 0,
            sidebar_selected: 0,
            picker_selected: 0,
            filter: String::new(),
            goto_filter: String::new(),
            help_scroll: 0,
            status_filter: None,
            active_jdk: 0,
            jdk_pinned: cfg.preferred_jdk.is_some(),
            active_maven: 0,
            active_config: HashMap::new(),
            eco_mode,
            overrides: HashMap::new(),
            override_draft: None,
            yml_picker: None,
            spring_configs_cache: RefCell::new(HashMap::new()),
            marked_projects: HashSet::new(),
            detached_sessions: Vec::new(),
            port_conflict: None,
            confirm_batch_pids: Vec::new(),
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
            cfg,
        };
        app.pick_default_tools();
        app.rebuild_rows();
        // Land on the first launchable item: the primary action is Enter -> start.
        if let Some(i) = app.rows.iter().position(|r| r.group == "PROJECTS") {
            app.selected = i;
        }
        app
    }

    pub fn is_editing(&self) -> bool {
        matches!(
            self.mode,
            Mode::Filter | Mode::Goto | Mode::LogSearch | Mode::Override
        )
    }

    pub fn is_rescanning(&self) -> bool {
        self.rescan_rx.is_some()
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
            // Prefer a JDK matching the Java version declared by the scanned poms;
            // an IDE-bundled JBR 25 must not silently run a Java 17 project.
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

    // ---------------------------------------------------------------- rows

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
            // Disambiguate modules sharing a main class by path in cmdline or IDEA <module>.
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

    pub fn rebuild_rows(&mut self) {
        let old_key = self.rows.get(self.selected).map(|r| self.row_key(r));
        let mut rows: Vec<Row> = Vec::new();
        let view = self.view;
        let show_running = matches!(view, View::All | View::Running);
        let show_projects = matches!(view, View::All | View::Projects);
        let tool_filter: Option<bool> = match view {
            View::EnvTools => Some(false),
            View::IdeaTools => Some(true),
            _ => None,
        };
        let show_tools = self.status_filter.is_none()
            && matches!(view, View::All | View::EnvTools | View::IdeaTools);

        // Managed processes started by this TUI first (they are the freshest state).
        if show_running {
            let mut managed_list: Vec<_> = self.runner.managed.values().collect();
            managed_list.sort_by(|a, b| a.label.cmp(&b.label).then_with(|| a.pid.cmp(&b.pid)));
            for m in managed_list {
                let matched_sys = self
                    .inv
                    .running
                    .iter()
                    .find(|a| self.managed_matches_running(m, a));
                let ports = matched_sys
                    .filter(|a| !a.ports.is_empty())
                    .map(|a| {
                        format!(
                            " · :{}",
                            a.ports
                                .iter()
                                .map(u16::to_string)
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    })
                    .unwrap_or_default();
                let mem = matched_sys
                    .and_then(|a| a.memory_mb)
                    .map(|mb| format!(" · {mb} MB"))
                    .unwrap_or_default();

                let phase = if m.is_building() {
                    " · building deps"
                } else {
                    ""
                };
                rows.push(Row {
                    kind: RowKind::App {
                        project: self
                            .inv
                            .projects
                            .iter()
                            .position(|p| p.path == m.project_path),
                        pid: Some(m.pid),
                    },
                    group: "RUNNING".into(),
                    label: m.label.clone(),
                    origin: Origin::Idea,
                    state: m.state,
                    detail: format!(
                        "pid {} · started {} · managed{}{}{}",
                        m.pid, m.started_at, phase, ports, mem
                    ),
                });
            }
            for a in &self.inv.running {
                if self.is_deduped_running_app(a) {
                    continue;
                }
                let ports = if a.ports.is_empty() {
                    String::new()
                } else {
                    format!(
                        " · :{}",
                        a.ports
                            .iter()
                            .map(u16::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                };
                let mem = a
                    .memory_mb
                    .map(|mb| format!(" · {mb} MB"))
                    .unwrap_or_default();
                let detached_tag = if self
                    .detached_sessions
                    .iter()
                    .any(|s| crate::runner::session_matches_running_app(s, a))
                {
                    " · detached"
                } else {
                    ""
                };
                rows.push(Row {
                    kind: RowKind::App {
                        project: self.match_running_project(a),
                        pid: Some(a.pid),
                    },
                    group: "RUNNING".into(),
                    label: a.name.clone(),
                    origin: Origin::System,
                    state: RunState::Running,
                    detail: format!(
                        "pid {} · {}{}{}{}",
                        a.pid, a.main_class, detached_tag, ports, mem
                    ),
                });
            }
        }

        if show_projects {
            for (i, p) in self.inv.projects.iter().enumerate() {
                let managed = self.runner.find_by_project(&p.path);
                let state = managed.map(|m| m.state).unwrap_or(RunState::Idle);
                let cfg_name = self
                    .config_of(i)
                    .map(|c| c.name.clone())
                    .unwrap_or_else(|| "spring-boot:run".into());
                let ov_badge = self
                    .overrides
                    .get(&p.path)
                    .filter(|ov| !ov.is_empty())
                    .map(|ov| format!(" [{}] ·", ov.summary()))
                    .unwrap_or_default();
                rows.push(Row {
                    kind: RowKind::App {
                        project: Some(i),
                        pid: managed.map(|m| m.pid),
                    },
                    group: "PROJECTS".into(),
                    label: p.name.clone(),
                    origin: p.origin,
                    state,
                    detail: format!(
                        "{} · {}{} {}",
                        p.build.label(),
                        cfg_name,
                        ov_badge,
                        p.path.display()
                    ),
                });
            }
        }

        if show_tools {
            for (i, j) in self.inv.jdks.iter().enumerate() {
                if tool_filter.is_some_and(|want_idea| (j.origin == Origin::Idea) != want_idea) {
                    continue;
                }
                rows.push(Row {
                    kind: RowKind::Jdk(i),
                    group: "JDK".into(),
                    label: format!("{} {}", j.name, j.version),
                    origin: j.origin,
                    state: RunState::Idle,
                    detail: j.home.display().to_string(),
                });
            }
            for (i, m) in self.inv.mavens.iter().enumerate() {
                if tool_filter.is_some_and(|want_idea| (m.origin == Origin::Idea) != want_idea) {
                    continue;
                }
                rows.push(Row {
                    kind: RowKind::Maven(i),
                    group: "MAVEN".into(),
                    label: format!("{} {}", m.name, m.version),
                    origin: m.origin,
                    state: RunState::Idle,
                    detail: m.home.display().to_string(),
                });
            }
        }

        let needle = self.filter.trim().to_lowercase();
        rows.retain(|r| {
            let status_ok = match r.kind {
                RowKind::App { .. } => self
                    .status_filter
                    .map(|f| f.matches(r.state))
                    .unwrap_or(true),
                _ => self.status_filter.is_none(),
            };
            status_ok && (needle.is_empty() || r.search_text().to_lowercase().contains(&needle))
        });
        self.rows = rows;
        self.selected = old_key
            .and_then(|k| self.rows.iter().position(|r| self.row_key(r) == k))
            .unwrap_or(self.selected)
            .min(self.rows.len().saturating_sub(1));
    }

    pub fn lines(&self) -> Vec<LineEntry> {
        let mut out = Vec::with_capacity(self.rows.len() + 4);
        let mut last = String::new();
        for (i, r) in self.rows.iter().enumerate() {
            if r.group != last {
                out.push(LineEntry {
                    row: None,
                    group: r.group.clone(),
                });
                last = r.group.clone();
            }
            out.push(LineEntry {
                row: Some(i),
                group: r.group.clone(),
            });
        }
        out
    }

    pub fn selected_line(&self) -> Option<usize> {
        self.lines()
            .iter()
            .position(|l| l.row == Some(self.selected))
    }

    pub fn current_row(&self) -> Option<&Row> {
        self.rows.get(self.selected)
    }

    fn running_row_count(&self) -> usize {
        self.runner.managed.len()
            + self
                .inv
                .running
                .iter()
                .filter(|a| !self.is_deduped_running_app(a))
                .count()
    }

    pub fn view_count(&self, view: View) -> usize {
        match view {
            View::All => {
                self.running_row_count()
                    + self.inv.projects.len()
                    + self.inv.jdks.len()
                    + self.inv.mavens.len()
            }
            View::Running => self.running_row_count(),
            View::Projects => self.inv.projects.len(),
            View::EnvTools => {
                self.inv
                    .jdks
                    .iter()
                    .filter(|j| j.origin != Origin::Idea)
                    .count()
                    + self
                        .inv
                        .mavens
                        .iter()
                        .filter(|m| m.origin != Origin::Idea)
                        .count()
            }
            View::IdeaTools => {
                self.inv
                    .jdks
                    .iter()
                    .filter(|j| j.origin == Origin::Idea)
                    .count()
                    + self
                        .inv
                        .mavens
                        .iter()
                        .filter(|m| m.origin == Origin::Idea)
                        .count()
            }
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

    pub fn spring_configs_for(&self, pi: usize) -> Vec<SpringConfig> {
        let Some(proj) = self.inv.projects.get(pi) else {
            return Vec::new();
        };
        if let Some(cached) = self.spring_configs_cache.borrow().get(&proj.path) {
            return cached.clone();
        }
        let discovered = crate::scan::project::discover_spring_configs(&proj.path);
        self.spring_configs_cache
            .borrow_mut()
            .insert(proj.path.clone(), discovered.clone());
        discovered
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

    /// Returns `(active_label, discovered_count, is_overridden)` for the currently selected project.
    pub fn current_yml_info(&self) -> Option<(String, usize, bool)> {
        let pi = self.current_row().and_then(|r| match r.kind {
            RowKind::App {
                project: Some(i), ..
            } => Some(i),
            _ => None,
        })?;
        let proj = self.inv.projects.get(pi)?;
        let configs = self.spring_configs_for(pi);
        let count = configs.len().saturating_sub(1);
        let ov = self.overrides.get(&proj.path);
        if let Some(o) = ov {
            if let Some(ref cfg_file) = o.config_file {
                let label = configs
                    .iter()
                    .find(|c| self.is_spring_config_active(pi, c))
                    .map(|c| c.label.clone())
                    .unwrap_or_else(|| {
                        cfg_file
                            .strip_prefix(&proj.path)
                            .unwrap_or(cfg_file)
                            .to_string_lossy()
                            .replace('\\', "/")
                    });
                return Some((label, count, true));
            }
            if !o.profiles.trim().is_empty() {
                let label = configs
                    .iter()
                    .find(|c| self.is_spring_config_active(pi, c))
                    .map(|c| c.label.clone())
                    .unwrap_or_else(|| o.profiles.trim().to_string());
                return Some((label, count, true));
            }
        }
        let idea_prof = self
            .config_of(pi)
            .map(|c| c.active_profiles.trim())
            .filter(|s| !s.is_empty());
        if let Some(p) = idea_prof {
            return Some((p.to_string(), count, false));
        }
        let default_label = configs
            .first()
            .map(|c| c.label.clone())
            .unwrap_or_else(|| "default".to_string());
        Some((default_label, count, false))
    }

    pub fn find_log_file_for_row(&self, row: &Row) -> Option<PathBuf> {
        let (project, pid) = match row.kind {
            RowKind::App { project, pid } => (project, pid),
            _ => return None,
        };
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

    /// The stream the LOG pane renders. The selected row wins, so moving the
    /// cursor over a RUNNING entry switches the pane immediately; the pid match
    /// keeps two launch configs of the same module apart. Rows that carry their
    /// own pid never borrow `selected_log_id` from another service if no stream
    /// is found; only idle projects and toolchain rows keep the previous stream
    /// so browsing them does not blank the pane.
    pub fn current_log_id(&self) -> Option<String> {
        let row = self.current_row();
        let row_has_pid = matches!(
            row.map(|r| &r.kind),
            Some(RowKind::App { pid: Some(_), .. })
        );
        let from_row = row.and_then(|row| match row.kind {
            RowKind::App { project, pid } => {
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
            }
            _ => None,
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
            Some(RowKind::App { pid, .. }) if pid.is_some() => *pid,
            Some(RowKind::App { .. }) => self.selected_log_pid,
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
            if r.group != "RUNNING" {
                continue;
            }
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

    /// Build a single-frame snapshot of the active log stream so DETAIL and LOG
    /// renderers share one read/filter pass instead of repeating it three times.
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

    // ---------------------------------------------------------------- actions

    pub fn handle(&mut self, action: Action) {
        // Key-up / auto-repeat pseudo-events are not user input: dropping them
        // here keeps one keystroke = one action and leaves a pending prefix intact.
        if action == Action::Ignored {
            return;
        }
        if action != Action::Prefix {
            self.prefix_active = false;
        }
        // Overlays keep classic relative navigation: inside a picker / help /
        // goto panel a Vim key simply means "move one line in that overlay".
        let action = if self.mode != Mode::Normal {
            match action {
                Action::Vim('j') | Action::Vim('l') => Action::Move(1),
                Action::Vim('k') | Action::Vim('h') => Action::Move(-1),
                other => other,
            }
        } else {
            action
        };
        match self.mode {
            Mode::Normal => self.handle_normal(action),
            Mode::Filter => self.handle_filter(action),
            Mode::LogSearch => self.handle_log_search(action),
            Mode::Goto => self.handle_goto(action),
            Mode::Help => self.handle_help(action),
            Mode::JdkPicker | Mode::MavenPicker | Mode::ConfigPicker => self.handle_picker(action),
            Mode::YmlPicker => self.handle_yml_picker(action),
            Mode::Override => self.handle_override(action),
            Mode::ConfirmStop | Mode::ConfirmQuit | Mode::ConfirmKillPort => {
                self.handle_confirm(action)
            }
            Mode::LogMenu => self.handle_log_menu(action),
        }
    }

    fn handle_normal(&mut self, action: Action) {
        // ---- layer-aware navigation: the same key means different things in
        // PANES (pick a window) and CONTENT (move inside that window). --------
        match action {
            // One key, no prefix: full screen the window you are in (CONTENT) or
            // the one you highlighted (PANES). Nothing targeted -> nothing to do.
            Action::Vim('z') if self.hover.is_some() => return self.toggle_zoom(),
            Action::Vim(c) => return self.navigate(c),
            Action::Move(d) => return self.navigate_move(d),
            Action::Enter => {
                if self.layer == Layer::Panes {
                    self.enter_pane(self.hover.unwrap_or(Focus::List));
                } else if self.is_log_content() {
                    self.insert_log_blank_line();
                } else {
                    self.primary_action();
                }
                return;
            }
            Action::Esc => return self.escape(),
            Action::Focus(n) => {
                let f = match n {
                    0 => Focus::Sidebar,
                    2 => Focus::Log,
                    _ => Focus::List,
                };
                return self.enter_pane(f);
            }
            Action::CopyMode => {
                self.enter_pane(Focus::Log);
                self.message =
                    "LOG: j/k scroll · v select · y yank · Y all · G tail · Esc panes".into();
                return;
            }
            Action::Visual if self.is_log_content() => return self.toggle_visual(),
            Action::CopyLine | Action::CopyAll if self.is_log_content() => {
                return self.copy_log(action == Action::CopyAll);
            }
            Action::ClearLog if self.is_log_content() => return self.clear_log(),
            Action::FilterMode if self.is_log_content() => {
                self.mode = Mode::LogSearch;
                self.log_search.clear();
                return;
            }
            Action::SearchNext if self.is_log_content() => return self.step_log_search(1),
            Action::SearchPrev if self.is_log_content() => return self.step_log_search(-1),
            Action::CycleLogLevel if self.is_log_content() => return self.cycle_log_level(),
            Action::NextError if self.is_log_content() => return self.step_log_error(1),
            Action::PrevError if self.is_log_content() => return self.step_log_error(-1),
            Action::SaveLog if self.is_log_content() => return self.save_log_to_file(),
            Action::Goto | Action::Home if self.is_log_content() => {
                return self.log_jump(0, false);
            }
            Action::End if self.is_log_content() => {
                let last = self.log_len().saturating_sub(1);
                return self.log_jump(last, true);
            }
            Action::PageDown | Action::PageUp if self.is_log_content() => {
                return self.log_page(if action == Action::PageDown { 1 } else { -1 });
            }
            Action::PageDown | Action::PageUp => {
                return self.navigate_move(if action == Action::PageDown { 10 } else { -10 });
            }
            Action::Home => {
                if self.layer == Layer::Content && self.focus == Focus::Sidebar {
                    self.set_view(View::ALL[0]);
                } else {
                    self.select_row(0);
                }
                return;
            }
            Action::End => {
                if self.layer == Layer::Content && self.focus == Focus::Sidebar {
                    if let Some(&last) = View::ALL.last() {
                        self.set_view(last);
                    }
                } else {
                    let last = self.rows.len().saturating_sub(1);
                    self.select_row(last);
                }
                return;
            }
            _ => {}
        }

        // ---- global / item actions (available in either layer) --------------
        match action {
            // `handle` already returns early for Ignored; this arm only keeps
            // the exhaustive match honest.
            Action::None | Action::Ignored => {}
            Action::Prefix => self.prefix_active = true,
            Action::Quit(stop) => {
                if stop && !self.runner.managed.is_empty() {
                    self.quit_stop = true;
                    self.mode = Mode::ConfirmQuit;
                } else {
                    self.should_quit = true;
                }
            }
            Action::Help => {
                self.mode = Mode::Help;
                self.help_scroll = 0;
            }
            Action::Goto => {
                self.mode = Mode::Goto;
                self.goto_filter.clear();
                self.picker_selected = self.selected;
            }
            Action::FilterMode => {
                self.mode = Mode::Filter;
                self.filter.clear();
            }
            Action::Move(d) => self.move_selection(d),
            Action::PageDown => self.move_selection(10),
            Action::PageUp => self.move_selection(-10),
            Action::Home => {
                self.select_row(0);
            }
            Action::End => {
                let last = self.rows.len().saturating_sub(1);
                self.select_row(last);
            }
            Action::Enter => self.primary_action(),
            Action::Esc => {
                self.filter.clear();
                self.status_filter = None;
                self.message.clear();
                self.zoom = None;
                self.rebuild_rows();
            }
            Action::FilterBackspace => {
                if !self.filter.is_empty() {
                    self.filter.pop();
                    self.rebuild_rows();
                }
            }
            Action::StatusFilter(c) => {
                if c == 'a' {
                    self.status_filter = None;
                } else {
                    let f = StatusFilter::from_key(c).unwrap();
                    self.status_filter = if self.status_filter == Some(f) {
                        None
                    } else {
                        Some(f)
                    };
                }
                self.rebuild_rows();
            }
            Action::Stop => self.stop_selected(),
            Action::Restart => self.restart_selected(),
            Action::ForceBuildLaunch => self.force_build_selected(),
            Action::FastLaunch => self.fast_launch_selected(),
            Action::Refresh => self.request_rescan(),
            Action::ToggleEco => {
                self.eco_mode = !self.eco_mode;
                self.cfg.eco_mode = self.eco_mode;
                self.message = format!(
                    "JVM Eco mode {} (-Xms64m -Xmx256m -XX:TieredStopAtLevel=1)",
                    if self.eco_mode { "ON" } else { "OFF" }
                );
            }
            Action::OverrideModal => self.open_override_modal(),
            Action::OpenBrowser => self.open_browser_selected(),
            Action::ToggleMark => self.toggle_mark_selected(),
            Action::ClearMarks => {
                if !self.marked_projects.is_empty() {
                    self.marked_projects.clear();
                    self.message = "cleared all marked projects".into();
                }
            }
            Action::ResolvePortConflict => self.open_port_conflict_resolver(),
            Action::SaveLog => self.save_log_to_file(),
            Action::CycleLogLevel => self.cycle_log_level(),
            Action::Focus(n) => self.set_focus(n),
            Action::ToggleSidebar => {
                self.show_sidebar = !self.show_sidebar;
                if !self.show_sidebar {
                    if self.focus == Focus::Sidebar {
                        self.reset_hidden_focus(Focus::List);
                    } else if self.zoom == Some(Focus::Sidebar) {
                        self.zoom = None;
                    }
                }
            }
            Action::ToggleLog => self.toggle_log_pane(),
            Action::CloseLog => {
                if self.show_log {
                    self.toggle_log_pane();
                }
            }
            Action::Zoom => self.toggle_zoom(),
            Action::NextView => self.shift_view(1),
            Action::PrevView => self.shift_view(-1),
            Action::View(i) => {
                if let Some(v) = View::ALL.get(i) {
                    self.set_view(*v);
                }
            }
            Action::JdkPicker => {
                if self.inv.jdks.is_empty() {
                    self.message = "no JDK found - press r to rescan".into();
                } else {
                    self.mode = Mode::JdkPicker;
                    self.picker_selected = self.active_jdk;
                }
            }
            Action::MavenPicker => {
                if self.inv.mavens.is_empty() {
                    self.message = "no Maven found - press r to rescan".into();
                } else {
                    self.mode = Mode::MavenPicker;
                    self.picker_selected = self.active_maven;
                }
            }
            Action::ConfigPicker => {
                if self.current_config_count() > 1 {
                    self.mode = Mode::ConfigPicker;
                    self.picker_selected = self
                        .current_row()
                        .and_then(|r| match r.kind {
                            RowKind::App {
                                project: Some(pi), ..
                            } => Some(self.config_index(pi)),
                            _ => None,
                        })
                        .unwrap_or(0);
                } else {
                    self.message = "only one launch configuration for this project".into();
                }
            }
            Action::YmlPicker => self.open_yml_picker(),
            Action::NextConfig => {
                let n = self.current_config_count();
                if n > 1
                    && let Some(pi) = self.current_row().and_then(|r| match r.kind {
                        RowKind::App {
                            project: Some(i), ..
                        } => Some(i),
                        _ => None,
                    })
                {
                    let next = (self.config_index(pi) + 1) % n;
                    self.active_config.insert(self.config_key(pi), next);
                    self.rebuild_rows();
                    self.message = format!(
                        "launch config: {}",
                        self.config_of(pi)
                            .map(|c| c.name.clone())
                            .unwrap_or_default()
                    );
                }
            }
            Action::CopyMode => {
                self.show_log = true;
                self.focus = Focus::Log;
                self.log_follow = false;
                self.message = "log scroll mode - PgUp/PgDn, End to follow".into();
            }
            Action::Mouse(m) => self.handle_mouse(m),
            Action::FilterChar(_) | Action::FilterClear | Action::MoveHorizontal(_) => {}
            Action::SearchNext | Action::SearchPrev => {
                self.message = "log search navigation needs the LOG window (/ to search)".into();
            }
            Action::NextError | Action::PrevError => {
                self.message = "error jump (]/[) works inside the LOG window".into();
            }
            // The actions below were already handled by the layer-aware match
            // above when relevant; these arms keep the match exhaustive and give
            // `v` its old "toggle the log pane" meaning outside the LOG window.
            Action::Vim(_) => {}
            Action::Visual => self.toggle_log_pane(),
            Action::CopyLine | Action::CopyAll => {
                self.message = "yank needs the LOG window - pick LOG with j, then Enter".into();
            }
            Action::ClearLog => {
                self.message =
                    "clear needs the LOG window - pick LOG with j, then Enter (or right-click LOG)"
                        .into();
            }
        }
    }

    fn handle_filter(&mut self, action: Action) {
        match action {
            Action::FilterChar(c) => {
                self.filter.push(c);
                self.rebuild_rows();
            }
            Action::FilterBackspace => {
                self.filter.pop();
                self.rebuild_rows();
            }
            Action::FilterClear => {
                self.filter.clear();
                self.rebuild_rows();
            }
            Action::Enter | Action::Esc => {
                if action == Action::Esc {
                    self.filter.clear();
                    self.rebuild_rows();
                }
                self.mode = Mode::Normal;
            }
            Action::Move(_) => {}
            _ => {}
        }
    }

    fn handle_log_search(&mut self, action: Action) {
        match action {
            Action::FilterChar(c) => {
                self.log_search.push(c);
                self.jump_to_latest_log_match();
            }
            Action::FilterBackspace => {
                self.log_search.pop();
                if !self.log_search.is_empty() {
                    self.jump_to_latest_log_match();
                }
            }
            Action::FilterClear => {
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

    fn handle_override(&mut self, action: Action) {
        let Some(mut draft) = self.override_draft.take() else {
            self.mode = Mode::Normal;
            return;
        };
        match action {
            Action::NextConfig | Action::Move(1) => {
                draft.field = (draft.field + 1) % 5;
                self.override_draft = Some(draft);
            }
            Action::Move(-1) => {
                draft.field = (draft.field + 4) % 5;
                self.override_draft = Some(draft);
            }
            Action::MoveHorizontal(d)
                if draft.field == 0 && !draft.discovered_profiles.is_empty() =>
            {
                let len = draft.discovered_profiles.len() as i32;
                let next = (draft.chip_cursor as i32 + d).rem_euclid(len) as usize;
                draft.chip_cursor = next;
                let chosen = &draft.discovered_profiles[next];
                toggle_csv_token(&mut draft.profiles, chosen);
                self.override_draft = Some(draft);
            }
            Action::FilterChar(c) => {
                match draft.field {
                    0 => draft.profiles.push(c),
                    1 => {
                        if c.is_ascii_digit() && draft.port.len() < 5 {
                            draft.port.push(c);
                        }
                    }
                    2 => draft.vm_options.push(c),
                    3 => draft.extra_args.push(c),
                    _ => draft.config_file.push(c),
                }
                self.override_draft = Some(draft);
            }
            Action::FilterBackspace => {
                match draft.field {
                    0 => {
                        draft.profiles.pop();
                    }
                    1 => {
                        draft.port.pop();
                    }
                    2 => {
                        draft.vm_options.pop();
                    }
                    3 => {
                        draft.extra_args.pop();
                    }
                    _ => {
                        draft.config_file.pop();
                    }
                }
                self.override_draft = Some(draft);
            }
            Action::FilterClear => {
                let cur_empty = match draft.field {
                    0 => draft.profiles.is_empty(),
                    1 => draft.port.is_empty(),
                    2 => draft.vm_options.is_empty(),
                    3 => draft.extra_args.is_empty(),
                    _ => draft.config_file.is_empty(),
                };
                if cur_empty {
                    draft.profiles.clear();
                    draft.port.clear();
                    draft.vm_options.clear();
                    draft.extra_args.clear();
                    draft.config_file.clear();
                } else {
                    match draft.field {
                        0 => draft.profiles.clear(),
                        1 => draft.port.clear(),
                        2 => draft.vm_options.clear(),
                        3 => draft.extra_args.clear(),
                        _ => draft.config_file.clear(),
                    }
                }
                self.override_draft = Some(draft);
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
                if let Some(proj) = self.inv.projects.get(draft.project_idx) {
                    if ov.is_empty() {
                        self.overrides.remove(&proj.path);
                        self.message = format!("cleared launch overrides for {}", proj.name);
                    } else {
                        self.message = format!("overrides for {}: {}", proj.name, ov.summary());
                        self.overrides.insert(proj.path.clone(), ov);
                    }
                }
                self.mode = Mode::Normal;
                self.rebuild_rows();
            }
            Action::Esc => {
                self.mode = Mode::Normal;
            }
            _ => {
                self.override_draft = Some(draft);
            }
        }
    }

    fn open_yml_picker(&mut self) {
        let Some(pi) = self.current_row().and_then(|r| match r.kind {
            RowKind::App {
                project: Some(i), ..
            } => Some(i),
            _ => None,
        }) else {
            self.message = "select a project first to switch yml config".into();
            return;
        };
        let proj = &self.inv.projects[pi];
        let items = crate::scan::project::discover_spring_configs(&proj.path);
        self.spring_configs_cache
            .borrow_mut()
            .insert(proj.path.clone(), items.clone());
        let selected = items
            .iter()
            .position(|c| self.is_spring_config_active(pi, c))
            .unwrap_or(0);
        self.yml_picker = Some(YmlPickerState {
            project_idx: pi,
            project_name: proj.name.clone(),
            items,
            selected,
        });
        self.mode = Mode::YmlPicker;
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
            self.message = format!("yml for {proj_name} -> {} (default)", chosen.label);
        } else {
            self.overrides.insert(proj.path.clone(), ov);
            self.message = format!(
                "yml for {proj_name} -> {} · Enter launch, R restart",
                chosen.label
            );
        }
        self.rebuild_rows();
    }

    fn launch_after_yml_pick(&mut self, pi: usize, force_build: bool, skip_build: bool) {
        if let Some(Row {
            kind: RowKind::App { pid: Some(pid), .. },
            ..
        }) = self.current_row()
            && self.runner.find_by_pid(*pid).is_none()
        {
            self.message = "yml saved · externally started process - stop it first (s)".into();
            return;
        }
        let path = self.inv.projects[pi].path.clone();
        if let Some(m) = self.runner.find_by_project(&path)
            && matches!(m.state, RunState::Starting | RunState::Running)
        {
            let id = m.id.clone();
            let _ = self.stop_managed(&id);
        }
        if let Err(e) = self.launch_project_with_mode(pi, force_build, skip_build) {
            self.message = format!("launch failed: {e:#}");
        }
    }

    fn handle_yml_picker(&mut self, action: Action) {
        let Some(mut picker) = self.yml_picker.take() else {
            self.mode = Mode::Normal;
            return;
        };
        let n = picker.items.len();
        match action {
            Action::Move(d) => {
                picker.selected = clamp_move(picker.selected, d, n);
                self.yml_picker = Some(picker);
            }
            Action::PageDown => {
                picker.selected = clamp_move(picker.selected, 8, n);
                self.yml_picker = Some(picker);
            }
            Action::PageUp => {
                picker.selected = clamp_move(picker.selected, -8, n);
                self.yml_picker = Some(picker);
            }
            Action::Home => {
                picker.selected = 0;
                self.yml_picker = Some(picker);
            }
            Action::End => {
                picker.selected = n.saturating_sub(1);
                self.yml_picker = Some(picker);
            }
            Action::Enter => {
                if let Some(chosen) = picker.items.get(picker.selected) {
                    self.apply_spring_config(picker.project_idx, chosen);
                }
                self.mode = Mode::Normal;
            }
            Action::Restart | Action::FastLaunch | Action::ForceBuildLaunch => {
                let pi = picker.project_idx;
                if let Some(chosen) = picker.items.get(picker.selected) {
                    self.apply_spring_config(pi, chosen);
                }
                self.mode = Mode::Normal;
                let (force_build, skip_build) = match action {
                    Action::ForceBuildLaunch => (true, false),
                    Action::FastLaunch => (false, true),
                    _ => (false, !self.cfg.build_on_launch),
                };
                self.launch_after_yml_pick(pi, force_build, skip_build);
            }
            Action::OverrideModal => {
                self.mode = Mode::Normal;
                self.open_override_modal();
            }
            Action::Esc => {
                self.mode = Mode::Normal;
            }
            _ => {
                self.yml_picker = Some(picker);
            }
        }
    }

    fn handle_goto(&mut self, action: Action) {
        match action {
            Action::FilterChar(c) => {
                self.goto_filter.push(c);
                self.picker_selected = 0;
            }
            Action::FilterBackspace => {
                self.goto_filter.pop();
            }
            Action::Move(d) => {
                let n = self.goto_items().len();
                self.picker_selected = clamp_move(self.picker_selected, d, n);
            }
            Action::Enter => {
                let items = self.goto_items();
                if let Some((_, row_idx)) = items.get(self.picker_selected) {
                    let target = *row_idx;
                    self.select_row(target);
                    self.enter_pane(Focus::List);
                }
                self.mode = Mode::Normal;
            }
            Action::Esc => self.mode = Mode::Normal,
            _ => {}
        }
    }

    pub fn goto_items(&self) -> Vec<(String, usize)> {
        let needle = self.goto_filter.trim().to_lowercase();
        let mut counts: HashMap<(&str, &str), usize> = HashMap::new();
        for r in &self.rows {
            *counts
                .entry((r.group.as_str(), r.label.as_str()))
                .or_insert(0) += 1;
        }
        self.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| needle.is_empty() || r.search_text().to_lowercase().contains(&needle))
            .map(|(i, r)| {
                let dup = counts
                    .get(&(r.group.as_str(), r.label.as_str()))
                    .copied()
                    .unwrap_or(0)
                    > 1;
                let title = if dup {
                    if let RowKind::App {
                        project: Some(pi), ..
                    } = r.kind
                    {
                        format!(
                            "[{}] {} ({})",
                            r.group,
                            r.label,
                            self.inv.projects[pi].path.display()
                        )
                    } else {
                        format!("[{}] {} ({})", r.group, r.label, r.detail)
                    }
                } else {
                    format!("[{}] {}", r.group, r.label)
                };
                (title, i)
            })
            .collect()
    }

    fn handle_help(&mut self, action: Action) {
        match action {
            Action::Move(d) => self.help_scroll = clamp_move(self.help_scroll, d, 58),
            Action::PageDown => self.help_scroll = clamp_move(self.help_scroll, 10, 58),
            Action::PageUp => self.help_scroll = clamp_move(self.help_scroll, -10, 58),
            Action::Home => self.help_scroll = 0,
            Action::Enter | Action::Esc | Action::Help => self.mode = Mode::Normal,
            Action::Quit(_) => self.should_quit = true,
            Action::FilterMode => self.mode = Mode::Normal,
            _ => {}
        }
    }

    fn handle_picker(&mut self, action: Action) {
        let n = match self.mode {
            Mode::JdkPicker => self.inv.jdks.len(),
            Mode::MavenPicker => self.inv.mavens.len(),
            Mode::ConfigPicker => self.current_config_count(),
            _ => 0,
        };
        match action {
            Action::Move(d) => self.picker_selected = clamp_move(self.picker_selected, d, n),
            Action::Enter => {
                match self.mode {
                    Mode::JdkPicker => {
                        self.active_jdk = self.picker_selected;
                        self.jdk_pinned = true;
                        self.message = format!("JDK -> {}", self.jdk_label());
                    }
                    Mode::MavenPicker => {
                        self.active_maven = self.picker_selected;
                        self.message = format!("Maven -> {}", self.maven_label());
                    }
                    Mode::ConfigPicker => {
                        if let Some(pi) = self.current_row().and_then(|r| match r.kind {
                            RowKind::App {
                                project: Some(i), ..
                            } => Some(i),
                            _ => None,
                        }) {
                            self.active_config
                                .insert(self.config_key(pi), self.picker_selected);
                            self.message =
                                format!("launch config -> {}", self.current_config_label());
                            self.rebuild_rows();
                        }
                    }
                    _ => {}
                }
                self.mode = Mode::Normal;
            }
            Action::Esc => self.mode = Mode::Normal,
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
                let mut stopped_ok = true;
                if let Some(m) = self.runner.find_by_pid(conflict.blocker_pid) {
                    let id = m.id.clone();
                    if let Err(e) = self.stop_managed(&id) {
                        self.message = format!("failed to stop pid {}: {e}", conflict.blocker_pid);
                        stopped_ok = false;
                    }
                } else if let Err(e) = Runner::stop_external(conflict.blocker_pid) {
                    self.message = format!("failed to kill pid {}: {e}", conflict.blocker_pid);
                    stopped_ok = false;
                }
                if stopped_ok {
                    self.inv.running.retain(|a| a.pid != conflict.blocker_pid);
                    std::thread::sleep(Duration::from_millis(150));
                    let _ = self.launch_project(conflict.project_idx);
                }
            }
            return;
        }
        if prev_mode == Mode::ConfirmStop {
            if !self.confirm_batch_pids.is_empty() {
                let pids = std::mem::take(&mut self.confirm_batch_pids);
                let mut stopped = 0usize;
                for pid in pids {
                    if let Some(m) = self.runner.find_by_pid(pid) {
                        let id = m.id.clone();
                        if self.stop_managed(&id).is_ok() {
                            stopped += 1;
                        }
                    } else if Runner::stop_external(pid).is_ok() {
                        self.file_logs.retain(|_, s| s.pid != Some(pid));
                        self.file_log_overlays.retain(|(_, p), _| *p != Some(pid));
                        self.inv.running.retain(|a| a.pid != pid);
                        stopped += 1;
                    }
                }
                self.reset_log_stream();
                self.rebuild_rows();
                self.request_process_refresh();
                self.message = format!("batch stopped {stopped} service(s)");
                return;
            }
            if let Some(pid) = self.confirm_pid.take() {
                if let Some(m) = self.runner.find_by_pid(pid) {
                    let id = m.id.clone();
                    self.finish_stop_managed(&id, false);
                } else {
                    match Runner::stop_external(pid) {
                        Ok(()) => {
                            self.reset_log_stream();
                            self.file_logs.retain(|_, s| s.pid != Some(pid));
                            self.file_log_overlays.retain(|(_, p), _| *p != Some(pid));
                            self.inv.running.retain(|a| a.pid != pid);
                            self.rebuild_rows();
                            self.message = format!("sent stop to pid {pid}");
                            self.request_process_refresh();
                        }
                        Err(e) => self.message = format!("stop failed: {e}"),
                    }
                }
            }
        } else {
            for id in self.runner.managed.keys().cloned().collect::<Vec<_>>() {
                let _ = self.stop_managed(&id);
            }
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
            // Shortcut keys work directly while the right-click menu is open.
            Action::ClearLog | Action::ConfigPicker => {
                self.execute_log_menu_item(LogMenuItem::ClearAll);
            }
            Action::CopyLine => self.execute_log_menu_item(LogMenuItem::CopyLine),
            Action::CopyAll => self.execute_log_menu_item(LogMenuItem::CopyAll),
            Action::End | Action::Goto => self.execute_log_menu_item(LogMenuItem::FollowTail),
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

    // ---------------------------------------------------------------- vim layers

    pub fn is_log_content(&self) -> bool {
        self.layer == Layer::Content && self.focus == Focus::Log
    }

    fn navigate(&mut self, c: char) {
        match self.layer {
            Layer::Panes => self.navigate_panes(c),
            Layer::Content => self.navigate_content(c),
        }
    }

    /// In PANES nothing is active yet: h/j/k/l targets a window by geometry.
    /// Sidebar is on the left, ITEMS on the top-right, LOG at the bottom-right.
    fn navigate_panes(&mut self, c: char) {
        let target = match c {
            'h' => Focus::Sidebar,
            'j' => Focus::Log,
            // `l` leaves the sidebar for the items; `k` climbs back up from LOG.
            'l' | 'k' => Focus::List,
            _ => self.hover.unwrap_or(Focus::List),
        };
        let target = match target {
            Focus::Sidebar if !self.show_sidebar => Focus::List,
            Focus::Log if !self.show_log => Focus::List,
            other => other,
        };
        self.hover = Some(target);
        self.focus = target;
        self.message = format!("{} selected · Enter enter · ? help", target.label());
    }

    fn navigate_content(&mut self, c: char) {
        match self.focus {
            Focus::List => match c {
                'j' => self.move_selection(1),
                'k' => self.move_selection(-1),
                'h' => self.shift_view(-1),
                'l' => self.shift_view(1),
                _ => {}
            },
            Focus::Sidebar => match c {
                'j' | 'l' => self.shift_view(1),
                'k' | 'h' => self.shift_view(-1),
                _ => {}
            },
            Focus::Log => match c {
                'j' => self.log_step(1),
                'k' => self.log_step(-1),
                'h' => self.log_page(-1),
                'l' => self.log_page(1),
                _ => {}
            },
        }
    }

    fn navigate_move(&mut self, d: i32) {
        match self.layer {
            Layer::Panes => self.navigate_panes(if d > 0 { 'j' } else { 'k' }),
            Layer::Content => self.move_selection(d),
        }
    }

    /// Hiding the window that owns the cursor must not leave CONTENT pointing
    /// at an invisible pane: drop back to PANES with nothing selected.
    fn reset_hidden_focus(&mut self, fallback: Focus) {
        self.focus = fallback;
        self.layer = Layer::Panes;
        self.hover = None;
        self.visual_anchor = None;
        self.zoom = None;
    }

    /// `z` inside a window, or `prefix z` from anywhere: show that pane on its
    /// own, hiding every other one. Pressing it again restores the split.
    fn toggle_zoom(&mut self) {
        if self.zoom.take().is_some() {
            self.message = "split layout restored · z shows one window".into();
            return;
        }
        // In PANES the highlight decides; in CONTENT the window you are in.
        let target = if self.layer == Layer::Panes {
            self.hover.unwrap_or(self.focus)
        } else {
            self.focus
        };
        self.zoom = Some(target);
        self.message = format!("{} full screen · z or Esc twice restores", target.label());
    }

    fn toggle_log_pane(&mut self) {
        self.show_log = !self.show_log;
        if !self.show_log {
            if self.focus == Focus::Log {
                self.reset_hidden_focus(Focus::List);
            } else {
                self.zoom = None;
            }
        }
    }

    fn enter_pane(&mut self, f: Focus) {
        match f {
            Focus::Sidebar => self.show_sidebar = true,
            Focus::Log => self.show_log = true,
            Focus::List => {}
        }
        self.focus = f;
        self.hover = Some(f);
        self.layer = Layer::Content;
        self.visual_anchor = None;
        // A zoomed layout always shows the pane you are in: without this,
        // escaping to PANES and entering another window keeps the old one on
        // screen and the Enter looks like it did nothing.
        if self.zoom.is_some() {
            self.zoom = Some(f);
        }
        if f == Focus::Log {
            // Never re-enable follow just by entering the pane: a frozen view
            // (after j/k or while yanking) must stay exactly where it is.
            if self.log_follow {
                self.log_cursor = self.log_len().saturating_sub(1);
            }
            self.sync_log_view();
            self.message = format!(
                "LOG · {} · j/k line · Enter blank · C/R-click clear · v/y/Y copy · G tail",
                if self.log_follow { "FOLLOW" } else { "SCROLL" }
            );
        } else {
            self.message = format!(
                "{} · j/k move · h/l workspace · Enter act · Esc panes",
                f.label()
            );
        }
    }

    fn escape(&mut self) {
        if self.visual_anchor.is_some() {
            self.visual_anchor = None;
            self.message = "visual selection cancelled".into();
            return;
        }
        if self.layer == Layer::Content {
            self.layer = Layer::Panes;
            self.hover = Some(self.focus);
            self.message =
                "PANES · h/j/k/l pick a window · Enter enter · Esc clears filters".into();
            return;
        }
        self.filter.clear();
        self.status_filter = None;
        self.log_search.clear();
        self.log_level_filter = LogLevelFilter::All;
        self.marked_projects.clear();
        self.message.clear();
        self.zoom = None;
        self.rebuild_rows();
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
            self.message = "no log lines yet - start an app first".into();
            return;
        }
        let cur = self.log_cursor.min(total - 1) as i64;
        let next = (cur + d as i64).clamp(0, total as i64 - 1) as usize;
        self.log_cursor = next;
        // Scrolling up freezes the viewport; scrolling back down to the final
        // line re-arms FOLLOW (unless extending a visual selection).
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
            self.message = "no active log search - press / inside LOG".into();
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

    /// Keep the yank cursor inside the visible window (unless following the tail).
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
            self.message = "VISUAL · j/k extend · y yank · Esc cancel".into();
        }
    }

    pub fn log_selection(&self) -> Option<(usize, usize)> {
        self.visual_anchor
            .map(|a| (a.min(self.log_cursor), a.max(self.log_cursor)))
    }

    /// Pure range calculation: `Y` yanks everything, `v` yanks anchor..cursor,
    /// plain `y` yanks the cursor line. Kept separate so it is unit-testable.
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
            self.message = "no log stream to yank - launch an app first".into();
            return;
        };
        // The buffer holds the raw stream; the clipboard gets what a terminal
        // would have shown, without colour codes.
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
            Ok(()) => format!("yanked {count} line(s) to the system clipboard"),
            Err(e) => match crate::clipboard::fallback_file(&text) {
                Ok(path) => format!("clipboard unavailable ({e}) - saved to {}", path.display()),
                Err(_) => format!("clipboard unavailable: {e}"),
            },
        };
    }

    fn current_config_count(&self) -> usize {
        self.current_row()
            .and_then(|r| match r.kind {
                RowKind::App {
                    project: Some(pi), ..
                } => Some(pi),
                _ => None,
            })
            .map(|pi| self.inv.projects[pi].launch_configs.len())
            .unwrap_or(0)
    }

    /// Legacy prefix focus shortcut: in the Vim model this enters the window.
    fn set_focus(&mut self, n: u8) {
        let f = match n {
            0 => Focus::Sidebar,
            2 => Focus::Log,
            _ => Focus::List,
        };
        self.enter_pane(f);
    }

    fn select_row(&mut self, idx: usize) {
        self.selected = idx.min(self.rows.len().saturating_sub(1));
        self.sync_log_target();
    }

    fn move_selection(&mut self, d: i32) {
        match self.focus {
            Focus::Sidebar => {
                let n = View::ALL.len();
                self.sidebar_selected = clamp_move(self.sidebar_selected, d, n);
                if let Some(v) = View::ALL.get(self.sidebar_selected) {
                    self.set_view(*v);
                }
            }
            Focus::List => {
                let next = clamp_move(self.selected, d, self.rows.len());
                self.select_row(next);
            }
            Focus::Log => self.log_step(d),
        }
    }

    fn shift_view(&mut self, d: i32) {
        let cur = View::ALL.iter().position(|v| *v == self.view).unwrap_or(0) as i32;
        let n = View::ALL.len() as i32;
        let next = (cur + d).rem_euclid(n) as usize;
        self.set_view(View::ALL[next]);
    }

    fn set_view(&mut self, v: View) {
        self.view = v;
        self.sidebar_selected = View::ALL.iter().position(|x| *x == v).unwrap_or(0);
        self.selected = 0;
        self.rebuild_rows();
        self.sync_log_target();
    }

    fn primary_action(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        match row.kind {
            RowKind::Jdk(i) => {
                self.active_jdk = i;
                self.jdk_pinned = true;
                self.message = format!("JDK -> {}", self.jdk_label());
            }
            RowKind::Maven(i) => {
                self.active_maven = i;
                self.message = format!("Maven -> {}", self.maven_label());
            }
            RowKind::App { project, pid } => {
                if !self.marked_projects.is_empty() && row.group == "PROJECTS" {
                    self.launch_marked_projects(false);
                    return;
                }
                if pid.is_some() || matches!(row.state, RunState::Running | RunState::Starting) {
                    self.selected_log_id = self.current_log_id();
                    self.enter_pane(Focus::Log);
                    self.log_follow = true;
                    self.sync_log_view();
                    self.message = "attached to live log · j/k scroll · y yank".into();
                    return;
                }
                match project {
                    Some(pi) => {
                        let _ = self.launch_project(pi);
                    }
                    None => self.message = "no project associated with this process".into(),
                }
            }
        }
    }

    pub(crate) fn resolve_jdk(&self, project: &Project, cfg: &LaunchConfig) -> Jdk {
        // Priority: explicit user/config JDK selection > IDEA run config JRE >
        // IDEA project SDK (.idea/misc.xml) > pom <java.version> match > active_jdk fallback.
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
        self.launch_project_ext(pi, false)
    }

    pub fn launch_project_ext(&mut self, pi: usize, force_build: bool) -> Result<String> {
        let skip_build = !force_build && !self.cfg.build_on_launch;
        self.launch_project_with_mode(pi, force_build, skip_build)
    }

    pub fn launch_project_with_mode(
        &mut self,
        pi: usize,
        force_build: bool,
        skip_build: bool,
    ) -> Result<String> {
        if self.inv.jdks.is_empty() {
            anyhow::bail!("no JDK discovered - press r to rescan or set preferred_jdk in config");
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
                self.enter_pane(Focus::Log);
                self.log_follow = true;
                self.rebuild_rows();
                self.sync_log_view();
                let eco_tag = if self.eco_mode { " [ECO]" } else { "" };
                let build_tag = if skip_build && !force_build && !is_building {
                    " [NO-BUILD]"
                } else {
                    ""
                };
                let yml_tag = override_cfg
                    .as_ref()
                    .filter(|o| o.config_file.is_some() || !o.profiles.trim().is_empty())
                    .map(|o| format!(" [{}]", o.summary()))
                    .unwrap_or_default();
                self.message = if is_building && skip_build && !force_build {
                    format!(
                        "classes missing, building deps for {}{}{} with {} ({}) · live log below",
                        project.name, yml_tag, eco_tag, jdk.name, jdk.version
                    )
                } else if is_building {
                    format!(
                        "building deps for {}{}{} with {} ({}) · live log below",
                        project.name, yml_tag, eco_tag, jdk.name, jdk.version
                    )
                } else {
                    format!(
                        "launched {}{}{}{} with {} ({}) · log is live",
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

    pub fn stop_managed(&mut self, id: &str) -> Result<()> {
        let matched_java_pid = if let Some(m) = self.runner.managed.get(id) {
            self.inv
                .running
                .iter()
                .find_map(|a| self.managed_matches_running(m, a).then_some(a.pid))
        } else {
            None
        };
        let res = self.runner.stop(id);
        if let Some(jpid) = matched_java_pid {
            let _ = Runner::stop_external(jpid);
        }
        res
    }

    fn finish_stop_managed(&mut self, id: &str, was_dead: bool) {
        match self.stop_managed(id) {
            Ok(()) => {
                self.reset_log_stream();
                self.message = if was_dead {
                    format!("dismissed {id}")
                } else {
                    format!("stopped {id}")
                };
                self.rebuild_rows();
                self.request_process_refresh();
            }
            Err(e) => self.message = format!("stop failed: {e}"),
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
        let RowKind::App { pid, .. } = row.kind else {
            self.message = "select an application first".into();
            return;
        };
        let Some(pid) = pid else {
            self.message = "not running".into();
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
            self.finish_stop_managed(&id, true);
        } else {
            self.confirm_pid = Some(pid);
            self.mode = Mode::ConfirmStop;
        }
    }

    fn restart_selected(&mut self) {
        self.restart_or_build_selected(false, !self.cfg.build_on_launch);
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
        let RowKind::App {
            project: Some(pi),
            pid,
            ..
        } = row.kind
        else {
            self.message = "no project selected".into();
            return;
        };
        if let Some(pid) = pid {
            if let Some(m) = self.runner.find_by_pid(pid) {
                let id = m.id.clone();
                let _ = self.stop_managed(&id);
            } else {
                self.message = "externally started process - stop it first (s)".into();
                return;
            }
        }
        if let Err(e) = self.launch_project_with_mode(pi, force_build, skip_build) {
            self.message = format!("launch failed: {e:#}");
        }
    }

    fn toggle_mark_selected(&mut self) {
        let Some(row) = self.current_row().cloned() else {
            return;
        };
        let RowKind::App {
            project: Some(pi), ..
        } = row.kind
        else {
            self.message = "mark works on project/app rows".into();
            return;
        };
        let path = self.inv.projects[pi].path.clone();
        if !self.marked_projects.remove(&path) {
            self.marked_projects.insert(path);
        }
        let count = self.marked_projects.len();
        if self.selected + 1 < self.rows.len() && self.rows[self.selected + 1].group == row.group {
            self.select_row(self.selected + 1);
        }
        self.message = if count == 0 {
            "no projects marked".into()
        } else {
            format!("{count} project(s) marked · Enter launch · R restart · s stop · u clear")
        };
    }

    fn launch_marked_projects(&mut self, force_build: bool) {
        self.launch_marked_projects_with_mode(
            force_build,
            !force_build && !self.cfg.build_on_launch,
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
        let mut started = 0usize;
        for pi in targets {
            let path = self.inv.projects[pi].path.clone();
            if let Some(m) = self.runner.find_by_project(&path)
                && matches!(m.state, RunState::Starting | RunState::Running)
            {
                if force_build || skip_build {
                    let id = m.id.clone();
                    let _ = self.stop_managed(&id);
                } else {
                    continue;
                }
            }
            if self
                .launch_project_with_mode(pi, force_build, skip_build)
                .is_ok()
            {
                started += 1;
            }
        }
        self.message = format!(
            "batch launched {started} of {} marked project(s)",
            self.marked_projects.len()
        );
    }

    fn open_override_modal(&mut self) {
        let Some(pi) = self.current_row().and_then(|r| match r.kind {
            RowKind::App {
                project: Some(i), ..
            } => Some(i),
            _ => None,
        }) else {
            self.message = "select a project first to override launch parameters".into();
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
        self.override_draft = Some(OverrideDraft {
            project_idx: pi,
            project_name: proj.name.clone(),
            field: 0,
            profiles: existing.profiles,
            port: existing.port.map(|p| p.to_string()).unwrap_or_default(),
            vm_options: existing.vm_options,
            extra_args: existing.extra_args,
            config_file,
            discovered_profiles,
            chip_cursor: 0,
        });
        self.mode = Mode::Override;
    }

    fn selected_service_port(&self) -> Option<u16> {
        let row = self.current_row()?;
        let RowKind::App { project, pid } = row.kind else {
            return None;
        };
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
            self.message = "no listening port detected for the selected row".into();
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
            self.message = "no active port conflict detected on failed launches".into();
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
        let owner = scan::process::find_port_owner(port).or_else(|| {
            self.inv
                .running
                .iter()
                .find(|a| a.ports.contains(&port))
                .map(|a| (a.pid, a.name.clone()))
        });
        if let Some((blocker_pid, blocker_name)) = owner {
            let project_name = self.inv.projects[project_idx].name.clone();
            self.message = format!(
                "port :{port} occupied by {blocker_name} (pid {blocker_pid}) · press K to kill & retry"
            );
            self.port_conflict = Some(PortConflict {
                project_idx,
                project_name,
                port,
                blocker_pid,
                blocker_name,
            });
        } else {
            self.message = format!("launch failed: port :{port} is already in use");
        }
    }

    pub fn request_rescan(&mut self) {
        if self.rescan_rx.is_some() {
            return;
        }
        let cfg = self.cfg.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        self.rescan_rx = Some(rx);
        self.message = "rescanning workspace in background…".into();
        if std::thread::Builder::new()
            .name("tspb-rescan".into())
            .spawn(move || {
                let _ = tx.send(scan::collect(&cfg));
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
                self.spring_configs_cache.borrow_mut().clear();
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
        self.spring_configs_cache.borrow_mut().clear();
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
            _ => None,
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
                if let RowKind::App {
                    pid: Some(ref mut p),
                    ..
                } = row.kind
                    && *p == old_pid
                {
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
        // While following the tail, every new line scrolls into view. An app
        // that is logging hard must not leave the cursor stranded mid-buffer.
        // Frozen views (j/k, v, y) keep their position: copying is not a scroll.
        if self.log_follow {
            self.sync_log_view();
        }
        self.poll_process_refresh();
        if self.last_proc_refresh.elapsed() >= Duration::from_secs(3) {
            self.request_process_refresh();
        }
    }

    /// Follow the cursor: when the selected row points at another stream or pid,
    /// drop the old scroll position, visual selection and jump back to live tail.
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
                // Mouse always acts on the pane under the pointer and enters it.
                if in_rect(self.hitboxes.log, x, y) {
                    if !self.is_log_content() {
                        self.enter_pane(Focus::Log);
                    }
                    self.log_step(d);
                } else if in_rect(self.hitboxes.list, x, y) {
                    if self.layer == Layer::Panes
                        || (self.layer == Layer::Content && self.focus != Focus::List)
                    {
                        self.enter_pane(Focus::List);
                    }
                    self.move_selection(d);
                } else if in_rect(self.hitboxes.sidebar, x, y) {
                    if self.layer == Layer::Panes
                        || (self.layer == Layer::Content && self.focus != Focus::Sidebar)
                    {
                        self.enter_pane(Focus::Sidebar);
                    }
                    self.move_selection(d);
                }
            }
            MouseEventKind::Down(MouseButton::Left) => {
                if in_rect(self.hitboxes.sidebar, x, y) {
                    if y > self.hitboxes.sidebar.y
                        && y + 1 < self.hitboxes.sidebar.y + self.hitboxes.sidebar.height
                    {
                        let idx = (y - self.hitboxes.sidebar.y - 1) as usize;
                        if let Some(v) = View::ALL.get(idx) {
                            self.set_view(*v);
                        }
                    }
                    self.enter_pane(Focus::Sidebar);
                } else if in_rect(self.hitboxes.list, x, y) {
                    if y > self.hitboxes.list.y
                        && y + 1 < self.hitboxes.list.height + self.hitboxes.list.y
                    {
                        let idx = self.list_scroll_offset + (y - self.hitboxes.list.y - 1) as usize;
                        if let Some(entry) = self.lines().get(idx)
                            && let Some(r) = entry.row
                        {
                            self.select_row(r);
                        }
                    }
                    self.enter_pane(Focus::List);
                } else if in_rect(self.hitboxes.log, x, y) {
                    self.enter_pane(Focus::Log);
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
                self.enter_pane(Focus::Log);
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
                if r.group == "PROJECTS" {
                    format!("PROJECTS::{}", self.inv.projects[pi].path.display())
                } else {
                    format!(
                        "{}::{}::{:?}",
                        r.group,
                        self.inv.projects[pi].path.display(),
                        pid
                    )
                }
            }
            RowKind::App { project: None, pid } => {
                format!("{}::{}::{:?}", r.group, r.label, pid)
            }
            RowKind::Jdk(i) => format!("JDK::{}", self.inv.jdks[i].home.display()),
            RowKind::Maven(i) => format!("MAVEN::{}", self.inv.mavens[i].home.display()),
        }
    }
}

/// Match a configured/IDEA JDK name against discovered JDKs.
/// Exact match (full name or SDK base name before ` (`) wins over substring match
/// so e.g. `"1.8"` never matches `"liberica-1.8 (1.8.0_513)"` by mistake.
fn find_jdk_by_name<'a>(jdks: &'a [Jdk], wanted: &str) -> Option<(usize, &'a Jdk)> {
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

fn jdk_major(version: &str) -> Option<u32> {
    let mut parts = version.trim_matches('"').split('.');
    let mut major: u32 = parts.next()?.parse().ok()?;
    if major == 1 {
        // Legacy "1.8.0_302" style version strings.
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

/// Returns `(thread_port_match, body_port_match)`. Thread pools like
/// `[http-nio-7017-exec-6]` positively identify the owning JVM thread.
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
        // Thread/startup identity always belongs to the JVM executing that line.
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

/// Filter log lines by minimum severity (`All`, `WarnPlus`, `ErrorOnly`) while
/// preserving multi-line exception stack traces attached to matching records.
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
