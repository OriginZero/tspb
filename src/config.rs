use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Unified build strategy before launching a Spring Boot service.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildMode {
    /// Smart incremental reactor pre-build when sources change (default).
    #[default]
    Auto,
    /// Skip compilation & reactor pre-build (auto-falls back if classes are missing).
    Skip,
    /// Always run full reactor pre-build + compile on every launch.
    Always,
}

impl BuildMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Skip => "skip",
            Self::Always => "always",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Auto => "auto (incremental when changed)",
            Self::Skip => "skip (fast launch, no compile)",
            Self::Always => "always (full reactor rebuild)",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Auto => Self::Skip,
            Self::Skip => Self::Always,
            Self::Always => Self::Auto,
        }
    }

    pub fn prev(self) -> Self {
        match self {
            Self::Auto => Self::Always,
            Self::Skip => Self::Auto,
            Self::Always => Self::Skip,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "skip" | "fast" | "no-build" => Some(Self::Skip),
            "always" | "force" | "rebuild" => Some(Self::Always),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(default)]
pub struct Config {
    /// Project scan roots. Empty (the default) means: index the repository
    /// containing the current working directory.
    pub scan_roots: Vec<PathBuf>,
    /// Preferred toolchain by name (matched case-insensitively, exact/base name first).
    pub preferred_jdk: Option<String>,
    pub preferred_maven: Option<String>,
    /// Unified build strategy on launch: "auto" | "skip" | "always".
    pub build_mode: BuildMode,
    /// Enable low-memory fast-startup JVM flags (`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1 ...`).
    pub eco_mode: bool,
    /// Lines kept in the in-memory log ring buffer per process.
    pub log_capacity: usize,
    /// Extra arguments appended to every launch (e.g. --spring.profiles.active=dev).
    pub extra_args: Vec<String>,
    /// Max directory depth for project discovery.
    pub max_depth: usize,
    /// Milliseconds between automatic inventory refresh / log redraw.
    pub tick_ms: u64,
    /// Skip IDE-bundled JetBrains Runtime (JBR) toolchains.
    pub skip_jbr: bool,
    /// Ignore IDEA's historical project roots; index only `scan_roots` / cwd.
    pub strict_roots: bool,
    /// List only modules that can actually be launched (own Spring Boot main class).
    pub launchable_only: bool,
    /// Keep ANSI colour output enabled (`SPRING_OUTPUT_ANSI_ENABLED=ALWAYS`) even over pipes.
    pub color_output: bool,
    /// Legacy option retained for backward compatibility with older config.toml files.
    pub build_reactor_deps: bool,
    /// Legacy option retained for backward compatibility with older config.toml files.
    pub build_on_launch: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scan_roots: Vec::new(),
            preferred_jdk: None,
            preferred_maven: None,
            build_mode: BuildMode::Auto,
            eco_mode: false,
            log_capacity: 2000,
            extra_args: vec![],
            max_depth: 6,
            tick_ms: 250,
            skip_jbr: false,
            strict_roots: true,
            launchable_only: true,
            color_output: true,
            build_reactor_deps: true,
            build_on_launch: true,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        dirs::config_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("tspb")
            .join("config.toml")
    }

    pub fn load() -> Result<Self> {
        let path = Self::path();
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("reading config {}", path.display()))?;
        let mut cfg: Self =
            toml::from_str(&raw).with_context(|| format!("parsing config {}", path.display()))?;
        cfg.normalize();
        Ok(cfg)
    }

    /// Reconcile legacy `build_on_launch = false` with the unified `build_mode`.
    pub fn normalize(&mut self) {
        if self.build_mode == BuildMode::Auto && !self.build_on_launch {
            self.build_mode = BuildMode::Skip;
        } else if self.build_mode == BuildMode::Skip {
            self.build_on_launch = false;
        }
    }

    pub fn effective_build_mode(&self) -> BuildMode {
        if self.build_mode == BuildMode::Auto && !self.build_on_launch {
            BuildMode::Skip
        } else {
            self.build_mode
        }
    }

    pub fn set_build_mode(&mut self, mode: BuildMode) {
        self.build_mode = mode;
        self.build_on_launch = mode != BuildMode::Skip;
    }

    pub fn save_default(path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let template = "\
# tspb configuration (most users need no config at all)
scan_roots = []
# preferred_jdk = \"temurin-17\"
# preferred_maven = \"IDEA Maven\"
build_mode = \"auto\"   # auto | skip | always
eco_mode = false
log_capacity = 2000
extra_args = []
";
        std::fs::write(path, template)?;
        Ok(())
    }

    /// Classic global discovery roots, used by `--wide`.
    pub fn global_roots() -> Vec<PathBuf> {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let mut roots = vec![std::env::current_dir().unwrap_or_else(|_| home.clone())];
        for candidate in [
            home.join("IdeaProjects"),
            home.join("workspace"),
            home.join("Projects"),
            home.join("dev"),
            home.join("code"),
            home.join("src"),
        ] {
            if candidate.is_dir() && !roots.contains(&candidate) {
                roots.push(candidate);
            }
        }
        roots
    }

    /// Roots actually used for project scanning.
    pub fn effective_roots(&self) -> Vec<PathBuf> {
        if self.scan_roots.is_empty() {
            let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
            vec![crate::scan::project::locate_repo_root(&cwd)]
        } else {
            self.scan_roots.clone()
        }
    }

    /// The primary root, shown in the header / scan output.
    pub fn effective_root(&self) -> PathBuf {
        self.effective_roots()
            .into_iter()
            .next()
            .unwrap_or_else(|| PathBuf::from("."))
    }
}
