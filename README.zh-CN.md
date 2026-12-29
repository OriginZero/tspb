# tspb

[English](README.md) | **中文**

![license](https://img.shields.io/badge/license-MIT-blue)
![rust](https://img.shields.io/badge/rust-1.88%2B-orange)
![platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

用 Rust 编写的轻量级 Spring Boot 终端启动器。自动识别本机 JDK、Maven/Gradle、IDEA 启动配置与 `@SpringBootApplication` 可启动模块，一键启停、实时看日志，退出即释放内存。

![tspb 主界面](docs/images/tspb.png)

## 安装

**Linux / macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/OriginZero/tspb/main/install.sh | sh
```

**Windows（PowerShell）**

```powershell
irm https://raw.githubusercontent.com/OriginZero/tspb/main/install.ps1 | iex
```

也可从 [Releases](https://github.com/OriginZero/tspb/releases) 下载预编译包，或从源码安装（需 Rust 1.88+）：

```bash
cargo install --path .
```

**更新**

```bash
tspb update                                # 更新到最新版本
tspb update --mirror https://ghfast.top/   # 可选镜像加速前缀
```

## 使用

在任意 Spring Boot 仓库目录直接运行，**无需任何参数或配置**：

```bash
cd /path/to/your-spring-repo
tspb
```

工具会自动向上定位仓库根、按 `.idea` / `pom.xml` 匹配 JDK，并直接聚焦到服务列表。

### 常用快捷键

界面内按 `?` 可查看一屏完整键位，按 `x` 打开可搜索的动作菜单（端口冲突一键杀进程重试、强制重编/跳过编译快启、Eco 省内存模式、浏览器打开、布局切换、导出日志、重扫仓库）。

| 键 | 动作 |
| --- | --- |
| `j` / `k`、`Tab` | 选择服务 / 在 **Services** 与 **Live Log** 间切换焦点 |
| `1` / `2` | 切换 `[1] Services` 与 `[2] Running` 标签 |
| `Enter` | 启动服务（已在运行时直接聚焦到实时日志） |
| `s` / `r` | 停止 / 重启选中或已勾选服务 |
| `p` / `c` | 快切 Profile 与 YML / 打开运行配置抽屉（JDK、Maven、端口、构建模式、VM 参数） |
| `/` / `Space` | 过滤列表 / 多选以批量启动、重启或停止 |
| `x` / `z` | 上下文动作菜单 / 全屏或还原当前面板 |
| `q` / `Q` | detach 退出（进程后台保活，下次打开自动续接日志） / 全停并退出 |

**日志区常用键（`Tab` 切入）：** `g`/`G` 首行/跟踪尾部，`/` 搜索（`n`/`N`），`L` 按级别过滤（`ALL`/`WARN+`/`ERROR`），`]`/`[` 跳转错误，`v`/`y`/`Y` 选择与复制，`S` 导出 `.log`。

### 常用命令行参数

```bash
tspb --scan-only                                 # 查看扫描到的 JDK、Maven、模块与运行中进程
tspb --launch my-service --profile dev           # 无界面启动并输出日志（加 --detach 可后台保活）
tspb --build skip                                # 构建模式：auto（默认）| skip | always
tspb --root /path/to/repo                        # 手动指定仓库根目录
tspb --help                                      # 查看全部参数
```

## MCP Server（AI Agents）

`tspb mcp` 提供标准 **MCP over stdio（JSON-RPC 2.0）** 接口，供 Claude Code、Cursor、Antigravity 等 AI Agent 直接查看、启停、重启 Spring Boot 服务、处理端口冲突并读取去噪日志与报错根因。

在 MCP 客户端配置中加入（默认自动识别当前工作目录 `cwd` 所在仓库，**无需写死路径**）：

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

- **动态切换仓库**：所有工具均支持可选 `root` 参数按需切换目标仓库（也可用 `--root /path/to/repo` 固定默认路径）。
- **与 TUI 共享会话**：断开 MCP 连接时默认 detach 保活，并实时记录会话日志，打开 `tspb` 即可接管查看；如需断开自动停服，追加 `--stop-on-exit`。

| Tool / Resource | 说明 |
| --- | --- |
| `list_services` | 列出可启动模块、Profile/YML、实时状态（`RUN`/`BUILD`/`BOOT`/`FAIL`/`STOP`）、PID、端口与内存 |
| `start_service` | 启动服务（支持 `profile`/`yml`/`port`/`jdk`/`build_mode`/`eco`/`kill_port_conflict`/`wait_ready_seconds`） |
| `restart_service` | 停止现有实例并按可选覆盖参数重新拉起 |
| `stop_service` | 停止指定服务或全部托管服务（`all: true`），作用域严格限定在当前仓库 |
| `get_logs` | 读取去 ANSI 纯文本日志（支持 `level`: `all`/`warn`/`error`、`search`、`tail`、`since_line`） |
| `resolve_port_conflict` | 释放 `BindException` 冲突端口并可选自动重拉 |
| `rescan_workspace` | 重新扫描模块、工具链与运行中进程 |
| `tspb://workspace` · `tspb://services/{name}/logs` | 只读 MCP 资源，暴露工作区状态与服务日志 |

## 配置

日常使用零配置即可。如需自定义默认值，可执行 `tspb --init-config` 生成 `config.toml`（字段示例见 [`config.example.toml`](./config.example.toml)，如 `preferred_jdk`、`build_mode`、`eco_mode`、`extra_args`）。

## 许可证

[MIT](./LICENSE) · [更新日志](./CHANGELOG.md)
