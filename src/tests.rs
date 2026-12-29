use crate::app::{
    App, ConfigDraft, Focus, LayoutMode, Mode, PaletteActionKind, ProfilePickerState,
};
use crate::config::{BuildMode, Config};
use crate::event::{self, Action};
use crate::model::*;
use crate::progress::{Reporter, STAGE_PROJECTS, ScanProgress};
use crate::runner::Runner;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Terminal;
use ratatui::backend::TestBackend;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

fn key(code: KeyCode, mods: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, mods))
}

fn launch_config(name: &str, origin: &str) -> LaunchConfig {
    LaunchConfig {
        name: name.into(),
        main_class: Some("com.example.DemoApplication".into()),
        module_dir: None,
        idea_module: None,
        jre_name: None,
        vm_options: String::new(),
        program_args: String::new(),
        active_profiles: String::new(),
        envs: Vec::new(),
        origin: origin.into(),
    }
}

fn fake_inventory() -> Inventory {
    Inventory {
        jdks: vec![
            Jdk {
                name: "temurin-17".into(),
                home: PathBuf::from("/opt/jdk17"),
                version: "17.0.9".into(),
                java: PathBuf::from("/opt/jdk17/bin/java"),
                origin: Origin::Env,
            },
            Jdk {
                name: "IDEA JBR 21".into(),
                home: PathBuf::from("/opt/idea/jbr"),
                version: "21.0.1".into(),
                java: PathBuf::from("/opt/idea/jbr/bin/java"),
                origin: Origin::Idea,
            },
        ],
        mavens: vec![Maven {
            name: "IDEA Maven 3.9".into(),
            home: PathBuf::from("/opt/idea/plugins/maven3"),
            version: "3.9".into(),
            executable: PathBuf::from("/opt/idea/plugins/maven3/bin/mvn"),
            origin: Origin::Idea,
            wrapper: false,
        }],
        projects: vec![
            Project {
                name: "demo-app".into(),
                path: PathBuf::from("/work/demo-app"),
                build: BuildTool::Maven,
                has_wrapper: true,
                main_class: Some("com.example.DemoApplication".into()),
                java_version: Some(17),
                idea_jdk_name: None,
                launch_configs: vec![
                    launch_config("DemoApplication", "IDEA run configuration"),
                    launch_config("spring-boot:run", "auto"),
                ],
                origin: Origin::Project,
            },
            Project {
                name: "gradle-app".into(),
                path: PathBuf::from("/work/gradle-app"),
                build: BuildTool::Gradle,
                has_wrapper: false,
                main_class: None,
                java_version: None,
                idea_jdk_name: None,
                launch_configs: vec![launch_config("bootRun", "auto")],
                origin: Origin::Idea,
            },
        ],
        running: vec![RunningApp {
            pid: 4242,
            ancestor_pids: vec![],
            main_class: "com.example.DemoApplication".into(),
            name: "DemoApplication".into(),
            jdk_home: Some(PathBuf::from("/opt/jdk17")),
            work_dir: Some(PathBuf::from("/work/demo-app")),
            ports: vec![18080],
            memory_mb: Some(256),
            cmdline: "java com.example.DemoApplication".into(),
            managed: false,
            origin: Origin::System,
        }],
    }
}

fn test_app() -> App {
    App::with_inventory(Config::default(), fake_inventory())
}

#[test]
fn core_keymap_is_flat_and_consistent() {
    assert_eq!(
        event::translate(key(KeyCode::Tab, KeyModifiers::NONE), false),
        Action::SwitchPane
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('1'), KeyModifiers::NONE), false),
        Action::ViewTab(0)
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('2'), KeyModifiers::NONE), false),
        Action::ViewTab(1)
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('x'), KeyModifiers::NONE), false),
        Action::Palette
    );
    assert_eq!(
        event::translate(key(KeyCode::Char(':'), KeyModifiers::NONE), false),
        Action::Palette
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('p'), KeyModifiers::NONE), false),
        Action::ProfilePicker
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('c'), KeyModifiers::NONE), false),
        Action::ConfigOrClear
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('z'), KeyModifiers::NONE), false),
        Action::Zoom
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('q'), KeyModifiers::NONE), false),
        Action::Quit(false)
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('Q'), KeyModifiers::SHIFT), false),
        Action::Quit(true)
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('?'), KeyModifiers::NONE), false),
        Action::Help
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('c'), KeyModifiers::CONTROL), true),
        Action::Quit(false)
    );
}

#[test]
fn key_up_and_auto_repeat_never_fire_a_second_action() {
    let keyup = |c: char, mods: KeyModifiers| {
        Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char(c),
            mods,
            KeyEventKind::Release,
        ))
    };
    let repeat = |c: char, mods: KeyModifiers| {
        Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char(c),
            mods,
            KeyEventKind::Repeat,
        ))
    };

    assert_eq!(
        event::translate(keyup('j', KeyModifiers::NONE), false),
        Action::Ignored
    );
    assert_eq!(
        event::translate(repeat('j', KeyModifiers::NONE), false),
        Action::Ignored
    );

    // Win32 sends Press + Release (and enhanced terminals add Repeat): the full
    // sequence for one tap must move the cursor exactly once right after startup.
    let mut app = test_app();
    assert_eq!(app.focus, Focus::Services);
    let start = app.selected;
    app.handle(event::translate(
        key(KeyCode::Char('j'), KeyModifiers::NONE),
        false,
    ));
    app.handle(event::translate(keyup('j', KeyModifiers::NONE), false));
    app.handle(event::translate(repeat('j', KeyModifiers::NONE), false));
    assert_eq!(
        app.selected,
        start + 1,
        "one physical keystroke must move exactly once"
    );

    // Filter editing must not receive a duplicate character either.
    let mut edit = test_app();
    edit.mode = Mode::Filter;
    edit.filter.clear();
    edit.handle(event::translate(
        key(KeyCode::Char('s'), KeyModifiers::NONE),
        true,
    ));
    edit.handle(event::translate(keyup('s', KeyModifiers::NONE), true));
    assert_eq!(edit.filter, "s", "key-up must not type a second character");
}

#[test]
fn direct_keys_and_run_state_markers() {
    assert_eq!(
        event::translate(key(KeyCode::Char('j'), KeyModifiers::NONE), false),
        Action::Move(1)
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('k'), KeyModifiers::NONE), false),
        Action::Move(-1)
    );
    assert_eq!(
        event::translate(key(KeyCode::Down, KeyModifiers::NONE), false),
        Action::Move(1)
    );
    assert_eq!(
        event::translate(key(KeyCode::Left, KeyModifiers::NONE), false),
        Action::MoveHorizontal(-1)
    );
    assert_eq!(RunState::Running.marker(), "RUN");
    assert_eq!(RunState::Starting.marker(), "BOOT");
    assert_eq!(RunState::Failed.marker(), "FAIL");
    assert_eq!(RunState::Idle.marker(), "STOP");
    assert_eq!(RunState::Exited.marker(), "EXIT");
}

#[test]
fn tui_renders_every_mode_and_layout_without_panic() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(140, 44)).unwrap();
    for mode in [
        Mode::Normal,
        Mode::Filter,
        Mode::LogSearch,
        Mode::ProfilePicker,
        Mode::ConfigDrawer,
        Mode::ActionPalette,
        Mode::Help,
        Mode::ConfirmStop,
        Mode::ConfirmQuit,
        Mode::ConfirmKillPort,
        Mode::LogMenu,
    ] {
        app.mode = mode;
        if mode == Mode::LogMenu {
            app.log_menu = Some(crate::app::LogContextMenu {
                x: 20,
                y: 20,
                selected: 0,
            });
        } else if mode == Mode::ProfilePicker {
            app.profile_picker = Some(ProfilePickerState {
                project_idx: 0,
                project_name: "demo-app".into(),
                items: vec![
                    SpringConfig {
                        label: "default (application.yml -> dev)".into(),
                        source: "src/main/resources/application.yml".into(),
                        kind: SpringConfigKind::Default,
                    },
                    SpringConfig {
                        label: "application-prod.yml".into(),
                        source: "src/main/resources/application-prod.yml".into(),
                        kind: SpringConfigKind::Profile("prod".into()),
                    },
                    SpringConfig {
                        label: "config/local.yml".into(),
                        source: "config/local.yml".into(),
                        kind: SpringConfigKind::ConfigFile {
                            path: PathBuf::from("/work/demo-app/config/local.yml"),
                            profile: None,
                        },
                    },
                ],
                selected: 1,
            });
        } else if mode == Mode::ConfigDrawer {
            app.config_draft = Some(ConfigDraft {
                project_idx: 0,
                project_name: "demo-app".into(),
                field: 0,
                profiles: "dev".into(),
                config_file: "config/local.yml".into(),
                port: "8081".into(),
                jdk_choice: None,
                maven_idx: 0,
                config_idx: 0,
                build_mode: BuildMode::Auto,
                eco_mode: false,
                vm_options: "-Xmx512m".into(),
                extra_args: "--debug".into(),
                discovered_profiles: vec!["dev".into(), "local".into(), "prod".into()],
                chip_cursor: 0,
            });
        }
        terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    }
    app.profile_picker = None;
    app.config_draft = None;
    app.log_menu = None;
    app.mode = Mode::Normal;
    for (focus, layout, zoom) in [
        (Focus::Services, LayoutMode::Stacked, false),
        (Focus::Log, LayoutMode::Stacked, false),
        (Focus::Services, LayoutMode::Split, false),
        (Focus::Log, LayoutMode::Split, false),
        (Focus::Services, LayoutMode::Stacked, true),
        (Focus::Log, LayoutMode::Stacked, true),
    ] {
        app.focus = focus;
        app.layout = layout;
        app.zoom = zoom;
        terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    }
    // Tiny terminal must not underflow any layout calculation.
    let mut small = Terminal::new(TestBackend::new(30, 10)).unwrap();
    small.draw(|f| crate::ui::render(f, &mut app)).unwrap();
}

#[test]
fn state_machine_navigation_tabs_config_drawer_and_palette() {
    let mut app = test_app();
    assert_eq!(app.focus, Focus::Services);
    assert_eq!(app.view, View::Services);
    assert_eq!(
        app.rows.len(),
        2,
        "unified Services list deduplicates running demo-app + gradle-app"
    );

    // Direct j/k works immediately on startup without entering any layer.
    assert_eq!(app.selected, 0);
    app.handle(Action::Move(1));
    assert_eq!(app.selected, 1);
    app.handle(Action::Home);
    assert_eq!(app.selected, 0);

    // Tab 2 shows only running/active services; Tab 1 returns to all services.
    app.handle(Action::ViewTab(1));
    assert_eq!(app.view, View::Running);
    assert_eq!(app.rows.len(), 1);
    assert_eq!(app.rows[0].state, RunState::Running);
    app.handle(Action::ViewTab(0));
    assert_eq!(app.view, View::Services);
    assert_eq!(app.rows.len(), 2);

    // Inline filter `/` narrows services and Esc clears.
    app.handle(Action::Search);
    assert_eq!(app.mode, Mode::Filter);
    for ch in "gradle".chars() {
        app.handle(Action::Char(ch));
    }
    assert_eq!(app.rows.len(), 1);
    assert_eq!(app.rows[0].label, "gradle-app");
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);
    app.handle(Action::Esc);
    assert_eq!(app.rows.len(), 2);

    // Unified Config Drawer (`c`) lets user pick JDK, Maven, BuildMode, Eco, etc.
    app.handle(Action::ConfigOrClear);
    assert_eq!(app.mode, Mode::ConfigDrawer);
    // Navigate to field 3 (JDK), cycle Auto -> JDK 0 -> JDK 1.
    app.handle(Action::Tab); // 1 config_file
    app.handle(Action::Tab); // 2 port
    app.handle(Action::Tab); // 3 jdk
    app.handle(Action::MoveHorizontal(1)); // JDK 0
    app.handle(Action::MoveHorizontal(1)); // JDK 1
    // Navigate to field 6 (BuildMode), cycle Auto -> Skip.
    app.handle(Action::Tab); // 4 maven
    app.handle(Action::Tab); // 5 idea_config
    app.handle(Action::Tab); // 6 build_mode
    app.handle(Action::MoveHorizontal(1)); // Skip
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.active_jdk, 1);
    assert!(app.jdk_pinned);
    assert_eq!(app.cfg.effective_build_mode(), BuildMode::Skip);

    // Context Action Palette (`x`) toggles LayoutMode and Eco mode cleanly.
    app.handle(Action::Palette);
    assert_eq!(app.mode, Mode::ActionPalette);
    for ch in "layout".chars() {
        app.handle(Action::Char(ch));
    }
    let matches = app.palette_actions();
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0].kind, PaletteActionKind::ToggleLayout);
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.layout, LayoutMode::Split);

    app.handle(Action::Help);
    assert_eq!(app.mode, Mode::Help);
    app.handle(Action::Esc);
    assert_eq!(app.mode, Mode::Normal);

    app.handle(Action::Quit(false));
    assert!(app.should_quit);
}

#[test]
fn confirm_gate_for_external_process_stop() {
    let mut app = test_app();
    let running_idx = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .unwrap();
    app.selected = running_idx;
    app.handle(Action::Stop);
    assert_eq!(
        app.mode,
        Mode::ConfirmStop,
        "stopping an external JVM must ask first"
    );
    app.handle(Action::Esc);
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.confirm_pid.is_none());
}

#[cfg(windows)]
#[test]
fn confirm_gate_for_managed_running_process_stop() {
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(100);
    let (project, id) = fake_service("svc-confirm", "CONFIRM_READY", &jdk, &mut runner);
    let tmp = project.path.clone();
    wait_for_line(&mut runner, &id, "CONFIRM_READY");
    let pid = runner.managed[&id].pid;

    let mut app = test_app();
    app.inv.projects = vec![project];
    app.inv.running.clear();
    app.runner = runner;
    app.rebuild_rows();
    app.selected = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(p), .. } if p == pid))
        .unwrap();

    // Pressing `s` on a running managed service must ask first instead of killing immediately.
    app.handle(Action::Stop);
    assert_eq!(app.mode, Mode::ConfirmStop);
    assert_eq!(app.confirm_pid, Some(pid));
    assert!(app.runner.managed.contains_key(&id));

    // Esc cancels without stopping.
    app.handle(Action::Esc);
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.confirm_pid.is_none());
    assert!(app.runner.managed.contains_key(&id));

    // Enter confirms and stops the managed service, clearing its log stream.
    app.handle(Action::Stop);
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);
    assert!(!app.runner.managed.contains_key(&id));
    assert!(app.current_log_id().is_none());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn config_roundtrip_preserves_settings() {
    let cfg = Config {
        build_mode: BuildMode::Skip,
        preferred_jdk: Some("temurin-21".into()),
        extra_args: vec!["--spring.profiles.active=dev".into()],
        skip_jbr: true,
        ..Default::default()
    };

    let raw = toml::to_string_pretty(&cfg).unwrap();
    let parsed: Config = toml::from_str(&raw).unwrap();
    assert_eq!(parsed.build_mode, BuildMode::Skip);
    assert_eq!(parsed.preferred_jdk.as_deref(), Some("temurin-21"));
    assert_eq!(parsed.extra_args, cfg.extra_args);
    assert!(parsed.skip_jbr);
    assert_eq!(parsed.max_depth, cfg.max_depth);

    // Legacy config files with `prefix` or `build_on_launch = false` still parse cleanly.
    let mut legacy: Config =
        toml::from_str("prefix = \"ctrl+a\"\nbuild_on_launch = false\n").unwrap();
    legacy.normalize();
    assert_eq!(legacy.effective_build_mode(), BuildMode::Skip);
}

#[test]
fn real_inventory_discovery_does_not_panic() {
    let inv = crate::scan::collect(&Config::default()).unwrap();
    println!("discovered: {}", inv.summary());
    assert!(inv.summary().contains("JDK"));
}

#[cfg(windows)]
#[test]
fn runner_streams_logs_and_kills_the_process_tree() {
    use std::fs;
    use std::thread::sleep;
    use std::time::Duration;

    let tmp = std::env::temp_dir().join(format!("tspb-runner-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).unwrap();
    // A fake mvn.cmd that prints a marker and then stays alive long enough to be killed.
    fs::write(
        bin.join("mvn.cmd"),
        "@echo off\r\necho TSPB_MARKER_OK\r\nping -n 30 127.0.0.1 >nul\r\n",
    )
    .unwrap();

    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: bin.join("java.exe"),
        origin: Origin::Env,
    };
    let mvn = Maven {
        name: "fake-maven".into(),
        home: tmp.clone(),
        version: "3".into(),
        executable: bin.join("mvn.cmd"),
        origin: Origin::Env,
        wrapper: false,
    };
    let project = Project {
        name: "fake-app".into(),
        path: tmp.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: None,
        java_version: None,
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config::default();
    let launch = project.launch_configs[0].clone();
    let mut runner = Runner::new(100);
    let id = runner
        .launch(&project, &launch, &jdk, Some(&mvn), &cfg)
        .unwrap();

    let mut logs = Vec::new();
    for _ in 0..20 {
        sleep(Duration::from_millis(150));
        runner.poll();
        logs = runner.logs_for(&id);
        if logs.iter().any(|l| l.contains("TSPB_MARKER_OK")) {
            break;
        }
    }
    assert!(
        logs.iter().any(|l| l.contains("TSPB_MARKER_OK")),
        "stdout was not captured: {logs:?}"
    );
    assert!(
        logs.iter().any(|l| l.contains("spring-boot:run")),
        "command line missing: {logs:?}"
    );
    assert!(runner.find_by_pid(runner.managed[&id].pid).is_some());

    runner.stop(&id).unwrap();
    assert!(runner.managed.is_empty());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn jdk_selection_honours_the_project_java_version() {
    let mut inv = fake_inventory();
    inv.jdks.insert(
        0,
        Jdk {
            name: "IDEA JBR 25".into(),
            home: PathBuf::from("/opt/idea/jbr25"),
            version: "25.0.4".into(),
            java: PathBuf::from("/opt/idea/jbr25/bin/java"),
            origin: Origin::Idea,
        },
    );
    let app = App::with_inventory(Config::default(), inv);
    assert!(
        app.jdk_label().contains("17"),
        "a Java 17 project must not default to JBR 25, got {}",
        app.jdk_label()
    );

    let explicit = Config {
        preferred_jdk: Some("jbr 21".into()),
        ..Default::default()
    };
    let app = App::with_inventory(explicit, fake_inventory());
    assert!(
        app.jdk_label().contains("JBR 21"),
        "explicit --jdk must win"
    );
}

#[test]
fn cli_argument_parsing_handles_repeated_roots() {
    let args: Vec<String> = [
        "--root",
        "a",
        "b",
        "--max-depth",
        "4",
        "--launch",
        "demo",
        "--detach",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    assert_eq!(crate::arg_values(&args, "--root"), vec!["a", "b"]);
    assert_eq!(crate::arg_value(&args, "--max-depth").as_deref(), Some("4"));
    assert_eq!(crate::arg_value(&args, "--launch").as_deref(), Some("demo"));
    assert!(crate::arg_value(&args, "--detach").is_none());
}

#[test]
fn multi_module_idea_run_configuration_is_bound_to_its_module() {
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-multimodule-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let module = tmp.join("server").join("app-start");
    fs::create_dir_all(module.join("src/main/java/com/example")).unwrap();
    fs::create_dir_all(tmp.join(".idea")).unwrap();
    fs::write(
        tmp.join("pom.xml"),
        "<project><artifactId>parent</artifactId><modules><module>server</module></modules>\
         <properties><java.version>17</java.version></properties></project>",
    )
    .unwrap();
    fs::write(
        module.join("pom.xml"),
        "<project><artifactId>app-start</artifactId><build><plugins><plugin>\
         <groupId>org.springframework.boot</groupId>\
         <artifactId>spring-boot-maven-plugin</artifactId></plugin></plugins></build></project>",
    )
    .unwrap();
    fs::write(
        module.join("src/main/java/com/example/DemoApplication.java"),
        "package com.example;\n@SpringBootApplication\npublic class DemoApplication {}\n",
    )
    .unwrap();
    fs::write(
        tmp.join(".idea/workspace.xml"),
        r#"<?xml version="1.0"?><project><component name="RunManager">
  <configuration name="DemoApplication" type="Application" temporary="true">
    <option name="MAIN_CLASS_NAME" value="com.example.DemoApplication" />
    <option name="VM_PARAMETERS" value="-Xmx1g" />
    <option name="PROGRAM_PARAMETERS" value="--spring.profiles.active=dev" />
  </configuration>
  <configuration default="true" type="Application">
    <option name="MAIN_CLASS_NAME" value="ignored" />
  </configuration>
  <configuration name="Unrelated" type="Application">
    <option name="MAIN_CLASS_NAME" value="com.other.Other" />
  </configuration>
</component></project>"#,
    )
    .unwrap();

    let cfg = Config {
        scan_roots: vec![tmp.clone()],
        max_depth: 3,
        strict_roots: true,
        ..Default::default()
    };
    let projects = crate::scan::project::scan(&cfg, &[], &crate::progress::Reporter::silent());
    let p = projects
        .iter()
        .find(|p| p.name == "app-start")
        .expect("module not discovered");
    assert_eq!(p.main_class.as_deref(), Some("com.example.DemoApplication"));
    assert_eq!(
        p.java_version,
        Some(17),
        "root pom java.version not inherited"
    );
    assert!(
        p.launch_configs.iter().any(|c| c.name == "DemoApplication"
            && c.vm_options == "-Xmx1g"
            && c.program_args.contains("dev")),
        "root .idea configuration was not bound: {:?}",
        p.launch_configs
            .iter()
            .map(|c| c.name.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        !p.launch_configs.iter().any(|c| c.name == "Unrelated"),
        "unrelated IDEA config must not leak into the module"
    );
    assert!(p.launch_configs.iter().any(|c| c.name == "spring-boot:run"));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn example_config_matches_current_schema() {
    let raw = std::fs::read_to_string("config.example.toml").unwrap();
    let cfg: Config = toml::from_str(&raw).unwrap();
    assert!(cfg.scan_roots.is_empty());
    assert!(cfg.strict_roots && cfg.launchable_only);
}

#[test]
fn default_config_indexes_only_the_current_tree() {
    let cfg = Config::default();
    assert!(
        cfg.scan_roots.is_empty(),
        "empty roots means cwd auto-detection"
    );
    assert!(
        cfg.strict_roots,
        "IDEA history must not leak into a cwd scan"
    );
    assert!(cfg.launchable_only);
    assert_eq!(cfg.effective_roots().len(), 1);
}

#[test]
fn cwd_inside_a_module_resolves_to_the_checkout_root() {
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-locate-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let module = tmp.join("modules").join("app-start");
    fs::create_dir_all(&module).unwrap();
    fs::create_dir_all(tmp.join(".git")).unwrap();
    fs::write(
        tmp.join("pom.xml"),
        "<project><modules><module>modules</module></modules></project>",
    )
    .unwrap();
    fs::write(module.join("pom.xml"), "<project/>").unwrap();

    assert_eq!(crate::scan::project::locate_repo_root(&module), tmp);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn launchable_filter_keeps_only_runnable_modules() {
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-launchable-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let repo = tmp.join("repo");
    let app = repo.join("app-start");
    let lib = repo.join("core");
    fs::create_dir_all(app.join("src/main/java/demo")).unwrap();
    fs::create_dir_all(lib.join("src/main/java/demo")).unwrap();
    fs::write(
        repo.join("pom.xml"),
        "<project><modules><module>app-start</module><module>core</module></modules></project>",
    )
    .unwrap();
    for module in [&app, &lib] {
        fs::write(
            module.join("pom.xml"),
            "<project><groupId>org.springframework.boot</groupId></project>",
        )
        .unwrap();
    }
    fs::write(
        lib.join("src/main/java/demo/Helper.java"),
        "package demo;\npublic class Helper {}\n",
    )
    .unwrap();
    fs::write(
        app.join("src/main/java/demo/DemoApplication.java"),
        "package demo;\n@SpringBootApplication\npublic class DemoApplication {}\n",
    )
    .unwrap();

    let cfg = Config {
        scan_roots: vec![repo.clone()],
        max_depth: 3,
        strict_roots: true,
        ..Default::default()
    };
    let names: Vec<String> =
        crate::scan::project::scan(&cfg, &[], &crate::progress::Reporter::silent())
            .iter()
            .map(|p| p.name.clone())
            .collect();
    assert_eq!(
        names,
        vec!["app-start".to_string()],
        "only the runnable module should be listed: {names:?}"
    );

    let loose = Config {
        launchable_only: false,
        ..cfg.clone()
    };
    let all = crate::scan::project::scan(&loose, &[], &crate::progress::Reporter::silent());
    assert!(
        all.iter().any(|p| p.name == "core"),
        "--all-modules must expose library modules"
    );

    // With no main class anywhere, fall back to every Spring module rather than
    // opening an empty picker.
    fs::remove_file(app.join("src/main/java/demo/DemoApplication.java")).unwrap();
    let fallback = crate::scan::project::scan(&cfg, &[], &crate::progress::Reporter::silent());
    assert_eq!(fallback.len(), 2, "fallback must not be empty");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn startup_focuses_services_directly_and_tab_switches_to_log() {
    let mut app = test_app();
    assert_eq!(app.focus, Focus::Services);
    assert_eq!(app.selected, 0);

    app.handle(Action::Move(1));
    assert_eq!(app.selected, 1, "j/k moves services immediately on startup");

    let view = app.view;
    app.handle(Action::MoveHorizontal(1));
    assert!(app.view != view, "h/l switches Services/Running tab");

    app.handle(Action::SwitchPane);
    assert_eq!(app.focus, Focus::Log, "Tab switches focus into Live Log");

    app.handle(Action::Esc);
    assert_eq!(
        app.focus,
        Focus::Services,
        "Esc inside Live Log returns focus to Services"
    );
}

#[test]
fn log_yank_ranges_cover_line_visual_and_all() {
    let lines: Vec<String> = (1..=5).map(|i| format!("line-{i}")).collect();
    let mut app = test_app();

    app.log_cursor = 2;
    assert_eq!(app.yank_text(&lines, false), "line-3");

    app.visual_anchor = Some(0);
    assert_eq!(app.yank_text(&lines, false), "line-1\nline-2\nline-3");
    app.log_cursor = 1;
    assert_eq!(app.yank_text(&lines, false), "line-1\nline-2");

    assert_eq!(
        app.yank_text(&lines, true),
        "line-1\nline-2\nline-3\nline-4\nline-5"
    );

    app.visual_anchor = None;
    app.log_cursor = 99;
    assert_eq!(app.yank_text(&lines, false), "line-5", "cursor is clamped");
    assert!(app.yank_text(&[], true).is_empty());
}

#[test]
fn renders_focus_states_log_cursor_and_visual_without_panic() {
    let mut app = test_app();
    let mut terminal = Terminal::new(TestBackend::new(140, 44)).unwrap();
    for (focus, visual) in [
        (Focus::Services, false),
        (Focus::Log, false),
        (Focus::Log, true),
    ] {
        app.focus = focus;
        app.visual_anchor = visual.then_some(0);
        app.log_cursor = 0;
        terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    }
    let mut small = Terminal::new(TestBackend::new(28, 8)).unwrap();
    small.draw(|f| crate::ui::render(f, &mut app)).unwrap();
}

/// A real short-lived process so `current_log_id()` / `logs_for()` are exercised
/// through the same path as a live `spring-boot:run`.
#[cfg(windows)]
fn fake_log_runner(tag: &str) -> (Runner, String, PathBuf) {
    use std::fs;
    use std::thread::sleep;
    use std::time::Duration;

    let tmp = std::env::temp_dir().join(format!("tspb-yank-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join("mvn.cmd"),
        "@echo off\r\necho YANK_LINE_ONE\r\necho YANK_LINE_TWO\r\nping -n 30 127.0.0.1 >nul\r\n",
    )
    .unwrap();
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: bin.join("java.exe"),
        origin: Origin::Env,
    };
    let mvn = Maven {
        name: "fake-maven".into(),
        home: tmp.clone(),
        version: "3".into(),
        executable: bin.join("mvn.cmd"),
        origin: Origin::Env,
        wrapper: false,
    };
    let project = Project {
        name: "fake-app".into(),
        path: tmp.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: None,
        java_version: None,
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let launch = project.launch_configs[0].clone();
    let mut runner = Runner::new(100);
    let id = runner
        .launch(&project, &launch, &jdk, Some(&mvn), &Config::default())
        .unwrap();
    for _ in 0..20 {
        sleep(Duration::from_millis(150));
        runner.poll();
        if runner
            .logs_for(&id)
            .iter()
            .any(|l| l.contains("YANK_LINE_TWO"))
        {
            break;
        }
    }
    (runner, id, tmp)
}

#[cfg(windows)]
#[test]
fn log_window_yanks_line_range_and_whole_log() {
    let (runner, id, tmp) = fake_log_runner("yank");
    let mut app = test_app();
    app.runner = runner;
    app.rebuild_rows();
    app.selected = 0;
    app.selected_log_id = Some(id.clone());
    let total = app.runner.log_len(&id);
    assert!(
        total >= 3,
        "expected command line + two yank lines: {total}"
    );

    app.handle(Action::SwitchPane); // Services -> Log
    assert_eq!(app.focus, Focus::Log);
    assert_eq!(app.log_cursor, total - 1);

    // A real log buffer also exercises the scrollbar + cursor-highlight branch.
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();

    app.handle(Action::CopyLine); // y
    assert_eq!(app.clipboard.as_deref().unwrap().lines().count(), 1);

    app.handle(Action::Move(-1));
    app.handle(Action::Visual); // v
    app.handle(Action::Move(-1));
    app.handle(Action::CopyLine); // y over VISUAL range
    assert_eq!(app.clipboard.as_deref().unwrap().lines().count(), 2);
    assert!(app.visual_anchor.is_none(), "a yank ends VISUAL mode");

    app.handle(Action::CopyAll); // Y
    assert_eq!(app.clipboard.as_deref().unwrap().lines().count(), total);

    let _ = app.runner.stop(&id);
    let _ = std::fs::remove_dir_all(&tmp);
}

fn tracked() -> (Arc<Mutex<ScanProgress>>, Reporter) {
    let shared = Arc::new(Mutex::new(ScanProgress::new()));
    let rep = Reporter::new(Arc::clone(&shared));
    (shared, rep)
}

#[test]
fn startup_progress_advances_with_stages_and_dirs() {
    let (shared, rep) = tracked();
    assert!(shared.lock().unwrap().ratio() < 0.1);

    rep.stage(STAGE_PROJECTS);
    rep.dirs(400);
    rep.projects(3);
    let ratio = shared.lock().unwrap().ratio();
    // Two stages done plus half of the project walk.
    assert!((0.6..0.7).contains(&ratio), "ratio after 400 dirs: {ratio}");

    rep.dirs(4000);
    assert!(shared.lock().unwrap().ratio() > ratio);

    rep.finish();
    assert_eq!(shared.lock().unwrap().ratio(), 1.0);

    // The silent reporter used by --scan-only, rescans and tests is a no-op.
    let silent = Reporter::silent();
    silent.stage(STAGE_PROJECTS);
    silent.dirs(1);
    silent.projects(1);
    silent.finish();
}

#[test]
fn startup_progress_renders_stage_counters_and_clips_long_paths() {
    let (shared, rep) = tracked();
    rep.stage(STAGE_PROJECTS);
    rep.dirs(1200);
    rep.projects(7);
    rep.jdks(3);
    rep.mavens(2);
    rep.detail(
        "C:\\Users\\someone\\Desktop\\Project\\a-really-long-repository-path-that-needs-clipping",
    );
    let snap = shared.lock().unwrap().clone();

    let mut terminal = Terminal::new(TestBackend::new(90, 24)).unwrap();
    terminal
        .draw(|f| crate::progress::render(f, &snap))
        .unwrap();
    let text = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect::<String>();
    assert!(text.contains("indexing workspace"));
    assert!(text.contains("Indexing Spring Boot projects"));
    assert!(text.contains("3 / 4"));
    assert!(text.contains("projects 7"));
    assert!(text.contains("dirs 1200"));
    assert!(text.contains('…'), "long root paths are ellipsized");

    // Both fallback layouts (too small for the box) must not panic either.
    for (w, h) in [(30u16, 6u16), (20, 4), (10, 2)] {
        let mut tiny = Terminal::new(TestBackend::new(w, h)).unwrap();
        tiny.draw(|f| crate::progress::render(f, &snap)).unwrap();
    }
}

/// Start a fake `spring-boot:run` shim that prints `{tag}_READY`, then stays
/// alive for ~30s. Two of them give the TUI two independent streams to switch
/// between, exercising `current_log_id()` the way two real services would.
#[cfg(windows)]
fn fake_service(dir: &str, tag: &str, jdk: &Jdk, runner: &mut Runner) -> (Project, String) {
    let script = format!(
        "@echo off\r\necho {tag}_READY\r\necho {tag}_SECOND\r\nping -n 30 127.0.0.1 >nul\r\n"
    );
    fake_service_script(dir, &script, jdk, runner)
}

/// Same shim, with a caller-supplied script — lets a test drip-feed lines
/// ("echo, wait, echo") to observe scrolling while output is still arriving.
#[cfg(windows)]
fn fake_service_script(
    dir: &str,
    script: &str,
    jdk: &Jdk,
    runner: &mut Runner,
) -> (Project, String) {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-svc-{}-{dir}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(bin.join("mvn.cmd"), script).unwrap();
    let mvn = Maven {
        name: format!("mvn-{dir}"),
        home: tmp.clone(),
        version: "3".into(),
        executable: bin.join("mvn.cmd"),
        origin: Origin::Env,
        wrapper: false,
    };
    let project = Project {
        name: dir.into(),
        path: tmp,
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: None,
        java_version: None,
        idea_jdk_name: None,
        launch_configs: vec![launch_config("auto", "auto")],
        origin: Origin::Project,
    };
    let id = runner
        .launch(
            &project,
            &project.launch_configs[0],
            jdk,
            Some(&mvn),
            &Config::default(),
        )
        .unwrap();
    (project, id)
}

#[cfg(windows)]
fn wait_for_line(runner: &mut Runner, id: &str, needle: &str) {
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        runner.poll();
        if runner.logs_for(id).iter().any(|l| l.contains(needle)) {
            return;
        }
    }
    panic!("log line {needle} never appeared for {id}");
}

#[cfg(windows)]
#[test]
fn selecting_another_running_row_switches_detail_and_log() {
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(200);
    let (proj_a, id_a) = fake_service("svc-a", "ALPHA", &jdk, &mut runner);
    let (proj_b, id_b) = fake_service("svc-b", "BETA", &jdk, &mut runner);
    wait_for_line(&mut runner, &id_a, "ALPHA_READY");
    wait_for_line(&mut runner, &id_b, "BETA_READY");
    let pid_a = runner.managed[&id_a].pid;
    let pid_b = runner.managed[&id_b].pid;

    let mut app = test_app();
    app.inv.projects = vec![proj_a, proj_b];
    app.runner = runner;
    app.rebuild_rows();

    let row_of = |app: &App, name: &str| {
        app.rows
            .iter()
            .position(|r| {
                matches!(r.kind, RowKind::App { pid: Some(_), .. }) && r.label.starts_with(name)
            })
            .unwrap_or_else(|| panic!("no running row for {name}"))
    };
    let (row_a, row_b) = (row_of(&app, "svc-a"), row_of(&app, "svc-b"));

    // Cursor on A: log, DETAIL and the live pid must all follow A.
    app.selected = row_a;
    app.tick();
    assert_eq!(app.current_log_id().as_deref(), Some(id_a.as_str()));
    assert_eq!(app.log_cursor, app.runner.log_len(&id_a).saturating_sub(1));

    // Cursor on B: the pane switches without pressing Enter on it first.
    app.selected = row_b;
    app.tick();
    assert_eq!(app.current_log_id().as_deref(), Some(id_b.as_str()));
    assert_eq!(app.selected_log_id.as_deref(), Some(id_b.as_str()));
    assert!(
        app.log_follow,
        "switching rows re-attaches to the live tail"
    );
    assert_eq!(app.log_cursor, app.runner.log_len(&id_b).saturating_sub(1));

    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(
        screen.contains("BETA_READY"),
        "LOG pane should render the selected stream"
    );
    assert!(
        !screen.contains("ALPHA_READY"),
        "the other service's stream must not leak into the pane"
    );
    // The list shows every pid, so check the DETAIL/LIVE LOG line specifically.
    let detail_row = screen
        .chars()
        .collect::<Vec<_>>()
        .chunks(120)
        .map(|c| c.iter().collect::<String>())
        .find(|r| r.contains("LIVE LOG"))
        .expect("DETAIL renders a LIVE LOG line");
    assert!(
        detail_row.contains(&format!("pid {pid_b}")),
        "DETAIL must report the pid of the selected row: {detail_row}"
    );
    assert!(
        !detail_row.contains(&format!("pid {pid_a}")),
        "DETAIL still points at the previous row: {detail_row}"
    );

    // Going back works the same way, and an idle project row keeps the last stream.
    app.selected = row_a;
    app.tick();
    assert_eq!(app.current_log_id().as_deref(), Some(id_a.as_str()));
    if let Some(idle_row) = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: None, .. }))
    {
        app.selected = idle_row;
        app.tick();
        assert_eq!(
            app.current_log_id().as_deref(),
            Some(id_a.as_str()),
            "an idle project row keeps the last stream instead of blanking the pane"
        );
    }

    let _ = app.runner.stop(&id_a);
    let _ = app.runner.stop(&id_b);
    for dir in ["svc-a", "svc-b"] {
        let _ = std::fs::remove_dir_all(
            std::env::temp_dir().join(format!("tspb-svc-{}-{dir}", std::process::id())),
        );
    }
}

/// `Child::try_wait` keeps returning `Some` after the child is reaped, so a
/// naive `poll` loop appended "[process exited]" on every tick and flooded the
/// ring buffer. The exit must be recorded once, no matter how often we poll.
#[cfg(windows)]
#[test]
fn exit_status_is_logged_exactly_once() {
    let tmp = std::env::temp_dir().join(format!("tspb-exit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join("mvn.cmd"),
        "@echo off\r\necho BOOT_FAILED\r\nexit /b 1\r\n",
    )
    .unwrap();
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: bin.join("java.exe"),
        origin: Origin::Env,
    };
    let mvn = Maven {
        name: "fake-maven".into(),
        home: tmp.clone(),
        version: "3".into(),
        executable: bin.join("mvn.cmd"),
        origin: Origin::Env,
        wrapper: false,
    };
    let project = Project {
        name: "breaking-app".into(),
        path: tmp.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: None,
        java_version: None,
        idea_jdk_name: None,
        launch_configs: vec![launch_config("auto", "auto")],
        origin: Origin::Project,
    };
    let mut runner = Runner::new(100);
    let id = runner
        .launch(
            &project,
            &project.launch_configs[0],
            &jdk,
            Some(&mvn),
            &Config::default(),
        )
        .unwrap();

    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        runner.poll();
    }
    // Simulate the UI keeping on ticking long after the process is gone.
    for _ in 0..30 {
        runner.poll();
    }

    let logs = runner.logs_for(&id);
    let exits = logs
        .iter()
        .filter(|l| l.contains("[process exited"))
        .count();
    assert_eq!(exits, 1, "exit reported once, got {exits}: {logs:?}");
    assert!(logs.iter().any(|l| l.contains("BOOT_FAILED")));
    assert_eq!(runner.managed[&id].state, RunState::Failed);
    // Sweeping the dead entry must not report a taskkill failure.
    assert!(
        runner.stop(&id).is_ok(),
        "stopping an already exited process is a no-op, not an error"
    );
    assert!(!runner.managed.contains_key(&id));
    let _ = std::fs::remove_dir_all(&tmp);
}

/// Two behaviours that pull in opposite directions: a live stream must keep the
/// cursor on the tail, while a yank must not move the viewport at all.
#[cfg(windows)]
#[test]
fn follow_tails_new_lines_but_copying_freezes_the_view() {
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(200);
    // TAIL_ONE immediately, TAIL_TWO after ~2s, then stay alive.
    let script = "@echo off\r\necho TAIL_ONE\r\nping -n 3 127.0.0.1 >nul\r\necho TAIL_TWO\r\nping -n 30 127.0.0.1 >nul\r\n";
    let (project, id) = fake_service_script("svc-tail", script, &jdk, &mut runner);
    let tmp = project.path.clone();
    wait_for_line(&mut runner, &id, "TAIL_ONE");

    let mut app = test_app();
    app.inv.projects = vec![project];
    app.runner = runner;
    app.rebuild_rows();
    app.selected = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .expect("a running row for the fake service");
    app.tick();
    assert_eq!(app.current_log_id().as_deref(), Some(id.as_str()));

    // Focusing the log pane keeps following the tail and parks the cursor on it.
    app.handle(Action::SwitchPane);
    assert_eq!(app.focus, Focus::Log);
    assert!(app.log_follow, "opening LOG keeps tailing");
    assert_eq!(app.log_cursor, app.runner.log_len(&id).saturating_sub(1));

    // Scroll up one line (freezes the view), then yank: nothing may move.
    app.handle(Action::Move(-1));
    assert!(!app.log_follow);
    let (cursor, scroll) = (app.log_cursor, app.log_scroll);
    app.handle(Action::CopyLine);
    assert_eq!(app.log_cursor, cursor, "yanking must not move the cursor");
    assert_eq!(app.log_scroll, scroll, "yanking must not scroll the pane");
    assert!(!app.log_follow, "yanking must not re-arm follow");

    // A line arriving while frozen must not drag the viewport to the bottom.
    let mut arrived = false;
    for _ in 0..80 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        app.last_proc_refresh = std::time::Instant::now();
        app.tick();
        if app
            .runner
            .logs_for(&id)
            .iter()
            .any(|l| l.contains("TAIL_TWO"))
        {
            arrived = true;
            break;
        }
    }
    assert!(arrived, "the shim should emit TAIL_TWO");
    assert_eq!(
        app.log_cursor, cursor,
        "new lines must not move a frozen view"
    );
    assert_eq!(app.log_scroll, scroll);

    // End returns to the tail and re-arms follow.
    app.handle(Action::End);
    assert!(app.log_follow);
    assert_eq!(app.log_cursor, app.runner.log_len(&id).saturating_sub(1));

    // While following, every tick pulls the cursor back onto the last line, so
    // a burst of output never leaves the status bar / `y` on a stale line.
    app.log_cursor = 0;
    app.tick();
    assert_eq!(
        app.log_cursor,
        app.runner.log_len(&id).saturating_sub(1),
        "follow mode keeps the cursor on the tail"
    );

    let _ = app.runner.stop(&id);
    let _ = std::fs::remove_dir_all(&tmp);
}

/// The buffer keeps the app's escape sequences; the pane turns SGR into styles.
/// Spring Boot writes "\u{1b}[34mINFO \u{1b}[0;39m" when colour is forced on.
#[test]
fn ansi_colours_become_spans_instead_of_literal_text() {
    use ratatui::style::Color;

    let spans = crate::ui::log_spans("\u{1b}[34mINFO \u{1b}[0;39m booted in 1.2 seconds");
    let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(text, "INFO  booted in 1.2 seconds");
    assert!(
        !text.contains('['),
        "escape parameters must never be rendered: {text:?}"
    );
    assert!(
        spans.iter().any(|s| s.style.fg == Some(Color::Blue)),
        "the app's own colour is kept: {spans:?}"
    );

    // Bold / reset round-trip, and a line without codes keeps keyword colouring.
    let bold = crate::ui::log_spans("\u{1b}[1mBUILD SUCCESS\u{1b}[0m");
    assert!(bold.iter().any(|s| {
        s.style
            .add_modifier
            .contains(ratatui::style::Modifier::BOLD)
    }));
    let plain = crate::ui::log_spans("caused by: error opening socket");
    assert_eq!(plain.len(), 1);
    assert_eq!(plain[0].style.fg, Some(Color::Red));
}

/// Plain-text sinks (clipboard, --launch) must not carry escape codes at all.
#[test]
fn plain_text_flattens_sgr_and_drops_other_escapes() {
    use crate::runner::plain_text;

    let nacos = "\u{1b}[34mINFO \u{1b}[0;39m \u{1b}[36mc.a.cloud.nacos.registry.NacosServiceRegistry:75\u{1b}[0;39m - nacos registry, DEFAULT_GROUP synergy-file 192.168.10.210:7010 register finished";
    assert_eq!(
        plain_text(nacos),
        "INFO  c.a.cloud.nacos.registry.NacosServiceRegistry:75 - nacos registry, DEFAULT_GROUP synergy-file 192.168.10.210:7010 register finished"
    );

    assert_eq!(plain_text("\u{1b}]0;window title\u{7}payload"), "payload");
    assert_eq!(plain_text("\u{1b}[2Kcleared"), "cleared");
    assert_eq!(plain_text("\u{1b}"), "");
    assert_eq!(plain_text("no escapes here"), "no escapes here");
    // A literal "[34m" that was never an escape sequence is text, not a code.
    assert_eq!(plain_text("list[0] = [34m"), "list[0] = [34m");
}

/// End to end: real pipe -> ring buffer -> rendered pane -> clipboard.
#[cfg(windows)]
#[test]
fn colourised_output_renders_as_style_and_yanks_as_plain_text() {
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(100);
    let script =
        "@echo off\r\necho \u{1b}[31mERROR \u{1b}[0;39m boom\r\nping -n 30 127.0.0.1 >nul\r\n";
    let (project, id) = fake_service_script("svc-ansi", script, &jdk, &mut runner);
    let tmp = project.path.clone();
    wait_for_line(&mut runner, &id, "boom");

    let mut app = test_app();
    app.inv.projects = vec![project];
    app.runner = runner;
    app.rebuild_rows();
    app.selected = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .expect("a running row for the shim");
    app.tick();

    // The raw stream stays raw so the pane can style it.
    let raw = app.runner.logs_for(&id);
    assert!(
        raw.iter().any(|l| l.contains('\u{1b}')),
        "the buffer keeps the escape bytes: {raw:?}"
    );

    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(screen.contains("ERROR"), "the message is visible");
    assert!(
        !screen.contains("[31m") && !screen.contains("[0;39m"),
        "the pane never shows escape parameters"
    );

    // Yanking the line drops the styling instead of copying it.
    app.handle(Action::SwitchPane);
    app.handle(Action::CopyLine);
    let yanked = app.clipboard.clone().expect("yanked to the clipboard");
    assert!(!yanked.contains('\u{1b}'), "clipboard is plain: {yanked:?}");
    assert!(yanked.contains("ERROR  boom"), "text survives: {yanked:?}");

    let _ = app.runner.stop(&id);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn zoom_toggles_full_screen_and_tab_switches_zoomed_pane() {
    let mut app = test_app();
    app.handle(Action::SwitchPane); // jump into LOG
    assert_eq!(app.focus, Focus::Log);
    app.handle(Action::Zoom);
    assert!(app.zoom);

    // Tab switches the zoomed view directly to Services.
    app.handle(Action::SwitchPane);
    assert_eq!(app.focus, Focus::Services);
    assert!(app.zoom);

    app.handle(Action::Zoom);
    assert!(!app.zoom, "z toggles back to dual-pane layout");
}

#[test]
fn zoomed_rendering_hides_the_other_pane() {
    let mut app = test_app();
    app.handle(Action::SwitchPane);
    app.handle(Action::Zoom);

    let mut terminal = Terminal::new(TestBackend::new(110, 28)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(
        screen.contains("ZOOM"),
        "the header flags the full-screen mode"
    );
    assert!(
        screen.contains("LIVE LOG"),
        "the zoomed pane is the one drawn"
    );
    assert!(
        !screen.contains(" SERVICES ("),
        "the Services pane must be hidden while LIVE LOG is zoomed"
    );
}

#[test]
fn bare_z_reaches_the_app_and_toggles_zoom() {
    assert_eq!(
        event::translate(key(KeyCode::Char('z'), KeyModifiers::NONE), false),
        Action::Zoom
    );
    let mut app = test_app();
    app.handle(Action::Zoom);
    assert!(app.zoom);
    assert_eq!(app.focus, Focus::Services);
    app.handle(Action::Zoom);
    assert!(!app.zoom);
}

#[test]
fn strip_comments_handles_lines_blocks_and_quotes() {
    use crate::scan::project::strip_comments;
    assert_eq!(strip_comments("// hello\nworld"), "\nworld");
    assert_eq!(strip_comments("/* block */hello"), " hello");
    assert_eq!(
        strip_comments("String url = \"http://localhost\";"),
        "String url = \"http://localhost\";"
    );
    assert!(!strip_comments("// @SpringBootApplication\n").contains("@SpringBootApplication"));
    assert!(
        !strip_comments("/*\n * @SpringBootApplication\n */").contains("@SpringBootApplication")
    );
}

#[test]
fn commented_out_spring_boot_application_is_not_launchable() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-commented-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let app = tmp.join("sub-module");
    fs::create_dir_all(app.join("src/main/java/demo")).unwrap();
    fs::write(
        app.join("pom.xml"),
        "<project><groupId>org.example</groupId></project>",
    )
    .unwrap();
    fs::write(
        app.join("src/main/java/demo/CommentedApplication.java"),
        "//package demo;\n//@SpringBootApplication\n//public class CommentedApplication {}\n",
    )
    .unwrap();

    let cfg = Config {
        scan_roots: vec![tmp.clone()],
        max_depth: 3,
        strict_roots: true,
        ..Default::default()
    };
    let found = crate::scan::project::scan(&cfg, &[], &crate::progress::Reporter::silent());
    assert!(
        found.is_empty(),
        "commented-out application must not be discovered"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(windows)]
#[test]
fn managed_app_deduplicates_scanned_java_process_and_inherits_ports() {
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(200);
    let script = "@echo off\r\necho Started DemoApplication in 1.23 seconds\r\nping -n 30 127.0.0.1 >nul\r\n";
    let (project, id) = fake_service_script("svc-dedup", script, &jdk, &mut runner);
    let tmp = project.path.clone();
    wait_for_line(&mut runner, &id, "Started DemoApplication");
    runner.poll();

    let mut app = test_app();
    let proj_path = project.path.clone();
    app.inv.projects.push(project);
    app.runner = runner;
    // Add a simulated unmanaged system Java process matching this project
    app.inv.running = vec![RunningApp {
        pid: 99999,
        ancestor_pids: vec![],
        main_class: "com.example.DemoApplication".into(),
        name: "DemoApplication".into(),
        jdk_home: None,
        work_dir: Some(proj_path),
        ports: vec![8080],
        memory_mb: Some(192),
        cmdline: "java com.example.DemoApplication".into(),
        managed: false,
        origin: Origin::System,
    }];
    app.rebuild_rows();

    // Verify there is ONLY ONE running row (the managed one, with port 8080 attached)
    let running_rows: Vec<_> = app
        .rows
        .iter()
        .filter(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .collect();
    assert_eq!(
        running_rows.len(),
        1,
        "scanned Java process must be deduplicated when managed: {running_rows:?}"
    );
    assert!(
        running_rows[0].ports.contains(&8080),
        "managed row should carry detected ports: {:?}",
        running_rows[0].ports
    );

    let _ = app.stop_managed(&id);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn unmanaged_running_app_discovers_log_file_and_streams_it() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-unmanaged-log-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let app_dir = tmp.join("server-module").join("demo-app-start");
    let logs_dir = tmp.join("server-module").join("logs");
    fs::create_dir_all(app_dir.join("src/main/resources")).unwrap();
    fs::create_dir_all(&logs_dir).unwrap();

    let logback = r#"<?xml version="1.0" encoding="UTF-8"?>
<configuration>
    <property name="LOG_HOME" value="../logs" />
    <appender name="FILE" class="ch.qos.logback.core.rolling.RollingFileAppender">
        <rollingPolicy class="ch.qos.logback.core.rolling.SizeAndTimeBasedRollingPolicy">
            <FileNamePattern>${LOG_HOME}/demo-app-%d{yyyy-MM-dd}.%i.log</FileNamePattern>
        </rollingPolicy>
    </appender>
</configuration>
"#;
    fs::write(
        app_dir.join("src/main/resources/logback-spring.xml"),
        logback,
    )
    .unwrap();
    let log_file = logs_dir.join("demo-app-2026-11-23.0.log");
    fs::write(
        &log_file,
        "Line 1: 2026-11-23 INFO Bootstrapping\nLine 2: 2026-11-23 INFO Started DemoAppApplication in 2.34s\n",
    )
    .unwrap();

    let project = Project {
        name: "demo-app-start".into(),
        path: app_dir.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.DemoAppApplication".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![],
        origin: Origin::Project,
    };

    let mut app = test_app();
    app.inv.projects.clear();
    app.inv.running.clear();
    app.cfg.scan_roots = vec![tmp.clone()];
    app.inv.projects.push(project);
    app.inv.running.push(RunningApp {
        pid: 12345,
        ancestor_pids: vec![],
        main_class: "com.example.DemoAppApplication".into(),
        name: "DemoAppApplication".into(),
        jdk_home: None,
        work_dir: Some(app_dir),
        ports: vec![8080],
        memory_mb: None,
        cmdline: "java com.example.DemoAppApplication".into(),
        managed: false,
        origin: Origin::System,
    });
    app.rebuild_rows();

    // Select the running unmanaged app row
    let running_idx = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(12345),
                    ..
                }
            )
        })
        .expect("must have running row for pid 12345");
    app.selected = running_idx;

    let log_id = app
        .current_log_id()
        .expect("must find log stream for unmanaged app");
    assert!(
        log_id.starts_with("file://"),
        "must be file log stream: {log_id}"
    );
    assert!(
        log_id.contains("demo-app-2026-11-23.0.log"),
        "must point to demo-app log file: {log_id}"
    );

    let logs = app.logs_for(&log_id);
    assert_eq!(logs.len(), 2);
    assert!(logs[1].contains("Started DemoAppApplication"));

    // Tick should update file_logs and keep following
    app.tick();
    assert_eq!(app.log_len_of(&log_id), 2);

    // When the external running process exits / is stopped, the stale file log must clear.
    app.inv.running.clear();
    app.rebuild_rows();
    app.tick();
    assert!(
        app.current_log_id().is_none(),
        "stopped external app must not leave stale file log on screen"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn read_file_tail_reads_tail_within_limit() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-tail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let file = tmp.join("test.log");

    let content = (0..50)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&file, content).unwrap();

    let tail = crate::scan::project::read_file_tail(&file, 10).unwrap();
    assert_eq!(tail.len(), 10);
    assert_eq!(tail[0], "line 40");
    assert_eq!(tail[9], "line 49");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn idea_module_binding_disambiguates_duplicate_main_classes() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-idea-mod-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_a = tmp.join("mod-process").join("mod-process-start");
    let mod_b = tmp.join("server-cloud").join("mod-process-cloud-start");
    for m in [&mod_a, &mod_b] {
        fs::create_dir_all(m.join("src/main/java/org/demo")).unwrap();
        fs::write(
            m.join("pom.xml"),
            "<project><build><plugins><plugin>\
             <groupId>org.springframework.boot</groupId>\
             <artifactId>spring-boot-maven-plugin</artifactId></plugin></plugins></build></project>",
        )
        .unwrap();
        fs::write(
            m.join("src/main/java/org/demo/ProcessCloudApplication.java"),
            "package org.demo;\n@SpringBootApplication\npublic class ProcessCloudApplication {}\n",
        )
        .unwrap();
    }
    fs::create_dir_all(tmp.join(".idea")).unwrap();
    // Commented java.version in root pom must be ignored in favour of 17.
    fs::write(
        tmp.join("pom.xml"),
        "<project><artifactId>parent</artifactId><packaging>pom</packaging>\
         <!-- <java.version>1.8</java.version> -->\
         <properties><java.version>17</java.version></properties></project>",
    )
    .unwrap();
    fs::write(
        tmp.join(".idea/workspace.xml"),
        r#"<?xml version="1.0"?><project><component name="RunManager">
  <configuration name="ProcessCloudApplication" type="Application" temporary="true">
    <option name="ALTERNATIVE_JRE_PATH" value="graalvm-17" />
    <option name="ALTERNATIVE_JRE_PATH_ENABLED" value="true" />
    <option name="MAIN_CLASS_NAME" value="org.demo.ProcessCloudApplication" />
    <module name="mod-process-cloud-start" />
  </configuration>
  <configuration name="MavenCleanInstall" type="MavenRunConfiguration">
    <option name="goals" value="clean install" />
  </configuration>
  <!-- spring-boot:run in comment elsewhere must not make MavenCleanInstall a boot cfg -->
</component></project>"#,
    )
    .unwrap();

    let cfg = Config {
        scan_roots: vec![tmp.clone()],
        max_depth: 4,
        strict_roots: true,
        ..Default::default()
    };
    let projects = crate::scan::project::scan(&cfg, &[], &crate::progress::Reporter::silent());
    let a = projects
        .iter()
        .find(|p| p.name == "mod-process-start")
        .unwrap();
    let b = projects
        .iter()
        .find(|p| p.name == "mod-process-cloud-start")
        .unwrap();

    assert_eq!(a.java_version, Some(17), "commented java.version ignored");
    assert!(
        !a.launch_configs
            .iter()
            .any(|c| c.name == "ProcessCloudApplication"),
        "IDEA config bound to mod-process-cloud-start must not leak to mod-process-start: {:?}",
        a.launch_configs
    );
    assert!(
        !b.launch_configs
            .iter()
            .any(|c| c.name == "MavenCleanInstall"),
        "unrelated MavenRunConfiguration must not be treated as spring-boot:run"
    );
    let idea_cfg = b
        .launch_configs
        .iter()
        .find(|c| c.name == "ProcessCloudApplication")
        .expect("IDEA config bound to mod-process-cloud-start");
    assert_eq!(idea_cfg.jre_name.as_deref(), Some("graalvm-17"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn find_log_file_does_not_cross_contaminate_shared_logs_dir() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-shared-logs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let cloud = tmp.join("server-cloud");
    let logs = cloud.join("logs");
    let sys_dir = cloud.join("sys-cloud-start");
    let gw_dir = cloud.join("cloud-gateway");
    let file_dir = cloud.join("file-cloud-start");
    for d in [&sys_dir, &gw_dir, &file_dir] {
        fs::create_dir_all(d.join("src/main/resources")).unwrap();
    }
    fs::create_dir_all(&logs).unwrap();

    fs::write(
        sys_dir.join("src/main/resources/logback-spring.xml"),
        "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
         <appender name=\"FILE\"><rollingPolicy><FileNamePattern>${LOG_HOME}/jeecg-system-%d{yyyy-MM-dd}.%i.log</FileNamePattern></rollingPolicy></appender>\
         <appender name=\"HTML\"><file>${LOG_HOME}/error-log.html</file></appender></configuration>",
    )
    .unwrap();
    fs::write(
        sys_dir.join("src/main/resources/application.yml"),
        "spring:\n  application:\n    name: synergy-system\n",
    )
    .unwrap();
    fs::write(
        gw_dir.join("src/main/resources/logback-spring.xml"),
        "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
         <appender name=\"FILE\"><rollingPolicy><FileNamePattern>${LOG_HOME}/jeecg-gateway-%d{yyyy-MM-dd}.%i.log</FileNamePattern></rollingPolicy></appender></configuration>",
    )
    .unwrap();
    fs::write(
        gw_dir.join("src/main/resources/application.yml"),
        "spring:\n  application:\n    name: synergy-gateway\n",
    )
    .unwrap();
    fs::write(
        file_dir.join("src/main/resources/logback-spring.xml"),
        "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
         <appender name=\"FILE\"><rollingPolicy><FileNamePattern>${LOG_HOME}/jeecg-demo-%d{yyyy-MM-dd}.%i.log</FileNamePattern></rollingPolicy></appender></configuration>",
    )
    .unwrap();

    // Only system and demo logs exist in shared ../logs; gateway has none.
    fs::write(logs.join("jeecg-system-2026-11-24.0.log"), "system line\n").unwrap();
    fs::write(logs.join("jeecg-demo-2026-11-13.0.log"), "demo line\n").unwrap();

    let found_sys = crate::scan::project::find_log_file(
        Some(&sys_dir),
        Some("sys-cloud-start"),
        Some("org.jeecg.JeecgSystemCloudApplication"),
        Some("JeecgSystemCloudApplication"),
        None,
        None,
        std::slice::from_ref(&tmp),
    );
    assert!(
        found_sys
            .as_ref()
            .is_some_and(|p| p.ends_with("jeecg-system-2026-11-24.0.log")),
        "system must pick its own log: {found_sys:?}"
    );

    let found_file = crate::scan::project::find_log_file(
        Some(&file_dir),
        Some("file-cloud-start"),
        Some("org.jeecg.JeecgFileCloudApplication"),
        Some("JeecgFileCloudApplication"),
        None,
        None,
        std::slice::from_ref(&tmp),
    );
    assert!(
        found_file
            .as_ref()
            .is_some_and(|p| p.ends_with("jeecg-demo-2026-11-13.0.log")),
        "file service must pick its own log: {found_file:?}"
    );

    let found_gw = crate::scan::project::find_log_file(
        Some(&gw_dir),
        Some("cloud-gateway"),
        Some("org.jeecg.JeecgGatewayApplication"),
        Some("JeecgGatewayApplication"),
        None,
        None,
        std::slice::from_ref(&tmp),
    );
    assert!(
        found_gw.is_none(),
        "gateway with no log must not hijack sibling jeecg-system log: {found_gw:?}"
    );

    // Idle project row (pid = None) must not bind to an external log file.
    let mut app = test_app();
    app.inv.projects = vec![Project {
        name: "sys-cloud-start".into(),
        path: sys_dir.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("org.jeecg.JeecgSystemCloudApplication".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![],
        origin: Origin::Project,
    }];
    app.inv.running.clear();
    app.rebuild_rows();
    app.selected = 0;
    assert!(
        app.current_log_id().is_none(),
        "idle project row should not pretend to have a live log stream"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn spring_config_extracts_nested_yaml_and_properties_log_settings() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-cfg-log-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_yml = tmp.join("yml-svc");
    let mod_props = tmp.join("props-svc");
    let custom_logs = tmp.join("custom-logs");
    fs::create_dir_all(mod_yml.join("src/main/resources")).unwrap();
    fs::create_dir_all(mod_props.join("src/main/resources")).unwrap();
    fs::create_dir_all(&custom_logs).unwrap();

    fs::write(
        mod_yml.join("src/main/resources/application.yml"),
        format!(
            "spring:\n  application:\n    name: order-svc\nlogging:\n  file:\n    name: {}/order-out.log\n",
            custom_logs.to_string_lossy().replace('\\', "/")
        ),
    )
    .unwrap();
    fs::write(custom_logs.join("order-out.log"), "started\n").unwrap();

    let found_yml = crate::scan::project::find_log_file(
        Some(&mod_yml),
        Some("yml-svc"),
        None,
        None,
        None,
        None,
        &[],
    );
    assert!(
        found_yml
            .as_ref()
            .is_some_and(|p| p.ends_with("order-out.log")),
        "nested YAML logging.file.name must resolve: {found_yml:?}"
    );

    fs::write(
        mod_props.join("src/main/resources/application.properties"),
        format!(
            "spring.application.name=bill-svc\nlogging.file.path={}\n",
            custom_logs.to_string_lossy().replace('\\', "/")
        ),
    )
    .unwrap();
    fs::write(custom_logs.join("bill-svc.log"), "billing\n").unwrap();

    let found_props = crate::scan::project::find_log_file(
        Some(&mod_props),
        Some("props-svc"),
        None,
        None,
        None,
        None,
        &[],
    );
    assert!(
        found_props
            .as_ref()
            .is_some_and(|p| p.ends_with("bill-svc.log")),
        "application.properties spring.application.name + logging.file.path must resolve: {found_props:?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(windows)]
#[test]
fn tui_jdk_picker_overrides_pom_java_version_and_reports_actual_jdk() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-jdk-pin-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join("mvn.cmd"),
        "@echo off\r\necho JDK_USED=%JAVA_HOME%\r\nping -n 30 127.0.0.1 >nul\r\n",
    )
    .unwrap();

    let mut inv = fake_inventory();
    inv.jdks = vec![
        Jdk {
            name: "azul-17".into(),
            home: tmp.join("jdk17"),
            version: "17.0.9".into(),
            java: tmp.join("jdk17/bin/java.exe"),
            origin: Origin::Idea,
        },
        Jdk {
            name: "corretto-21".into(),
            home: tmp.join("jdk21"),
            version: "21.0.5".into(),
            java: tmp.join("jdk21/bin/java.exe"),
            origin: Origin::Idea,
        },
    ];
    inv.mavens = vec![Maven {
        name: "fake-mvn".into(),
        home: tmp.clone(),
        version: "3.9".into(),
        executable: bin.join("mvn.cmd"),
        origin: Origin::Env,
        wrapper: false,
    }];
    inv.projects = vec![Project {
        name: "svc17".into(),
        path: tmp.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.DemoApplication".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("DemoApplication", "IDEA run configuration")],
        origin: Origin::Project,
    }];

    let mut app = App::with_inventory(Config::default(), inv);
    assert_eq!(app.active_jdk, 0);
    // Explicitly switch to JDK 21 via Unified Config Drawer (`c`).
    app.handle(Action::ConfigOrClear);
    assert_eq!(app.mode, Mode::ConfigDrawer);
    app.handle(Action::Tab); // 1 config_file
    app.handle(Action::Tab); // 2 port
    app.handle(Action::Tab); // 3 jdk
    app.handle(Action::MoveHorizontal(1)); // JDK 0
    app.handle(Action::MoveHorizontal(1)); // JDK 1 (corretto-21)
    app.handle(Action::Enter);
    assert_eq!(app.active_jdk, 1);
    assert!(app.jdk_pinned);

    app.selected = 0;
    let id = app.launch_project(0).unwrap();
    wait_for_line(&mut app.runner, &id, "JDK_USED=");
    let logs = app.runner.logs_for(&id);
    assert!(
        logs.iter().any(|l| l.contains("jdk21")),
        "TUI JdkPicker choice must override pom java.version 17: {logs:?}"
    );
    assert!(
        app.message.contains("corretto-21"),
        "status message must report actual JDK used: {}",
        app.message
    );

    let _ = app.stop_managed(&id);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn process_scan_extracts_sb3_launcher_jar_and_strips_unc() {
    use crate::scan::process::extract_main_class;
    assert_eq!(
        extract_main_class(&[
            "java".into(),
            "-cp".into(),
            "app.jar".into(),
            "org.springframework.boot.loader.launch.JarLauncher".into(),
        ]),
        Some((
            "org.springframework.boot.loader.launch.JarLauncher".into(),
            Some("app".into())
        ))
    );
    assert_eq!(
        extract_main_class(&[
            "java".into(),
            "-Xmx512m".into(),
            "-jar".into(),
            "/opt/apps/synergy-gateway.jar".into(),
            "--server.port=9999".into(),
        ]),
        Some(("synergy-gateway".into(), Some("synergy-gateway".into())))
    );
    assert_eq!(
        extract_main_class(&[
            "java".into(),
            "-cp".into(),
            "classes".into(),
            "org.jeecg.JeecgSystemCloudApplication".into(),
            "server".into(),
        ]),
        Some(("org.jeecg.JeecgSystemCloudApplication".into(), None))
    );
    assert_eq!(
        crate::scan::strip_unc_prefix(std::path::Path::new(r"\\?\C:\Users\demo\.jdks\jdk17")),
        PathBuf::from(r"C:\Users\demo\.jdks\jdk17")
    );
}

#[test]
fn gradle_project_uses_gradlew_and_not_mvnw() {
    let project = Project {
        name: "gradle-svc".into(),
        path: PathBuf::from("/work/gradle-svc"),
        build: BuildTool::Gradle,
        has_wrapper: true,
        main_class: Some("com.example.App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("bootRun", "auto")],
        origin: Origin::Project,
    };
    let maven = Maven {
        name: "mvn".into(),
        home: PathBuf::from("/opt/mvn"),
        version: "3.9".into(),
        executable: PathBuf::from("/opt/mvn/bin/mvn"),
        origin: Origin::Env,
        wrapper: false,
    };
    let (program, args) = crate::runner::build_invocation(
        &project,
        &project.launch_configs[0],
        Some(&maven),
        &Config::default(),
    );
    let pname = program.file_name().unwrap().to_string_lossy();
    assert!(
        pname.starts_with("gradlew"),
        "gradle project must invoke gradlew, got {pname}"
    );
    assert!(args.iter().any(|a| a == "bootRun"));
}

#[test]
fn view_counts_cjk_wrapping_and_scrolled_mouse_click_stay_consistent() {
    let mut app = test_app();
    // Managed process + deduped running app should count once in Running.
    app.inv.running.push(RunningApp {
        pid: 5555,
        ancestor_pids: vec![],
        main_class: "org.other.OtherApp".into(),
        name: "OtherApp".into(),
        jdk_home: None,
        work_dir: None,
        ports: vec![],
        memory_mb: None,
        cmdline: "java org.other.OtherApp".into(),
        managed: false,
        origin: Origin::System,
    });
    app.rebuild_rows();
    let expected_running = app
        .rows
        .iter()
        .filter(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .count();
    assert_eq!(app.view_count(View::Running), expected_running);
    assert_eq!(app.view_count(View::Services), app.rows.len());

    // CJK characters occupy 2 terminal columns each.
    let cjk = "2026-11-24 INFO 任务【测试】创建通知已发送至执行人";
    assert!(
        crate::ui::visual_rows(cjk, 40) >= 2,
        "CJK double-width line must budget >=2 rows at width 40"
    );

    // Scrolled mouse click respects list_scroll_offset (+1 border, +1 column header).
    app.list_scroll_offset = 1;
    app.hitboxes.list = ratatui::layout::Rect::new(0, 0, 80, 10);
    app.handle(Action::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
        column: 5,
        row: 3, // y=2 is first row -> list_scroll_offset(1) + 1 = row 2
        modifiers: crossterm::event::KeyModifiers::NONE,
    }));
    if app.rows.len() > 2 {
        assert_eq!(app.selected, 2);
    }
}

#[cfg(windows)]
#[test]
fn descendant_process_dedups_even_when_sibling_modules_share_main_class() {
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(100);
    let (proj_b, id_b) = fake_service("mod-part-cloud-start", "PART_OK", &jdk, &mut runner);
    let mut proj_a = proj_b.clone();
    proj_a.name = "mod-part-start".into();
    proj_a.path = proj_b.path.with_file_name("mod-part-start");
    let shared_main = "org.jeecg.JeecgPartCloudApplication".to_string();
    proj_a.main_class = Some(shared_main.clone());
    let mut proj_b = proj_b;
    proj_b.main_class = Some(shared_main.clone());

    wait_for_line(&mut runner, &id_b, "PART_OK");
    let managed_pid = runner.managed[&id_b].pid;

    let mut app = test_app();
    // Alphabetically proj_a comes first and shares the exact same main_class with no IDEA config.
    app.inv.projects = vec![proj_a, proj_b.clone()];
    app.runner = runner;
    app.inv.running = vec![RunningApp {
        pid: 88888,
        ancestor_pids: vec![77777, managed_pid],
        main_class: shared_main,
        name: "JeecgPartCloudApplication".into(),
        jdk_home: None,
        work_dir: None,
        ports: vec![7020],
        memory_mb: None,
        cmdline: "java -cp @temp.argfile org.jeecg.JeecgPartCloudApplication".into(),
        managed: false,
        origin: Origin::System,
    }];
    app.rebuild_rows();

    let running_rows: Vec<_> = app
        .rows
        .iter()
        .filter(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .collect();
    assert_eq!(
        running_rows.len(),
        1,
        "child JVM spawned under managed pid must dedup regardless of duplicate main_class: {running_rows:?}"
    );
    assert!(running_rows[0].ports.contains(&7020));

    // Also verify argfile classpath module resolution for detached/external processes.
    let cp = r#""C:\\repo\\synergy-server-cloud\\synergy-process-cloud-start\\target\\classes;C:\\Users\\x\\.m2\\a.jar""#;
    assert_eq!(
        crate::scan::process::parse_module_dir_from_classpath(cp),
        Some(PathBuf::from(
            r"C:\repo\synergy-server-cloud\synergy-process-cloud-start"
        ))
    );

    let _ = app.stop_managed(&id_b);
    let _ = std::fs::remove_dir_all(&proj_b.path);
}

#[test]
fn switching_to_running_service_without_log_clears_previous_stream() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-switch-nolog-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_a = tmp.join("svc-a");
    let mod_b = tmp.join("svc-b");
    let logs = tmp.join("logs");
    fs::create_dir_all(mod_a.join("src/main/resources")).unwrap();
    fs::create_dir_all(mod_b.join("src/main/resources")).unwrap();
    fs::create_dir_all(&logs).unwrap();

    fs::write(
        mod_a.join("src/main/resources/logback-spring.xml"),
        "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
         <appender name=\"F\"><rollingPolicy><FileNamePattern>${LOG_HOME}/svc-a-%d.log</FileNamePattern></rollingPolicy></appender></configuration>",
    )
    .unwrap();
    fs::write(
        mod_b.join("src/main/resources/logback-spring.xml"),
        "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
         <appender name=\"F\"><rollingPolicy><FileNamePattern>${LOG_HOME}/svc-b-%d.log</FileNamePattern></rollingPolicy></appender></configuration>",
    )
    .unwrap();
    fs::write(logs.join("svc-a-2026-11-24.log"), "SVC_A_LINE\n").unwrap();

    let mut app = test_app();
    app.inv.projects = vec![
        Project {
            name: "svc-a".into(),
            path: mod_a.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("com.example.AppA".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![],
            origin: Origin::Project,
        },
        Project {
            name: "svc-b".into(),
            path: mod_b.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("com.example.AppB".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![],
            origin: Origin::Project,
        },
    ];
    app.cfg.scan_roots = vec![tmp.clone()];
    app.inv.running = vec![
        RunningApp {
            pid: 10001,
            ancestor_pids: vec![],
            main_class: "com.example.AppA".into(),
            name: "AppA".into(),
            jdk_home: None,
            work_dir: Some(mod_a),
            ports: vec![8001],
            memory_mb: None,
            cmdline: "java com.example.AppA".into(),
            managed: false,
            origin: Origin::System,
        },
        RunningApp {
            pid: 10002,
            ancestor_pids: vec![],
            main_class: "com.example.AppB".into(),
            name: "AppB".into(),
            jdk_home: None,
            work_dir: Some(mod_b),
            ports: vec![8002],
            memory_mb: None,
            cmdline: "java com.example.AppB".into(),
            managed: false,
            origin: Origin::System,
        },
    ];
    app.rebuild_rows();

    let row_a = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(10001),
                    ..
                }
            )
        })
        .unwrap();
    let row_b = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(10002),
                    ..
                }
            )
        })
        .unwrap();

    // Focus Services and land on AppA: stream points to svc-a log.
    app.focus = Focus::Services;
    app.selected = row_a;
    app.tick();
    assert!(
        app.current_log_id()
            .as_deref()
            .is_some_and(|s| s.contains("svc-a-2026-11-24.log"))
    );

    // Move to AppB via navigation: AppB has no log file, so AppA's log must NOT stick.
    let delta = row_b as i32 - row_a as i32;
    app.handle(Action::Move(delta));
    assert_eq!(app.selected, row_b);
    assert!(
        app.current_log_id().is_none(),
        "switching to a running app with no log must clear the prior app's log"
    );
    app.tick();
    assert!(app.current_log_id().is_none());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn shared_file_log_and_immediate_move_sync_are_reported() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-shared-flag-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_a = tmp.join("svc-process");
    let mod_b = tmp.join("svc-system");
    let logs = tmp.join("logs");
    fs::create_dir_all(mod_a.join("src/main/resources")).unwrap();
    fs::create_dir_all(mod_b.join("src/main/resources")).unwrap();
    fs::create_dir_all(&logs).unwrap();

    for m in [&mod_a, &mod_b] {
        fs::write(
            m.join("src/main/resources/logback-spring.xml"),
            "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
             <appender name=\"F\"><rollingPolicy><FileNamePattern>${LOG_HOME}/jeecg-system-%d.log</FileNamePattern></rollingPolicy></appender></configuration>",
        )
        .unwrap();
    }
    fs::write(
        logs.join("jeecg-system-2026-11-24.log"),
        "\
2026-11-24 18:44:56.443 [main] INFO  org.jeecg.SystemApp:53 - Starting SystemApp with PID 20002\n\
2026-11-24 18:44:59.693 [main] INFO  org.jeecg.ProcessApp:53 - Starting ProcessApp with PID 20001\n\
2026-11-24 18:59:14.024 [http-nio-7017-exec-6] INFO  FlowDefinitionServiceImpl - FLOWABLE_PROCESS_ONLY\n\
\tat com.example.Flow.run(Flow.java:10)\n\
2026-11-24 18:59:14.928 [http-nio-7001-exec-5] INFO  SysUserServiceImpl - SYSTEM_USER_ONLY\n\
2026-11-24 19:39:32.887 [nacos-grpc] INFO  naming - new ips(1) DEFAULT_GROUP@@svc-system port:7001\n",
    )
    .unwrap();

    let mut app = test_app();
    app.cfg.scan_roots = vec![tmp.clone()];
    app.inv.projects = vec![
        Project {
            name: "svc-process".into(),
            path: mod_a.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("org.jeecg.ProcessApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![],
            origin: Origin::Project,
        },
        Project {
            name: "svc-system".into(),
            path: mod_b.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("org.jeecg.SystemApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![],
            origin: Origin::Project,
        },
    ];
    app.inv.running = vec![
        RunningApp {
            pid: 20001,
            ancestor_pids: vec![],
            main_class: "org.jeecg.ProcessApp".into(),
            name: "ProcessApp".into(),
            jdk_home: None,
            work_dir: Some(mod_a),
            ports: vec![7017],
            memory_mb: None,
            cmdline: "java org.jeecg.ProcessApp".into(),
            managed: false,
            origin: Origin::System,
        },
        RunningApp {
            pid: 20002,
            ancestor_pids: vec![],
            main_class: "org.jeecg.SystemApp".into(),
            name: "SystemApp".into(),
            jdk_home: None,
            work_dir: Some(mod_b),
            ports: vec![7001],
            memory_mb: None,
            cmdline: "java org.jeecg.SystemApp".into(),
            managed: false,
            origin: Origin::System,
        },
    ];
    app.rebuild_rows();
    app.focus = Focus::Services;
    let row_proc = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(20001),
                    ..
                }
            )
        })
        .unwrap();
    let row_sys = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(20002),
                    ..
                }
            )
        })
        .unwrap();

    // Selecting ProcessApp (pid 20001, :7017) filters to process lines + stacktrace.
    app.selected = row_proc;
    app.tick();
    let id = app.current_log_id().expect("shared log file resolved");
    assert!(app.shared_log_counts(&id).is_some());
    let proc_logs = app.logs_for(&id);
    assert!(
        proc_logs
            .iter()
            .any(|l| l.contains("FLOWABLE_PROCESS_ONLY"))
    );
    assert!(proc_logs.iter().any(|l| l.contains("Flow.run")));
    assert!(!proc_logs.iter().any(|l| l.contains("SYSTEM_USER_ONLY")));

    // Freeze scroll on ProcessApp, then switch to SystemApp (pid 20002, :7001):
    // both log content AND shown_log_pid + log_follow must update immediately.
    app.log_follow = false;
    app.handle(Action::Move(row_sys as i32 - row_proc as i32));
    assert_eq!(app.shown_log_pid, Some(20002));
    assert!(app.log_follow);
    let sys_logs = app.logs_for(&id);
    assert!(sys_logs.iter().any(|l| l.contains("SYSTEM_USER_ONLY")));
    assert!(!sys_logs.iter().any(|l| l.contains("FLOWABLE_PROCESS_ONLY")));

    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    let screen: String = terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|c| c.symbol())
        .collect();
    assert!(
        screen.contains("shared"),
        "shared external log must be clearly flagged in DETAIL/LOG title"
    );
    assert!(screen.contains("SYSTEM_USER_ONLY"));
    assert!(!screen.contains("FLOWABLE_PROCESS_ONLY"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn parse_netstat_extracts_listening_ports_per_pid() {
    let sample = "\
  Proto  Local Address          Foreign Address        State           PID\n\
  TCP    0.0.0.0:7001           0.0.0.0:0              LISTENING       10724\n\
  TCP    0.0.0.0:7017           0.0.0.0:0              LISTENING       32632\n\
  TCP    [::]:8720              [::]:0                 侦听            32632\n\
  TCP    192.168.10.1:50000     10.0.0.3:3306          ESTABLISHED     10724\n";
    let parsed = crate::scan::process::parse_netstat_listening(sample);
    assert_eq!(parsed.get(&10724).map(Vec::as_slice), Some(&[7001][..]));
    assert_eq!(
        parsed.get(&32632).map(Vec::as_slice),
        Some(&[7017, 8720][..])
    );
}

#[test]
fn find_maven_reactor_resolves_nested_and_profile_modules() {
    use crate::scan::project::find_maven_reactor;
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-reactor-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);

    // 3-level JeecgBoot/Synergy-style layout: root pom declares `server-cloud` inside
    // an activeByDefault profile, and `server-cloud` declares `system-cloud-start`.
    let repo = tmp.join("synergy-boot");
    let biz = repo
        .join("synergy-module-system")
        .join("synergy-system-biz");
    let cloud = repo.join("synergy-server-cloud");
    let start = cloud.join("synergy-system-cloud-start");
    let standalone = tmp.join("standalone-app");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(&biz).unwrap();
    fs::create_dir_all(&start).unwrap();
    fs::create_dir_all(&standalone).unwrap();

    fs::write(
        repo.join("pom.xml"),
        r#"<project>
            <modules>
                <module>synergy-module-system</module>
            </modules>
            <profiles>
                <profile>
                    <id>dev</id>
                    <activation><activeByDefault>true</activeByDefault></activation>
                </profile>
                <profile>
                    <id>SpringCloud</id>
                    <activation><activeByDefault>true</activeByDefault></activation>
                    <modules>
                        <module>synergy-server-cloud</module>
                    </modules>
                </profile>
            </profiles>
        </project>"#,
    )
    .unwrap();
    fs::write(
        cloud.join("pom.xml"),
        r#"<project>
            <modules>
                <module>synergy-system-cloud-start</module>
            </modules>
        </project>"#,
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>synergy-system-cloud-start</artifactId></project>",
    )
    .unwrap();
    fs::write(
        standalone.join("pom.xml"),
        "<project><artifactId>standalone-app</artifactId></project>",
    )
    .unwrap();

    let reactor =
        find_maven_reactor(&start).expect("nested cloud start must find enclosing reactor");
    assert_eq!(
        fs::canonicalize(&reactor.root).unwrap(),
        fs::canonicalize(&repo).unwrap()
    );
    assert_eq!(
        reactor.module_rel,
        "synergy-server-cloud/synergy-system-cloud-start"
    );
    assert_eq!(
        reactor.required_profiles,
        vec![("SpringCloud".to_string(), true)]
    );

    assert!(
        find_maven_reactor(&standalone).is_none(),
        "standalone single-module project must not trigger a reactor pre-build"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn reactor_build_invocation_preserves_default_profiles_and_forwards_maven_flags() {
    use crate::runner::build_reactor_invocation;
    use crate::scan::project::MavenReactor;

    let reactor_default = MavenReactor {
        root: PathBuf::from("/work/synergy-boot"),
        module_rel: "synergy-server-cloud/synergy-system-cloud-start".into(),
        required_profiles: vec![("SpringCloud".into(), true)],
    };
    let mvn_bin = PathBuf::from("/opt/mvn/bin/mvn");

    // Without user -P, activeByDefault profiles must NOT be passed via -P
    // (otherwise Maven disables other activeByDefault profiles like `dev`).
    let cfg = Config {
        extra_args: vec![
            "-s".into(),
            "/custom/settings.xml".into(),
            "-o".into(),
            "-Dmaven.repo.local=/tmp/m2".into(),
            "-Dspring-boot.run.profiles=local".into(),
            "--unknown-boot-flag".into(),
        ],
        ..Config::default()
    };
    let (_, args) = build_reactor_invocation(&reactor_default, &mvn_bin, None, &cfg);
    assert_eq!(
        args,
        vec![
            "-B",
            "-pl",
            "synergy-server-cloud/synergy-system-cloud-start",
            "-am",
            "-DskipTests",
            "-Dspring-boot.repackage.skip=true",
            "-s",
            "/custom/settings.xml",
            "-o",
            "-Dmaven.repo.local=/tmp/m2",
            "install",
        ]
    );

    // When the user explicitly sets -P test, activeByDefault SpringCloud would be
    // deactivated by Maven unless appended to -P.
    let cfg_with_p = Config {
        extra_args: vec!["-P".into(), "test".into()],
        ..Config::default()
    };
    let (_, args_p) = build_reactor_invocation(&reactor_default, &mvn_bin, None, &cfg_with_p);
    assert!(args_p.windows(2).any(|w| w == ["-P", "test,SpringCloud"]));

    // A non-default required profile must always be activated via -P.
    let reactor_opt = MavenReactor {
        root: PathBuf::from("/work/synergy-boot"),
        module_rel: "cloud-start".into(),
        required_profiles: vec![("cloud".into(), false)],
    };
    let (_, args_opt) = build_reactor_invocation(&reactor_opt, &mvn_bin, None, &Config::default());
    assert!(args_opt.windows(2).any(|w| w == ["-P", "cloud"]));
}

fn write_fake_mvn(dir: &std::path::Path, name: &str, win_body: &str, unix_body: &str) -> Maven {
    let exe = if cfg!(windows) {
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, win_body).unwrap();
        p
    } else {
        let p = dir.join(name);
        std::fs::write(&p, unix_body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        p
    };
    Maven {
        name: "fake-mvn".into(),
        home: dir.to_path_buf(),
        version: "3.9.9".into(),
        executable: exe,
        origin: Origin::Project,
        wrapper: false,
    }
}

#[test]
fn runner_two_stage_reactor_launch_runs_build_then_app() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-twostage-ok-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("cloud").join("system-start");
    let bin = tmp.join("bin");
    fs::create_dir_all(&start).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>cloud/system-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>system-start</artifactId></project>",
    )
    .unwrap();

    // Step 1 prints "Started build in 0.1 seconds" (must NOT flip state to Running)
    // and exits 0; Step 2 prints "Started SystemApp in 1.2 seconds" and stays alive.
    let win = "@echo off\r\n\
        echo ARGS=%*\r\n\
        echo CWD=%CD%\r\n\
        echo %* | findstr /C:\"install\" >nul\r\n\
        if %ERRORLEVEL%==0 (\r\n\
            echo Started build in 0.1 seconds\r\n\
            echo PREBUILD_OK\r\n\
            exit /b 0\r\n\
        )\r\n\
        echo Started SystemApp in 1.2 seconds\r\n\
        ping -n 30 127.0.0.1 >nul\r\n";
    let unix = "#!/bin/sh\n\
        echo \"ARGS=$*\"\n\
        echo \"CWD=$(pwd)\"\n\
        case \"$*\" in\n\
          *install*)\n\
            echo \"Started build in 0.1 seconds\"\n\
            echo \"PREBUILD_OK\"\n\
            exit 0\n\
            ;;\n\
        esac\n\
        echo \"Started SystemApp in 1.2 seconds\"\n\
        sleep 30\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "system-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.SystemApp".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config::default();
    let mut runner = Runner::new(200);
    let id = runner
        .launch(&project, &project.launch_configs[0], &jdk, Some(&mvn), &cfg)
        .unwrap();
    let step1_pid = runner.managed[&id].pid;

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut saw_pid_update = false;
    while Instant::now() < deadline {
        let poll = runner.poll();
        if poll
            .pid_updates
            .iter()
            .any(|(old, new)| *old == step1_pid && *new != step1_pid)
        {
            saw_pid_update = true;
        }
        if runner.managed[&id].state == RunState::Running {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let logs = runner.logs_for(&id);
    assert_eq!(
        runner.managed[&id].state,
        RunState::Running,
        "logs: {logs:#?}"
    );
    assert!(
        saw_pid_update,
        "Step 1 -> Step 2 transition must report new PID; logs: {logs:#?}"
    );
    assert_ne!(runner.managed[&id].pid, step1_pid);
    assert!(
        logs.iter()
            .any(|l| l.contains("-pl cloud/system-start -am"))
    );
    assert!(logs.iter().any(|l| l.contains("PREBUILD_OK")));
    assert!(logs.iter().any(|l| l.contains("[pre-build succeeded]")));
    assert!(logs.iter().any(|l| l.contains("spring-boot:run")));
    assert!(
        logs.iter()
            .any(|l| l.contains("Started SystemApp in 1.2 seconds"))
    );

    runner.stop(&id).unwrap();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn runner_two_stage_stops_on_prebuild_failure() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-twostage-fail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("system-start");
    let bin = tmp.join("bin");
    fs::create_dir_all(&start).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>system-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>system-start</artifactId></project>",
    )
    .unwrap();

    let win = "@echo off\r\n\
        echo %* | findstr /C:\"install\" >nul\r\n\
        if %ERRORLEVEL%==0 (\r\n\
            echo [ERROR] compilation error in synergy-system-biz\r\n\
            exit /b 1\r\n\
        )\r\n\
        echo SHOULD_NEVER_RUN\r\n";
    let unix = "#!/bin/sh\n\
        case \"$*\" in\n\
          *install*)\n\
            echo \"[ERROR] compilation error in synergy-system-biz\"\n\
            exit 1\n\
            ;;\n\
        esac\n\
        echo \"SHOULD_NEVER_RUN\"\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-fail", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "system-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.SystemApp".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let mut runner = Runner::new(200);
    let id = runner
        .launch(
            &project,
            &project.launch_configs[0],
            &jdk,
            Some(&mvn),
            &Config::default(),
        )
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        runner.poll();
        if runner.managed[&id].state == RunState::Failed {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    assert_eq!(runner.managed[&id].state, RunState::Failed);
    let logs = runner.logs_for(&id);
    assert!(
        logs.iter()
            .any(|l| l.contains("compilation error in synergy-system-biz"))
    );
    assert!(logs.iter().any(|l| l.contains("[pre-build failed:")));
    assert!(!logs.iter().any(|l| l.contains("SHOULD_NEVER_RUN")));

    let _ = runner.stop(&id);
    let _ = fs::remove_dir_all(&tmp);
}
#[test]
fn runner_skips_prebuild_when_disabled_in_config() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-twostage-off-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("system-start");
    let bin = tmp.join("bin");
    fs::create_dir_all(&start).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>system-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>system-start</artifactId></project>",
    )
    .unwrap();

    let win = "@echo off\r\n\
        echo DIRECT_ARGS=%*\r\n\
        echo Started DirectApp in 0.5 seconds\r\n\
        ping -n 30 127.0.0.1 >nul\r\n";
    let unix = "#!/bin/sh\n\
        echo \"DIRECT_ARGS=$*\"\n\
        echo \"Started DirectApp in 0.5 seconds\"\n\
        sleep 30\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-direct", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "system-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.DirectApp".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config {
        build_reactor_deps: false,
        ..Config::default()
    };
    let mut runner = Runner::new(200);
    let id = runner
        .launch(&project, &project.launch_configs[0], &jdk, Some(&mvn), &cfg)
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        runner.poll();
        if runner.managed[&id].state == RunState::Running {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(runner.managed[&id].state, RunState::Running);
    let logs = runner.logs_for(&id);
    assert!(!logs.iter().any(|l| l.contains("[pre-build]")));
    assert!(
        logs.iter()
            .any(|l| l.contains("DIRECT_ARGS=spring-boot:run"))
    );

    runner.stop(&id).unwrap();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn idea_style_log_enter_blank_lines_and_right_click_clear_file_log() {
    use crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    use std::fs::{self, OpenOptions};
    use std::io::Write;

    let tmp = std::env::temp_dir().join(format!("tspb-idea-log-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_a = tmp.join("svc-a");
    let logs = tmp.join("logs");
    fs::create_dir_all(mod_a.join("src/main/resources")).unwrap();
    fs::create_dir_all(&logs).unwrap();

    fs::write(
        mod_a.join("src/main/resources/logback-spring.xml"),
        "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
         <appender name=\"F\"><rollingPolicy><FileNamePattern>${LOG_HOME}/svc-a-%d.log</FileNamePattern></rollingPolicy></appender></configuration>",
    )
    .unwrap();
    let log_file = logs.join("svc-a-2026-12-10.log");
    fs::write(&log_file, "LINE_ONE\nLINE_TWO\n").unwrap();

    let mut app = test_app();
    app.cfg.scan_roots = vec![tmp.clone()];
    app.inv.projects = vec![Project {
        name: "svc-a".into(),
        path: mod_a.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.AppA".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("auto", "auto")],
        origin: Origin::Project,
    }];
    app.inv.running = vec![RunningApp {
        pid: 31001,
        ancestor_pids: vec![],
        main_class: "com.example.AppA".into(),
        name: "AppA".into(),
        jdk_home: None,
        work_dir: Some(mod_a),
        ports: vec![8081],
        memory_mb: None,
        cmdline: "java com.example.AppA".into(),
        managed: false,
        origin: Origin::System,
    }];
    app.rebuild_rows();
    app.focus = Focus::Services;
    app.selected = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .unwrap();
    app.tick();

    let id = app.current_log_id().expect("file log resolved");
    assert_eq!(app.logs_for(&id), vec!["LINE_ONE", "LINE_TWO"]);

    // Focus LOG pane via Tab and press Enter 3 times to insert 3 blank separator lines.
    let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    app.handle(Action::SwitchPane);
    assert_eq!(app.focus, Focus::Log);
    for _ in 0..3 {
        app.handle(Action::Enter);
    }
    assert!(app.log_follow);
    assert_eq!(app.logs_for(&id), vec!["LINE_ONE", "LINE_TWO", "", "", ""]);
    assert_eq!(app.log_cursor, 4);

    // New log output arriving later must appear AFTER the 3 blank lines.
    {
        let mut f = OpenOptions::new().append(true).open(&log_file).unwrap();
        writeln!(f, "LINE_THREE").unwrap();
    }
    app.file_logs.get_mut(&id).unwrap().last_read =
        std::time::Instant::now() - std::time::Duration::from_secs(1);
    app.tick();
    assert_eq!(
        app.logs_for(&id),
        vec!["LINE_ONE", "LINE_TWO", "", "", "", "LINE_THREE"]
    );

    // Right-click inside the LOG pane opens the context menu; clicking Clear All clears it.
    let log_rect = app.hitboxes.log;
    app.handle(Action::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: log_rect.x + 4,
        row: log_rect.y + 2,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(app.mode, Mode::LogMenu);
    terminal.draw(|f| crate::ui::render(f, &mut app)).unwrap();
    let menu_rect = app.hitboxes.log_menu;
    assert!(menu_rect.width > 0 && menu_rect.height > 2);

    // First row inside the menu border is Clear All.
    app.handle(Action::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: menu_rect.x + 2,
        row: menu_rect.y + 1,
        modifiers: KeyModifiers::NONE,
    }));
    assert_eq!(app.mode, Mode::Normal);
    assert!(app.logs_for(&id).is_empty());

    // Subsequent poll must not resurrect cleared lines, only newly appended lines.
    app.file_logs.get_mut(&id).unwrap().last_read =
        std::time::Instant::now() - std::time::Duration::from_secs(1);
    app.tick();
    assert!(app.logs_for(&id).is_empty());

    {
        let mut f = OpenOptions::new().append(true).open(&log_file).unwrap();
        writeln!(f, "AFTER_CLEAR").unwrap();
    }
    app.file_logs.get_mut(&id).unwrap().last_read =
        std::time::Instant::now() - std::time::Duration::from_secs(1);
    app.tick();
    assert_eq!(app.logs_for(&id), vec!["AFTER_CLEAR"]);

    // Verify Ctrl+L, Shift+C, and lowercase `c` inside LOG clear directly.
    assert_eq!(
        event::translate(key(KeyCode::Char('l'), KeyModifiers::CONTROL), false),
        Action::ClearLog
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('C'), KeyModifiers::SHIFT), false),
        Action::ClearLog
    );
    assert_eq!(
        event::translate(key(KeyCode::Char('c'), KeyModifiers::NONE), false),
        Action::ConfigOrClear
    );
    app.handle(Action::ClearLog);
    assert!(app.logs_for(&id).is_empty());

    // Truncating/rotating the file recovers cleanly.
    fs::write(&log_file, "ROTATED_LINE\n").unwrap();
    app.file_logs.get_mut(&id).unwrap().last_read =
        std::time::Instant::now() - std::time::Duration::from_secs(1);
    app.tick();
    assert_eq!(app.logs_for(&id), vec!["ROTATED_LINE"]);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn idea_style_shared_file_log_clear_and_blank_lines_are_per_pid() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-idea-shared-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_a = tmp.join("svc-process");
    let mod_b = tmp.join("svc-system");
    let logs = tmp.join("logs");
    fs::create_dir_all(mod_a.join("src/main/resources")).unwrap();
    fs::create_dir_all(mod_b.join("src/main/resources")).unwrap();
    fs::create_dir_all(&logs).unwrap();

    for m in [&mod_a, &mod_b] {
        fs::write(
            m.join("src/main/resources/logback-spring.xml"),
            "<configuration><property name=\"LOG_HOME\" value=\"../logs\" />\
             <appender name=\"F\"><rollingPolicy><FileNamePattern>${LOG_HOME}/jeecg-system-%d.log</FileNamePattern></rollingPolicy></appender></configuration>",
        )
        .unwrap();
    }
    fs::write(
        logs.join("jeecg-system-2026-12-10.log"),
        "\
2026-12-10 10:00:00.000 [http-nio-7017-exec-1] INFO  ProcSvc - PROC_LINE\n\
2026-12-10 10:00:01.000 [http-nio-7001-exec-1] INFO  SysSvc - SYS_LINE\n",
    )
    .unwrap();

    let mut app = test_app();
    app.cfg.scan_roots = vec![tmp.clone()];
    app.inv.projects = vec![
        Project {
            name: "svc-process".into(),
            path: mod_a.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("org.jeecg.ProcessApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![],
            origin: Origin::Project,
        },
        Project {
            name: "svc-system".into(),
            path: mod_b.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("org.jeecg.SystemApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![],
            origin: Origin::Project,
        },
    ];
    app.inv.running = vec![
        RunningApp {
            pid: 20001,
            ancestor_pids: vec![],
            main_class: "org.jeecg.ProcessApp".into(),
            name: "ProcessApp".into(),
            jdk_home: None,
            work_dir: Some(mod_a),
            ports: vec![7017],
            memory_mb: None,
            cmdline: "java org.jeecg.ProcessApp".into(),
            managed: false,
            origin: Origin::System,
        },
        RunningApp {
            pid: 20002,
            ancestor_pids: vec![],
            main_class: "org.jeecg.SystemApp".into(),
            name: "SystemApp".into(),
            jdk_home: None,
            work_dir: Some(mod_b),
            ports: vec![7001],
            memory_mb: None,
            cmdline: "java org.jeecg.SystemApp".into(),
            managed: false,
            origin: Origin::System,
        },
    ];
    app.rebuild_rows();
    app.focus = Focus::Services;
    let row_proc = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(20001),
                    ..
                }
            )
        })
        .unwrap();
    let row_sys = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    pid: Some(20002),
                    ..
                }
            )
        })
        .unwrap();

    app.selected = row_proc;
    app.tick();
    let id = app.current_log_id().unwrap();
    app.handle(Action::SwitchPane);
    app.handle(Action::ConfigOrClear); // `c` in Log clears
    app.handle(Action::Enter);
    app.handle(Action::Enter);
    assert_eq!(app.logs_for(&id), vec!["", ""]);

    // Switching to SystemApp keeps its own lines intact.
    app.handle(Action::Esc); // Log -> Services
    app.handle(Action::Move(row_sys as i32 - row_proc as i32));
    let sys_logs = app.logs_for(&id);
    assert_eq!(sys_logs.len(), 1);
    assert!(sys_logs[0].contains("SYS_LINE"));

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(windows)]
#[test]
fn managed_log_enter_blank_lines_scroll_to_end_follow_and_clear() {
    let (runner, id, tmp) = fake_log_runner("blank");
    let mut app = test_app();
    app.runner = runner;
    app.rebuild_rows();
    app.selected = 0;
    app.selected_log_id = Some(id.clone());

    app.handle(Action::SwitchPane); // Services -> Log
    let before = app.logs_for(&id).len();
    assert!(before >= 3);

    // Scroll up freezes follow; scrolling back down to the final line re-arms FOLLOW.
    app.handle(Action::Move(-1));
    assert!(!app.log_follow);
    app.handle(Action::Move(1));
    assert!(app.log_follow);

    // Enter inserts blank lines at the end without disturbing running state.
    app.handle(Action::Enter);
    app.handle(Action::Enter);
    let after_enter = app.logs_for(&id);
    assert_eq!(after_enter.len(), before + 2);
    assert_eq!(after_enter[before], "");
    assert_eq!(after_enter[before + 1], "");
    assert!(app.log_follow);

    // Clear removes all buffered lines.
    app.handle(Action::ClearLog);
    assert!(app.logs_for(&id).is_empty());
    assert_eq!(app.log_cursor, 0);
    assert!(app.log_follow);

    let _ = app.runner.stop(&id);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn parse_idea_misc_jdk_reads_project_root_manager() {
    let tmp = std::env::temp_dir().join(format!("tspb_misc_jdk_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    let idea = tmp.join(".idea");
    std::fs::create_dir_all(&idea).unwrap();

    let misc = idea.join("misc.xml");
    std::fs::write(
        &misc,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<project version="4">
  <component name="ProjectRootManager" version="2" languageLevel="JDK_17" project-jdk-name="liberica-17" project-jdk-type="JavaSDK" />
</project>"#,
    )
    .unwrap();
    assert_eq!(
        crate::scan::project::read_idea_jdk_name(&tmp).as_deref(),
        Some("liberica-17")
    );

    // Non-JavaSDK or empty name must be ignored.
    std::fs::write(
        &misc,
        r#"<project version="4"><component name="ProjectRootManager" project-jdk-name="Python 3.12" project-jdk-type="Python SDK" /></project>"#,
    )
    .unwrap();
    assert_eq!(crate::scan::project::read_idea_jdk_name(&tmp), None);

    std::fs::write(
        &misc,
        r#"<project version="4"><component name="ProjectRootManager" project-jdk-name="" project-jdk-type="JavaSDK" /></project>"#,
    )
    .unwrap();
    assert_eq!(crate::scan::project::read_idea_jdk_name(&tmp), None);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn resolve_jdk_priority_user_then_run_cfg_then_idea_misc_then_pom() {
    let jdks = vec![
        Jdk {
            name: "azul-17.0.20.1".into(),
            home: PathBuf::from("/jdks/azul-17"),
            version: "17.0.20.1".into(),
            java: PathBuf::from("/jdks/azul-17/bin/java"),
            origin: Origin::Idea,
        },
        Jdk {
            name: "graalvm-17 (17.0.12)".into(),
            home: PathBuf::from("/jdks/graalvm-17"),
            version: "17.0.12".into(),
            java: PathBuf::from("/jdks/graalvm-17/bin/java"),
            origin: Origin::Idea,
        },
        Jdk {
            name: "liberica-1.8 (1.8.0_513)".into(),
            home: PathBuf::from("/jdks/liberica-1.8"),
            version: "1.8.0_513".into(),
            java: PathBuf::from("/jdks/liberica-1.8/bin/java"),
            origin: Origin::Idea,
        },
        Jdk {
            name: "1.8 (1.8.0_482)".into(),
            home: PathBuf::from("/jdks/azul-1.8"),
            version: "1.8.0_482".into(),
            java: PathBuf::from("/jdks/azul-1.8/bin/java"),
            origin: Origin::Idea,
        },
        Jdk {
            name: "liberica-17 (17.0.21)".into(),
            home: PathBuf::from("/jdks/liberica-17"),
            version: "17.0.21.0.3".into(),
            java: PathBuf::from("/jdks/liberica-17/bin/java"),
            origin: Origin::Idea,
        },
        Jdk {
            name: "liberica-21 (21.0.13)".into(),
            home: PathBuf::from("/jdks/liberica-21"),
            version: "21.0.13.0.3".into(),
            java: PathBuf::from("/jdks/liberica-21/bin/java"),
            origin: Origin::Idea,
        },
    ];

    let mut cfg_plain = launch_config("JeecgFileCloudApplication", "IDEA run configuration");
    cfg_plain.jre_name = None;
    let mut cfg_alt = launch_config("JeecgSystemCloudApplication", "IDEA run configuration");
    cfg_alt.jre_name = Some("graalvm-17".into());

    let project_with_idea = Project {
        name: "synergy-file-cloud-start".into(),
        path: PathBuf::from("/repo/synergy-file-cloud-start"),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("org.jeecg.JeecgFileCloudApplication".into()),
        java_version: Some(17),
        idea_jdk_name: Some("liberica-17".into()),
        launch_configs: vec![cfg_plain.clone()],
        origin: Origin::Project,
    };
    let project_no_idea = Project {
        idea_jdk_name: None,
        ..project_with_idea.clone()
    };

    // 1. Without user pin, pick_default_tools selects .idea/misc.xml JDK (not alphabetically first azul-17).
    let inv = Inventory {
        jdks: jdks.clone(),
        mavens: vec![],
        projects: vec![project_with_idea.clone()],
        running: vec![],
    };
    let mut app = App::with_inventory(Config::default(), inv.clone());
    assert_eq!(app.inv.jdks[app.active_jdk].name, "liberica-17 (17.0.21)");
    // No run-config JRE -> uses .idea/misc.xml JDK over alphabetically first azul-17.
    assert_eq!(
        app.resolve_jdk(&project_with_idea, &cfg_plain).name,
        "liberica-17 (17.0.21)"
    );
    // Run-config ALTERNATIVE_JRE_PATH overrides .idea/misc.xml JDK.
    assert_eq!(
        app.resolve_jdk(&project_with_idea, &cfg_alt).name,
        "graalvm-17 (17.0.12)"
    );
    // Exact SDK base-name match beats substring match even when liberica-1.8 comes first.
    let mut cfg_18 = launch_config("LegacyApp", "IDEA run configuration");
    cfg_18.jre_name = Some("1.8".into());
    assert_eq!(
        app.resolve_jdk(&project_with_idea, &cfg_18).name,
        "1.8 (1.8.0_482)"
    );
    // Without .idea/misc.xml and without run-config JRE, falls back to pom java_version match.
    assert_eq!(
        app.resolve_jdk(&project_no_idea, &cfg_plain).name,
        "azul-17.0.20.1"
    );

    // 2. Explicit user config (preferred_jdk) overrides BOTH run-config JRE and .idea/misc.xml.
    let user_cfg = Config {
        preferred_jdk: Some("liberica-21".into()),
        ..Config::default()
    };
    let app_pinned = App::with_inventory(user_cfg, inv.clone());
    assert!(app_pinned.jdk_pinned);
    assert_eq!(
        app_pinned.resolve_jdk(&project_with_idea, &cfg_plain).name,
        "liberica-21 (21.0.13)"
    );
    assert_eq!(
        app_pinned.resolve_jdk(&project_with_idea, &cfg_alt).name,
        "liberica-21 (21.0.13)"
    );

    // 3. Manual TUI pick sets jdk_pinned and overrides IDEA config as well.
    app.active_jdk = 5;
    app.jdk_pinned = true;
    assert_eq!(
        app.resolve_jdk(&project_with_idea, &cfg_alt).name,
        "liberica-21 (21.0.13)"
    );
}

#[test]
fn log_search_level_filter_error_jump_and_file_export() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-log-power-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_dir = tmp.join("order-svc");
    let logs_dir = mod_dir.join("logs");
    fs::create_dir_all(&logs_dir).unwrap();
    let log_file = logs_dir.join("order-svc.log");
    fs::write(
        &log_file,
        "\
2026-12-24 10:00:01.000 INFO  OrderApp - Booting order-svc with Nacos\n\
2026-12-24 10:00:02.000 WARN  HikariPool - Slow DB connection pool init\n\
2026-12-24 10:00:03.000 ERROR OrderService - Failed to create order\n\
java.lang.IllegalStateException: inventory unavailable\n\
\tat com.example.OrderService.create(OrderService.java:88)\n\
\t... 14 common frames omitted\n\
2026-12-24 10:00:04.000 INFO  NacosWatch - Heartbeat OK\n\
2026-12-24 10:00:05.000 ERROR PaymentClient - Timeout calling nacos gateway\n",
    )
    .unwrap();

    let mut app = test_app();
    app.cfg.scan_roots = vec![tmp.clone()];
    app.inv.projects = vec![Project {
        name: "order-svc".into(),
        path: mod_dir.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.OrderApp".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("auto", "auto")],
        origin: Origin::Project,
    }];
    app.inv.running = vec![RunningApp {
        pid: 41001,
        ancestor_pids: vec![],
        main_class: "com.example.OrderApp".into(),
        name: "OrderApp".into(),
        jdk_home: None,
        work_dir: Some(mod_dir),
        ports: vec![8091],
        memory_mb: Some(184),
        cmdline: "java com.example.OrderApp".into(),
        managed: false,
        origin: Origin::System,
    }];
    app.rebuild_rows();
    app.selected = app
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .unwrap();
    app.tick();
    assert_eq!(app.total_running_memory_mb(), 184);
    assert_eq!(app.rows[app.selected].memory_mb, Some(184));

    // Focus LOG via Tab.
    app.handle(Action::SwitchPane);
    assert_eq!(app.focus, Focus::Log);
    let id = app.current_log_id().unwrap();
    assert_eq!(app.logs_for(&id).len(), 8);

    // `/` inside LOG opens LogSearch (not Services filter), highlights & navigates matches.
    app.handle(Action::Search);
    assert_eq!(app.mode, Mode::LogSearch);
    for ch in "nacos".chars() {
        app.handle(Action::Char(ch));
    }
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);
    assert_eq!(app.log_search_matches(), vec![0, 6, 7]);
    assert_eq!(app.log_cursor, 7, "typing jumps to latest match");

    app.handle(Action::SearchNext); // wraps around to 0
    assert_eq!(app.log_cursor, 0);
    app.handle(Action::SearchPrev); // wraps back to 7
    assert_eq!(app.log_cursor, 7);

    // Unicode-safe case-insensitive span highlighting never panics on CJK/Unicode.
    let highlighted = crate::ui::log_spans_highlighted("订单 Nacos 网关异常", "nacos");
    let joined: String = highlighted.iter().map(|s| s.content.as_ref()).collect();
    assert_eq!(joined, "订单 Nacos 网关异常");
    assert!(
        highlighted
            .iter()
            .any(|s| s.style.bg == Some(ratatui::style::Color::Yellow))
    );

    // Error jump `]` / `[` lands on ERROR / Exception headers.
    app.log_cursor = 0;
    app.handle(Action::NextError);
    assert_eq!(app.log_cursor, 2); // first ERROR
    app.handle(Action::NextError);
    assert_eq!(app.log_cursor, 3); // IllegalStateException line
    app.handle(Action::PrevError);
    assert_eq!(app.log_cursor, 2);

    // Level filter `L`: ALL -> WARN+ -> ERROR -> ALL, keeping multi-line stack traces intact!
    app.handle(Action::CycleLogLevel);
    assert_eq!(app.log_level_filter, LogLevelFilter::WarnPlus);
    let warn_lines = app.logs_for(&id);
    assert_eq!(
        warn_lines.len(),
        6,
        "WARN + 2 ERRORs + 3 stack lines: {warn_lines:#?}"
    );
    assert!(warn_lines.iter().any(|l| l.contains("Slow DB connection")));
    assert!(
        warn_lines
            .iter()
            .any(|l| l.contains("OrderService.java:88"))
    );

    app.handle(Action::CycleLogLevel);
    assert_eq!(app.log_level_filter, LogLevelFilter::ErrorOnly);
    let err_lines = app.logs_for(&id);
    assert_eq!(
        err_lines.len(),
        5,
        "2 ERRORs + 3 stack lines without WARN: {err_lines:#?}"
    );
    assert!(!err_lines.iter().any(|l| l.contains("Slow DB connection")));
    assert!(
        err_lines
            .iter()
            .any(|l| l.contains("common frames omitted"))
    );

    // Save Log `S` writes the filtered plain text to disk.
    app.handle(Action::SaveLog);
    assert!(
        app.message.starts_with("saved 5 lines to "),
        "unexpected save message: {}",
        app.message
    );
    let saved_path = PathBuf::from(app.message.trim_start_matches("saved 5 lines to "));
    assert!(saved_path.is_file());
    let saved_body = fs::read_to_string(&saved_path).unwrap();
    assert!(saved_body.contains("OrderService.java:88"));
    let _ = fs::remove_file(&saved_path);

    app.handle(Action::CycleLogLevel);
    assert_eq!(app.log_level_filter, LogLevelFilter::All);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn eco_mode_launch_overrides_profile_discovery_and_batch_marks() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-override-eco-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let res = tmp.join("demo-svc").join("src/main/resources");
    fs::create_dir_all(&res).unwrap();
    fs::write(res.join("application-dev.yml"), "server:\n  port: 8081\n").unwrap();
    fs::write(
        res.join("bootstrap-local.properties"),
        "spring.cloud.nacos.config.enabled=false\n",
    )
    .unwrap();
    fs::write(
        res.join("application.yml"),
        "spring:\n  config:\n    activate:\n      on-profile: staging\n",
    )
    .unwrap();
    fs::write(
        res.join("logback-spring.xml"),
        "<configuration><springProfile name=\"prod, cloud\"/></configuration>",
    )
    .unwrap();

    let profiles = crate::scan::project::discover_spring_profiles(&tmp.join("demo-svc"));
    assert_eq!(profiles, vec!["cloud", "dev", "local", "prod", "staging"]);

    let mut app = test_app();
    app.inv.projects[0].path = tmp.join("demo-svc");
    app.rebuild_rows();
    app.selected = app
        .rows
        .iter()
        .position(|r| {
            matches!(
                r.kind,
                RowKind::App {
                    project: Some(0),
                    ..
                }
            )
        })
        .unwrap();

    // Toggle Eco mode via Context Action Palette (`x` -> type "eco" -> Enter).
    assert!(!app.eco_mode);
    app.handle(Action::Palette);
    for ch in "eco".chars() {
        app.handle(Action::Char(ch));
    }
    app.handle(Action::Enter);
    assert!(app.eco_mode);

    // Open Unified Config Drawer with `c`, toggle discovered profile chip, set port 8095 & VM flag.
    app.handle(Action::ConfigOrClear);
    assert_eq!(app.mode, Mode::ConfigDrawer);
    app.handle(Action::MoveHorizontal(1)); // field 0: toggles "dev" chip (index 1 after "cloud")
    app.handle(Action::Tab); // field 1: config_file
    app.handle(Action::Tab); // field 2: Server Port
    for ch in "8095".chars() {
        app.handle(Action::Char(ch));
    }
    for _ in 0..6 {
        app.handle(Action::Tab); // field 8: VM Options
    }
    for ch in "-Dtenant=acme".chars() {
        app.handle(Action::Char(ch));
    }
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);

    let ov = app
        .overrides
        .get(&tmp.join("demo-svc"))
        .expect("override saved");
    assert_eq!(ov.profiles, "dev");
    assert_eq!(ov.port, Some(8095));
    assert_eq!(ov.vm_options, "-Dtenant=acme");

    // Verify Maven invocation includes Eco flags + Override profiles/port/vm.
    let built_mvn = crate::runner::build_invocation_with_options(
        &app.inv.projects[0],
        &app.inv.projects[0].launch_configs[1], // "auto" spring-boot:run
        None,
        &app.cfg,
        &crate::runner::LaunchOptions {
            override_cfg: Some(ov),
            eco_mode: app.eco_mode,
            force_build: false,
            skip_build: false,
        },
    );
    assert!(
        built_mvn
            .args
            .contains(&"-Dspring-boot.run.profiles=dev".to_string())
    );
    assert!(
        built_mvn
            .args
            .iter()
            .any(|a| a.starts_with("-Dspring-boot.run.jvmArguments=")
                && a.contains("-Dtenant=acme")
                && a.contains("-Xmx256m")
                && a.contains("-XX:TieredStopAtLevel=1"))
    );
    assert!(
        built_mvn
            .args
            .contains(&"-Dspring-boot.run.arguments=--server.port=8095".to_string())
    );

    // Verify Gradle invocation forwards profiles & port via `--args=` and JVM opts via env.
    let built_gradle = crate::runner::build_invocation_with_options(
        &app.inv.projects[1],
        &app.inv.projects[1].launch_configs[0],
        None,
        &app.cfg,
        &crate::runner::LaunchOptions {
            override_cfg: Some(ov),
            eco_mode: app.eco_mode,
            force_build: false,
            skip_build: false,
        },
    );
    assert!(
        built_gradle
            .args
            .contains(&"--args=--spring.profiles.active=dev --server.port=8095".to_string())
    );
    assert!(
        built_gradle
            .gradle_jvm_opts
            .as_deref()
            .is_some_and(|v| v.contains("-Xmx256m") && v.contains("-Dtenant=acme"))
    );

    // Space marks multiple services; Esc clears marks.
    app.handle(Action::ToggleMark);
    app.handle(Action::ToggleMark);
    assert_eq!(app.marked_projects.len(), 2);
    app.handle(Action::Esc);
    assert!(app.marked_projects.is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn idea_run_config_parses_envs_working_dir_and_additional_params() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-idea-envs-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let mod_dir = tmp.join("gateway-start");
    let custom_wd = tmp.join("custom-workdir");
    fs::create_dir_all(mod_dir.join("src/main/java/demo")).unwrap();
    fs::create_dir_all(&custom_wd).unwrap();
    fs::create_dir_all(tmp.join(".idea/runConfigurations")).unwrap();
    fs::write(
        mod_dir.join("pom.xml"),
        "<project><artifactId>gateway-start</artifactId><groupId>org.springframework.boot</groupId></project>",
    )
    .unwrap();
    fs::write(
        mod_dir.join("src/main/java/demo/GatewayApp.java"),
        "package demo;\n@SpringBootApplication\npublic class GatewayApp {}\n",
    )
    .unwrap();
    fs::write(
        tmp.join(".idea/runConfigurations/GatewayApp.xml"),
        r#"<component name="ProjectRunConfigurationManager">
  <configuration default="false" name="GatewayLocal" type="SpringBootApplicationConfigurationType">
    <module name="gateway-start" />
    <option name="SPRING_BOOT_MAIN_CLASS" value="demo.GatewayApp" />
    <option name="ACTIVE_PROFILES" value="local" />
    <option name="WORKING_DIRECTORY" value="$PROJECT_DIR$/custom-workdir" />
    <envs>
      <env name="NACOS_ADDR" value="127.0.0.1:8848" />
      <env name="NACOS_NAMESPACE" value="dev-ns" />
    </envs>
    <additionalParameters>
      <param>
        <option name="enabled" value="true" />
        <option name="name" value="server.port" />
        <option name="value" value="9000" />
      </param>
    </additionalParameters>
  </configuration>
</component>"#,
    )
    .unwrap();

    let cfg = Config {
        scan_roots: vec![tmp.clone()],
        max_depth: 3,
        strict_roots: true,
        ..Default::default()
    };
    let projects = crate::scan::project::scan(&cfg, &[], &crate::progress::Reporter::silent());
    let p = projects.iter().find(|p| p.name == "gateway-start").unwrap();
    let rc = p
        .launch_configs
        .iter()
        .find(|c| c.name == "GatewayLocal")
        .expect("GatewayLocal parsed");
    assert_eq!(rc.active_profiles, "local");
    assert_eq!(
        rc.envs,
        vec![
            ("NACOS_ADDR".into(), "127.0.0.1:8848".into()),
            ("NACOS_NAMESPACE".into(), "dev-ns".into()),
        ]
    );
    assert_eq!(
        fs::canonicalize(rc.module_dir.as_ref().unwrap()).unwrap(),
        fs::canonicalize(&custom_wd).unwrap()
    );
    assert!(rc.program_args.contains("--server.port=9000"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn smart_reactor_prebuild_skips_unchanged_tree_and_rebuilds_on_edit_or_force() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-smart-skip-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("app-start");
    let bin = tmp.join("bin");
    fs::create_dir_all(start.join("src/main/java")).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>app-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>app-start</artifactId></project>",
    )
    .unwrap();
    fs::write(
        start.join("src/main/java/App.java"),
        "public class App {}\n",
    )
    .unwrap();

    let win = "@echo off\r\n\
        echo %* | findstr /C:\"install\" >nul\r\n\
        if %ERRORLEVEL%==0 (\r\n\
            echo PREBUILD_RAN\r\n\
            exit /b 0\r\n\
        )\r\n\
        echo Started App in 0.2 seconds\r\n\
        exit /b 0\r\n";
    let unix = "#!/bin/sh\n\
        case \"$*\" in\n\
          *install*) echo \"PREBUILD_RAN\"; exit 0 ;;\n\
        esac\n\
        echo \"Started App in 0.2 seconds\"\n\
        exit 0\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-skip", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "app-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config::default();
    let mut runner = Runner::new(200);

    let run_to_exit = |runner: &mut Runner, force_build: bool| -> Vec<String> {
        let id = runner
            .launch_with_options(
                &project,
                &project.launch_configs[0],
                &jdk,
                Some(&mvn),
                &cfg,
                crate::runner::LaunchOptions {
                    override_cfg: None,
                    eco_mode: false,
                    force_build,
                    skip_build: false,
                },
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            runner.poll();
            if matches!(
                runner.managed[&id].state,
                RunState::Exited | RunState::Failed
            ) {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let logs = runner.logs_for(&id);
        let _ = runner.stop(&id);
        logs
    };

    // Wait briefly so initial file mtimes strictly precede build_started_at.
    std::thread::sleep(Duration::from_millis(50));

    // 1st launch: no stamp yet -> MUST run pre-build.
    let logs1 = run_to_exit(&mut runner, false);
    assert!(
        logs1.iter().any(|l| l.contains("PREBUILD_RAN")),
        "{logs1:#?}"
    );

    // 2nd launch with untouched sources -> MUST skip pre-build!
    let logs2 = run_to_exit(&mut runner, false);
    assert!(
        logs2.iter().any(|l| l.contains("[pre-build skipped]")),
        "expected smart skip on unchanged sources: {logs2:#?}"
    );
    assert!(!logs2.iter().any(|l| l.contains("PREBUILD_RAN")));

    // Force-build launch (`B`) -> MUST run pre-build even when sources are unchanged.
    let logs3 = run_to_exit(&mut runner, true);
    assert!(
        logs3.iter().any(|l| l.contains("PREBUILD_RAN")),
        "{logs3:#?}"
    );

    // Editing a source file -> MUST invalidate stamp and run pre-build automatically.
    std::thread::sleep(Duration::from_millis(50));
    fs::write(
        start.join("src/main/java/App.java"),
        "public class App { int v = 2; }\n",
    )
    .unwrap();
    let logs4 = run_to_exit(&mut runner, false);
    assert!(
        logs4.iter().any(|l| l.contains("PREBUILD_RAN")),
        "source edit must invalidate reactor stamp: {logs4:#?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn reactor_prebuild_detects_deep_packages_resources_out_package_and_deletions() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-deep-reactor-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("parent/app-start");
    let biz = root.join("parent/app-biz");
    let deep_java = biz.join("src/main/java/com/company/project/domain/service/impl/UserImpl.java");
    let out_pkg_java = biz.join("src/main/java/com/company/out/OutDto.java");
    let ftl_tpl = biz.join("src/main/resources/templates/mail.ftl");
    let bin = tmp.join("bin");

    fs::create_dir_all(start.join("src/main/java")).unwrap();
    fs::create_dir_all(deep_java.parent().unwrap()).unwrap();
    fs::create_dir_all(out_pkg_java.parent().unwrap()).unwrap();
    fs::create_dir_all(ftl_tpl.parent().unwrap()).unwrap();
    fs::create_dir_all(&bin).unwrap();

    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>parent</module></modules></project>",
    )
    .unwrap();
    fs::write(
        root.join("parent/pom.xml"),
        "<project><modules><module>app-biz</module><module>app-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        biz.join("pom.xml"),
        "<project><artifactId>app-biz</artifactId></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>app-start</artifactId></project>",
    )
    .unwrap();
    fs::write(deep_java.as_path(), "public class UserImpl {}\n").unwrap();
    fs::write(out_pkg_java.as_path(), "public class OutDto {}\n").unwrap();
    fs::write(ftl_tpl.as_path(), "<p>v1</p>\n").unwrap();

    let win = "@echo off\r\n\
        echo %* | findstr /C:\"install\" >nul\r\n\
        if %ERRORLEVEL%==0 (\r\n\
            echo PREBUILD_RAN\r\n\
            exit /b 0\r\n\
        )\r\n\
        echo Started App in 0.2 seconds\r\n\
        exit /b 0\r\n";
    let unix = "#!/bin/sh\n\
        case \"$*\" in\n\
          *install*) echo \"PREBUILD_RAN\"; exit 0 ;;\n\
        esac\n\
        echo \"Started App in 0.2 seconds\"\n\
        exit 0\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-deep", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "app-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config::default();
    let mut runner = Runner::new(200);

    let run_to_exit = |runner: &mut Runner| -> Vec<String> {
        let id = runner
            .launch_with_options(
                &project,
                &project.launch_configs[0],
                &jdk,
                Some(&mvn),
                &cfg,
                crate::runner::LaunchOptions::default(),
            )
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            runner.poll();
            if matches!(
                runner.managed[&id].state,
                RunState::Exited | RunState::Failed
            ) {
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let logs = runner.logs_for(&id);
        let _ = runner.stop(&id);
        logs
    };

    std::thread::sleep(Duration::from_millis(50));
    let logs1 = run_to_exit(&mut runner);
    assert!(logs1.iter().any(|l| l.contains("PREBUILD_RAN")));

    let logs2 = run_to_exit(&mut runner);
    assert!(logs2.iter().any(|l| l.contains("[pre-build skipped]")));

    // Edit file at depth 12 below reactor root.
    std::thread::sleep(Duration::from_millis(50));
    fs::write(&deep_java, "public class UserImpl { int v = 2; }\n").unwrap();
    let logs3 = run_to_exit(&mut runner);
    assert!(
        logs3.iter().any(|l| l.contains("PREBUILD_RAN")),
        "deep Java edit (>8 levels) must trigger pre-build: {logs3:#?}"
    );

    // Edit non-standard template resource extension under src/.
    std::thread::sleep(Duration::from_millis(50));
    fs::write(&ftl_tpl, "<p>v2</p>\n").unwrap();
    let logs4 = run_to_exit(&mut runner);
    assert!(
        logs4.iter().any(|l| l.contains("PREBUILD_RAN")),
        ".ftl template edit must trigger pre-build: {logs4:#?}"
    );

    // Edit Java file inside a package literally named `out`.
    std::thread::sleep(Duration::from_millis(50));
    fs::write(&out_pkg_java, "public class OutDto { String x; }\n").unwrap();
    let logs5 = run_to_exit(&mut runner);
    assert!(
        logs5.iter().any(|l| l.contains("PREBUILD_RAN")),
        "edit under src/.../out package must trigger pre-build: {logs5:#?}"
    );

    // Delete a resource file.
    fs::remove_file(&ftl_tpl).unwrap();
    let logs6 = run_to_exit(&mut runner);
    assert!(
        logs6.iter().any(|l| l.contains("PREBUILD_RAN")),
        "deleting a resource file must trigger pre-build: {logs6:#?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn reactor_prebuild_runs_when_idea_workdir_is_project_root() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-idea-wd-reactor-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("app-start");
    let bin = tmp.join("bin");
    fs::create_dir_all(start.join("src/main/java")).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>app-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>app-start</artifactId></project>",
    )
    .unwrap();

    let win = "@echo off\r\n\
        echo %* | findstr /C:\"install\" >nul\r\n\
        if %ERRORLEVEL%==0 (\r\n\
            echo PREBUILD_RAN\r\n\
            exit /b 0\r\n\
        )\r\n\
        echo Started App in 0.2 seconds\r\n\
        exit /b 0\r\n";
    let unix = "#!/bin/sh\n\
        case \"$*\" in\n\
          *install*) echo \"PREBUILD_RAN\"; exit 0 ;;\n\
        esac\n\
        echo \"Started App in 0.2 seconds\"\n\
        exit 0\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-wd", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let mut lc = launch_config("App", "IDEA run configuration");
    lc.module_dir = Some(root.clone());
    let project = Project {
        name: "app-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![lc],
        origin: Origin::Project,
    };
    let cfg = Config::default();
    let mut runner = Runner::new(200);
    let id = runner
        .launch_with_options(
            &project,
            &project.launch_configs[0],
            &jdk,
            Some(&mvn),
            &cfg,
            crate::runner::LaunchOptions::default(),
        )
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        runner.poll();
        if matches!(
            runner.managed[&id].state,
            RunState::Exited | RunState::Failed
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let logs = runner.logs_for(&id);
    let _ = runner.stop(&id);
    assert!(
        logs.iter().any(|l| l.contains("PREBUILD_RAN")),
        "reactor pre-build must run even when IDEA WORKING_DIRECTORY is $PROJECT_DIR$: {logs:#?}"
    );
    let expected_wd = format!("-Dspring-boot.run.workingDirectory={}", root.display());
    assert!(
        logs.iter().any(|l| l.contains(&expected_wd)),
        "expected {expected_wd} in launch command: {logs:#?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn detached_session_persists_log_file_and_reattaches_on_next_open() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-detach-reattach-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let bin = tmp.join("bin");
    fs::create_dir_all(&bin).unwrap();
    let manifest = tmp.join("sessions.toml");

    let win = "@echo off\r\necho DETACHED_CONSOLE_LINE_1\r\nping -n 25 127.0.0.1 >nul\r\n";
    let unix = "#!/bin/sh\necho \"DETACHED_CONSOLE_LINE_1\"\nsleep 25\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-detach", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "detach-svc".into(),
        path: tmp.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.DetachApp".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("auto", "auto")],
        origin: Origin::Project,
    };

    let mut runner = Runner::new(100);
    let id = runner
        .launch(
            &project,
            &project.launch_configs[0],
            &jdk,
            Some(&mvn),
            &Config::default(),
        )
        .unwrap();
    let detached_pid = runner.managed[&id].pid;
    let session_log_path = runner.managed[&id].log_path.clone();

    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        runner.poll();
        if runner
            .logs_for(&id)
            .iter()
            .any(|l| l.contains("DETACHED_CONSOLE_LINE_1"))
        {
            break;
        }
    }
    assert!(
        runner
            .logs_for(&id)
            .iter()
            .any(|l| l.contains("DETACHED_CONSOLE_LINE_1"))
    );

    // Detach (simulating `q` exit): managed map clears, but log file & manifest persist!
    runner.detach_all_to(&manifest);
    assert!(runner.managed.is_empty());
    assert!(manifest.is_file());
    assert!(session_log_path.is_file());

    // Simulate reopening `tspb` where OS process scan reports the child JVM under `detached_pid`.
    let mut reopened = test_app();
    reopened.inv.projects = vec![project];
    reopened.inv.running = vec![RunningApp {
        pid: 99123,
        ancestor_pids: vec![detached_pid],
        main_class: "com.example.DetachApp".into(),
        name: "DetachApp".into(),
        jdk_home: None,
        work_dir: Some(tmp.clone()),
        ports: vec![8088],
        memory_mb: Some(140),
        cmdline: "java com.example.DetachApp".into(),
        managed: false,
        origin: Origin::System,
    }];
    reopened.reattach_sessions_from(&manifest);
    let run_idx = reopened
        .rows
        .iter()
        .position(|r| matches!(r.kind, RowKind::App { pid: Some(_), .. }))
        .unwrap();
    assert!(
        reopened.rows[run_idx].detail.contains("detached"),
        "row detail should flag detached session: {}",
        reopened.rows[run_idx].detail
    );
    reopened.selected = run_idx;
    reopened.tick();
    let attached_id = reopened
        .current_log_id()
        .expect("reopened TUI reattaches detached stdout log");
    let attached_lines = reopened.logs_for(&attached_id);
    assert!(
        attached_lines
            .iter()
            .any(|l| l.contains("DETACHED_CONSOLE_LINE_1")),
        "detached console output must survive across TUI restarts: {attached_lines:?}"
    );

    let _ = Runner::stop_external(detached_pid);
    // Pruning with no running processes cleans up both manifest and session log file.
    let remaining = crate::runner::load_live_detached_sessions(&manifest, &[]);
    assert!(remaining.is_empty());
    assert!(!session_log_path.exists());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn port_conflict_detector_and_console_decoder_handle_edge_cases() {
    use crate::runner::{decode_console_bytes, extract_conflict_port};

    let sb_logs = vec![
        "[18:10:00] ***************************".to_string(),
        "[18:10:00] APPLICATION FAILED TO START".to_string(),
        "[18:10:00] Web server failed to start. Port 8080 was already in use.".to_string(),
    ];
    assert_eq!(extract_conflict_port(&sb_logs), Some(8080));

    let netty_logs = vec![
        "[18:11:02] Caused by: java.net.BindException: Address already in use: 0.0.0.0:7017"
            .to_string(),
    ];
    assert_eq!(extract_conflict_port(&netty_logs), Some(7017));

    assert_eq!(
        extract_conflict_port(&["[18:12:00] INFO Started normally".to_string()]),
        None
    );

    // Valid UTF-8 always round-trips verbatim on every OS.
    assert_eq!(
        decode_console_bytes("编译成功 🚀".as_bytes()),
        "编译成功 🚀"
    );

    // On Windows, raw GBK bytes ("错误: 找不到符号") decode cleanly without `` mojibake.
    #[cfg(windows)]
    {
        // GBK encoding for "错误: 找不到符号":
        // 错=B4ED 误=CEF3 :=3A ' '=20 找=D5D2 不=B2BB 到=B5BD 符=B7FB 号=BAC5
        let gbk_bytes: &[u8] = &[
            0xB4, 0xED, 0xCE, 0xF3, 0x3A, 0x20, 0xD5, 0xD2, 0xB2, 0xBB, 0xB5, 0xBD, 0xB7, 0xFB,
            0xBA, 0xC5,
        ];
        assert_eq!(decode_console_bytes(gbk_bytes), "错误: 找不到符号");
    }
}

#[test]
fn windows_cmd_line_quotes_spaced_program_and_spaced_args() {
    let prog = PathBuf::from(
        r"C:\Program Files\JetBrains\IntelliJ IDEA OSS\plugins/maven-plugin/lib/maven3\bin\mvn.cmd",
    );
    let args = vec![
        "spring-boot:run".to_string(),
        "-Dspring-boot.run.jvmArguments=-Xms64m -Xmx256m -XX:TieredStopAtLevel=1".to_string(),
    ];
    let cmdline = crate::runner::windows_cmd_line(&prog, &args);
    assert_eq!(
        cmdline,
        r#"""C:\Program Files\JetBrains\IntelliJ IDEA OSS\plugins\maven-plugin\lib\maven3\bin\mvn.cmd" spring-boot:run "-Dspring-boot.run.jvmArguments=-Xms64m -Xmx256m -XX:TieredStopAtLevel=1"""#
    );
}

#[cfg(windows)]
#[test]
fn runner_launches_cmd_with_spaces_in_path_and_eco_jvm_args() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb spaced dir {}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let bin = tmp.join("Program Files").join("maven3").join("bin");
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        bin.join("mvn.cmd"),
        "@echo off\r\necho SPACED_CMD_OK\r\necho ARGS=%*\r\nping -n 15 127.0.0.1 >nul\r\n",
    )
    .unwrap();

    let mvn = Maven {
        name: "spaced-mvn".into(),
        home: tmp.join("Program Files").join("maven3"),
        version: "3.9".into(),
        executable: bin.join("mvn.cmd"),
        origin: Origin::Idea,
        wrapper: false,
    };
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: bin.join("java.exe"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "spaced-app".into(),
        path: tmp.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config {
        eco_mode: true,
        build_reactor_deps: false,
        ..Config::default()
    };
    let mut runner = Runner::new(100);
    let id = runner
        .launch(&project, &project.launch_configs[0], &jdk, Some(&mvn), &cfg)
        .unwrap();

    let deadline = Instant::now() + Duration::from_secs(8);
    let mut logs = Vec::new();
    while Instant::now() < deadline {
        runner.poll();
        logs = runner.logs_for(&id);
        if logs.iter().any(|l| l.contains("ARGS=")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    assert!(
        logs.iter().any(|l| l.contains("SPACED_CMD_OK")),
        "spaced mvn.cmd with spaced --eco args failed to launch: {logs:#?}"
    );
    assert!(
        logs.iter()
            .any(|l| l.contains("-Xmx256m") && l.contains("-XX:TieredStopAtLevel=1")),
        "eco jvmArguments were lost: {logs:#?}"
    );

    let _ = runner.stop(&id);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn no_build_invocation_skips_compile_without_skipping_resources() {
    let mvn_proj = Project {
        name: "svc-mvn".into(),
        path: PathBuf::from("/tmp/svc-mvn"),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config::default();
    assert!(cfg.build_on_launch, "default must compile on launch");

    let built_mvn = crate::runner::build_invocation_with_options(
        &mvn_proj,
        &mvn_proj.launch_configs[0],
        None,
        &cfg,
        &crate::runner::LaunchOptions {
            skip_build: true,
            ..Default::default()
        },
    );
    assert!(
        built_mvn.args.contains(&"-Dmaven.main.skip=true".into()),
        "{:?}",
        built_mvn.args
    );
    assert!(
        built_mvn.args.contains(&"-Dmaven.test.skip=true".into()),
        "{:?}",
        built_mvn.args
    );
    assert!(
        !built_mvn
            .args
            .iter()
            .any(|a| a.contains("maven.resources.skip")),
        "resources must remain enabled so config edits apply: {:?}",
        built_mvn.args
    );

    // force_build wins over skip_build.
    let built_mvn_forced = crate::runner::build_invocation_with_options(
        &mvn_proj,
        &mvn_proj.launch_configs[0],
        None,
        &cfg,
        &crate::runner::LaunchOptions {
            skip_build: true,
            force_build: true,
            ..Default::default()
        },
    );
    assert!(
        !built_mvn_forced
            .args
            .iter()
            .any(|a| a.contains("maven.main.skip"))
    );

    // Duplicate flags in extra_args are not appended twice.
    let cfg_dedup = Config {
        extra_args: vec!["-Dmaven.main.skip=false".into()],
        ..Default::default()
    };
    let built_mvn_dedup = crate::runner::build_invocation_with_options(
        &mvn_proj,
        &mvn_proj.launch_configs[0],
        None,
        &cfg_dedup,
        &crate::runner::LaunchOptions {
            skip_build: true,
            ..Default::default()
        },
    );
    assert_eq!(
        built_mvn_dedup
            .args
            .iter()
            .filter(|a| a.starts_with("-Dmaven.main.skip="))
            .count(),
        1
    );

    let gradle_proj = Project {
        name: "svc-gradle".into(),
        path: PathBuf::from("/tmp/svc-gradle"),
        build: BuildTool::Gradle,
        has_wrapper: true,
        main_class: Some("com.example.App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("bootRun", "auto")],
        origin: Origin::Project,
    };
    let built_gradle = crate::runner::build_invocation_with_options(
        &gradle_proj,
        &gradle_proj.launch_configs[0],
        None,
        &cfg,
        &crate::runner::LaunchOptions {
            skip_build: true,
            ..Default::default()
        },
    );
    assert!(
        built_gradle
            .args
            .windows(2)
            .any(|w| w == ["-x", "compileJava"]),
        "{:?}",
        built_gradle.args
    );
    assert!(
        built_gradle
            .args
            .windows(2)
            .any(|w| w == ["-x", "compileKotlin"]),
        "{:?}",
        built_gradle.args
    );
    assert!(
        !built_gradle.args.iter().any(|a| a == "processResources"),
        "processResources must stay enabled: {:?}",
        built_gradle.args
    );
}

#[test]
fn no_build_launch_falls_back_when_classes_missing_and_skips_when_present() {
    use std::fs;
    use std::time::{Duration, Instant};

    let tmp = std::env::temp_dir().join(format!("tspb-no-build-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let root = tmp.join("repo");
    let start = root.join("app-start");
    let bin = tmp.join("bin");
    fs::create_dir_all(start.join("src/main/java")).unwrap();
    fs::create_dir_all(&bin).unwrap();
    fs::write(
        root.join("pom.xml"),
        "<project><modules><module>app-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        start.join("pom.xml"),
        "<project><artifactId>app-start</artifactId></project>",
    )
    .unwrap();
    fs::write(
        start.join("src/main/java/App.java"),
        "public class App {}\n",
    )
    .unwrap();

    let win = "@echo off\r\n\
        echo %* | findstr /C:\"install\" >nul\r\n\
        if %ERRORLEVEL%==0 (\r\n\
            echo PREBUILD_RAN\r\n\
            exit /b 0\r\n\
        )\r\n\
        echo RUN_ARGS=%*\r\n\
        echo Started App in 0.2 seconds\r\n\
        exit /b 0\r\n";
    let unix = "#!/bin/sh\n\
        case \"$*\" in\n\
          *install*) echo \"PREBUILD_RAN\"; exit 0 ;;\n\
        esac\n\
        echo \"RUN_ARGS=$*\"\n\
        echo \"Started App in 0.2 seconds\"\n\
        exit 0\n";
    let mvn = write_fake_mvn(&bin, "fake-mvn-nobuild", win, unix);
    let jdk = Jdk {
        name: "test-jdk".into(),
        home: tmp.clone(),
        version: "17".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let project = Project {
        name: "app-start".into(),
        path: start.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("App".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let cfg = Config {
        build_on_launch: false,
        ..Default::default()
    };
    let mut runner = Runner::new(200);

    let run_to_exit =
        |runner: &mut Runner, opts: crate::runner::LaunchOptions<'_>| -> Vec<String> {
            let id = runner
                .launch_with_options(
                    &project,
                    &project.launch_configs[0],
                    &jdk,
                    Some(&mvn),
                    &cfg,
                    opts,
                )
                .unwrap();
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                runner.poll();
                if matches!(
                    runner.managed[&id].state,
                    RunState::Exited | RunState::Failed
                ) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            let logs = runner.logs_for(&id);
            let _ = runner.stop(&id);
            logs
        };

    // 1. No target/classes yet -> must fall back to compiling & running reactor pre-build.
    let logs_fallback = run_to_exit(
        &mut runner,
        crate::runner::LaunchOptions {
            skip_build: true,
            ..Default::default()
        },
    );
    assert!(
        logs_fallback
            .iter()
            .any(|l| l.contains("[no-build fallback]")),
        "expected fallback message when classes missing: {logs_fallback:#?}"
    );
    assert!(
        logs_fallback.iter().any(|l| l.contains("PREBUILD_RAN")),
        "expected reactor pre-build on fallback: {logs_fallback:#?}"
    );

    // 2. Populate target/classes -> no-build must skip pre-build and pass maven skip flags.
    fs::create_dir_all(start.join("target/classes")).unwrap();
    fs::write(start.join("target/classes/App.class"), b"bytecode").unwrap();
    let logs_skip = run_to_exit(
        &mut runner,
        crate::runner::LaunchOptions {
            skip_build: true,
            ..Default::default()
        },
    );
    assert!(
        logs_skip.iter().any(|l| l.contains("[no-build]")),
        "expected [no-build] marker: {logs_skip:#?}"
    );
    assert!(
        !logs_skip.iter().any(|l| l.contains("PREBUILD_RAN")),
        "no-build must skip reactor pre-build: {logs_skip:#?}"
    );
    assert!(
        logs_skip
            .iter()
            .any(|l| l.contains("-Dmaven.main.skip=true") && l.contains("-Dmaven.test.skip=true")),
        "expected maven skip flags in launch args: {logs_skip:#?}"
    );

    // 3. Force build (`B`) overrides no-build even when target/classes exists.
    let logs_force = run_to_exit(
        &mut runner,
        crate::runner::LaunchOptions {
            skip_build: true,
            force_build: true,
            ..Default::default()
        },
    );
    assert!(
        logs_force.iter().any(|l| l.contains("PREBUILD_RAN")),
        "force_build must override skip_build: {logs_force:#?}"
    );
    assert!(
        !logs_force
            .iter()
            .any(|l| l.contains("-Dmaven.main.skip=true"))
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn action_palette_contains_fast_launch_and_pins_port_conflict_fix() {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    assert_eq!(
        crate::event::translate(
            Event::Key(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE)),
            false
        ),
        Action::Palette
    );
    assert_eq!(
        crate::event::translate(
            Event::Key(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::CONTROL)),
            false
        ),
        Action::PageDown
    );

    let mut app = test_app();
    let actions = app.palette_actions();
    assert!(
        actions
            .iter()
            .any(|a| a.kind == PaletteActionKind::FastLaunch)
    );
    assert!(
        actions
            .iter()
            .any(|a| a.kind == PaletteActionKind::ForceRebuildLaunch)
    );

    // When a port conflict is active, the FIX action is automatically pinned at index 0.
    app.port_conflict = Some(crate::app::PortConflict {
        project_idx: 0,
        project_name: "demo-app".into(),
        port: 8091,
        blocker_pid: 41204,
        blocker_name: "java".into(),
    });
    let actions = app.palette_actions();
    assert_eq!(actions[0].kind, PaletteActionKind::ResolvePortConflict);
    assert!(actions[0].pinned);
}

#[test]
fn discover_spring_configs_finds_profiles_custom_ymls_and_ignores_non_spring_files() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-yml-disc-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let svc = tmp.join("order-svc");
    let res = svc.join("src/main/resources");
    let env_qa = res.join("env/qa");
    let cfg_dir = svc.join("config");
    let mapper_dir = res.join("mapper");
    fs::create_dir_all(&env_qa).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::create_dir_all(&mapper_dir).unwrap();

    // application.yml declares default active profile `dev`, an unrelated `hikari.active: true`,
    // and a multi-doc `on-profile: staging`.
    fs::write(
        res.join("application.yml"),
        "spring:\n  profiles:\n    active: dev\nhikari:\n  active: true\n---\nspring:\n  config:\n    activate:\n      on-profile: staging\n",
    )
    .unwrap();
    fs::write(res.join("application-dev.yml"), "server:\n  port: 8081\n").unwrap();
    fs::write(res.join("bootstrap-dev.yml"), "spring:\n  cloud: {}\n").unwrap();
    fs::write(res.join("application-prod.yml"), "server:\n  port: 8082\n").unwrap();
    fs::write(res.join("application_stage.yml"), "server:\n  port: 8083\n").unwrap();
    fs::write(env_qa.join("application.yml"), "server:\n  port: 8084\n").unwrap();
    fs::write(cfg_dir.join("local.yml"), "server:\n  port: 8085\n").unwrap();
    // Non-Spring files that MUST be ignored.
    fs::write(svc.join("docker-compose.yml"), "services: {}\n").unwrap();
    fs::write(cfg_dir.join("swagger.yml"), "openapi: 3.0.0\n").unwrap();
    fs::write(mapper_dir.join("order.yml"), "sql: select 1\n").unwrap();

    let configs = crate::scan::project::discover_spring_configs(&svc);
    assert_eq!(configs[0].kind, SpringConfigKind::Default);
    assert!(
        configs[0].label.contains("application.yml -> dev"),
        "expected default active profile in label: {:?}",
        configs[0]
    );

    // `dev` groups application-dev.yml and bootstrap-dev.yml into one Profile entry.
    let dev_cfg = configs
        .iter()
        .find(|c| c.kind == SpringConfigKind::Profile("dev".into()))
        .expect("dev profile discovered");
    assert!(
        dev_cfg.label.contains("application-dev.yml")
            && dev_cfg.label.contains("bootstrap-dev.yml"),
        "expected grouped dev filenames: {:?}",
        dev_cfg
    );

    assert!(
        configs
            .iter()
            .any(|c| c.kind == SpringConfigKind::Profile("prod".into())),
        "prod profile discovered: {configs:?}"
    );
    assert!(
        configs
            .iter()
            .any(|c| c.kind == SpringConfigKind::Profile("staging".into())),
        "staging on-profile discovered: {configs:?}"
    );
    assert!(
        !configs
            .iter()
            .any(|c| c.kind == SpringConfigKind::Profile("true".into())),
        "unrelated hikari.active: true must NOT become a Spring profile: {configs:?}"
    );

    // Custom / subdirectory yml files discovered as ConfigFile entries.
    assert!(
        configs.iter().any(|c| matches!(
            &c.kind,
            SpringConfigKind::ConfigFile { path, .. } if path == &cfg_dir.join("local.yml")
        )),
        "config/local.yml discovered: {configs:?}"
    );
    assert!(
        configs.iter().any(|c| matches!(
            &c.kind,
            SpringConfigKind::ConfigFile { path, .. } if path == &env_qa.join("application.yml")
        )),
        "src/main/resources/env/qa/application.yml discovered: {configs:?}"
    );
    assert!(
        configs.iter().any(|c| matches!(
            &c.kind,
            SpringConfigKind::ConfigFile { path, .. } if path == &res.join("application_stage.yml")
        )),
        "application_stage.yml discovered: {configs:?}"
    );

    // Non-Spring files excluded.
    assert!(
        !configs.iter().any(|c| c.source.contains("docker-compose")
            || c.source.contains("swagger")
            || c.source.contains("mapper")),
        "non-Spring YAML files must be ignored: {configs:?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn runner_passes_config_file_and_strips_conflicting_idea_and_global_profiles() {
    let project = Project {
        name: "order-svc".into(),
        path: PathBuf::from("/work/order svc"),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("com.example.OrderApp".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![],
        origin: Origin::Project,
    };
    let mut cfg = launch_config("OrderApp", "IDEA run configuration");
    cfg.active_profiles = "dev".into();
    cfg.vm_options = "-Xmx512m -Dspring.profiles.active=dev -Dfoo=bar".into();
    cfg.program_args =
        "--spring.profiles.active=dev --spring.config.location=file:/old.yml --debug".into();

    let app_cfg = Config {
        extra_args: vec![
            "-Dspring-boot.run.profiles=legacy".into(),
            "-Dcustom.flag=1".into(),
        ],
        ..Default::default()
    };
    let ov = LaunchOverride {
        profiles: "prod".into(),
        config_file: Some(PathBuf::from("/work/order svc/config/prod custom.yml")),
        port: Some(9090),
        vm_options: String::new(),
        extra_args: String::new(),
    };
    let built = crate::runner::build_invocation_with_options(
        &project,
        &cfg,
        None,
        &app_cfg,
        &crate::runner::LaunchOptions {
            override_cfg: Some(&ov),
            ..Default::default()
        },
    );

    assert!(
        built
            .args
            .contains(&"-Dspring-boot.run.profiles=prod".to_string()),
        "override profile must be passed: {:?}",
        built.args
    );
    assert!(
        !built.args.iter().any(|a| a.contains("legacy")),
        "stale global profile extra_arg must be stripped: {:?}",
        built.args
    );
    let vm_arg = built
        .args
        .iter()
        .find(|a| a.starts_with("-Dspring-boot.run.jvmArguments="))
        .expect("jvmArguments present");
    assert!(
        !vm_arg.contains("spring.profiles.active=dev")
            && vm_arg.contains("-Xmx512m")
            && vm_arg.contains("-Dfoo=bar"),
        "conflicting IDEA -Dspring.profiles.active stripped while keeping other VM opts: {vm_arg}"
    );
    let prog_arg = built
        .args
        .iter()
        .find(|a| a.starts_with("-Dspring-boot.run.arguments="))
        .expect("arguments present");
    assert!(
        !prog_arg.contains("spring.profiles.active=dev")
            && !prog_arg.contains("old.yml")
            && prog_arg.contains("--debug")
            && prog_arg.contains("--server.port=9090")
            && prog_arg.contains(
                "\"--spring.config.additional-location=file:/work/order svc/config/prod custom.yml\""
            ),
        "expected quoted config_file, port, and stripped conflicts: {prog_arg}"
    );
    assert!(
        built.args.contains(&"-Dcustom.flag=1".to_string()),
        "unrelated extra_args preserved: {:?}",
        built.args
    );

    // Gradle forwarding check.
    let mut gradle_project = project.clone();
    gradle_project.build = BuildTool::Gradle;
    let built_gradle = crate::runner::build_invocation_with_options(
        &gradle_project,
        &cfg,
        None,
        &app_cfg,
        &crate::runner::LaunchOptions {
            override_cfg: Some(&ov),
            ..Default::default()
        },
    );
    let g_args = built_gradle
        .args
        .iter()
        .find(|a| a.starts_with("--args="))
        .expect("gradle --args present");
    assert!(
        g_args.contains("--spring.profiles.active=prod")
            && g_args.contains(
                "\"--spring.config.additional-location=file:/work/order svc/config/prod custom.yml\""
            )
            && g_args.contains("--server.port=9090"),
        "expected gradle profile + config_file + port: {g_args}"
    );
}

#[test]
fn yml_picker_switches_config_preserves_port_and_launches_with_switched_yml() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-yml-picker-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let svc = tmp.join("yml-svc");
    let res = svc.join("src/main/resources");
    let cfg_dir = svc.join("config");
    fs::create_dir_all(&res).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(
        res.join("application.yml"),
        "spring:\n  application:\n    name: yml-svc\n",
    )
    .unwrap();
    fs::write(res.join("application-dev.yml"), "server:\n  port: 8081\n").unwrap();
    fs::write(res.join("application-prod.yml"), "server:\n  port: 8082\n").unwrap();
    fs::write(cfg_dir.join("local.yml"), "server:\n  port: 8083\n").unwrap();

    // Fake Maven executable that prints its arguments so we can verify end-to-end launch args.
    let bin_dir = tmp.join("fake-mvn/bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_mvn = {
        #[cfg(windows)]
        {
            let p = bin_dir.join("mvn.cmd");
            fs::write(&p, "@echo off\r\necho ARGS=%*\r\n").unwrap();
            p
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = bin_dir.join("mvn");
            fs::write(&p, "#!/bin/sh\necho \"ARGS=$*\"\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
    };

    let inv = Inventory {
        jdks: vec![Jdk {
            name: "temurin-17".into(),
            home: tmp.clone(),
            version: "17.0.9".into(),
            java: tmp.join("java"),
            origin: Origin::Env,
        }],
        mavens: vec![Maven {
            name: "Fake Maven".into(),
            home: tmp.join("fake-mvn"),
            version: "3.9.6".into(),
            executable: fake_mvn,
            origin: Origin::Env,
            wrapper: false,
        }],
        projects: vec![Project {
            name: "yml-svc".into(),
            path: svc.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("com.example.YmlSvcApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![launch_config("spring-boot:run", "auto")],
            origin: Origin::Project,
        }],
        running: vec![],
    };

    let mut app = App::with_inventory(Config::default(), inv);
    app.overrides.insert(
        svc.clone(),
        LaunchOverride {
            port: Some(8099),
            ..Default::default()
        },
    );

    // Direct `p` maps to Action::ProfilePicker.
    assert_eq!(
        event::translate(key(KeyCode::Char('p'), KeyModifiers::NONE), false),
        Action::ProfilePicker
    );

    // Open ProfilePicker with `p`, select `application-prod.yml`, press Enter to apply.
    app.handle(Action::ProfilePicker);
    assert_eq!(app.mode, Mode::ProfilePicker);
    let prod_idx = app
        .profile_picker
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|c| c.kind == SpringConfigKind::Profile("prod".into()))
        .expect("prod item in ProfilePicker");
    app.profile_picker.as_mut().unwrap().selected = prod_idx;
    app.handle(Action::Enter);
    assert_eq!(app.mode, Mode::Normal);

    let ov = app.overrides.get(&svc).expect("override present");
    assert_eq!(ov.profiles, "prod");
    assert_eq!(
        ov.port,
        Some(8099),
        "switching yml must preserve existing port override"
    );
    assert_eq!(app.rows[0].profile, "prod");
    assert!(app.rows[0].profile_overridden);

    // Re-open ProfilePicker, pick `config/local.yml`, and press `r` to switch & launch directly.
    app.handle(Action::ProfilePicker);
    let local_idx = app
        .profile_picker
        .as_ref()
        .unwrap()
        .items
        .iter()
        .position(|c| matches!(&c.kind, SpringConfigKind::ConfigFile { .. }))
        .expect("config/local.yml item in ProfilePicker");
    app.profile_picker.as_mut().unwrap().selected = local_idx;
    app.handle(Action::Restart); // `r` launches immediately
    assert_eq!(app.mode, Mode::Normal);

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        app.tick();
        if !app.has_pending_ops()
            && !app.runner.managed.is_empty()
            && app
                .runner
                .managed
                .values()
                .all(|m| matches!(m.state, RunState::Exited | RunState::Failed))
        {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let id = app
        .runner
        .managed
        .keys()
        .next()
        .cloned()
        .expect("managed run");
    let logs = app.runner.logs_for(&id);
    assert!(
        logs.iter()
            .any(|l| l.contains("--spring.config.additional-location=file:")
                && l.contains("config/local.yml")
                && l.contains("--server.port=8099")),
        "expected switched custom yml and preserved port in launched process output: {logs:#?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn cli_resolve_yml_override_matches_discovered_and_custom_paths() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-cli-yml-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let svc = tmp.join("cli-svc");
    let res = svc.join("src/main/resources");
    let cfg_dir = svc.join("config");
    fs::create_dir_all(&res).unwrap();
    fs::create_dir_all(&cfg_dir).unwrap();
    fs::write(res.join("application-prod.yml"), "server:\n  port: 8082\n").unwrap();
    fs::write(cfg_dir.join("local.yml"), "server:\n  port: 8085\n").unwrap();
    let ext = tmp.join("external.yml");
    fs::write(&ext, "server:\n  port: 8090\n").unwrap();

    // Match discovered profile yml by filename.
    let ov1 = crate::resolve_cli_yml_override(&svc, None, Some("application-prod.yml"))
        .unwrap()
        .unwrap();
    assert_eq!(ov1.profiles, "prod");
    assert!(ov1.config_file.is_none());

    // Match discovered custom yml by relative path.
    let ov2 = crate::resolve_cli_yml_override(&svc, None, Some("config/local.yml"))
        .unwrap()
        .unwrap();
    assert_eq!(ov2.config_file, Some(cfg_dir.join("local.yml")));

    // Match external absolute yml path combined with --profile.
    let ov3 = crate::resolve_cli_yml_override(&svc, Some("dev"), Some(&ext.to_string_lossy()))
        .unwrap()
        .unwrap();
    assert_eq!(ov3.profiles, "dev");
    assert_eq!(ov3.config_file, Some(ext));

    // Missing yml returns an error mentioning available configs.
    let err = crate::resolve_cli_yml_override(&svc, None, Some("nonexistent.yml")).unwrap_err();
    assert!(
        err.to_string().contains("application-prod.yml"),
        "expected helpful error listing available configs: {err}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn jeecg_style_maven_profiles_activate_dash_p_in_prebuild_and_run_plus_jvm_sysprop() {
    use std::fs;
    let tmp = std::env::temp_dir().join(format!("tspb-jeecg-prof-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let repo = tmp.join("jeecgboot-server");
    let sys_parent = repo.join("jeecg-module-system");
    let start_mod = sys_parent.join("jeecg-system-start");
    fs::create_dir_all(&start_mod).unwrap();

    fs::write(
        repo.join("pom.xml"),
        r#"<project>
            <modelVersion>4.0.0</modelVersion>
            <groupId>org.jeecgframework.boot</groupId>
            <artifactId>jeecg-boot-parent</artifactId>
            <packaging>pom</packaging>
            <modules>
                <module>jeecg-module-system</module>
            </modules>
            <profiles>
                <profile>
                    <id>dev</id>
                    <activation><activeByDefault>true</activeByDefault></activation>
                    <properties><profile.name>dev</profile.name></properties>
                </profile>
                <profile>
                    <id>prod</id>
                    <properties><profile.name>prod</profile.name></properties>
                </profile>
                <profile>
                    <id>SpringCloud</id>
                    <activation><activeByDefault>true</activeByDefault></activation>
                </profile>
            </profiles>
        </project>"#,
    )
    .unwrap();
    fs::write(
        sys_parent.join("pom.xml"),
        r#"<project>
            <modelVersion>4.0.0</modelVersion>
            <artifactId>jeecg-module-system</artifactId>
            <packaging>pom</packaging>
            <modules>
                <module>jeecg-system-start</module>
            </modules>
        </project>"#,
    )
    .unwrap();
    fs::write(
        start_mod.join("pom.xml"),
        r#"<project>
            <modelVersion>4.0.0</modelVersion>
            <artifactId>jeecg-system-start</artifactId>
        </project>"#,
    )
    .unwrap();

    // Fake Maven binary logging stage args so we verify both pre-build and spring-boot:run.
    let bin_dir = tmp.join("fake-mvn/bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let fake_mvn = {
        #[cfg(windows)]
        {
            let p = bin_dir.join("mvn.cmd");
            fs::write(&p, "@echo off\r\necho MVN_CALL=%*\r\n").unwrap();
            p
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let p = bin_dir.join("mvn");
            fs::write(&p, "#!/bin/sh\necho \"MVN_CALL=$*\"\n").unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
            p
        }
    };

    let project = Project {
        name: "jeecg-system-start".into(),
        path: start_mod.clone(),
        build: BuildTool::Maven,
        has_wrapper: false,
        main_class: Some("org.jeecg.JeecgSystemApplication".into()),
        java_version: Some(17),
        idea_jdk_name: None,
        launch_configs: vec![launch_config("spring-boot:run", "auto")],
        origin: Origin::Project,
    };
    let jdk = Jdk {
        name: "graalvm-17".into(),
        home: tmp.clone(),
        version: "17.0.12".into(),
        java: tmp.join("java"),
        origin: Origin::Env,
    };
    let maven = Maven {
        name: "Fake Maven".into(),
        home: tmp.join("fake-mvn"),
        version: "3.9.6".into(),
        executable: fake_mvn,
        origin: Origin::Env,
        wrapper: false,
    };
    let cfg = launch_config("spring-boot:run", "auto");
    let app_cfg = Config::default();

    // 1. Profile matching pom.xml (`prod`): passes `-P prod` in BOTH pre-build and run,
    //    plus `-Dspring-boot.run.profiles=prod` AND `-Dspring.profiles.active=prod` in jvmArguments.
    let mut runner = Runner::new(500);
    let run_with_profile = |runner: &mut Runner, prof: &str| -> Vec<String> {
        let ov = LaunchOverride {
            profiles: prof.into(),
            ..Default::default()
        };
        let id = runner
            .launch_with_options(
                &project,
                &cfg,
                &jdk,
                Some(&maven),
                &app_cfg,
                crate::runner::LaunchOptions {
                    override_cfg: Some(&ov),
                    ..Default::default()
                },
            )
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(6);
        while std::time::Instant::now() < deadline {
            runner.poll();
            if runner
                .managed
                .get(&id)
                .is_some_and(|m| matches!(m.state, RunState::Exited | RunState::Failed))
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        runner.logs_for(&id)
    };

    let dev_logs = run_with_profile(&mut runner, "dev");
    assert!(
        dev_logs
            .iter()
            .any(|l| l.contains("MVN_CALL=") && l.contains("install") && l.contains("-P dev")),
        "stage 1 pre-build must pass -P dev: {dev_logs:#?}"
    );
    assert!(
        dev_logs.iter().any(|l| l.contains("MVN_CALL=")
            && l.contains("spring-boot:run")
            && l.contains("-P dev")
            && l.contains("-Dspring-boot.run.profiles=dev")
            && l.contains("-Dspring.profiles.active=dev")),
        "stage 2 run must pass -P dev, -Dspring-boot.run.profiles=dev, and JVM -Dspring.profiles.active=dev: {dev_logs:#?}"
    );

    // 2. Switching from `dev` to `prod` MUST invalidate the reactor stamp and re-run pre-build with `-P prod`.
    let prod_logs = run_with_profile(&mut runner, "prod");
    assert!(
        prod_logs
            .iter()
            .any(|l| l.contains("MVN_CALL=") && l.contains("install") && l.contains("-P prod")),
        "switching dev -> prod must re-run pre-build with -P prod: {prod_logs:#?}"
    );
    assert!(
        prod_logs.iter().any(|l| l.contains("MVN_CALL=")
            && l.contains("spring-boot:run")
            && l.contains("-P prod")
            && l.contains("-Dspring-boot.run.profiles=prod")
            && l.contains("-Dspring.profiles.active=prod")),
        "stage 2 run must pass -P prod and JVM -Dspring.profiles.active=prod: {prod_logs:#?}"
    );

    // 3. Spring-only profile NOT declared in pom.xml (`local`) must NOT emit `-P local`,
    //    while still passing `-Dspring-boot.run.profiles=local` and JVM `-Dspring.profiles.active=local`.
    let local_logs = run_with_profile(&mut runner, "local");
    assert!(
        !local_logs.iter().any(|l| l.contains("-P local")),
        "undeclared Maven profile must not pass -P local: {local_logs:#?}"
    );
    assert!(
        local_logs.iter().any(|l| l.contains("MVN_CALL=")
            && l.contains("spring-boot:run")
            && l.contains("-Dspring-boot.run.profiles=local")
            && l.contains("-Dspring.profiles.active=local")),
        "undeclared Maven profile must still pass Spring & JVM profile args: {local_logs:#?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(windows)]
#[test]
fn async_restart_is_non_blocking_and_debounced() {
    use std::time::{Duration, Instant};

    let jdk = Jdk {
        name: "test-jdk".into(),
        home: std::env::temp_dir(),
        version: "17".into(),
        java: PathBuf::from("java.exe"),
        origin: Origin::Env,
    };
    let mut runner = Runner::new(100);
    let (project, id) = fake_service("svc-async-restart", "RESTART_READY", &jdk, &mut runner);
    let tmp = project.path.clone();
    wait_for_line(&mut runner, &id, "RESTART_READY");
    let old_pid = runner.managed[&id].pid;

    let mut inv = fake_inventory();
    inv.projects = vec![project.clone()];
    inv.running.clear();
    inv.mavens = vec![Maven {
        name: "fake-mvn".into(),
        home: tmp.clone(),
        version: "3.9".into(),
        executable: tmp.join("bin/mvn.cmd"),
        origin: Origin::Env,
        wrapper: false,
    }];

    let mut app = App::with_inventory(Config::default(), inv);
    app.runner = runner;
    app.rebuild_rows();
    app.selected = 0;

    // 1. Pressing `r` returns immediately without blocking on taskkill / spawn.
    let t0 = Instant::now();
    app.handle(Action::Restart);
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "restart must not block the UI thread: took {:?}",
        t0.elapsed()
    );
    assert!(app.has_pending_ops());
    assert_eq!(
        app.busy_projects.get(&project.path).copied(),
        Some(PendingOp::Restarting)
    );
    assert_eq!(app.rows[0].pending_op, Some(PendingOp::Restarting));

    // 2. A second `r` while already restarting is ignored immediately.
    app.handle(Action::Restart);
    assert!(
        app.message.contains("already"),
        "in-flight duplicate restart must be guarded: {}",
        app.message
    );

    // 3. Background worker completes and tick() installs the new process.
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && app.has_pending_ops() {
        app.tick();
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(!app.has_pending_ops(), "async restart should complete");
    let new_id = app
        .runner
        .managed
        .keys()
        .next()
        .cloned()
        .expect("restarted managed run present");
    let new_pid = app.runner.managed[&new_id].pid;
    assert_ne!(new_pid, old_pid, "restarted service must have a fresh pid");

    // 4. Pressing `r` again immediately within debounce_window is debounced.
    app.handle(Action::Restart);
    assert!(
        app.message.contains("debounced"),
        "rapid restart within cooldown must be debounced: {}",
        app.message
    );
    assert!(!app.has_pending_ops());

    let _ = app.stop_managed(&new_id);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn rescan_is_debounced_against_rapid_triggers() {
    let mut app = test_app();
    app.request_rescan();
    assert!(app.is_rescanning());

    // While in progress, another trigger is rejected without spawning a second thread.
    app.request_rescan();
    assert!(app.message.contains("already in progress"));

    // Wait for rescan to finish, then trigger immediately -> debounced!
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while std::time::Instant::now() < deadline && app.is_rescanning() {
        app.tick();
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(!app.is_rescanning());
    app.request_rescan();
    assert!(
        app.message.contains("debounced"),
        "immediate rescan after completion must be debounced: {}",
        app.message
    );
    assert!(!app.is_rescanning());
}

#[test]
fn mcp_protocol_handshake_tools_resources_and_errors() {
    use crate::mcp::{McpOptions, McpServer};
    use serde_json::{Value, json};

    let tmp = std::env::temp_dir().join(format!("tspb-mcp-proto-{}", std::process::id()));
    let manifest = tmp.join("sessions.toml");
    let mut server = McpServer::with_inventory(
        Config::default(),
        fake_inventory(),
        manifest,
        McpOptions::default(),
    );

    // 1. initialize handshake negotiates supported protocol version.
    let init_reply: Value = serde_json::from_str(
        &server
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": 1,
                    "method": "initialize",
                    "params": {
                        "protocolVersion": "2025-06-18",
                        "capabilities": {},
                        "clientInfo": { "name": "test-agent", "version": "1.0" }
                    }
                })
                .to_string(),
            )
            .expect("initialize returns a response"),
    )
    .unwrap();
    assert_eq!(init_reply["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(init_reply["result"]["serverInfo"]["name"], "tspb");
    assert!(init_reply["result"]["capabilities"]["tools"].is_object());

    // 2. Notification must NEVER return a response frame.
    assert!(
        server
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none()
    );
    assert!(server.initialized);

    // 3. ping returns empty object.
    let ping: Value = serde_json::from_str(
        &server
            .handle_line(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ping["result"], json!({}));

    // 4. tools/list advertises all 7 expected tools with JSON Schemas.
    let tools_reply: Value = serde_json::from_str(
        &server
            .handle_line(r#"{"jsonrpc":"2.0","id":3,"method":"tools/list"}"#)
            .unwrap(),
    )
    .unwrap();
    let tool_names: Vec<&str> = tools_reply["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        tool_names,
        vec![
            "list_services",
            "start_service",
            "restart_service",
            "stop_service",
            "get_logs",
            "resolve_port_conflict",
            "rescan_workspace",
        ]
    );

    // 5. resources/list & resources/read expose workspace JSON.
    let res_list: Value = serde_json::from_str(
        &server
            .handle_line(r#"{"jsonrpc":"2.0","id":4,"method":"resources/list"}"#)
            .unwrap(),
    )
    .unwrap();
    assert!(
        res_list["result"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["uri"] == "tspb://workspace")
    );
    let res_read: Value = serde_json::from_str(
        &server
            .handle_line(
                r#"{"jsonrpc":"2.0","id":5,"method":"resources/read","params":{"uri":"tspb://workspace"}}"#,
            )
            .unwrap(),
    )
    .unwrap();
    let ws_text = res_read["result"]["contents"][0]["text"].as_str().unwrap();
    assert!(ws_text.contains("demo-app"));

    // 6. Protocol errors (-32700 parse, -32601 unknown method) & domain error (isError: true).
    let bad_json: Value = serde_json::from_str(&server.handle_line("{not-json").unwrap()).unwrap();
    assert_eq!(bad_json["error"]["code"], -32700);

    let unknown: Value = serde_json::from_str(
        &server
            .handle_line(r#"{"jsonrpc":"2.0","id":6,"method":"no/such/method"}"#)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(unknown["error"]["code"], -32601);

    let missing_svc: Value = serde_json::from_str(
        &server
            .handle_line(
                r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"start_service","arguments":{"service":"ghost-svc"}}}"#,
            )
            .unwrap(),
    )
    .unwrap();
    assert_eq!(missing_svc["result"]["isError"], true);
    assert!(
        missing_svc["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("demo-app")
    );
}

#[test]
fn mcp_start_restart_get_logs_and_stop_real_service() {
    use crate::mcp::{McpOptions, McpServer};
    use serde_json::{Value, json};
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-mcp-e2e-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let svc_dir = tmp.join("order-svc");
    let res_dir = svc_dir.join("src/main/resources");
    let bin_dir = tmp.join("bin");
    fs::create_dir_all(&res_dir).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();
    fs::write(
        res_dir.join("application-dev.yml"),
        "server:\n  port: 8081\n",
    )
    .unwrap();
    fs::write(
        res_dir.join("application-prod.yml"),
        "server:\n  port: 8082\n",
    )
    .unwrap();

    let win = "@echo off\r\n\
        echo \u{1b}[34mINFO \u{1b}[0;39m ARGS=%*\r\n\
        echo 2026-12-29 18:00:01 WARN  Slow cache warm-up\r\n\
        echo 2026-12-29 18:00:02 ERROR OrderService failed once\r\n\
        echo     at com.example.OrderService.load(OrderService.java:42)\r\n\
        echo 2026-12-29 18:00:03 INFO  Started OrderApp in 0.2 seconds\r\n\
        ping -n 30 127.0.0.1 >nul\r\n";
    let unix = "#!/bin/sh\n\
        printf '\\033[34mINFO \\033[0;39m ARGS=%s\\n' \"$*\"\n\
        echo '2026-12-29 18:00:01 WARN  Slow cache warm-up'\n\
        echo '2026-12-29 18:00:02 ERROR OrderService failed once'\n\
        echo '    at com.example.OrderService.load(OrderService.java:42)'\n\
        echo '2026-12-29 18:00:03 INFO  Started OrderApp in 0.2 seconds'\n\
        sleep 30\n";
    let mvn = write_fake_mvn(&bin_dir, "mcp-mvn", win, unix);

    let inv = Inventory {
        jdks: vec![Jdk {
            name: "temurin-17".into(),
            home: tmp.clone(),
            version: "17.0.9".into(),
            java: tmp.join("java"),
            origin: Origin::Env,
        }],
        mavens: vec![mvn],
        projects: vec![Project {
            name: "order-svc".into(),
            path: svc_dir.clone(),
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("com.example.OrderApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![launch_config("spring-boot:run", "auto")],
            origin: Origin::Project,
        }],
        running: vec![],
    };

    let manifest = tmp.join("sessions.toml");
    let mut server = McpServer::with_inventory(
        Config {
            build_reactor_deps: false,
            ..Default::default()
        },
        inv,
        manifest.clone(),
        McpOptions {
            stop_on_exit: true,
            default_profile: None,
        },
    );

    let call = |server: &mut McpServer, id: u32, name: &str, args: Value| -> Value {
        let raw = server
            .handle_line(
                &json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "method": "tools/call",
                    "params": { "name": name, "arguments": args }
                })
                .to_string(),
            )
            .unwrap();
        let envelope: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(
            envelope["result"]["isError"], false,
            "tool {name} returned error: {envelope}"
        );
        let text = envelope["result"]["content"][0]["text"].as_str().unwrap();
        serde_json::from_str(text).unwrap()
    };

    // 1. list_services sees stopped service + discovered configs.
    let list = call(&mut server, 1, "list_services", json!({}));
    assert_eq!(list["services"][0]["name"], "order-svc");
    assert_eq!(list["services"][0]["state"], "STOP");

    // 2. start_service waits until Started ... and persists live session manifest.
    let started = call(
        &mut server,
        2,
        "start_service",
        json!({
            "service": "order-svc",
            "profile": "prod",
            "port": 8099,
            "wait_ready_seconds": 8
        }),
    );
    assert_eq!(started["status"], "RUN");
    let pid1 = started["pid"].as_u64().unwrap();
    assert!(
        manifest.is_file(),
        "live session manifest persisted for TUI sharing"
    );
    let tail_joined = started["tail_logs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        tail_joined.contains("prod"),
        "profile forwarded: {tail_joined}"
    );
    assert!(
        tail_joined.contains("--server.port=8099"),
        "port forwarded: {tail_joined}"
    );
    assert!(!tail_joined.contains("\u{1b}"), "ANSI codes stripped");

    // 3. Repeated start_service is idempotent (already_running: true).
    let again = call(
        &mut server,
        3,
        "start_service",
        json!({ "service": "order-svc" }),
    );
    assert_eq!(again["already_running"], true);
    assert_eq!(again["pid"].as_u64().unwrap(), pid1);

    // 4. get_logs filters severity while preserving stack trace and supports since_line.
    let err_logs = call(
        &mut server,
        4,
        "get_logs",
        json!({ "service": "order-svc", "level": "error" }),
    );
    let err_lines: Vec<&str> = err_logs["lines"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(
        err_lines
            .iter()
            .any(|l| l.contains("OrderService failed once"))
            && err_lines.iter().any(|l| l.contains("OrderService.java:42"))
            && !err_lines.iter().any(|l| l.contains("Slow cache")),
        "expected ERROR + stack trace without WARN: {err_lines:#?}"
    );
    let next_line = err_logs["next_line"].as_u64().unwrap();
    let incr = call(
        &mut server,
        5,
        "get_logs",
        json!({ "service": "order-svc", "level": "error", "since_line": next_line }),
    );
    assert_eq!(incr["returned_lines"], 0);

    // 5. restart_service stops pid1 and launches fresh pid2 with dev profile.
    let restarted = call(
        &mut server,
        6,
        "restart_service",
        json!({
            "service": "order-svc",
            "profile": "dev",
            "wait_ready_seconds": 8
        }),
    );
    assert_eq!(restarted["status"], "RUN");
    let pid2 = restarted["pid"].as_u64().unwrap();
    assert_ne!(pid2, pid1, "restart must produce a new process pid");

    // 6. stop_service stops cleanly.
    let stopped = call(
        &mut server,
        7,
        "stop_service",
        json!({ "service": "order-svc" }),
    );
    assert_eq!(stopped["status"], "STOP");
    assert!(server.runner.managed.is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn mcp_failed_launch_returns_diagnosis_and_port_conflict() {
    use crate::mcp::{McpOptions, McpServer};
    use serde_json::{Value, json};
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-mcp-fail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let svc_dir = tmp.join("broken-svc");
    let bin_dir = tmp.join("bin");
    fs::create_dir_all(&svc_dir).unwrap();
    fs::create_dir_all(&bin_dir).unwrap();

    let win = "@echo off\r\n\
        echo APPLICATION FAILED TO START\r\n\
        echo Web server failed to start. Port 18099 was already in use.\r\n\
        exit /b 1\r\n";
    let unix = "#!/bin/sh\n\
        echo 'APPLICATION FAILED TO START'\n\
        echo 'Web server failed to start. Port 18099 was already in use.'\n\
        exit 1\n";
    let mvn = write_fake_mvn(&bin_dir, "mcp-fail-mvn", win, unix);

    let inv = Inventory {
        jdks: vec![Jdk {
            name: "temurin-17".into(),
            home: tmp.clone(),
            version: "17.0.9".into(),
            java: tmp.join("java"),
            origin: Origin::Env,
        }],
        mavens: vec![mvn],
        projects: vec![Project {
            name: "broken-svc".into(),
            path: svc_dir,
            build: BuildTool::Maven,
            has_wrapper: false,
            main_class: Some("com.example.BrokenApp".into()),
            java_version: Some(17),
            idea_jdk_name: None,
            launch_configs: vec![launch_config("spring-boot:run", "auto")],
            origin: Origin::Project,
        }],
        running: vec![],
    };

    let mut server = McpServer::with_inventory(
        Config {
            build_reactor_deps: false,
            ..Default::default()
        },
        inv,
        tmp.join("sessions.toml"),
        McpOptions::default(),
    );

    let raw = server
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "start_service",
                    "arguments": { "service": "broken-svc", "wait_ready_seconds": 8 }
                }
            })
            .to_string(),
        )
        .unwrap();
    let envelope: Value = serde_json::from_str(&raw).unwrap();
    let payload: Value =
        serde_json::from_str(envelope["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["status"], "FAIL");
    assert_eq!(payload["port_conflict"]["port"], 18099);
    let diag = payload["diagnosis"].as_array().unwrap();
    assert!(
        diag.iter()
            .any(|l| l.as_str().unwrap_or("").contains("Port 18099")),
        "expected port conflict line in diagnosis: {diag:#?}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn mcp_dynamic_root_switches_workspace_on_demand() {
    use crate::mcp::{McpOptions, McpServer};
    use serde_json::{Value, json};
    use std::fs;

    let tmp = std::env::temp_dir().join(format!("tspb-mcp-root-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let repo = tmp.join("my-spring-repo");
    let svc = repo.join("billing-start");
    fs::create_dir_all(svc.join("src/main/java/com/example")).unwrap();
    fs::write(
        repo.join("pom.xml"),
        "<project><modules><module>billing-start</module></modules></project>",
    )
    .unwrap();
    fs::write(
        svc.join("pom.xml"),
        "<project><artifactId>billing-start</artifactId><dependencies><dependency>\
         <groupId>org.springframework.boot</groupId><artifactId>spring-boot-starter</artifactId>\
         </dependency></dependencies></project>",
    )
    .unwrap();
    fs::write(
        svc.join("src/main/java/com/example/BillingApplication.java"),
        "package com.example;\n@SpringBootApplication\npublic class BillingApplication {}\n",
    )
    .unwrap();

    // Start server with an empty inventory (simulating global launch outside the repo).
    let mut server = McpServer::with_inventory(
        Config::default(),
        Inventory::default(),
        tmp.join("sessions.toml"),
        McpOptions::default(),
    );

    // Passing optional `root` dynamically switches to the target repo and discovers `billing-start`.
    let raw = server
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "list_services",
                    "arguments": { "root": svc.to_string_lossy() }
                }
            })
            .to_string(),
        )
        .unwrap();
    let envelope: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(envelope["result"]["isError"], false);
    let payload: Value =
        serde_json::from_str(envelope["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["services"][0]["name"], "billing-start");

    // Nonexistent root returns a clean domain error (isError: true).
    let bad = server
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "list_services",
                    "arguments": { "root": tmp.join("does-not-exist").to_string_lossy() }
                }
            })
            .to_string(),
        )
        .unwrap();
    let bad_env: Value = serde_json::from_str(&bad).unwrap();
    assert_eq!(bad_env["result"]["isError"], true);

    let _ = fs::remove_dir_all(&tmp);
}
