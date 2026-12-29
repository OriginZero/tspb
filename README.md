# tspb

**English** | [中文](README.zh-CN.md)

![license](https://img.shields.io/badge/license-MIT-blue)
![rust](https://img.shields.io/badge/rust-1.88%2B-orange)
![platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

A terminal launcher for Spring Boot, written in Rust. It indexes your JDKs, Maven installs and launchable modules, starts one with a single key, and keeps the log right next to it — then gives the memory back when you quit.

The interaction model follows modern TUI conventions (`lazygit`, `k9s`, `process-compose`): one static binary, zero learning curve, **opens directly focused on the Services list**, dual-pane layout (Services + Live Log), `Tab` to switch focus, **~10 core keys + `x` Context Action Palette + `c` Unified Config Drawer**, `/` filtering, mouse support, and detach that leaves apps running.

![tspb UI](docs/images/tspb.png)

> Screenshot: header with `@repo` and `[1] Services` / `[2] Running` tabs, SERVICES table on top, single-line toolchain/main-class context strip, live colorized LIVE LOG below, and context-sensitive footer shortcuts.

## Scope: a low-memory "start it and watch the log" tool

**tspb is not a replacement for IntelliJ IDEA, VS Code, or any other IDE. Its goal is to cut memory usage in the cases where a full IDE is overkill.**

A resident full-featured IDE spends most of its memory on indexing, syntax trees, background compilation and a pile of always-on services — not on the few lines of business code you actually want to run. But plenty of moments don't need any of that:

- You changed one config value or one `@Value` and just want to restart and read the log;
- You run a gateway plus several services plus a scheduled job locally, with a run window per module open in the IDE, and memory is tight;
- You only want to watch logs or boot once more with another profile, without opening an IDE for one process;
- The machine is small (a modest laptop, with a browser, Docker and a database already running).

In those cases tspb is a single binary: no JVM, no indexing service, no background daemon — memory goes back the moment you quit. What it keeps is the part that is actually useful: **start a module, stream its log, do it from the keyboard**.

When you need to edit code, set breakpoints or refactor, go back to your IDE.

### What it does not do

| Not this | Detail |
| --- | --- |
| Edit code | No editor, completion, highlighting or refactoring |
| Debug | No breakpoints, variable inspection or expression evaluation |
| Reshape the build | No project generation, no `pom.xml` edits, no dependency downloads |

### What it does

| This | Detail |
| --- | --- |
| Index the environment | JDK / Maven (including IDEA's bundled JBR and Maven), running Spring Boot processes |
| Find launchable modules | Only modules with a `@SpringBootApplication` main class; parent / aggregator / api / biz modules are excluded |
| Launch with one key | Pick JDK, Maven and an IDEA run configuration; `Enter` runs `spring-boot:run` / `bootRun` |
| Stream logs | Ring buffer plus FOLLOW, scrollable, copyable (line / selection / all) |
| Manage lifetime | Stop, restart, detach, stop-all-and-quit; Windows kills the whole process tree |

## Install

Linux / macOS:

```bash
curl -fsSL https://raw.githubusercontent.com/OriginZero/tspb/main/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/OriginZero/tspb/main/install.ps1 | iex
```

The installer detects the platform and architecture, verifies the release checksum when the release ships `SHA256SUMS.txt`, installs into `~/.local/bin` (`%LOCALAPPDATA%\Programs\tspb` on Windows) and adds that directory to your `PATH` if it is missing.

Rather do it by hand? Every tag ships prebuilt binaries named `tspb-<tag>-<target>`:

| Platform | Target triple |
| --- | --- |
| Windows x86_64 | `x86_64-pc-windows-msvc` (`.zip`) |
| Linux x86_64 | `x86_64-unknown-linux-gnu` (`.tar.gz`) |
| Linux arm64 | `aarch64-unknown-linux-gnu` (`.tar.gz`) |
| macOS Apple silicon | `aarch64-apple-darwin` (`.tar.gz`) |
| macOS Intel | `x86_64-apple-darwin` (`.tar.gz`) |

Or build from source (Rust 1.88+):

```bash
cargo install --path .
```

## Quick start

Run it inside any Spring Boot repository — **no arguments needed**:

```bash
cd /path/to/your-spring-repo
tspb
```

It then:

1. **Indexes the environment** — JDK / Maven from environment variables, `PATH`, common install locations, IDEA's bundled JBR and Maven, and IDEA's `jdk.table.xml`; plus running Spring Boot Java processes.
2. **Locates the repository root** — walks up from the current directory to the `.git` root or the outermost Maven/Gradle aggregator pom. Run it from any submodule and the whole repository is still indexed.
3. **Picks the launchable items** — only modules with a `@SpringBootApplication` main class, excluding parent / aggregator / api / biz dependency modules; `<java.version>` is read to match a JDK, and IDEA run configurations under the repository root `.idea` are bound to their modules.
4. **Opens the TUI ready to act** — opens directly focused on the **Services** pane (no empty pane layer, no prefix chords): `j/k` picks a service, `Enter` starts it (or focuses Live Log if running), `Tab` switches between Services and Live Log, `p` switches Profile/YML, `c` opens the unified Run Configuration drawer, and `x` opens the searchable Context Action Palette.

The `@<directory>` tag in the header shows the indexed repository root next to the `[1] Services` and `[2] Running` tabs, current build mode, and total JVM RAM; the footer displays the core shortcuts for the active pane. If nothing launchable is found, it tells you to change directory or pass `--root`.

## What it scans

| Category | Sources |
| --- | --- |
| JDK / JRE | `JAVA_HOME`, `JDK_HOME`, `java` on `PATH`, `/usr/lib/jvm`, `%ProgramFiles%\Java`, `~/.sdkman`, `~/.jdks`, macOS `Contents/Home` |
| Maven | `MAVEN_HOME` / `M2_HOME` / `M3_HOME`, `mvn` on `PATH`, `/usr/share/maven`, `~/.sdkman` |
| IDEA bundled | `jbr` (JetBrains Runtime), `plugins/maven-plugin/lib/maven3` (older builds: `plugins/maven/lib/maven3`), JDKs registered in `jdk.table.xml` |
| Launch items | `pom.xml` / `build.gradle(.kts)` modules in the repository tree, `@SpringBootApplication` main classes, run configurations from `.idea/runConfigurations/*.xml` and `workspace.xml` |
| Running apps | Spring Boot Java processes (Maven embedder, Gradle daemon and IDEA itself are excluded) |

Versions are never obtained by running `java -version` / `mvn -v`: a JDK version comes from the standard `release` file, a Maven version from the `lib/maven-core-<ver>.jar` filename — fast and side-effect free.

**Multi-module and Spring Cloud specifics:**

- Run configurations often live in the **repository root** `.idea/workspace.xml` (as temporary `type="Application"` entries). The scanner walks up to four levels, binds each configuration to its module by `MAIN_CLASS_NAME`, and never mixes another module's configuration in.
- `<java.version>` / `<maven.compiler.release>` are read from the module pom and its parents, so the JDK whose major version matches is preferred; an explicit `preferred_jdk` or `--jdk` wins.
- Only modules with their own main class are listed. If a repository genuinely has none (Kotlin, generated sources, main class inside a dependency jar), it falls back to listing all Spring modules instead of showing an empty list.

## Build

```bash
cargo build --release
cd /path/to/your-spring-repo
path/to/tspb.exe          # Windows; tspb on Linux/macOS
```

Toolchain: `rust-toolchain.toml` only pins the `stable` channel and the `rustfmt` / `clippy` components, so every platform builds with its own host toolchain — plain `cargo build` works on Windows, Linux and macOS.

> Windows note: the default GNU toolchain (`stable-x86_64-pc-windows-gnu`) lacks `dlltool.exe` on some machines, and `windows-*` crates then fail to link with unresolved symbols. Pin MSVC for your checkout locally — **do not** commit a host-specific channel (it breaks clones on Linux/macOS):
>
> ```bash
> rustup override set stable-x86_64-pc-windows-msvc
> ```

## Command line (non-interactive)

| Flag | Purpose |
| --- | --- |
| `--scan-only` | Print scan root, JDKs / Maven / launch items / running apps — for troubleshooting |
| `--root DIR [DIR...]` | Index these trees instead of auto-locating from cwd |
| `--wide` | Global discovery: configured global roots plus IDEA recent projects (slower, many projects) |
| `--all-modules` | Also list non-launchable parent / library modules |
| `--build MODE` | Unified build strategy: `auto` (default incremental) / `skip` (fast launch) / `always` (full rebuild) |
| `--no-build` | Shorthand for `--build skip` |
| `--no-build-deps` | Skip pre-building Maven reactor dependencies before launch |
| `--eco` | Enable the low-memory fast-boot JVM preset (`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1 ...`) |
| `--max-depth N` | Project scan depth, default 6 (fits multi-module trees) |
| `--launch NAME` | Match one project by name / main class / path, start it, stream its log to stdout |
| `--watch-seconds N` | Observation window for `--launch`, default 90s; the process tree is stopped when it elapses or the app exits |
| `--detach` | Keep the `--launch` process running on exit |
| `--jdk SUBSTRING` | Force a JDK by name, overriding pom version matching |
| `--profile PROFILES` | Activate Spring profile(s) (e.g. `dev` or `dev,local`) |
| `--yml FILE` | Select a discovered YML config (e.g. `application-prod.yml`) or custom file path for `--launch` |
| `--init-config` / `--help` | Write a default config / show help |
| `update` | Replace this binary with a release (`--version TAG`, `--mirror URL`) |

```bash
# Simplest use: go to the repo, open the TUI
cd /path/to/your-spring-repo && tspb

# See what this repository indexed
tspb --scan-only

# Start one module headlessly with live logs (process tree stopped on exit)
tspb --launch your-start-module --watch-seconds 180

# Keep it running: add --detach, or detach from the TUI with q
```

On failure, `--launch` also prints a `diagnosis` block that picks the real root cause out of the log (`Caused by:`, `CommunicationsException`, `BindException`, …) instead of Maven's generic help text.

## MCP Server (for AI Agents)

`tspb mcp` exposes a standard **MCP over stdio (JSON-RPC 2.0)** server so AI coding agents (Claude Code, Cursor, Antigravity, etc.) can discover modules, switch profiles, start/restart/stop services, and read filtered plain-text logs with root-cause diagnosis — with zero daemon overhead.

Add to your MCP client configuration (auto-detects the repository enclosing `cwd` by default — **no hardcoded path required**):

```json
{
  "mcpServers": {
    "tspb": {
      "command": "tspb",
      "args": ["mcp"]
    }
  }
}
```

> If a GUI client starts the MCP server outside the project directory, AI agents can pass an optional `root` argument on any tool call to switch repositories on the fly (or pin a fixed default with `--root /path/to/repo`). By default, disconnecting the MCP client **detaches** running services (persisting live console logs in `sessions.toml` so opening the `tspb` TUI immediately attaches to them). Pass `--stop-on-exit` to stop all MCP-launched services on disconnect.

Exposed tools & resources:

| Tool / Resource | Description |
| --- | --- |
| `list_services` | List launchable modules, discovered profiles/YMLs, live state (`RUN`/`BUILD`/`BOOT`/`FAIL`/`STOP`), PID, ports, RAM, and toolchains |
| `start_service` | Start a service with optional `profile`, `yml`, `port`, `jdk`, `build_mode`, `eco`, `kill_port_conflict`, and `wait_ready_seconds` (returns status, ports, or `diagnosis`) |
| `restart_service` | Gracefully stop an existing managed or workspace-matched instance and relaunch with optional overrides |
| `stop_service` | Gracefully stop a service or all managed services (`all: true`), strictly scoped to the indexed repository |
| `get_logs` | Read ANSI-stripped logs with severity filtering (`all`/`warn`/`error`, keeping stack traces), `search`, `tail`, and incremental `since_line` |
| `resolve_port_conflict` | Identify and stop the process occupying a conflicting port (`BindException`) and optionally relaunch |
| `rescan_workspace` | Re-index modules, toolchains, and running Java processes |
| `tspb://workspace` / `tspb://services/{name}/logs` | Read-only MCP Resources for workspace topology and service logs |

## Updating

```bash
tspb update                        # latest release
tspb update --version v0.1.0       # reinstall a specific release
tspb update --mirror https://ghfast.top/   # same as TSPB_MIRROR=...
```

`update` asks the GitHub API for the latest tag, downloads the archive for your target triple, verifies it against the release `SHA256SUMS.txt` when present, and replaces the running binary (on Windows the old one is parked as `tspb.exe.old` until the next update).

**Mirrors:** by default the direct `github.com` URL is tried first, then each public mirror in `update.rs` (`MIRRORS`) is used as a fallback — handy when GitHub is slow or blocked. Set `TSPB_MIRROR` (or `--mirror`) to pin a single prefix instead; the value is prepended to the real URL verbatim, e.g. `https://ghfast.top/`. `install.sh` and `install.ps1` use the same fallback order.

## Verification

The repository ships automated tests and static checks covering environment scanning, repository-root resolution from cwd, launch-item filtering and the fallback, multi-module IDEA configuration binding, key-event de-duplication, Vim layer navigation, log copy ranges and scrollbar rendering, rendering in every mode, and real process start / log capture / process-tree stop:

```bash
cargo test
cargo clippy --all-targets
cargo build --release
```

CI (`.github/workflows/ci.yml`) runs the same three steps on Windows, macOS and Linux.

`--scan-only` output looks like this; the numbers and paths depend on your machine:

```text
JDK <n> | Maven <n> | Projects <n> | Running <n>
scan roots: <repository root that was indexed>
```

`--launch NAME --watch-seconds N` starts a single module headlessly, streams its log, and cleans up the process tree when the window ends or the app exits — handy for reproducing a failure.

### Startup progress

Scanning IDEA installs, many JDKs/Mavens and a deep multi-module tree can take a few seconds, so the UI opens immediately and shows a progress screen instead of a silently blocked terminal:

- one stage per category, ticked off as the scan advances: `idea → toolchains → projects → processes`;
- a gauge plus a live counter (JDKs / Maven / projects / directories visited) and the directory currently being walked;
- `Esc` (or `q` / `ctrl+c`) aborts before anything is launched.

The scan runs on a worker thread; the TUI is swapped in as soon as the inventory is ready. `--scan-only` / `--launch` skip the splash and scan synchronously.

## Interaction (modern dual-pane TUI)

> One key press produces exactly one action: Windows key-up events and enhanced-terminal auto-repeats are dropped before the state machine, so `j/k` never skips two rows, `/` never doubles characters, and `Enter` never starts two processes.

Design principle: **~10 high-frequency keys directly on the keyboard, every power/secondary action inside the searchable `x` Action Palette, and all toolchain/override settings consolidated in the `c` Run Configuration Drawer**. Press `?` to see the entire keymap on one screen without scrolling.

### Global keys

| Key | Action |
| --- | --- |
| `Tab` | Switch focus between **Services** and **Live Log** |
| `1` / `2` | Switch view tab: `[1] Services` (deduplicated unified list) / `[2] Running` |
| `z` | Zoom / restore the active pane |
| `x` or `:` | Open the searchable **Context Action Palette** (auto-pins port-conflict fix on failure) |
| `?` | Toggle the 1-screen keymap reference |
| `q` / `Q` / `Ctrl+C` | Detach (keep running) / Stop all managed apps & quit / Quit |

### Services pane (default focus on startup)

| Key | Action |
| --- | --- |
| `j` / `k` (`↓` / `↑`) | Move selection (Live Log follows immediately) |
| `Enter` | Start service (or batch start marked); if already running, focus its Live Log |
| `s` / `r` | Stop (asks first when running) / Restart selected or marked services |
| `p` | Open **Quick Profile / YML Switcher** (`Enter` apply, `r` apply & restart, `c` full config) |
| `c` | Open **Unified Run Configuration Drawer** (Profile/YML, config file, port, JDK, Maven, IDEA run config, `build_mode`, Eco mode, VM/program args + live command preview) |
| `/` | Inline filter services (`Enter` keep, `Esc` clear) |
| `Space` | Toggle multi-select mark for batch start / restart / stop |
| `Esc` | Clear filter / marks / zoom |

### Context Action Palette (`x` or `:`)

All secondary and power actions live in one searchable menu — zero memorization:

- **Port Conflict Resolver (auto-pinned)**: when a launch fails with `BindException`, `Kill port :N & Retry` is pinned at the top
- **Force Rebuild & Launch** (one-off `always`) / **Fast Launch — Skip Compile** (one-off `skip`)
- **Open in Browser** (`http://localhost:<port>`)
- **Toggle JVM Eco Mode** (`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1`)
- **Cycle Build Mode** (`auto` → `skip` → `always`)
- **Toggle Layout** (`Stacked` top/bottom ↔ `Split` side-by-side)
- **Export Log** / **Insert Blank Line** / **Clear Log** / **Rescan Workspace** / **Clear Marks** / **Stop All & Quit**

### Live Log (`less` / `vim` muscle memory)

Every launched service owns an isolated ring buffer (`log_capacity` lines) and the log pane follows the selected service automatically. New output tails in `FOLLOW`; manual scrolling freezes in `SCROLL` and **copying never scrolls the viewport**. `G` jumps to the tail and re-arms `FOLLOW`. ANSI SGR sequences are rendered via [ansi-to-tui](https://crates.io/crates/ansi-to-tui) and flattened to plain text on copy/export.

| Key | Action |
| --- | --- |
| `j` / `k`, `h` / `l` | Move line cursor / Page up & down |
| `g` / `G` (`End` / `F`) | First line / Tail & re-arm `FOLLOW` |
| `/` then `n` / `N` | Search active log (case-insensitive highlight) and step next / previous match |
| `L` | Cycle severity filter (`ALL → WARN+ → ERROR`), preserving attached stack traces |
| `]` / `[` | Jump to next / previous `ERROR` or `Exception` line |
| `v` / `y` / `Y` | Visual line range / Copy line or selection / Copy all |
| `c` / `Ctrl+L` / Right-click | Clear active log / Open IDEA-style LOG context menu |
| `Enter` | Insert blank separator line at tail |
| `S` | Export active log stream to a local `.log` file |
| `Esc` | Cancel VISUAL / clear log search / return focus to Services |

Status markers: `● RUN` running, `◐ BUILD` / `◐ BOOT` building or starting, `✖ FAIL` failed, `○ STOP` idle/stopped, `⊘ EXIT` exited.

## Launching an app

1. Run `tspb` in your repository; it opens directly focused on the Services list.
2. Move with `j/k` or filter with `/`. Press `p` to switch Profile/YML, or `c` to adjust JDK / Maven / Port / Build Mode / VM options.
3. Press `Enter`; tspb launches the module (wrapping `.cmd` via `cmd.exe /C` on Windows):

```
mvn.cmd spring-boot:run \
  -Dspring-boot.run.main-class=<main class from the IDEA config> \
  -Dspring-boot.run.profiles=... \
  -Dspring-boot.run.jvmArguments=... \
  -Dspring-boot.run.arguments=...
```

A `mvnw` / `mvnw.cmd` wrapper in the project wins over a global Maven. Before launching it injects `JAVA_HOME`, prepends `<jdk>/bin` to `PATH`, sets `MAVEN_HOME` / `M2_HOME`, and strips inherited `JAVA_TOOL_OPTIONS` / `_JAVA_OPTIONS`.

4. Live logs stream immediately below; `Started ... in ... seconds` flips status to `● RUN`. Press `Tab` to scroll, search, filter, or copy logs.
5. `s` stops, `r` restarts, `q` detaches. Managed processes write directly to session log files on disk rather than anonymous pipes, so detaching never causes `SIGPIPE` and reopening `tspb` automatically re-attaches live console logs without a daemon.

## Configuration

`tspb --init-config` prints the config path (Windows: `%APPDATA%\tspb\config.toml`). Most workflows need **no config at all**; see [`config.example.toml`](./config.example.toml):

| Field | Meaning |
| --- | --- |
| `scan_roots` | Project roots to index; **empty (default) = auto-detect the repository containing cwd** |
| `preferred_jdk` / `preferred_maven` | Default toolchain (unset auto-matches from `.idea` / `pom.xml`) |
| `build_mode` | Unified build strategy: `auto` (smart incremental), `skip` (fast launch, falls back if classes missing), `always` (full reactor rebuild) |
| `eco_mode` | Default false: low-memory fast-boot JVM preset (`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1 ...`) |
| `log_capacity` | Log ring-buffer lines per managed process (default 2000) |
| `extra_args` | Extra arguments appended to every launch |

> Legacy `config.toml` keys (`build_on_launch`, `build_reactor_deps`, `max_depth`, `skip_jbr`, `color_output`) remain supported for backward compatibility.

## Known limitations

- **Logs of external processes cannot be captured**: a JVM started by IDEA or from a shell owns its own console, so the TUI only shows its command line. Stop it with `s`, or select the project and let the TUI start it to get live logs.
- **External dependencies are yours to provide**: databases, Redis, Nacos, service registries and so on are decided by the project's configuration. tspb only starts the process with the selected JDK / Maven and shows its log; it does not check whether those dependencies are up.
- On Windows, stopping uses `taskkill /PID /T /F`, which force-kills the whole process tree; on Unix `SIGTERM` goes to the process group.
- Maven output in the system GBK encoding may look garbled; add `-Dfile.encoding=UTF-8` to `extra_args`, or configure UTF-8 logging in Spring Boot.
- Gradle projects get basic detection and `bootRun`; parsing of IDEA Gradle run configurations is simpler than for Maven.
- Project scans are capped at 400 entries; for large monorepos lower `max_depth` or narrow the scope with `--root`.
- The process list refreshes every 3 seconds (projects are not re-scanned); use `r` for a full rescan.

## Code layout

```
src/
├── main.rs           CLI (incl. --launch smoke mode), raw mode, event loop, panic recovery
├── app.rs            State machine: view/focus/filter/prefix/picker/confirm, JDK version matching
├── event.rs          Key translation (prefix state machine + direct keys + mouse)
├── ui.rs             ratatui rendering: sidebar / list / detail / log pane / overlays
├── progress.rs       Startup scan progress: shared state, staged gauge, splash screen
├── runner.rs         Process start, stop, log capture, detach
├── config.rs         TOML config, cwd repository-root resolution, global roots
├── model.rs          Data structures and state enums
├── scan/
│   ├── env.rs        Environment variables / PATH / install directories
│   ├── idea.rs       IDEA install, bundled JBR/Maven, XML configs
│   ├── project.rs    Repository root, launchable filter, main class, java.version, IDEA run configs
│   └── process.rs    Running Spring Boot processes
├── clipboard.rs      System clipboard with temp-file fallback
├── update.rs         tspb update: GitHub release download, checksum, binary replace
└── tests.rs          36 tests (real process start/log/stop, two-service log switching, ANSI styling, Vim layers, log copy, rendering, cwd resolution, key de-duplication, startup progress)
```

## Contributing

```bash
cargo fmt --all
cargo clippy --all-targets
cargo test
```

Make these three pass locally before opening a PR; CI runs them again on all three platforms. Change history lives in [`CHANGELOG.md`](./CHANGELOG.md); key-binding or layout changes must update the tables in both `README.md` and `README.zh-CN.md`.

## License

[MIT](./LICENSE)
