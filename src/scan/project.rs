use crate::config::Config;
use crate::model::{BuildTool, LaunchConfig, Origin, Project, SpringConfig, SpringConfigKind};
use crate::progress::Reporter;
use quick_xml::Reader;
use quick_xml::events::Event;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use walkdir::{DirEntry, WalkDir};

const SKIP_DIRS: &[&str] = &[
    ".git",
    ".idea",
    ".gradle",
    "target",
    "build",
    "out",
    "node_modules",
    "dist",
    ".venv",
    "venv",
    "__pycache__",
    ".mvn",
    "bin",
    "obj",
    "vendor",
    ".next",
    "logs",
    "coverage",
    ".cache",
    "cmake-build-debug",
];

/// Walk up from `cwd` to the enclosing repository root. A `.git` directory is a
/// hard boundary; otherwise the outermost Maven/Gradle aggregator or `.idea`
/// checkout wins. Never crosses the user's home or a drive root.
pub fn locate_repo_root(cwd: &Path) -> PathBuf {
    let home = dirs::home_dir().unwrap_or_default();
    let mut best: Option<PathBuf> = None;
    let mut cur = Some(cwd);
    for _ in 0..=5 {
        let Some(dir) = cur else { break };
        if dir == home.as_path() || dir.parent().is_none() {
            break;
        }
        if dir.join(".git").exists() {
            return dir.to_path_buf();
        }
        if is_aggregator_pom(&dir.join("pom.xml"))
            || dir.join("settings.gradle").is_file()
            || dir.join("settings.gradle.kts").is_file()
            || dir.join(".idea").is_dir()
        {
            best = Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    best.unwrap_or_else(|| cwd.to_path_buf())
}

fn is_aggregator_pom(path: &Path) -> bool {
    fs::read_to_string(path).is_ok_and(|s| {
        let clean = strip_xml_comments(&s);
        clean.contains("<modules>") || clean.contains("<module>")
    })
}

/// Enclosing Maven multi-module reactor for a launchable child module.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct MavenReactor {
    /// Outermost aggregator directory whose `<modules>` chain reaches the module.
    pub root: PathBuf,
    /// Forward-slash relative path from `root` to the module (for `mvn -pl`).
    pub module_rel: String,
    /// Profiles encountered along the `<modules>` chain: `(profile_id, active_by_default)`.
    pub required_profiles: Vec<(String, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PomModule {
    pub path: String,
    pub profile: Option<(String, bool)>,
}

/// Extract `<module>` entries from top-level `<modules>` and `<profiles>/<profile>/<modules>`.
pub(crate) fn parse_pom_modules(raw: &str) -> Vec<PomModule> {
    let clean = strip_xml_comments(raw);
    let mut reader = Reader::from_str(&clean);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<String> = Vec::new();
    let mut top_modules: Vec<PomModule> = Vec::new();
    let mut profile_modules: Vec<PomModule> = Vec::new();

    let mut cur_profile_id: Option<String> = None;
    let mut cur_profile_default = false;
    let mut cur_profile_mods: Vec<String> = Vec::new();
    let mut text_buf = String::new();
    let mut capture = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Start(e) => {
                let tag = e.name().as_ref().to_string();
                stack.push(tag);
                let path_slice: Vec<&str> = stack.iter().map(String::as_str).collect();
                match path_slice.as_slice() {
                    ["project", "profiles", "profile"] => {
                        cur_profile_id = None;
                        cur_profile_default = false;
                        cur_profile_mods.clear();
                    }
                    ["project", "modules", "module"]
                    | ["project", "profiles", "profile", "id"]
                    | [
                        "project",
                        "profiles",
                        "profile",
                        "activation",
                        "activeByDefault",
                    ]
                    | ["project", "profiles", "profile", "modules", "module"] => {
                        text_buf.clear();
                        capture = true;
                    }
                    _ => {}
                }
            }
            Event::Text(t) if capture => {
                text_buf.push_str(t.as_ref());
            }
            Event::CData(c) if capture => {
                text_buf.push_str(c.as_ref());
            }
            Event::End(_) => {
                let path_slice: Vec<&str> = stack.iter().map(String::as_str).collect();
                match path_slice.as_slice() {
                    ["project", "modules", "module"] => {
                        let v = text_buf.trim();
                        if !v.is_empty() {
                            top_modules.push(PomModule {
                                path: v.to_string(),
                                profile: None,
                            });
                        }
                        capture = false;
                    }
                    ["project", "profiles", "profile", "id"] => {
                        let v = text_buf.trim();
                        if !v.is_empty() {
                            cur_profile_id = Some(v.to_string());
                        }
                        capture = false;
                    }
                    [
                        "project",
                        "profiles",
                        "profile",
                        "activation",
                        "activeByDefault",
                    ] => {
                        cur_profile_default = text_buf.trim().eq_ignore_ascii_case("true");
                        capture = false;
                    }
                    ["project", "profiles", "profile", "modules", "module"] => {
                        let v = text_buf.trim();
                        if !v.is_empty() {
                            cur_profile_mods.push(v.to_string());
                        }
                        capture = false;
                    }
                    ["project", "profiles", "profile"] => {
                        let prof = cur_profile_id.take().map(|id| (id, cur_profile_default));
                        for m in cur_profile_mods.drain(..) {
                            profile_modules.push(PomModule {
                                path: m,
                                profile: prof.clone(),
                            });
                        }
                        cur_profile_default = false;
                    }
                    _ => {}
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }

    // Prefer top-level <modules> over profile-declared duplicates.
    top_modules.extend(profile_modules);
    top_modules
}

/// Extract all `<project><profiles><profile><id>` values from a `pom.xml`.
pub(crate) fn parse_pom_profile_ids(raw: &str) -> Vec<String> {
    let clean = strip_xml_comments(raw);
    let mut reader = Reader::from_str(&clean);
    reader.config_mut().trim_text(true);

    let mut stack: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut text_buf = String::new();
    let mut capture = false;

    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Start(e) => {
                stack.push(e.name().as_ref().to_string());
                let path_slice: Vec<&str> = stack.iter().map(String::as_str).collect();
                if path_slice.as_slice() == ["project", "profiles", "profile", "id"] {
                    text_buf.clear();
                    capture = true;
                }
            }
            Event::Text(t) if capture => text_buf.push_str(t.as_ref()),
            Event::CData(c) if capture => text_buf.push_str(c.as_ref()),
            Event::End(_) => {
                let path_slice: Vec<&str> = stack.iter().map(String::as_str).collect();
                if path_slice.as_slice() == ["project", "profiles", "profile", "id"] {
                    let v = text_buf.trim();
                    if !v.is_empty() && !ids.iter().any(|x| x.eq_ignore_ascii_case(v)) {
                        ids.push(v.to_string());
                    }
                    capture = false;
                }
                stack.pop();
            }
            Event::Eof => break,
            _ => {}
        }
    }
    ids
}

/// Match comma-separated Spring profile names against Maven `<profile><id>` entries
/// declared in `module_dir/pom.xml` or its enclosing parent/reactor POMs.
/// Returns the matched Maven profile IDs (in exact POM casing), empty if none match.
pub(crate) fn matching_maven_profiles(
    module_dir: &Path,
    reactor_root: Option<&Path>,
    spring_profiles: &str,
) -> Vec<String> {
    let wanted: Vec<&str> = spring_profiles
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if wanted.is_empty() {
        return Vec::new();
    }
    let home = dirs::home_dir().unwrap_or_default();
    let stop_key = reactor_root.map(normalize_path_key);
    let mut declared: Vec<String> = Vec::new();
    let mut cur = Some(module_dir);
    for _ in 0..=6 {
        let Some(dir) = cur else { break };
        if (!home.as_os_str().is_empty() && dir == home.as_path()) || dir.parent().is_none() {
            break;
        }
        let pom = dir.join("pom.xml");
        if pom.is_file()
            && let Ok(raw) = fs::read_to_string(&pom)
        {
            for id in parse_pom_profile_ids(&raw) {
                if !declared.iter().any(|x| x.eq_ignore_ascii_case(&id)) {
                    declared.push(id);
                }
            }
        }
        if let Some(ref sk) = stop_key
            && normalize_path_key(dir) == *sk
        {
            break;
        }
        if stop_key.is_none() && dir.join(".git").exists() {
            break;
        }
        cur = dir.parent();
    }

    let mut matched = Vec::new();
    for w in wanted {
        if let Some(id) = declared.iter().find(|d| d.eq_ignore_ascii_case(w))
            && !matched.iter().any(|m: &String| m.eq_ignore_ascii_case(id))
        {
            matched.push(id.clone());
        }
    }
    matched
}

fn normalize_path_key(p: &Path) -> String {
    if let Ok(canon) = fs::canonicalize(p) {
        let s = canon.to_string_lossy();
        return if cfg!(windows) {
            s.to_lowercase()
        } else {
            s.into_owned()
        };
    }
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let s = out.to_string_lossy();
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.into_owned()
    }
}

fn join_pom_module(base: &Path, rel: &str) -> PathBuf {
    let mut out = base.to_path_buf();
    for seg in rel.replace('\\', "/").split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Walk up from `module_dir` to find the outermost enclosing Maven aggregator
/// whose `<modules>` chain reaches `module_dir`. Returns `None` for standalone
/// single-module projects.
pub(crate) fn find_maven_reactor(module_dir: &Path) -> Option<MavenReactor> {
    if !module_dir.join("pom.xml").is_file() {
        return None;
    }
    let home = dirs::home_dir().unwrap_or_default();
    let mut cur_target_key = normalize_path_key(module_dir);
    let mut best_root: Option<PathBuf> = None;
    let mut required_profiles: Vec<(String, bool)> = Vec::new();
    let mut cur = module_dir.parent();

    for _ in 0..6 {
        let Some(dir) = cur else { break };
        if (!home.as_os_str().is_empty() && dir == home.as_path()) || dir.parent().is_none() {
            break;
        }
        let pom = dir.join("pom.xml");
        if pom.is_file()
            && let Ok(raw) = fs::read_to_string(&pom)
        {
            let modules = parse_pom_modules(&raw);
            if let Some(matched) = modules
                .iter()
                .find(|m| normalize_path_key(&join_pom_module(dir, &m.path)) == cur_target_key)
            {
                best_root = Some(dir.to_path_buf());
                cur_target_key = normalize_path_key(dir);
                if let Some((pid, is_def)) = &matched.profile
                    && !required_profiles.iter().any(|(id, _)| id == pid)
                {
                    required_profiles.push((pid.clone(), *is_def));
                }
            }
        }
        if dir.join(".git").exists() {
            break;
        }
        cur = dir.parent();
    }

    let root = best_root?;
    let rel_buf = if let Ok(p) = module_dir.strip_prefix(&root) {
        p.to_path_buf()
    } else {
        let canon_mod = fs::canonicalize(module_dir).ok()?;
        let canon_root = fs::canonicalize(&root).ok()?;
        canon_mod.strip_prefix(&canon_root).ok()?.to_path_buf()
    };
    let module_rel = rel_buf
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/");
    if module_rel.is_empty() {
        return None;
    }
    Some(MavenReactor {
        root,
        module_rel,
        required_profiles,
    })
}

/// Snapshot of all build-relevant files inside a Maven reactor tree.
/// Combines file count, newest modification time, and an order-independent
/// content-metadata fingerprint so edits (including deep Java packages,
/// non-standard resource extensions, additions, deletions, and renames)
/// always invalidate the pre-build stamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ReactorSnapshot {
    pub file_count: usize,
    pub latest_mtime: std::time::SystemTime,
    pub fingerprint: u64,
}

/// Walk the entire Maven reactor tree (with no shallow depth cutoff) and
/// compute a [`ReactorSnapshot`]. Returns `None` if the tree cannot be
/// completely inspected (e.g. exceeds the safety cap or contains no matching
/// files), signaling callers to fail safe and run the pre-build.
pub(crate) fn reactor_source_snapshot(reactor_root: &Path) -> Option<ReactorSnapshot> {
    const MAX_ENTRIES: usize = 100_000;
    const SOURCE_EXTS: &[&str] = &[
        "java",
        "kt",
        "kts",
        "groovy",
        "scala",
        "xml",
        "yml",
        "yaml",
        "properties",
        "json",
        "sql",
        "html",
        "ftl",
        "vm",
        "jsp",
        "txt",
        "conf",
        "toml",
        "proto",
        "graphql",
        "xsd",
        "wsdl",
    ];
    let mut file_count = 0usize;
    let mut latest_mtime: Option<std::time::SystemTime> = None;
    let mut fingerprint = 0u64;
    let mut visited = 0usize;

    let walker = WalkDir::new(reactor_root)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| !is_reactor_walk_skipped(e));
    for entry in walker.filter_map(Result::ok) {
        visited += 1;
        if visited > MAX_ENTRIES {
            return None;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let rel = path.strip_prefix(reactor_root).unwrap_or(path);
        let in_src = rel.components().any(|c| c.as_os_str() == "src");
        let relevant = in_src
            || path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| SOURCE_EXTS.iter().any(|k| ext.eq_ignore_ascii_case(k)));
        if !relevant {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            return None;
        };
        let Ok(mod_time) = meta.modified() else {
            return None;
        };
        file_count += 1;
        latest_mtime = Some(match latest_mtime {
            Some(prev) if prev >= mod_time => prev,
            _ => mod_time,
        });
        let mtime_nanos = mod_time
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for b in rel.to_string_lossy().as_bytes() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for b in meta.len().to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        for b in mtime_nanos.to_le_bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        // Order-independent combine so directory iteration order never causes churn.
        h ^= h >> 30;
        h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
        h ^= h >> 27;
        h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
        h ^= h >> 31;
        fingerprint = fingerprint.wrapping_add(h);
    }
    let latest_mtime = latest_mtime?;
    Some(ReactorSnapshot {
        file_count,
        latest_mtime,
        fingerprint,
    })
}

fn is_reactor_walk_skipped(e: &DirEntry) -> bool {
    if e.depth() == 0 || !e.file_type().is_dir() {
        return false;
    }
    let Some(name) = e.file_name().to_str() else {
        return false;
    };
    if name.starts_with('.')
        || matches!(
            name,
            "target"
                | "node_modules"
                | "logs"
                | "coverage"
                | "cmake-build-debug"
                | "__pycache__"
                | "venv"
        )
    {
        return true;
    }
    // Skip root/module-level output dirs like `build/`, `out/`, `dist/`, `bin/`, `obj/`, `vendor/`,
    // but never skip Java/Kotlin packages with those names inside `src/`.
    let in_src = e.path().components().any(|c| c.as_os_str() == "src");
    !in_src && matches!(name, "build" | "out" | "dist" | "bin" | "obj" | "vendor")
}

const NON_CONFIG_RESOURCE_DIRS: &[&str] = &[
    "static",
    "templates",
    "public",
    "mapper",
    "mappers",
    "mybatis",
    "meta-inf",
    "db",
    "sql",
    "i18n",
    "lua",
    "banner",
    "certs",
    "fonts",
    "images",
    "img",
    "assets",
    "js",
    "css",
    "views",
    "wsdl",
    "xsd",
    "proto",
    "graphql",
    "target",
    "build",
    "node_modules",
];

fn is_valid_profile_token(token: &str) -> bool {
    !token.is_empty()
        && !token.contains('$')
        && !token.contains('@')
        && !token.eq_ignore_ascii_case("default")
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

fn push_profile_tokens(raw: &str, out: &mut Vec<String>) {
    for part in raw.split([',', '|', '&', '(', ')']) {
        let clean = part
            .trim()
            .trim_matches(['"', '\'', '[', ']'])
            .trim_start_matches('!')
            .trim();
        if is_valid_profile_token(clean) && !out.iter().any(|p| p.eq_ignore_ascii_case(clean)) {
            out.push(clean.to_string());
        }
    }
}

fn is_config_ext(fname: &str) -> bool {
    let lower = fname.to_lowercase();
    lower.ends_with(".yml") || lower.ends_with(".yaml") || lower.ends_with(".properties")
}

fn is_yaml_ext(fname: &str) -> bool {
    let lower = fname.to_lowercase();
    lower.ends_with(".yml") || lower.ends_with(".yaml")
}

fn is_spring_base_config(fname: &str) -> bool {
    matches!(
        fname.to_lowercase().as_str(),
        "application.yml"
            | "application.yaml"
            | "application.properties"
            | "bootstrap.yml"
            | "bootstrap.yaml"
            | "bootstrap.properties"
    )
}

fn extract_profile_from_config_filename(fname: &str) -> Option<String> {
    let lower = fname.to_lowercase();
    let rest_start = if lower.starts_with("application-") {
        "application-".len()
    } else if lower.starts_with("bootstrap-") {
        "bootstrap-".len()
    } else {
        return None;
    };
    let rest = &fname[rest_start..];
    let rest_lower = &lower[rest_start..];
    for ext in [".yml", ".yaml", ".properties"] {
        if rest_lower.ends_with(ext) {
            let prof = &rest[..rest.len() - ext.len()];
            if is_valid_profile_token(prof) {
                return Some(prof.to_string());
            }
        }
    }
    None
}

fn is_excluded_non_spring_config(fname: &str) -> bool {
    let lower = fname.to_lowercase();
    lower.starts_with("docker-compose")
        || lower.starts_with("compose")
        || lower.starts_with("logback")
        || lower.starts_with("log4j")
        || lower.starts_with("swagger")
        || lower.starts_with("openapi")
        || lower.starts_with("api-docs")
        || lower.starts_with("redisson")
        || lower.starts_with("ehcache")
        || lower.starts_with("sharding")
        || lower.starts_with("sentinel")
        || lower.starts_with("skywalking")
        || lower.starts_with("prometheus")
        || lower.starts_with("k8s")
        || lower.starts_with("kube")
        || lower.starts_with("helm")
        || lower.starts_with("values")
        || lower.starts_with("messages")
        || lower.starts_with("banner")
        || lower.starts_with("hibernate")
        || lower.starts_with("mybatis")
        || matches!(
            lower.as_str(),
            "chart.yaml"
                | "pnpm-lock.yaml"
                | "git.properties"
                | "build-info.properties"
                | "junit-platform.properties"
                | "quartz.properties"
        )
}

fn rel_forward(base: &Path, path: &Path) -> String {
    path.strip_prefix(base)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Extract `(default_active, all_profiles)` from a Spring YAML or `.properties` file.
fn extract_spring_file_profiles(raw: &str, is_properties: bool) -> (Option<String>, Vec<String>) {
    let mut default_active: Option<String> = None;
    let mut profiles: Vec<String> = Vec::new();
    let mut record = |key: &str, val: &str| {
        if key == "spring.profiles.active" {
            let mut active_tokens = Vec::new();
            push_profile_tokens(val, &mut active_tokens);
            if default_active.is_none() && !active_tokens.is_empty() {
                default_active = Some(active_tokens.join(","));
            }
            for t in active_tokens {
                if !profiles.iter().any(|p| p.eq_ignore_ascii_case(&t)) {
                    profiles.push(t);
                }
            }
        } else if matches!(
            key,
            "spring.config.activate.on-profile"
                | "on-profile"
                | "spring.profiles"
                | "spring.profiles.include"
        ) {
            push_profile_tokens(val, &mut profiles);
        }
    };

    if is_properties {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=').or_else(|| trimmed.split_once(':')) else {
                continue;
            };
            record(k.trim(), v.trim());
        }
        return (default_active, profiles);
    }

    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in raw.lines() {
        let clean = strip_inline_comment(line);
        let trimmed = clean.trim();
        if trimmed == "---" {
            stack.clear();
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with('-') {
            continue;
        }
        let indent = clean
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();
        let Some((raw_k, raw_v)) = trimmed.split_once(':') else {
            continue;
        };
        let k = raw_k.trim().trim_matches(['"', '\'']);
        if k.is_empty() {
            continue;
        }
        while stack.last().is_some_and(|(ind, _)| *ind >= indent) {
            stack.pop();
        }
        let v = raw_v.trim();
        if v.is_empty() || v == "|" || v == ">" {
            stack.push((indent, k.to_string()));
            continue;
        }
        let full_key: String = stack
            .iter()
            .map(|(_, seg)| seg.as_str())
            .chain(std::iter::once(k))
            .collect::<Vec<_>>()
            .join(".");
        record(&full_key, v);
    }
    (default_active, profiles)
}

/// Discover switchable Spring Boot YAML/properties configurations and profiles for `project_dir`.
///
/// Always puts `SpringConfigKind::Default` at index 0, followed by:
/// 1. Standard profile-backed files (`application-<profile>.*`, `bootstrap-<profile>.*`)
/// 2. Custom / subdirectory `.yml`/`.yaml`/`.properties` files (loaded via
///    `--spring.config.additional-location=file:<path>`)
/// 3. Profile-only entries discovered from `on-profile`, `spring.profiles.active`, or `<springProfile>`.
pub fn discover_spring_configs(project_dir: &Path) -> Vec<SpringConfig> {
    let res_dir = project_dir.join("src").join("main").join("resources");
    let res_config_dir = res_dir.join("config");
    let root_config_dir = project_dir.join("config");
    let std_dirs = [
        res_dir.clone(),
        res_config_dir.clone(),
        root_config_dir.clone(),
        project_dir.to_path_buf(),
    ];

    let mut base_names: Vec<String> = Vec::new();
    let mut base_rels: Vec<String> = Vec::new();
    let mut default_active: Option<String> = None;

    // profile_lower -> (canonical_name, filenames, rel_paths)
    let mut std_profiles: HashMap<String, (String, Vec<String>, Vec<String>)> = HashMap::new();
    // profile_lower -> (canonical_name, source_note)
    let mut extra_profiles: HashMap<String, (String, String)> = HashMap::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut custom_files: Vec<(String, String, PathBuf, Option<String>)> = Vec::new();

    for (dir_idx, dir) in std_dirs.iter().enumerate() {
        if !dir.is_dir() {
            continue;
        }
        let Ok(rd) = fs::read_dir(dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if !path.is_file() {
                continue;
            }
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let rel = rel_forward(project_dir, &path);
            let path_key = normalize_path_key(&path);

            if is_spring_base_config(fname) {
                seen_paths.insert(path_key);
                if !base_names.iter().any(|n| n.eq_ignore_ascii_case(fname)) {
                    base_names.push(fname.to_string());
                }
                base_rels.push(rel);
                if let Ok(raw) = fs::read_to_string(&path) {
                    let is_props = fname.to_lowercase().ends_with(".properties");
                    let (act, profs) = extract_spring_file_profiles(&raw, is_props);
                    if default_active.is_none() {
                        default_active = act;
                    }
                    for p in profs {
                        extra_profiles
                            .entry(p.to_lowercase())
                            .or_insert_with(|| (p, format!("on-profile ({fname})")));
                    }
                }
                continue;
            }

            if let Some(prof) = extract_profile_from_config_filename(fname) {
                seen_paths.insert(path_key);
                let entry = std_profiles
                    .entry(prof.to_lowercase())
                    .or_insert_with(|| (prof, Vec::new(), Vec::new()));
                if !entry.1.iter().any(|n| n.eq_ignore_ascii_case(fname)) {
                    entry.1.push(fname.to_string());
                }
                entry.2.push(rel);
                continue;
            }

            if matches!(fname, "logback-spring.xml" | "logback.xml")
                && let Ok(raw) = fs::read_to_string(&path)
            {
                let mut reader = Reader::from_str(&raw);
                reader.config_mut().trim_text(true);
                while let Ok(ev) = reader.read_event() {
                    match ev {
                        Event::Start(e) | Event::Empty(e) => {
                            if e.name().as_ref().eq_ignore_ascii_case("springProfile")
                                && let Some(name) = attr(&e, "name")
                            {
                                let mut profs = Vec::new();
                                push_profile_tokens(&name, &mut profs);
                                for p in profs {
                                    extra_profiles.entry(p.to_lowercase()).or_insert_with(|| {
                                        (p, format!("<springProfile> ({fname})"))
                                    });
                                }
                            }
                        }
                        Event::Eof => break,
                        _ => {}
                    }
                }
                continue;
            }

            // Non-standard yml/properties inside `src/main/resources/config` or `<project>/config`
            // (e.g. `config/local.yml`, `config/dev.yml`), or `application*`/`bootstrap*` variants
            // like `application_dev.yml` / `application.local.yml` in any standard config dir.
            let lower_fname = fname.to_lowercase();
            let is_app_variant = is_config_ext(fname)
                && (lower_fname.starts_with("application") || lower_fname.starts_with("bootstrap"));
            if ((matches!(dir_idx, 1 | 2) && is_config_ext(fname)) || is_app_variant)
                && !is_excluded_non_spring_config(fname)
                && seen_paths.insert(path_key)
            {
                let label = if dir_idx == 0 || dir_idx == 1 {
                    rel_forward(&res_dir, &path)
                } else {
                    rel.clone()
                };
                custom_files.push((label, rel, path, None));
            }
        }
    }

    // Walk subdirectories of `src/main/resources` and `<project>/config` (depth 1..=3)
    // for environment-folder configs like `src/main/resources/dev/application.yml` or
    // `src/main/resources/profiles/application-prod.yml`.
    for (scan_root, label_base) in [
        (res_dir.as_path(), res_dir.as_path()),
        (root_config_dir.as_path(), project_dir),
    ] {
        if !scan_root.is_dir() {
            continue;
        }
        let walker = WalkDir::new(scan_root)
            .max_depth(4)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                if e.depth() == 0 || !e.file_type().is_dir() {
                    return true;
                }
                let Some(name) = e.file_name().to_str() else {
                    return false;
                };
                !name.starts_with('.')
                    && !NON_CONFIG_RESOURCE_DIRS
                        .iter()
                        .any(|skip| skip.eq_ignore_ascii_case(name))
            });
        for entry in walker.filter_map(Result::ok) {
            if entry.depth() < 2 || !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path().to_path_buf();
            let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            let is_app_or_boot = is_spring_base_config(fname)
                || extract_profile_from_config_filename(fname).is_some();
            if !(is_app_or_boot || (is_yaml_ext(fname) && !is_excluded_non_spring_config(fname))) {
                continue;
            }
            let path_key = normalize_path_key(&path);
            if !seen_paths.insert(path_key) {
                continue;
            }
            let rel = rel_forward(project_dir, &path);
            let label = rel_forward(label_base, &path);
            let prof = extract_profile_from_config_filename(fname);
            custom_files.push((label, rel, path, prof));
        }
    }

    let mut out: Vec<SpringConfig> = Vec::new();
    let default_label = match (base_names.first(), default_active.as_deref()) {
        (Some(base), Some(act)) => format!("default ({base} -> {act})"),
        (Some(base), None) => format!("default ({base})"),
        (None, Some(act)) => format!("default (-> {act})"),
        (None, None) => "default".to_string(),
    };
    let default_source = if base_rels.is_empty() {
        "project / IDEA default".to_string()
    } else {
        base_rels.join(", ")
    };
    out.push(SpringConfig {
        label: default_label,
        source: default_source,
        kind: SpringConfigKind::Default,
    });

    let mut std_entries: Vec<(String, String, Vec<String>, Vec<String>)> = std_profiles
        .into_iter()
        .map(|(k, (prof, mut files, rels))| {
            files.sort_by(|a, b| {
                let a_app = a.to_lowercase().starts_with("application-");
                let b_app = b.to_lowercase().starts_with("application-");
                b_app
                    .cmp(&a_app)
                    .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
            });
            (k, prof, files, rels)
        })
        .collect();
    std_entries.sort_by(|a, b| a.0.cmp(&b.0));

    let mut covered_profiles: HashSet<String> = HashSet::new();
    for (key, prof, files, rels) in std_entries {
        covered_profiles.insert(key);
        let label = match files.as_slice() {
            [only] => only.clone(),
            [first, rest @ ..] => format!("{first} (+{})", rest.join(", ")),
            [] => prof.clone(),
        };
        out.push(SpringConfig {
            label,
            source: rels.join(", "),
            kind: SpringConfigKind::Profile(prof),
        });
    }

    custom_files.sort_by_key(|a| a.1.to_lowercase());
    for (label, rel, path, profile) in custom_files {
        out.push(SpringConfig {
            label,
            source: rel,
            kind: SpringConfigKind::ConfigFile { path, profile },
        });
    }

    let mut extra_entries: Vec<(String, String, String)> = extra_profiles
        .into_iter()
        .filter(|(k, _)| !covered_profiles.contains(k))
        .map(|(k, (prof, src))| (k, prof, src))
        .collect();
    extra_entries.sort_by(|a, b| a.0.cmp(&b.0));
    for (_, prof, src) in extra_entries {
        out.push(SpringConfig {
            label: prof.clone(),
            source: src,
            kind: SpringConfigKind::Profile(prof),
        });
    }

    out
}

/// Discover available Spring profiles from `application-<profile>.*`, `bootstrap-<profile>.*`,
/// multi-document `on-profile` rules, and `<springProfile>` tags under `project_dir`.
pub fn discover_spring_profiles(project_dir: &Path) -> Vec<String> {
    let mut profiles: Vec<String> = Vec::new();
    for cfg in discover_spring_configs(project_dir) {
        match cfg.kind {
            SpringConfigKind::Profile(p)
            | SpringConfigKind::ConfigFile {
                profile: Some(p), ..
            } if !profiles.iter().any(|x| x.eq_ignore_ascii_case(&p)) => {
                profiles.push(p);
            }
            _ => {}
        }
    }
    profiles.sort_by_key(|p| p.to_lowercase());
    profiles
}

pub fn scan(cfg: &Config, idea_roots: &[PathBuf], rep: &Reporter) -> Vec<Project> {
    let mut roots: Vec<PathBuf> = cfg.effective_roots();
    if !cfg.strict_roots {
        roots.extend(idea_roots.iter().cloned());
    }
    let mut seen = HashSet::new();
    // (Project, launchable) keeps the loose fallback available for unusual trees.
    let mut found: Vec<(Project, bool)> = Vec::new();
    // Directories visited across all roots; drives the startup progress gauge.
    let mut visited = 0usize;

    for root in roots {
        if !root.is_dir() || found.len() >= 400 {
            continue;
        }
        rep.detail(root.display().to_string());
        // In a multi-module Maven project all IDEA run configurations live in the
        // repository root's .idea/, not in each module directory.
        let root_configs = root_run_configs(&root);
        let root_jdk_name = root_idea_jdk_name(&root);
        let walker = WalkDir::new(&root)
            .max_depth(cfg.max_depth)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| !is_skipped(e));
        for entry in walker.filter_map(Result::ok) {
            visited += 1;
            if visited.is_multiple_of(64) {
                // Cheap progress signal: one lock bump per 64 entries.
                rep.dirs(visited);
            }
            if !entry.file_type().is_file() || found.len() >= 400 {
                continue;
            }
            let fname = entry.file_name().to_string_lossy();
            let build = match fname.as_ref() {
                "pom.xml" => BuildTool::Maven,
                "build.gradle" | "build.gradle.kts" => BuildTool::Gradle,
                _ => continue,
            };
            let dir = match entry.path().parent() {
                Some(d) => d.to_path_buf(),
                None => continue,
            };
            let key = fs::canonicalize(&dir)
                .unwrap_or_else(|_| dir.clone())
                .to_string_lossy()
                .to_lowercase();
            if !seen.insert(key) {
                continue;
            }
            let raw = fs::read_to_string(entry.path()).unwrap_or_default();
            if !looks_like_spring_boot(&raw, &dir) {
                continue;
            }
            let name = dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "project".into());
            let has_wrapper = ["mvnw", "mvnw.cmd", "gradlew", "gradlew.bat"]
                .iter()
                .any(|w| dir.join(w).exists());
            let main_class = find_main_class(&dir);
            let clean_pom = (build == BuildTool::Maven).then(|| strip_xml_comments(&raw));
            let is_pom_packaging = clean_pom
                .as_deref()
                .and_then(|s| xml_tag_value(s, "packaging"))
                .as_deref()
                == Some("pom");
            let artifact_id = clean_pom.as_deref().and_then(pom_artifact_id);
            // A launch item needs its own Spring Boot main class. Parent poms,
            // api/biz libraries and aggregators merely depend on Spring Boot.
            let launchable = main_class.is_some() && !is_pom_packaging;
            let java_version = java_version_of(&dir);
            let idea_jdk_name = read_idea_jdk_name(&dir).or_else(|| root_jdk_name.clone());
            let mut launch_configs: Vec<LaunchConfig> = read_run_configurations(&dir)
                .into_iter()
                .filter(|c| {
                    config_matches_local_dir(
                        c,
                        &name,
                        artifact_id.as_deref(),
                        main_class.as_deref(),
                        is_pom_packaging,
                    )
                })
                .collect();
            for c in &root_configs {
                if config_matches_module(
                    c,
                    &name,
                    artifact_id.as_deref(),
                    main_class.as_deref(),
                    is_pom_packaging,
                ) && !launch_configs.iter().any(|x| x.name == c.name)
                {
                    launch_configs.push(c.clone());
                }
            }
            let default_cfg = default_launch_config(build, main_class.as_deref());
            if !launch_configs.iter().any(|x| x.name == default_cfg.name) {
                launch_configs.push(default_cfg);
            }
            let origin = if idea_roots.iter().any(|r| dir.starts_with(r)) {
                Origin::Idea
            } else {
                Origin::Project
            };

            found.push((
                Project {
                    name,
                    path: dir,
                    build,
                    has_wrapper,
                    main_class,
                    java_version,
                    idea_jdk_name,
                    launch_configs,
                    origin,
                },
                launchable,
            ));
            rep.projects(found.len());
        }
    }
    rep.dirs(visited);

    let mut out: Vec<Project> = if cfg.launchable_only {
        let strict: Vec<Project> = found
            .iter()
            .filter(|(_, launchable)| *launchable)
            .map(|(p, _)| p.clone())
            .collect();
        if strict.is_empty() {
            // Kotlin / generated-source / main-class-in-a-dependency layouts
            // still deserve a populated picker instead of an empty TUI.
            found.into_iter().map(|(p, _)| p).collect()
        } else {
            strict
        }
    } else {
        found.into_iter().map(|(p, _)| p).collect()
    };
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn is_skipped(e: &DirEntry) -> bool {
    if e.depth() == 0 {
        return false;
    }
    e.file_type().is_dir()
        && e.file_name()
            .to_str()
            .is_some_and(|n| SKIP_DIRS.contains(&n) || n.starts_with('.'))
}

fn looks_like_spring_boot(raw: &str, dir: &Path) -> bool {
    if raw.contains("spring-boot")
        || raw.contains("org.springframework.boot")
        || raw.contains("springboot")
    {
        return true;
    }
    let src = dir.join("src").join("main").join("java");
    if !src.is_dir() {
        return false;
    }
    WalkDir::new(src)
        .max_depth(5)
        .into_iter()
        .filter_map(Result::ok)
        .take(60)
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .ends_with("Application.java")
                && fs::read_to_string(e.path())
                    .map(|s| strip_comments(&s).contains("@SpringBootApplication"))
                    .unwrap_or(false)
        })
}

/// Strip single-line `//` and multi-line `/* */` comments from Java/Kotlin source,
/// respecting string literals.
pub(crate) fn strip_comments(code: &str) -> String {
    let mut res = String::with_capacity(code.len());
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '/' {
            if let Some(&'/') = chars.peek() {
                chars.next();
                for next_c in chars.by_ref() {
                    if next_c == '\n' {
                        res.push('\n');
                        break;
                    }
                }
            } else if let Some(&'*') = chars.peek() {
                chars.next();
                while let Some(next_c) = chars.next() {
                    if next_c == '\n' {
                        res.push('\n');
                    } else if next_c == '*' && chars.peek() == Some(&'/') {
                        chars.next();
                        res.push(' ');
                        break;
                    }
                }
            } else {
                res.push(c);
            }
        } else if c == '"' {
            res.push(c);
            let mut escape = false;
            for next_c in chars.by_ref() {
                res.push(next_c);
                if escape {
                    escape = false;
                } else if next_c == '\\' {
                    escape = true;
                } else if next_c == '"' {
                    break;
                }
            }
        } else if c == '\'' {
            res.push(c);
            let mut escape = false;
            for next_c in chars.by_ref() {
                res.push(next_c);
                if escape {
                    escape = false;
                } else if next_c == '\\' {
                    escape = true;
                } else if next_c == '\'' {
                    break;
                }
            }
        } else {
            res.push(c);
        }
    }
    res
}

/// Read the declared Java version from this pom or its parent poms.
/// Multi-module Maven projects usually declare `<java.version>` only in the root pom.
pub fn java_version_of(dir: &Path) -> Option<u32> {
    let mut cur = Some(dir);
    for _ in 0..=4 {
        let Some(d) = cur else { break };
        if let Ok(raw) = fs::read_to_string(d.join("pom.xml")) {
            let clean = strip_xml_comments(&raw);
            for tag in [
                "java.version",
                "maven.compiler.release",
                "maven.compiler.source",
            ] {
                if let Some(v) = xml_tag_value(&clean, tag)
                    && let Some(major) = parse_major(&v)
                {
                    return Some(major);
                }
            }
        }
        cur = d.parent();
    }
    None
}

fn strip_xml_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 4..];
        match after.find("-->") {
            Some(end) => rest = &after[end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn pom_artifact_id(raw: &str) -> Option<String> {
    let mut reader = Reader::from_str(raw);
    reader.config_mut().trim_text(true);
    let mut depth = 0usize;
    let mut in_artifact_id = false;
    while let Ok(ev) = reader.read_event() {
        match ev {
            Event::Start(e) => {
                depth += 1;
                in_artifact_id = depth == 2 && e.name().as_ref() == "artifactId";
            }
            Event::Text(t) if in_artifact_id => {
                let v = t.as_ref().trim();
                if !v.is_empty() {
                    return Some(v.to_string());
                }
            }
            Event::End(_) => {
                in_artifact_id = false;
                depth = depth.saturating_sub(1);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    None
}

fn xml_tag_value(raw: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = raw.find(&open)? + open.len();
    let end = raw[start..].find(&close)? + start;
    let value = raw[start..end].trim();
    // Property references such as ${java.version} need the parent pom instead.
    (!value.is_empty() && !value.starts_with("${")).then(|| value.to_string())
}

fn parse_major(v: &str) -> Option<u32> {
    let digits: String = v
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let mut parts = digits.split('.');
    let mut major: u32 = parts.next()?.parse().ok()?;
    if major == 1 {
        major = parts.next()?.parse().ok()?; // 1.8 -> 8
    }
    Some(major)
}

/// Resolve `package x.y; ... @SpringBootApplication public class DemoApplication` -> `x.y.DemoApplication`.
fn find_main_class(dir: &Path) -> Option<String> {
    let mut roots = vec![dir.join("src").join("main").join("java")];
    roots.push(dir.join("src").join("main").join("kotlin"));
    for root in roots.iter().filter(|r| r.is_dir()) {
        for entry in WalkDir::new(root)
            .max_depth(8)
            .into_iter()
            .filter_map(Result::ok)
            .take(400)
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let name = entry.file_name().to_string_lossy();
            if !name.ends_with(".java") && !name.ends_with(".kt") {
                continue;
            }
            let Ok(raw) = fs::read_to_string(entry.path()) else {
                continue;
            };
            let code = strip_comments(&raw);
            if !code.contains("@SpringBootApplication") {
                continue;
            }
            let package = code
                .lines()
                .find_map(|l| {
                    l.trim()
                        .strip_prefix("package ")
                        .map(|s| s.trim().trim_end_matches(';'))
                })
                .unwrap_or("")
                .to_string();
            let class = name.trim_end_matches(".java").trim_end_matches(".kt");
            return Some(if package.is_empty() {
                class.to_string()
            } else {
                format!("{package}.{class}")
            });
        }
    }
    None
}

fn default_launch_config(build: BuildTool, main: Option<&str>) -> LaunchConfig {
    LaunchConfig {
        name: match build {
            BuildTool::Maven => "spring-boot:run".into(),
            BuildTool::Gradle => "bootRun".into(),
        },
        main_class: main.map(str::to_string),
        module_dir: None,
        idea_module: None,
        jre_name: None,
        vm_options: String::new(),
        program_args: String::new(),
        active_profiles: String::new(),
        envs: Vec::new(),
        origin: "auto".into(),
    }
}

fn idea_module_matches(idea_mod: &str, module_name: &str, artifact_id: Option<&str>) -> bool {
    let short = idea_mod.rsplit('.').next().unwrap_or(idea_mod);
    idea_mod.eq_ignore_ascii_case(module_name)
        || short.eq_ignore_ascii_case(module_name)
        || artifact_id
            .is_some_and(|a| a.eq_ignore_ascii_case(idea_mod) || a.eq_ignore_ascii_case(short))
}

fn config_matches_module(
    c: &LaunchConfig,
    module_name: &str,
    artifact_id: Option<&str>,
    main_class: Option<&str>,
    is_pom_packaging: bool,
) -> bool {
    if let Some(m) = c.idea_module.as_deref() {
        return idea_module_matches(m, module_name, artifact_id);
    }
    if is_pom_packaging {
        return false;
    }
    match (c.main_class.as_deref(), main_class) {
        (Some(cm), Some(pm)) => cm == pm,
        _ => false,
    }
}

fn config_matches_local_dir(
    c: &LaunchConfig,
    module_name: &str,
    artifact_id: Option<&str>,
    main_class: Option<&str>,
    is_pom_packaging: bool,
) -> bool {
    if let Some(m) = c.idea_module.as_deref() {
        return idea_module_matches(m, module_name, artifact_id);
    }
    if is_pom_packaging {
        return false;
    }
    match (c.main_class.as_deref(), main_class) {
        (Some(cm), Some(pm)) => cm == pm,
        // Standalone module without a detected main class still keeps its local configs.
        (_, None) | (None, _) => true,
    }
}

/// Read the project SDK name from `.idea/misc.xml` (`ProjectRootManager/@project-jdk-name`)
/// in `dir` itself.
pub(crate) fn read_idea_jdk_name(dir: &Path) -> Option<String> {
    parse_idea_misc_jdk(&dir.join(".idea").join("misc.xml"))
}

/// Find `project-jdk-name` in the nearest enclosing `.idea/misc.xml`.
fn root_idea_jdk_name(root: &Path) -> Option<String> {
    let mut cur = Some(root);
    for _ in 0..=4 {
        let Some(dir) = cur else { break };
        if dir.join(".idea").is_dir() {
            return read_idea_jdk_name(dir);
        }
        cur = dir.parent();
    }
    None
}

pub(crate) fn parse_idea_misc_jdk(path: &Path) -> Option<String> {
    let raw = fs::read_to_string(path).ok()?;
    let mut reader = Reader::from_str(&raw);
    reader.config_mut().trim_text(true);
    while let Ok(ev) = reader.read_event() {
        let e = match ev {
            Event::Start(x) | Event::Empty(x) => x,
            Event::Eof => break,
            _ => continue,
        };
        if e.name().as_ref() != "component" {
            continue;
        }
        if attr(&e, "name").as_deref() != Some("ProjectRootManager") {
            continue;
        }
        if let Some(sdk_type) = attr(&e, "project-jdk-type")
            && !sdk_type.is_empty()
            && !sdk_type.eq_ignore_ascii_case("JavaSDK")
        {
            return None;
        }
        if let Some(name) = attr(&e, "project-jdk-name") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Collect IDEA run configurations from the nearest enclosing `.idea` directory.
/// Multi-module repositories keep the RunManager in the checkout root, several
/// levels above the individual `-start` modules.
fn root_run_configs(root: &Path) -> Vec<LaunchConfig> {
    let mut cur = Some(root);
    for _ in 0..=4 {
        let Some(dir) = cur else { break };
        let idea = dir.join(".idea");
        if idea.is_dir() {
            let mut files = Vec::new();
            if let Ok(rd) = fs::read_dir(idea.join("runConfigurations")) {
                for e in rd.flatten() {
                    if e.path().extension().is_some_and(|x| x == "xml") {
                        files.push(e.path());
                    }
                }
            }
            let workspace = idea.join("workspace.xml");
            if workspace.is_file() {
                files.push(workspace);
            }
            let mut out = Vec::new();
            for f in files {
                parse_run_xml(&f, &mut out);
            }
            return out;
        }
        cur = dir.parent();
    }
    Vec::new()
}

/// Read `.idea/runConfigurations/*.xml` and `.idea/workspace.xml` RunManager entries.
fn read_run_configurations(dir: &Path) -> Vec<LaunchConfig> {
    let mut files: Vec<PathBuf> = Vec::new();
    let rc_dir = dir.join(".idea").join("runConfigurations");
    if let Ok(rd) = fs::read_dir(rc_dir) {
        for e in rd.flatten() {
            if e.path().extension().is_some_and(|x| x == "xml") {
                files.push(e.path());
            }
        }
    }
    let workspace = dir.join(".idea").join("workspace.xml");
    if workspace.is_file() {
        files.push(workspace);
    }
    let mut out = Vec::new();
    for f in files {
        parse_run_xml(&f, &mut out);
    }
    out
}

fn parse_run_xml(path: &Path, out: &mut Vec<LaunchConfig>) {
    let Ok(raw) = fs::read_to_string(path) else {
        return;
    };
    let idea_project_root = path.ancestors().find_map(|a| {
        (a.file_name().and_then(|n| n.to_str()) == Some(".idea"))
            .then(|| a.parent().map(Path::to_path_buf))
            .flatten()
    });
    let mut reader = Reader::from_str(&raw);
    reader.config_mut().trim_text(true);
    let mut in_cfg = false;
    let mut is_build_tool_cfg = false;
    let mut has_boot_goal = false;
    let mut alt_jre_enabled: Option<bool> = None;
    let mut in_add_param = false;
    let mut param_name = String::new();
    let mut param_value = String::new();
    let mut current: Option<LaunchConfig> = None;

    let commit = |cfg: Option<LaunchConfig>,
                  build_cfg: bool,
                  boot_goal: bool,
                  jre_enabled: Option<bool>,
                  list: &mut Vec<LaunchConfig>| {
        if let Some(mut c) = cfg {
            if build_cfg && !boot_goal {
                return;
            }
            if jre_enabled == Some(false) {
                c.jre_name = None;
            }
            if !list.iter().any(|x: &LaunchConfig| x.name == c.name) {
                list.push(c);
            }
        }
    };

    while let Ok(event) = reader.read_event() {
        // Both Start and Empty carry the same BytesStart payload; track self-closing
        // elements so a `<configuration ... />` is committed without waiting for End.
        let (e, is_empty) = match event {
            Event::Start(x) => (x, false),
            Event::Empty(x) => (x, true),
            Event::Text(t) => {
                if in_cfg && is_build_tool_cfg {
                    let s = t.as_ref();
                    if s.contains("spring-boot:run") || s.contains("bootRun") {
                        has_boot_goal = true;
                    }
                }
                continue;
            }
            Event::End(x) => {
                if x.name().as_ref() == "param" && in_add_param {
                    in_add_param = false;
                    if !param_name.trim().is_empty()
                        && let Some(c) = current.as_mut()
                    {
                        let flag = if param_name.starts_with('-') {
                            if param_value.is_empty() {
                                param_name.trim().to_string()
                            } else {
                                format!("{}={}", param_name.trim(), param_value.trim())
                            }
                        } else {
                            format!("--{}={}", param_name.trim(), param_value.trim())
                        };
                        if !c.program_args.is_empty() {
                            c.program_args.push(' ');
                        }
                        c.program_args.push_str(&flag);
                    }
                    param_name.clear();
                    param_value.clear();
                } else if x.name().as_ref() == "configuration" {
                    commit(
                        current.take(),
                        is_build_tool_cfg,
                        has_boot_goal,
                        alt_jre_enabled,
                        out,
                    );
                    in_cfg = false;
                    is_build_tool_cfg = false;
                    has_boot_goal = false;
                    in_add_param = false;
                    alt_jre_enabled = None;
                }
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };

        let tag = e.name().as_ref().to_string();
        if tag == "configuration" {
            let is_default = e
                .attributes()
                .flatten()
                .any(|a| a.key.as_ref() == "default" && a.value.as_ref() == "true");
            if is_default {
                continue;
            }
            let ctype = attr(&e, "type").unwrap_or_default();
            // IDEA records Spring Boot mains as plain `Application` configurations
            // (often temporary=true). They are accepted here and bound to a module
            // via `<module name="..." />` or `MAIN_CLASS_NAME`.
            let is_app = ctype == "SpringBootApplicationConfigurationType"
                || ctype == "SpringApplicationConfigurationType"
                || ctype == "Application";
            let is_build = ctype == "MavenRunConfiguration" || ctype == "GradleRunConfiguration";
            if is_app || is_build {
                in_cfg = true;
                is_build_tool_cfg = is_build;
                has_boot_goal = false;
                alt_jre_enabled = None;
                let c = LaunchConfig {
                    name: attr(&e, "name").unwrap_or_else(|| "Spring Boot".into()),
                    main_class: attr(&e, "MAIN_CLASS_NAME"),
                    module_dir: None,
                    idea_module: None,
                    jre_name: None,
                    vm_options: String::new(),
                    program_args: String::new(),
                    active_profiles: String::new(),
                    envs: Vec::new(),
                    origin: "IDEA run configuration".into(),
                };
                if is_empty {
                    commit(
                        Some(c),
                        is_build_tool_cfg,
                        has_boot_goal,
                        alt_jre_enabled,
                        out,
                    );
                    in_cfg = false;
                    is_build_tool_cfg = false;
                } else {
                    current = Some(c);
                }
            }
        } else if in_cfg && tag == "module" {
            if let Some(c) = current.as_mut()
                && let Some(name) = attr(&e, "name").filter(|s| !s.is_empty())
            {
                c.idea_module = Some(name);
            }
        } else if in_cfg && tag == "env" {
            if let Some(c) = current.as_mut()
                && let Some(k) = attr(&e, "name").filter(|s| !s.trim().is_empty())
            {
                let v = attr(&e, "value").unwrap_or_default();
                if let Some(slot) = c.envs.iter_mut().find(|(ek, _)| ek == &k) {
                    slot.1 = v;
                } else {
                    c.envs.push((k, v));
                }
            }
        } else if in_cfg && tag == "param" && !is_empty {
            in_add_param = true;
            param_name.clear();
            param_value.clear();
        } else if in_cfg && tag == "option" {
            let key = attr(&e, "name").unwrap_or_default();
            let val = attr(&e, "value").unwrap_or_default();
            if in_add_param {
                match key.as_str() {
                    "name" => param_name = val,
                    "value" => param_value = val,
                    _ => {}
                }
                continue;
            }
            if is_build_tool_cfg && (val.contains("spring-boot:run") || val.contains("bootRun")) {
                has_boot_goal = true;
            }
            if let Some(c) = current.as_mut() {
                match key.as_str() {
                    "MAIN_CLASS_NAME" | "SPRING_BOOT_MAIN_CLASS" if !val.is_empty() => {
                        c.main_class = Some(val);
                    }
                    "VM_PARAMETERS" => c.vm_options = val,
                    "PROGRAM_PARAMETERS" => {
                        if c.program_args.is_empty() {
                            c.program_args = val;
                        } else if !val.is_empty() {
                            c.program_args = format!("{val} {}", c.program_args);
                        }
                    }
                    "ACTIVE_PROFILES" => c.active_profiles = val,
                    "WORKING_DIRECTORY" if !val.trim().is_empty() => {
                        if let Some(wd) =
                            resolve_idea_working_dir(&val, idea_project_root.as_deref())
                        {
                            c.module_dir = Some(wd);
                        }
                    }
                    "ALTERNATIVE_JRE_PATH" if !val.is_empty() => {
                        c.jre_name = Some(val);
                    }
                    "ALTERNATIVE_JRE_PATH_ENABLED" => {
                        alt_jre_enabled = Some(val.eq_ignore_ascii_case("true"));
                    }
                    _ => {}
                }
            }
        }
    }
    commit(
        current.take(),
        is_build_tool_cfg,
        has_boot_goal,
        alt_jre_enabled,
        out,
    );
}

fn attr(e: &quick_xml::events::BytesStart<'_>, key: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.as_ref().eq_ignore_ascii_case(key))
        .map(|a| crate::scan::unescape_xml(a.value.as_ref()))
}

fn resolve_idea_working_dir(raw: &str, project_root: Option<&Path>) -> Option<PathBuf> {
    let trimmed = raw.trim().trim_start_matches("file://");
    // Module-relative macros already match `project.path`, which `Runner` uses by default.
    if trimmed.is_empty()
        || trimmed == "$MODULE_WORKING_DIR$"
        || trimmed == "$MODULE_DIR$"
        || trimmed == "%MODULE_WORKING_DIR%"
    {
        return None;
    }
    let mut expanded = trimmed.to_string();
    if let Some(root) = project_root {
        expanded = expanded.replace("$PROJECT_DIR$", &root.to_string_lossy());
    } else if expanded.contains("$PROJECT_DIR$") {
        return None;
    }
    let path = crate::scan::expand_idea_macros(&expanded, None);
    let candidate = if path.is_relative() {
        project_root?.join(path)
    } else {
        path
    };
    candidate.is_dir().then_some(candidate)
}

/// Read up to `max_lines` from the tail of a log file, reading at most the last 2MB.
pub fn read_file_tail(path: &Path, max_lines: usize) -> std::io::Result<Vec<String>> {
    use std::fs::File;
    use std::io::{Read, Seek, SeekFrom};

    let mut file = File::open(path)?;
    let metadata = file.metadata()?;
    let len = metadata.len();
    if len == 0 {
        return Ok(Vec::new());
    }

    const MAX_BYTES: u64 = 2 * 1024 * 1024;
    let seek_pos = len.saturating_sub(MAX_BYTES);
    if seek_pos > 0 {
        file.seek(SeekFrom::Start(seek_pos))?;
    }

    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;

    let text = crate::runner::decode_console_bytes(&buf);
    let mut lines: Vec<&str> = text.lines().collect();

    if seek_pos > 0 && !lines.is_empty() {
        lines.remove(0);
    }

    let count = lines.len();
    let skip = count.saturating_sub(max_lines);
    Ok(lines.into_iter().skip(skip).map(String::from).collect())
}

/// Read `spring.application.name` from `application.{yml,yaml,properties}` under `project_dir`.
pub fn spring_app_name(project_dir: &Path) -> Option<String> {
    let mut dirs = Vec::new();
    let mut config_prefixes = Vec::new();
    let mut app_prefixes = Vec::new();
    collect_spring_configs(
        project_dir,
        &mut dirs,
        &mut config_prefixes,
        &mut app_prefixes,
        false,
    );
    app_prefixes.into_iter().next()
}

fn collect_spring_configs(
    p: &Path,
    dirs: &mut Vec<PathBuf>,
    config_prefixes: &mut Vec<String>,
    app_prefixes: &mut Vec<String>,
    include_xml: bool,
) {
    let res_dir = p.join("src").join("main").join("resources");
    for dir in [&res_dir, p] {
        if !dir.is_dir() {
            continue;
        }
        if include_xml {
            for name in [
                "logback-spring.xml",
                "logback.xml",
                "log4j2-spring.xml",
                "log4j2.xml",
            ] {
                let xml_file = dir.join(name);
                if let Ok(raw) = fs::read_to_string(&xml_file) {
                    extract_logback_info(&raw, p, dirs, config_prefixes);
                }
            }
        }
        for (name, is_props) in [
            ("application.yml", false),
            ("application.yaml", false),
            ("application.properties", true),
        ] {
            let cfg_file = dir.join(name);
            if let Ok(raw) = fs::read_to_string(&cfg_file) {
                extract_spring_config_log_info(
                    &raw,
                    is_props,
                    p,
                    dirs,
                    config_prefixes,
                    app_prefixes,
                );
            }
        }
    }
}

/// Discover the most relevant active log file for a running application or project.
pub fn find_log_file(
    project_path: Option<&Path>,
    project_name: Option<&str>,
    main_class: Option<&str>,
    app_name: Option<&str>,
    work_dir: Option<&Path>,
    cmdline: Option<&str>,
    scan_roots: &[PathBuf],
) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    // Explicit log file stems from logback / logging.file.name / -Dlogging.file.name.
    let mut config_prefixes: Vec<String> = Vec::new();
    // Service / project / app name prefixes.
    let mut app_prefixes: Vec<String> = Vec::new();

    // 1. Check project configuration files (logback, log4j2, application.yml/.properties)
    if let Some(p) = project_path {
        collect_spring_configs(p, &mut dirs, &mut config_prefixes, &mut app_prefixes, true);
    }

    // 2. JVM command line arguments (e.g. -Dlogging.file.name, -DLOG_HOME)
    if let Some(cmd) = cmdline {
        extract_cmdline_log_info(cmd, project_path, &mut dirs, &mut config_prefixes);
    }

    // 3. Conventional directory locations
    if let Some(p) = project_path {
        dirs.push(p.join("logs"));
        dirs.push(p.join("log"));
        dirs.push(p.to_path_buf());
        for ancestor in p.ancestors().skip(1).take(3) {
            dirs.push(ancestor.join("logs"));
            dirs.push(ancestor.join("log"));
        }
    }
    if let Some(w) = work_dir {
        dirs.push(w.join("logs"));
        dirs.push(w.join("log"));
        dirs.push(w.to_path_buf());
    }
    for root in scan_roots {
        dirs.push(root.join("logs"));
        dirs.push(root.join("log"));
    }

    // Collect name tokens
    let mut tokens: Vec<String> = Vec::new();
    if let Some(mc) = main_class {
        let short = mc.rsplit('.').next().unwrap_or(mc);
        for w in split_words(short) {
            if w.len() >= 3 && !tokens.contains(&w) {
                tokens.push(w);
            }
        }
    }
    if let Some(pn) = project_name {
        for w in split_words(pn) {
            if w.len() >= 3 && !tokens.contains(&w) {
                tokens.push(w);
            }
        }
        push_unique_lower(&mut app_prefixes, pn);
    }
    if let Some(an) = app_name {
        for w in split_words(an) {
            if w.len() >= 3 && !tokens.contains(&w) {
                tokens.push(w);
            }
        }
        push_unique_lower(&mut app_prefixes, an);
    }

    let canon_project = project_path.and_then(|p| p.canonicalize().ok());
    // Filter and deduplicate existing candidate directories
    let mut checked_dirs: HashSet<PathBuf> = HashSet::new();
    let mut valid_dirs: Vec<(PathBuf, bool)> = Vec::new();
    for d in dirs {
        let resolved = d.canonicalize().ok();
        let dir_path = resolved.clone().unwrap_or(d);
        if dir_path.is_dir() && checked_dirs.insert(dir_path.clone()) {
            let exclusive = canon_project
                .as_ref()
                .is_some_and(|cp| dir_path.starts_with(cp));
            valid_dirs.push((dir_path, exclusive));
        }
    }

    // Scan candidate directories for log files
    struct Candidate {
        path: PathBuf,
        score: i64,
        modified: std::time::SystemTime,
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    let crit = LogCriteria {
        config_prefixes: &config_prefixes,
        app_prefixes: &app_prefixes,
        tokens: &tokens,
    };

    for (d, exclusive) in valid_dirs {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Some(cand) = score_log_file(&path, &entry, &crit, exclusive) {
                    candidates.push(Candidate {
                        path: cand.0,
                        score: cand.1,
                        modified: cand.2,
                    });
                }
            } else if path.is_dir() {
                // Check 1 level of subdirectories if folder name relates to app/logs
                let dname = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_lowercase();
                let matches_dir = tokens.iter().any(|t| dname.contains(t))
                    || config_prefixes.iter().any(|p| dname.contains(p))
                    || app_prefixes.iter().any(|p| dname.contains(p));
                if matches_dir && let Ok(sub_entries) = fs::read_dir(&path) {
                    for sub in sub_entries.flatten() {
                        let sub_path = sub.path();
                        if sub_path.is_file()
                            && let Some(cand) = score_log_file(&sub_path, &sub, &crit, exclusive)
                        {
                            candidates.push(Candidate {
                                path: cand.0,
                                score: cand.1,
                                modified: cand.2,
                            });
                        }
                    }
                }
            }
        }
    }

    candidates.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| b.modified.cmp(&a.modified))
    });
    candidates
        .first()
        .filter(|c| c.score > 0)
        .map(|c| crate::scan::strip_unc_prefix(&c.path))
}

struct LogCriteria<'a> {
    config_prefixes: &'a [String],
    app_prefixes: &'a [String],
    tokens: &'a [String],
}

fn is_generic_token(token: &str) -> bool {
    ["application", "start", "server", "boot", "service", "main"].contains(&token)
}

fn push_unique_lower(list: &mut Vec<String>, val: &str) {
    let lower = val.trim().to_lowercase();
    if !lower.is_empty() && !list.contains(&lower) {
        list.push(lower);
    }
}

fn score_log_file(
    path: &Path,
    entry: &fs::DirEntry,
    crit: &LogCriteria<'_>,
    dir_exclusive: bool,
) -> Option<(PathBuf, i64, std::time::SystemTime)> {
    let fname = path.file_name()?.to_string_lossy().to_lowercase();
    if !fname.ends_with(".log")
        && !fname.ends_with(".out")
        && !fname.ends_with(".txt")
        && !fname.contains(".log.")
    {
        return None;
    }
    let mut score = 0i64;
    let mut strong_match = false;

    if crit
        .config_prefixes
        .iter()
        .any(|p| !p.is_empty() && fname.contains(p))
    {
        score += 200;
        strong_match = true;
    }

    if crit
        .app_prefixes
        .iter()
        .any(|p| !p.is_empty() && fname.contains(p))
    {
        score += 120;
        strong_match = true;
    }

    let specific_total = crit
        .tokens
        .iter()
        .filter(|t| !is_generic_token(t.as_str()))
        .count();
    let mut specific_hits = 0usize;
    for token in crit.tokens {
        if fname.contains(token) {
            if is_generic_token(token.as_str()) {
                score += 5;
            } else {
                specific_hits += 1;
                score += 25;
            }
        }
    }
    // Without an explicit log config prefix, require strong multi-token agreement
    // (or all specific tokens if 1) so shared prefixes like "jeecg" do not match sibling services.
    if crit.config_prefixes.is_empty()
        && specific_hits > 0
        && specific_hits >= specific_total.min(2)
    {
        strong_match = true;
    }

    // Never pick an unmatched log file out of a shared ../logs directory.
    if !strong_match && !dir_exclusive {
        return None;
    }

    let meta = entry.metadata().ok()?;
    let len = meta.len();
    if len == 0 {
        score -= 20;
    } else {
        score += 10;
    }

    let modified = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    if let Ok(elapsed) = modified.elapsed() {
        let secs = elapsed.as_secs();
        if secs < 600 {
            score += 50;
        } else if secs < 3600 * 2 {
            score += 35;
        } else if secs < 3600 * 24 {
            score += 20;
        } else if secs < 3600 * 24 * 7 {
            score += 0;
        } else {
            score -= 10;
        }
    }

    Some((path.to_path_buf(), score, modified))
}

fn split_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut current = String::new();
    for c in s.chars() {
        if c == '-' || c == '_' || c == '.' || c == '/' || c == '\\' {
            if !current.is_empty() {
                words.push(current.to_lowercase());
                current.clear();
            }
        } else if c.is_uppercase()
            && !current.is_empty()
            && current.chars().last().is_some_and(|l| l.is_lowercase())
        {
            words.push(current.to_lowercase());
            current.clear();
            current.push(c);
        } else {
            current.push(c);
        }
    }
    if !current.is_empty() {
        words.push(current.to_lowercase());
    }
    words
}

fn expand_home_placeholders(raw: &str) -> String {
    let home = dirs::home_dir().unwrap_or_default();
    let home_str = home.to_string_lossy();
    raw.replace("${user.home}", &home_str)
        .replace("${USER_HOME}", &home_str)
}

fn resolve_log_path(raw: &str, base: Option<&Path>) -> PathBuf {
    let expanded = expand_home_placeholders(raw);
    let p = Path::new(&expanded);
    match (p.is_relative(), base) {
        (true, Some(b)) => b.join(p),
        _ => p.to_path_buf(),
    }
}

fn is_non_text_log_pattern(name_lower: &str) -> bool {
    name_lower.ends_with(".html")
        || name_lower.ends_with(".htm")
        || name_lower.ends_with(".gz")
        || name_lower.ends_with(".zip")
}

fn extract_logback_info(
    raw: &str,
    project_dir: &Path,
    dirs: &mut Vec<PathBuf>,
    prefixes: &mut Vec<String>,
) {
    let mut reader = Reader::from_str(raw);
    reader.config_mut().trim_text(true);
    let mut properties: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut current_tag = String::new();

    while let Ok(event) = reader.read_event() {
        match event {
            Event::Start(e) | Event::Empty(e) => {
                let qname = e.name();
                let tag = qname.as_ref();
                if tag.eq_ignore_ascii_case("property") {
                    let name = attr(&e, "name").unwrap_or_default();
                    let mut val = expand_home_placeholders(&attr(&e, "value").unwrap_or_default());
                    if !name.is_empty() && !val.is_empty() {
                        for (pk, pv) in &properties {
                            let placeholder = format!("${{{pk}}}");
                            if val.contains(&placeholder) {
                                val = val.replace(&placeholder, pv);
                            }
                        }
                        properties.insert(name.clone(), val.clone());
                        let name_lower = name.to_lowercase();
                        if name_lower.contains("log")
                            || name_lower.contains("dir")
                            || name_lower.contains("path")
                        {
                            dirs.push(resolve_log_path(&val, Some(project_dir)));
                        }
                    }
                }
                current_tag = tag.to_string();
            }
            Event::Text(t) => {
                let tag_lower = current_tag.to_lowercase();
                if tag_lower == "file" || tag_lower.contains("filenamepattern") {
                    let mut text = expand_home_placeholders(t.as_ref());
                    for (pk, pv) in &properties {
                        let placeholder = format!("${{{pk}}}");
                        if text.contains(&placeholder) {
                            text = text.replace(&placeholder, pv);
                        }
                    }
                    if !text.is_empty() {
                        let resolved = resolve_log_path(&text, Some(project_dir));
                        let fname_lower = resolved
                            .file_name()
                            .and_then(|f| f.to_str())
                            .unwrap_or("")
                            .to_lowercase();
                        if is_non_text_log_pattern(&fname_lower) {
                            continue;
                        }
                        if let Some(parent) = resolved.parent()
                            && !parent.as_os_str().is_empty()
                        {
                            dirs.push(parent.to_path_buf());
                        }
                        if let Some(fname) = resolved.file_name().and_then(|f| f.to_str()) {
                            let clean = fname
                                .split('%')
                                .next()
                                .unwrap_or(fname)
                                .trim_end_matches(".log")
                                .trim_end_matches(".out")
                                .trim_end_matches(".txt")
                                .trim_matches(['-', '_', '.']);
                            if clean.len() >= 3 {
                                push_unique_lower(prefixes, clean);
                            }
                        }
                    }
                }
            }
            Event::End(_) => {
                current_tag.clear();
            }
            Event::Eof => break,
            _ => {}
        }
    }
}

fn strip_inline_comment(line: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = line.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &line[..i];
            }
            _ => {}
        }
    }
    line
}

fn record_spring_log_kv(
    key: &str,
    raw_val: &str,
    project_dir: &Path,
    dirs: &mut Vec<PathBuf>,
    config_prefixes: &mut Vec<String>,
    app_prefixes: &mut Vec<String>,
) {
    let val = raw_val.trim().trim_matches(['"', '\'']);
    if val.is_empty() {
        return;
    }
    if key == "spring.application.name" {
        push_unique_lower(app_prefixes, val);
    } else if key == "logging.file.name" || key == "logging.file" {
        let resolved = resolve_log_path(val, Some(project_dir));
        if let Some(parent) = resolved.parent()
            && !parent.as_os_str().is_empty()
        {
            dirs.push(parent.to_path_buf());
        }
        if let Some(stem) = resolved.file_stem().and_then(|s| s.to_str()) {
            push_unique_lower(config_prefixes, stem);
        }
    } else if key == "logging.file.path" || key == "logging.path" || key == "log.path" {
        dirs.push(resolve_log_path(val, Some(project_dir)));
    }
}

fn extract_spring_config_log_info(
    raw: &str,
    is_properties: bool,
    project_dir: &Path,
    dirs: &mut Vec<PathBuf>,
    config_prefixes: &mut Vec<String>,
    app_prefixes: &mut Vec<String>,
) {
    if is_properties {
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
                continue;
            }
            let Some((k, v)) = trimmed.split_once('=').or_else(|| trimmed.split_once(':')) else {
                continue;
            };
            record_spring_log_kv(
                k.trim(),
                v,
                project_dir,
                dirs,
                config_prefixes,
                app_prefixes,
            );
        }
        return;
    }

    // Track indentation stack so nested YAML keys (spring.application.name,
    // logging.file.name, logging.file.path) resolve cleanly without a YAML crate.
    let mut stack: Vec<(usize, String)> = Vec::new();
    for line in raw.lines() {
        let clean = strip_inline_comment(line);
        let trimmed = clean.trim();
        if trimmed.is_empty() || trimmed == "---" || trimmed.starts_with('-') {
            continue;
        }
        let indent = clean
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .map(|c| if c == '\t' { 2 } else { 1 })
            .sum::<usize>();
        let Some((raw_k, raw_v)) = trimmed.split_once(':') else {
            continue;
        };
        let k = raw_k.trim().trim_matches(['"', '\'']);
        if k.is_empty() {
            continue;
        }
        while stack.last().is_some_and(|(ind, _)| *ind >= indent) {
            stack.pop();
        }
        let v = raw_v.trim();
        if v.is_empty() || v == "|" || v == ">" {
            stack.push((indent, k.to_string()));
            continue;
        }
        let full_key: String = stack
            .iter()
            .map(|(_, seg)| seg.as_str())
            .chain(std::iter::once(k))
            .collect::<Vec<_>>()
            .join(".");
        record_spring_log_kv(
            &full_key,
            v,
            project_dir,
            dirs,
            config_prefixes,
            app_prefixes,
        );
    }
}

fn extract_cmdline_log_info(
    cmd: &str,
    project_dir: Option<&Path>,
    dirs: &mut Vec<PathBuf>,
    prefixes: &mut Vec<String>,
) {
    for token in cmd.split_whitespace() {
        let clean = token.trim_matches('"').trim_matches('\'');
        for key in [
            "-Dlogging.file.name=",
            "-Dlogging.file=",
            "-DLOG_PATH=",
            "-DLOG_HOME=",
            "-Dlogging.file.path=",
        ] {
            if let Some(val) = clean.strip_prefix(key) {
                let resolved = resolve_log_path(val, project_dir);
                if val.ends_with(".log") || val.ends_with(".out") || val.ends_with(".txt") {
                    if let Some(parent) = resolved.parent()
                        && !parent.as_os_str().is_empty()
                    {
                        dirs.push(parent.to_path_buf());
                    }
                    if let Some(stem) = resolved.file_stem().and_then(|s| s.to_str()) {
                        push_unique_lower(prefixes, stem);
                    }
                } else {
                    dirs.push(resolved);
                }
            }
        }
    }
}
