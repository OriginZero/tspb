# tspb

**English** | [中文](README.zh-CN.md)

![license](https://img.shields.io/badge/license-MIT-blue)
![rust](https://img.shields.io/badge/rust-1.88%2B-orange)
![platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

A lightweight terminal launcher for Spring Boot, written in Rust. Auto-detects your JDKs, Maven/Gradle, IDEA run configurations, and launchable `@SpringBootApplication` modules — start services with one key, stream live logs beside them, and free all memory on quit.

![tspb UI](docs/images/tspb.png)

## Install

**Linux / macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/OriginZero/tspb/main/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/OriginZero/tspb/main/install.ps1 | iex
```

Or download a prebuilt archive from [Releases](https://github.com/OriginZero/tspb/releases), or build from source (Rust 1.88+):

```bash
cargo install --path .
```

**Update**

```bash
tspb update                                # latest release
tspb update --mirror https://ghfast.top/   # optional mirror prefix
```

## Usage

Run `tspb` anywhere inside a Spring Boot repository — **no arguments or config needed**:

```bash
cd /path/to/your-spring-repo
tspb
```

It automatically locates the repository root, matches JDK versions from `.idea` / `pom.xml`, and opens directly on the Services list.

### Core Shortcuts

Press `?` in-app for the full keymap, or `x` for the searchable Action Palette (port-conflict kill & retry, force rebuild / fast skip-compile launch, JVM Eco mode, open in browser, layout toggle, log export, rescan).

| Key | Action |
| --- | --- |
| `j` / `k`, `Tab` | Select service / switch focus between **Services** and **Live Log** |
| `1` / `2` | Switch `[1] Services` and `[2] Running` tabs |
| `Enter` | Start service (or focus Live Log if already running) |
| `s` / `r` | Stop / Restart selected or marked services |
| `p` / `c` | Quick switch Profile & YML / Open Run Configuration drawer (JDK, Maven, Port, Build Mode, VM args) |
| `/` / `Space` | Filter list / Multi-select for batch start, restart, or stop |
| `x` / `z` | Context Action Palette / Zoom active pane |
| `q` / `Q` | Detach (keep apps running & re-attach logs next time) / Stop all & quit |

**In Live Log (`Tab`):** `g`/`G` top/follow tail, `/` search (`n`/`N`), `L` filter level (`ALL`/`WARN+`/`ERROR`), `]`/`[` jump errors, `v`/`y`/`Y` select & copy, `S` export `.log`.

### Common CLI Flags

```bash
tspb --scan-only                                 # inspect detected JDKs, Maven, modules, and running apps
tspb --launch my-service --profile dev           # run headlessly with live logs (add --detach to keep running)
tspb --build skip                                # build mode: auto (default) | skip | always
tspb --root /path/to/repo                        # override repository root
tspb --help                                      # show all options
```

## MCP Server (AI Agents)

`tspb mcp` exposes a standard **MCP over stdio (JSON-RPC 2.0)** server so AI agents (Claude Code, Cursor, Antigravity, etc.) can inspect, start, restart, stop services, resolve port conflicts, and read filtered logs with root-cause diagnosis.

Add to your MCP client config (auto-detects the repo from `cwd` — no hardcoded path needed):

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

- **Dynamic workspace:** any tool accepts an optional `root` path to switch repositories on the fly (or pin a default via `--root /path/to/repo`).
- **Session handoff:** services stay running on disconnect by default and share live logs with the `tspb` TUI; pass `--stop-on-exit` to stop MCP-launched services on disconnect.

| Tool / Resource | Description |
| --- | --- |
| `list_services` | List modules, profiles/YMLs, status (`RUN`/`BUILD`/`BOOT`/`FAIL`/`STOP`), PID, ports, and RAM |
| `start_service` | Start a module (`profile`, `yml`, `port`, `jdk`, `build_mode`, `eco`, `kill_port_conflict`, `wait_ready_seconds`) |
| `restart_service` | Stop an existing instance and relaunch with optional overrides |
| `stop_service` | Stop a service or all managed services (`all: true`) within the workspace |
| `get_logs` | Read ANSI-stripped logs (`level`: `all`/`warn`/`error`, `search`, `tail`, `since_line`) |
| `resolve_port_conflict` | Free a conflicting port (`BindException`) and optionally relaunch |
| `rescan_workspace` | Re-index modules, toolchains, and running processes |
| `tspb://workspace` · `tspb://services/{name}/logs` | Read-only MCP resources for workspace state and service logs |

## Configuration

Zero configuration is required for daily use. Run `tspb --init-config` to generate a `config.toml` (see [`config.example.toml`](./config.example.toml) for options like `preferred_jdk`, `build_mode`, `eco_mode`, and `extra_args`).

## License

[MIT](./LICENSE) · [Changelog](./CHANGELOG.md)
