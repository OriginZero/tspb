# Changelog

All notable changes to tspb are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.0] - 2026-12-29

### Added

- **Built-in MCP Server (`tspb mcp`) for AI Agents.**
  Added a zero-daemon, zero-tokio **MCP over stdio (JSON-RPC 2.0)** server so AI coding agents (Claude Code, Cursor, Antigravity, etc.) can inspect modules, switch profiles/YMLs, start/restart/stop Spring Boot services, resolve port conflicts, and read ANSI-stripped logs with severity filtering (`all`/`warn`/`error`, preserving stack traces) and root-cause `diagnosis`.
  - Exposes 7 tools (`list_services`, `start_service`, `restart_service`, `stop_service`, `get_logs`, `resolve_port_conflict`, `rescan_workspace`) and 2 read-only resources (`tspb://workspace`, `tspb://services/{name}/logs`).
  - Auto-detects the enclosing repository from `cwd` with zero hardcoded paths (`"args": ["mcp"]`), while supporting an optional `root` argument on every tool (or `--root` flag) to switch workspaces dynamically.
  - Persists live session logs to `sessions.toml` on launch so services launched via MCP stay detached by default (`--stop-on-exit` optional) and seamlessly share live console logs with the `tspb` TUI.

### Changed

- **Updated UI screenshot and streamlined READMEs.**
  Replaced `docs/images/tspb.png` with the v0.6+ dual-pane TUI screenshot and condensed `README.md` and `README.zh-CN.md` to focus on installation, everyday usage, and MCP setup.

## [0.6.1] - 2026-12-29

### Changed

- **Non-blocking asynchronous lifecycle operations (`launch` / `restart` / `stop` / batch stop / port-conflict fix & probe).**
  Moved blocking process-tree termination (`taskkill` / `SIGTERM` grace waits), Maven reactor source-tree snapshotting, subprocess spawning, and OS port-owner lookup (`netstat` / `lsof`) off the TUI event loop onto background worker threads with event-driven dirty wakeups. Pressing `r` / `s` / `Enter` now returns immediately (`<1ms`), showing live `◐ RSTRT` / `◐ STOP..` / `◐ LAUNCH` row states and a header `BUSY…` badge while keeping the service pinned in the active list; `Q` (stop all & quit) now terminates managed processes in parallel.
- **Per-service in-flight guards & action debounce.**
  Prevented duplicate triggers while a service has an in-flight `Launching` / `Restarting` / `Stopping` worker and added an 800ms cooldown window for repeated launch/restart triggers (1500ms for workspace rescan) so rapid double-taps or buffered keypresses cannot double-restart a service.

### Fixed

- **Out-of-bounds panic in `row_key` when a background rescan shrinks the project list.**
  Guarded `self.inv.projects.get(pi)` in `App::row_key` so rescanning a workspace with fewer modules never panics.

## [0.6.0] - 2026-12-29

### Changed

- **Redesigned TUI interaction model for lower cognitive load (`lazygit` / `k9s` / `process-compose` style).**
  Removed the empty-focus `PANES` layer and tmux-style `Ctrl+b` prefix chord: `tspb` now opens directly focused on the **Services** list so `j/k` and `Enter` work immediately. Replaced the 4-panel layout (permanent 26-column `WORKSPACES` sidebar + `DETAIL` box) with a clean dual-pane layout (**Services** + **Live Log**, switchable between `Stacked` and `Split` layouts) with `[1] Services` / `[2] Running` header tabs, a 1-line context summary strip, `Tab` pane switching, and `z` zoom.
- **Consolidated ~45 scattered keys into ~10 core keys + `x` Context Action Palette + `c` Unified Run Configuration Drawer.**
  - **Services core keys**: `j/k`, `Enter` (start / focus running log), `s` stop, `r` restart, `p` Quick Profile/YML Switcher, `c` Unified Run Configuration Drawer, `x` (or `:`) Context Action Palette, `/` inline filter, `Space` multi-select mark.
  - **Live Log core keys** (`less`/`vim` aligned): `j/k` scroll, `g`/`G` top/tail (`FOLLOW`), `/` search + `n`/`N` jump, `L` severity filter, `[`/`]` error jump, `v`/`y`/`Y` copy, `c` clear, `Enter` blank separator line, `S` export, plus right-click menu.
  - **Unified Run Configuration Drawer (`c`)**: merges JDK, Maven, IDEA run config, Profile/YML, custom config file, port override, `build_mode`, Eco mode, VM options, and program args into one dialog with a live effective command preview.
  - **Searchable Context Action Palette (`x` / `:`)**: collects all secondary/power actions (force rebuild, fast no-build launch, open in browser, toggle Eco, cycle build mode, toggle Stacked/Split layout, export log, rescan, stop all) and automatically pins port-conflict resolution (`Kill port :N & Retry`) at the top on `BindException` failures.
  - **One-screen Help (`?`)**: fits the entire keymap cleanly on a single screen without scrolling.
- **Unified service list & intuitive status labels.**
  Deduplicated running services and projects into a single Services table (no duplicate `RUNNING` / `PROJECTS` entries or toolchain clutter in the daily list) and replaced Kanban terminology (`DONE`/`WORKING`/`BLOCKED`) with intuitive lifecycle labels (`RUN` / `BUILD` / `BOOT` / `FAIL` / `STOP` / `EXIT`).
- **Unified build strategy (`build_mode` / `--build`).**
  Consolidated `build_on_launch` and `build_reactor_deps` into `build_mode = "auto" | "skip" | "always"` (and `--build auto|skip|always`), while keeping full backward compatibility with legacy `config.toml` keys (`build_on_launch`, `build_reactor_deps`, `prefix`) and `--no-build` / `--no-build-deps`.

## [0.5.1] - 2026-12-29

### Fixed

- **Activate matching Maven `-P` profiles and JVM system properties when switching YML/profiles.**
  When a switched Spring profile matches a `<profile><id>` declared in the
  module or enclosing parent/reactor `pom.xml` (such as JeecgBoot's
  `dev`/`test`/`prod` resource-filtering profiles), `tspb` now passes
  `-P <profile>` (preserving required reactor profiles like `SpringCloud`) to
  both Stage 1 (`[pre-build]` `mvn install`) and Stage 2 (`spring-boot:run`),
  and includes `maven_profiles` in `ReactorStampKey` so switching profiles
  always re-filters resources. Stage 2 also injects
  `-Dspring.profiles.active=<profile>` (and
  `-Dspring.config.additional-location=file:<path>` for custom YML files) into
  JVM arguments alongside `-Dspring-boot.run.profiles` /
  `-Dspring-boot.run.arguments`, matching IntelliJ IDEA's behavior for
  `bootstrap.yml`, Nacos, Logback, and main classes that omit forwarding
  `args`.

## [0.5.0] - 2026-12-29

### Added

- **YML & Spring Profile config switcher and direct launch (`p`, `--yml`, `--profile`).**
  Press `p` on any project or running service in the TUI to open the **YML /
  Profile Config Picker**, automatically discovering standard profile files
  (`application-<profile>.{yml,yaml,properties}`, `bootstrap-<profile>.*`),
  multi-document `on-profile` rules, `<springProfile>` tags, and custom or
  subdirectory YAML files (e.g. `config/local.yml`,
  `src/main/resources/<env>/application.yml`, `application_*.yml`) while
  ignoring non-Spring files (`docker-compose*`, `swagger*`, `mapper/`, etc.).
  Inside the picker, press `Enter` to select (preserving existing port/VM
  overrides), `R` to switch and launch/restart immediately, `f` to switch and
  fast-launch without compiling, `B` to switch and force-rebuild, or `o` to
  open the Override modal (which also gained a `Config File` field). Active YML
  selection and available config counts are surfaced in the header and `DETAIL`
  pane, and `--launch` / `--scan-only` now support `--yml` / `--config-file`
  and `--profile`.
- **No-build fast launch mode (`f` / `--no-build` / `build_on_launch`).**
  Press `f` for a one-off fast launch that skips Maven reactor pre-build and
  source compilation (`-Dmaven.main.skip=true -Dmaven.test.skip=true` for
  Maven; `-x compileJava ...` for Gradle, while still processing resources),
  or pass `--no-build` / set `build_on_launch = false` to make it the default.
  Automatically falls back to building when compiled classes are missing, and
  `B` always forces a full rebuild.

### Fixed

- **Profile & config-location override precedence.** Switching YML/profile now
  strips conflicting `--spring.profiles.active`, `-Dspring.profiles.active`,
  `-Dspring-boot.run.profiles`, and `--spring.config.(additional-)location`
  flags inherited from IDEA run configurations or global `extra_args`, and
  quotes `--spring.config.additional-location=file:<path>` safely when paths
  contain spaces. Indentation-aware YAML parsing also prevents unrelated keys
  like `hikari.active: true` from being misdetected as Spring profiles.

## [0.4.2] - 2026-12-28

### Fixed

- **Smart Maven reactor pre-build falsely skipped recompilation after source changes.**
  Replaced the depth-limited `latest_reactor_source_mtime` scan (`max_depth(8)` and
  silent `take(25_000)` truncation) with a full-tree `reactor_source_snapshot`
  tracking file count, newest mtime, and an order-independent metadata fingerprint.
  Now detects edits in deep Java/Kotlin package trees, all files under `src/`
  (including templates like `.ftl`/`.html` and packages named `out`/`build`/`bin`/
  `vendor`/`dist`), deletions, and renames; fails safe to rebuild when the scan
  exceeds its safety cap or hits metadata errors. Stamp keys also include JDK,
  Maven, and `extra_args`, and skip only when `latest_mtime < build_started_at`.
- **IDEA `WORKING_DIRECTORY` prevented Maven reactor pre-build discovery.**
  When an IDEA run configuration sets `WORKING_DIRECTORY` to `$PROJECT_DIR$` or a
  non-module subdirectory, Maven now still runs from the module directory to locate
  its enclosing reactor while forwarding `-Dspring-boot.run.workingDirectory=<dir>`
  to preserve the runtime working directory.

## [0.4.1] - 2026-12-25

### Fixed

- **Windows `.cmd`/`.bat` launch failure when both executable path and arguments contain spaces.**
  Switch `wrap_command` to `cmd.exe /S /C` with `CommandExt::raw_arg` and an outer
  quote guard (normalizing `/` to `\`), preventing `cmd.exe` from stripping quotes
  around paths like `C:\Program Files\JetBrains\...\mvn.cmd` when launching with
  `--eco` or spaced `vm_options` / `program_args`.

## [0.4.0] - 2026-12-25

### Added

- **Log search, severity filtering, error jumping & file export.** Inside
  `CONTENT:LOG`, press `/` to search case-insensitively with Unicode-safe match
  highlighting and `n` / `N` to step through hits; press `L` to cycle severity
  filters (`ALL -> WARN+ -> ERROR`) while preserving attached multi-line stack
  traces; press `]` / `[` to jump across errors and exceptions; and press `S`
  (or use the right-click menu) to export the active log stream to a `.log` file.
- **JVM Eco preset & live RSS memory display.** Process scanning now collects
  resident memory (`memory_mb`) for running JVMs and shows per-service RAM and
  total RAM in the header and sidebar. Press `E` (or pass `--eco` / set
  `eco_mode = true`) to launch with low-memory fast-boot flags (`-Xms64m
  -Xmx256m -XX:TieredStopAtLevel=1 -XX:MaxMetaspaceSize=192m
  -Dspring.jmx.enabled=false`).
- **Non-destructive Launch Overrides (`o`) & Spring profile discovery.** Auto-
  discovers profiles from `application-*.{yml,yaml,properties}`,
  `bootstrap-*.{yml,yaml,properties}`, `on-profile`, and `<springProfile>` tags,
  exposing chip toggles plus per-project port, VM options, and program args
  overrides without modifying `pom.xml` or `.idea`.
- **Multi-select batch orchestration (`Space` / `u`), port conflict resolver
  (`K`), and browser shortcut (`O`).** Mark multiple projects to batch start,
  stop (with confirmation), or restart; automatically detect `BindException` /
  `Port N was already in use`, identify the occupying process, and kill &
  relaunch with `K`; open a listening service in the default browser with `O`.
- **Zero-daemon detached session persistence & reattach.** Managed subprocess
  stdout/stderr now write directly to session log files tracked in
  `sessions.toml`, avoiding broken pipes / `SIGPIPE` on detach and letting the
  next `tspb` launch re-attach live console logs for still-running processes.

### Changed

- **Smart Maven reactor pre-build skipping & forced rebuild (`B`).** Tracks
  successful reactor build timestamps and skips redundant `mvn install` runs
  when reactor sources, configs, and POMs are unchanged; press `B` to force a
  fresh pre-build.
- **Event-driven UI wakeups & single-pass log snapshots.** Background log
  tailers mark a dirty flag to wake the render loop immediately when lines
  arrive, and `DETAIL`/`LOG` share one snapshot per frame.
- **Two-phase graceful shutdown, ANSI colour & Windows GB18030 decoding.**
  Stopping managed/external processes attempts graceful termination before
  escalating to force-kill; `SPRING_OUTPUT_ANSI_ENABLED=ALWAYS` preserves
  Spring Boot colours over non-TTY streams (`color_output = true`); Windows
  decodes non-UTF-8 console bytes via GB18030 / ACP fallback to prevent
  mojibake.
- **Expanded IDEA & Gradle support.** Parses IDEA `<envs>`,
  `WORKING_DIRECTORY`, and `<additionalParameters>`, forwards profiles / port /
  VM options for Gradle `bootRun`, makes `r` rescan asynchronously, stops
  excluding `javaw.exe` processes during scanning, and adds Windows
  `System32\tar.exe` / `Expand-Archive` fallback for `tspb update`.

### Fixed

- **Avoid arm64 macOS queue cancellations in CI/Release.** Switched CI and the
  `x86_64-apple-darwin` release job to `macos-15-intel`.

## [0.3.6] - 2026-12-24

### Fixed

- **Honor IDEA project SDK from `.idea/misc.xml`.** Scan
  `ProjectRootManager/@project-jdk-name` from the module's or nearest enclosing
  `.idea/misc.xml` (ignoring empty or non-`JavaSDK` entries) so services without
  an explicit run-configuration `ALTERNATIVE_JRE_PATH` use the project's
  configured SDK instead of whichever matching major version sorts first
  alphabetically (e.g. an unregistered directory under `~/.jdks`).
- **Clear JDK resolution priority & exact SDK name matching.** Resolve JDKs in
  order: explicit user/config pick (`--jdk` / `preferred_jdk` / TUI `J`) >
  IDEA run configuration `ALTERNATIVE_JRE_PATH` > `.idea/misc.xml` project SDK
  > `pom.xml` `<java.version>` > `active_jdk`. Match SDK names by exact full
  name or base name (before ` (`) before falling back to substring matching so
  names like `"1.8"` never collide with `"liberica-1.8"`.

## [0.3.5] - 2026-12-10

### Added

- **IDEA-style `LOG` right-click context menu & Clear All.** Right-clicking
  inside the `LOG` pane opens a popup menu (`Clear All`, `Insert Blank Line`,
  `Copy Line`/`Copy Selection`, `Copy All`, `Scroll to End`); pressing `C` or
  `Ctrl+L` inside `LOG` also clears the active stream immediately.
- **Pressing `Enter` in `LOG` inserts blank separator lines.** Pressing `Enter`
  inside `CONTENT:LOG` appends empty separator lines at the tail and stays in
  `FOLLOW` mode, matching IntelliJ IDEA's console workflow. For external
  `file://` logs, clearing and blank lines are tracked per `(stream, pid)` via
  incremental sequence overlays without modifying log files on disk.

### Changed

- **Auto-follow & click-to-select improvements in `LOG`.** Scrolling down to
  the final line (outside `VISUAL` selection) re-arms `FOLLOW` automatically,
  and left-clicking a log line moves the yank cursor directly to that line.

## [0.3.4] - 2026-12-01

### Added

- **Automatic Maven multi-module reactor pre-build.** Launching or restarting a
  Maven module inside a multi-module reactor now automatically runs an
  incremental upstream build (`mvn -B -pl <module> -am -DskipTests
  -Dspring-boot.repackage.skip=true install`) from the outermost enclosing
  aggregator root before starting `spring-boot:run`, ensuring edits in sibling
  modules (such as `*-api` / `*-biz`) are compiled and installed into the local
  repository. Supports nested `<modules>` and `<profiles>/<profile>/<modules>`
  chains while preserving `<activeByDefault>true</activeByDefault>` profiles,
  and can be disabled via `build_reactor_deps = false` in `config.toml` or
  `--no-build-deps` on the CLI.
- **Live pre-build logs & stage status.** Pre-build output streams directly into
  the `LOG` pane with cyan `[pre-build]` stage markers, `building deps` status
  in `RUNNING` and the status bar, automatic PID handoff into `spring-boot:run`,
  and immediate failure reporting if compilation fails.

### Fixed

- **Eliminated UI stutter on launch, stop, and periodic refresh.** Process
  enumeration (`sysinfo` + `netstat`/`lsof`) now runs on a background worker
  thread instead of blocking the main TUI event loop on launch/stop and every 3
  seconds, so pressing `Enter` immediately switches to live build/startup logs.

## [0.3.3] - 2026-11-25

### Added

- **OS listening port discovery for running processes.** Process scanning now
  collects active TCP listening sockets (`netstat` on Windows / `lsof` on Unix,
  with lightweight caching) alongside command-line `--server.port` flags,
  surfacing Nacos/config-assigned ports (e.g. `:7001`, `:7017`) in `RUNNING`.

### Fixed

- **Maven/Gradle child JVM deduplication across sibling modules.** `RunningApp`
  records OS parent-process chains (`ancestor_pids`), resolves
  `-Dmaven.multiModuleProjectDirectory=` from ancestor Maven launchers, and
  falls back to `@*.argfile` module classpath entries (`target/classes`,
  `build/classes/...`). Managed processes now deduplicate reliably even when
  sibling modules share an identical `@SpringBootApplication` main class and no
  `-Duser.dir=` is set.
- **Switching `RUNNING` services always updates the `LOG` view.** Rows carrying a
  live `pid` no longer inherit the previously viewed service's `selected_log_id`
  when they have no log file of their own, and external processes no longer
  borrow another run's managed buffer via `find_by_project`. Selection moves
  sync target stream state immediately, `find_by_project` prefers active runs,
  and `row_key` keeps `PROJECTS` cursor selection stable across launches.
- **Per-PID log isolation for shared Logback files.** When multiple external
  `[SYSTEM]` services write to the same Logback file (e.g. copied
  `jeecg-system-%d.log` patterns), switching PIDs now resets scroll/follow
  state via `(shown_log_id, shown_log_pid)` and filters lines per service using
  exclusive listening ports (such as `[http-nio-7017-*]` vs `[http-nio-7001-*]`),
  PID markers, unique main class / `spring.application.name`, and attached
  stacktrace continuations, while reporting matched counts in `DETAIL` and `LOG`.

## [0.3.2] - 2026-11-24

### Added

- **Confirmation prompt for stopping running services.** Pressing `s` (or `x`)
  on any live service (whether started inside `tspb` or externally) now prompts
  for confirmation before terminating its process tree; already exited/failed
  entries are still dismissed immediately.
- **IDEA `ALTERNATIVE_JRE_PATH` support.** IDEA run configurations with an
  enabled alternative JRE are matched against discovered JDKs when no manual
  or `--jdk` override is set.

### Fixed

- **Multi-module IDEA run configuration binding & deduplication.** `parse_run_xml`
  now binds `<module name="..." />` entries to their target module and scopes
  Maven/Gradle goal checks to each `<configuration>` block, preventing shared
  main-class modules (e.g. Spring Cloud `-start` vs `-cloud-start` modules) or
  parent aggregator POMs from inheriting another module's configuration.
  `match_running_project` also disambiguates running processes across shared
  main classes and `--wide` checkouts.
- **Shared `logs` directory isolation & config parsing.** External log discovery
  separates module-exclusive folders from shared `../logs` folders so sibling
  services do not hijack each other's log files, avoids attaching file logs to
  idle project rows, parses nested YAML (`spring.application.name`,
  `logging.file.*`) and `.properties` (`=`) files, expands `${user.home}`, and
  caches file lookups across UI frames.
- **Clear stale logs after stopping services.** Stopping an external or managed
  process—or an external process exiting on its own—now clears `selected_log_id`
  and prunes stale `file://` cache entries instead of leaving old logs pinned.
- **TUI JDK picker override.** Selecting a JDK in the TUI (`J` or `Enter` on a
  JDK row) now overrides `<java.version>` auto-selection and accurately reports
  the launched JDK in the status bar.
- **Gradle wrapper, process detection & UI polish.** Gradle projects invoke
  `gradlew`/`gradle` instead of `mvn`; process scanning recognizes Spring Boot
  3.2+ `loader.launch.*` and `-jar` launches while stripping Windows `\\?\`
  prefixes; `SCROLL` mode accounts for CJK display width and word wrapping;
  scrolled list mouse clicks respect list offset; sidebar `Running`/`All` counts
  include managed processes; reader threads get a brief flush window on exit.

## [0.3.1] - 2026-11-23

### Added

- **Live log streaming for external applications.** `tspb` now automatically
  locates active log files for applications started outside the TUI (e.g. from
  IntelliJ IDEA). It inspects `logback-spring.xml` / `logback.xml` rolling file
  patterns (`LOG_HOME`, `LOG_PATH`, `<FileNamePattern>`), Spring configuration
  properties (`logging.file.name`, `logging.file.path`), and conventional `logs`
  directories, scoring candidate files by name tokens and recency.
- The LOG pane displays the matched log file badge (e.g. `[app.log]`), and
  DETAIL reports the file name alongside live line counts.

### Fixed

- **Commented-out annotations are ignored during project scanning.** Comments
  (`//` and `/* */`) in Java and Kotlin source files are stripped before checking
  for `@SpringBootApplication`, preventing commented-out modules from being
  mistakenly listed as runnable.
- **Deduplicated managed applications.** Java processes launched by `tspb`
  runner are deduplicated against system process scans and inherit detected
  ports. Stopping a managed runner instance now cascades termination to child
  JVM processes, and exited/failed runner rows can be cleanly dismissed.
- **Log follow mode visual line wrapping.** In FOLLOW mode, the start line
  index is now computed using visual terminal row budget calculated backwards
  from the tail, ensuring wrapped lines do not push newest log output off-screen.

## [0.3.0] - 2026-11-13

### Added

- **The LOG pane follows the selection.** Moving the cursor onto another
  `RUNNING` entry switches DETAIL and LOG to that stream immediately — no
  `Enter` needed. Streams are matched by pid, so two launch configurations of
  the same module no longer collide.
- **`z` puts a window on its own.** Inside a window, or in PANES once a window is
  highlighted, `z` full-screens it and hides the others; `z` again restores the
  split. `prefix z` keeps working from anywhere.
- **Logs keep the app's colours.** ANSI SGR codes are parsed with
  [`ansi-to-tui`](https://crates.io/crates/ansi-to-tui) into real cell styles, so
  INFO / WARN / ERROR look the way the logger intended. Lines without codes
  (Maven, plain `println`) still use the pane's keyword colouring.
- DETAIL reports the pid, buffered line count and FOLLOW/SCROLL mode of the
  stream currently shown in LOG.

### Fixed

- Opening the LOG pane no longer disables FOLLOW; new lines scroll in on every
  tick and the cursor stays on the tail.
- `y` / `Y` no longer move the cursor or the viewport, and freshly arriving
  output does not drag a frozen view back to the bottom.
- A finished process is reported once instead of appending
  `[process exited: ...]` on every tick until the 2000-line ring buffer held
  nothing else.
- `s` on a process that already exited is a no-op instead of a `taskkill`
  failure with a misleading `[stop requested]` line.
- Colourised output no longer shows its escape parameters as a literal
  `[34mINFO [0;39m` in the pane, the clipboard or `--launch` output.
- An active zoom follows the pane you enter, so `Esc` → pick another window →
  `Enter` shows that window instead of the previously zoomed one.
- A bare `z` now reaches the handler; it used to fall through to `Action::None`.

### Changed

- ANSI styling is parsed per visible line at render time rather than stripped in
  the reader thread, which keeps the original colours and leaves the ring buffer
  byte-for-byte faithful to the child process.

## Earlier releases

- `v0.2.0` — startup progress screen, install scripts, `tspb update` with a
  GitHub mirror fallback.
- `v0.1.1`, `v0.1.0` — first releases: environment/index scanning, one-key
  launch, live log capture, process-tree stop.

[0.3.2]: https://github.com/OriginZero/tspb/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/OriginZero/tspb/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/OriginZero/tspb/compare/v0.2.0...v0.3.0
