use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Origin {
    Env,
    Idea,
    System,
    Sdkman,
    Project,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::Env => "ENV",
            Origin::Idea => "IDEA",
            Origin::System => "SYSTEM",
            Origin::Sdkman => "SDKMAN",
            Origin::Project => "PROJECT",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Jdk {
    pub name: String,
    pub home: PathBuf,
    pub version: String,
    pub java: PathBuf,
    pub origin: Origin,
}

#[derive(Clone, Debug)]
pub struct Maven {
    pub name: String,
    pub home: PathBuf,
    pub version: String,
    pub executable: PathBuf,
    pub origin: Origin,
    pub wrapper: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuildTool {
    Maven,
    Gradle,
}

impl BuildTool {
    pub fn label(self) -> &'static str {
        match self {
            BuildTool::Maven => "maven",
            BuildTool::Gradle => "gradle",
        }
    }
}

/// IDEA `SpringBootApplicationConfigurationType` run configuration, or a synthesized default.
#[derive(Clone, Debug)]
pub struct LaunchConfig {
    pub name: String,
    pub main_class: Option<String>,
    pub module_dir: Option<PathBuf>,
    pub idea_module: Option<String>,
    pub jre_name: Option<String>,
    pub vm_options: String,
    pub program_args: String,
    pub active_profiles: String,
    pub envs: Vec<(String, String)>,
    pub origin: String,
}

/// A discovered Spring Boot YAML/properties configuration or profile for a module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SpringConfigKind {
    /// Use project / IDEA default configuration (clears YML/profile overrides).
    Default,
    /// Activate a standard Spring profile (`-Dspring-boot.run.profiles=<p>` /
    /// `--spring.profiles.active=<p>`).
    Profile(String),
    /// Load a specific `.yml`/`.yaml`/`.properties` file via
    /// `--spring.config.additional-location=file:<path>`, optionally also activating a profile.
    ConfigFile {
        path: PathBuf,
        profile: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpringConfig {
    pub label: String,
    pub source: String,
    pub kind: SpringConfigKind,
}

/// Non-destructive per-project launch parameter overrides configured inside the TUI.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LaunchOverride {
    #[serde(default)]
    pub profiles: String,
    #[serde(default)]
    pub config_file: Option<PathBuf>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub vm_options: String,
    #[serde(default)]
    pub extra_args: String,
}

impl LaunchOverride {
    pub fn is_empty(&self) -> bool {
        self.profiles.trim().is_empty()
            && self.config_file.is_none()
            && self.port.is_none()
            && self.vm_options.trim().is_empty()
            && self.extra_args.trim().is_empty()
    }

    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(ref cfg_file) = self.config_file {
            let short = cfg_file
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| cfg_file.display().to_string());
            parts.push(format!("yml={short}"));
        }
        if !self.profiles.trim().is_empty() {
            parts.push(format!("profile={}", self.profiles.trim()));
        }
        if let Some(port) = self.port {
            parts.push(format!(":{port}"));
        }
        if !self.vm_options.trim().is_empty() {
            parts.push(format!("vm={}", self.vm_options.trim()));
        }
        if !self.extra_args.trim().is_empty() {
            parts.push(format!("args={}", self.extra_args.trim()));
        }
        parts.join(" ")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogLevelFilter {
    #[default]
    All,
    WarnPlus,
    ErrorOnly,
}

impl LogLevelFilter {
    pub fn next(self) -> Self {
        match self {
            Self::All => Self::WarnPlus,
            Self::WarnPlus => Self::ErrorOnly,
            Self::ErrorOnly => Self::All,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "ALL",
            Self::WarnPlus => "WARN+",
            Self::ErrorOnly => "ERROR",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    pub name: String,
    pub path: PathBuf,
    pub build: BuildTool,
    pub has_wrapper: bool,
    pub main_class: Option<String>,
    /// Major Java version declared by this module or one of its parent poms.
    pub java_version: Option<u32>,
    /// Project SDK name declared in the nearest enclosing `.idea/misc.xml`.
    pub idea_jdk_name: Option<String>,
    pub launch_configs: Vec<LaunchConfig>,
    pub origin: Origin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunState {
    Idle,
    Starting,
    Running,
    Failed,
    Exited,
}

impl RunState {
    /// Concise, intuitive service lifecycle label.
    pub fn marker(self) -> &'static str {
        match self {
            RunState::Running => "RUN",
            RunState::Starting => "BOOT",
            RunState::Failed => "FAIL",
            RunState::Idle => "STOP",
            RunState::Exited => "EXIT",
        }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            RunState::Starting => "\u{25d0}",
            RunState::Failed => "\u{2716}",
            RunState::Idle => "\u{25cb}",
            RunState::Exited => "\u{2298}",
            RunState::Running => "\u{25cf}",
        }
    }
}

#[derive(Clone, Debug)]
pub struct RunningApp {
    pub pid: u32,
    pub ancestor_pids: Vec<u32>,
    pub main_class: String,
    pub name: String,
    pub jdk_home: Option<PathBuf>,
    pub work_dir: Option<PathBuf>,
    pub ports: Vec<u16>,
    /// Resident physical memory (RSS) in MiB, when available from OS scan.
    pub memory_mb: Option<u64>,
    pub cmdline: String,
    pub managed: bool,
    pub origin: Origin,
}

#[derive(Clone, Debug, Default)]
pub struct Inventory {
    pub jdks: Vec<Jdk>,
    pub mavens: Vec<Maven>,
    pub projects: Vec<Project>,
    pub running: Vec<RunningApp>,
}

impl Inventory {
    pub fn summary(&self) -> String {
        format!(
            "JDK {} | Maven {} | Projects {} | Running {}",
            self.jdks.len(),
            self.mavens.len(),
            self.projects.len(),
            self.running.len()
        )
    }
}

/// One row in the Services list. Indices point into `Inventory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    App {
        project: Option<usize>,
        pid: Option<u32>,
    },
}

/// In-flight asynchronous lifecycle operation on a service.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingOp {
    Launching,
    Stopping,
    Restarting,
}

impl PendingOp {
    pub fn label(self) -> &'static str {
        match self {
            Self::Launching => "LAUNCH",
            Self::Stopping => "STOP..",
            Self::Restarting => "RSTRT",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    pub kind: RowKind,
    pub label: String,
    pub origin: Origin,
    pub state: RunState,
    pub building: bool,
    pub pending_op: Option<PendingOp>,
    pub profile: String,
    pub profile_overridden: bool,
    pub ports: Vec<u16>,
    pub port_overridden: bool,
    pub port_conflict: bool,
    pub memory_mb: Option<u64>,
    pub managed: bool,
    pub detail: String,
}

impl Row {
    pub fn search_text(&self) -> String {
        let ports_str: String = self
            .ports
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "{} {} {} {} {} {}",
            self.state.marker(),
            self.label,
            self.profile,
            ports_str,
            self.origin.label(),
            self.detail
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Services,
    Running,
}

impl View {
    pub const ALL: [View; 2] = [View::Services, View::Running];

    pub fn title(self) -> &'static str {
        match self {
            View::Services => "Services",
            View::Running => "Running",
        }
    }
}
