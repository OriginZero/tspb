# tspb

[English](README.md) | **中文**

![license](https://img.shields.io/badge/license-MIT-blue)
![rust](https://img.shields.io/badge/rust-1.88%2B-orange)
![platform](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-lightgrey)

用 Rust 写的 Spring Boot 终端启动器。在仓库里索引 JDK / Maven / 可启动模块，一个键拉起进程，日志就在旁边，退出即释放内存。

交互模型对齐 `lazygit` / `k9s` / `process-compose` 的现代 TUI 规范：单二进制、零前置学习成本、**打开即聚焦服务列表**、双区布局（Services + Live Log）、`Tab` 切焦点、**约 10 个核心高频键 + `x` 上下文动作菜单 + `c` 统一配置抽屉**、`/` 过滤、鼠标可用、detach 后进程继续运行。

![tspb 主界面](docs/images/tspb.png)

> 截图：顶部 `@仓库名` 与 `[1] Services` / `[2] Running` 标签、上方 SERVICES 服务列表、单行工具链/主类上下文条、下方实时 LIVE LOG，以及底部当前焦点快捷键提示。

## 定位：省内存的「启动 + 看日志」工具

**tspb 不是 IDEA、VS Code 或任何 IDE 的替代品，目标是部分场景下减少内存开支。**

一个常驻的全功能 IDE，内存大头是索引、语法树、后台编译和一堆一直开着的服务，而不是你要跑的那几行业务代码。但很多时候你根本不需要这些能力：

- 只改了一个配置项或一行 `@Value`，想重启服务看日志；
- 本地要同时跑网关 + 多个服务 + 定时任务，IDE 里挂着好几个运行窗口，内存吃紧；
- 只想看日志、换个 profile 再起一次，不想为一个进程开整个 IDE；
- 机器内存有限（低配笔记本、同时开着浏览器 / Docker / 数据库）。

这些场景里，tspb 是一个单文件二进制：没有 JVM、没有索引服务、没有常驻后台，退出即释放，同时保留真正用得上的三件事——**按模块启动、实时日志、快捷键**。

需要写代码、断点调试、重构的时候，回 IDE 就好。

### 它不做什么

| 不做 | 说明 |
| --- | --- |
| 编辑代码 | 没有编辑器、补全、语法高亮、重构 |
| 调试 | 没有断点、变量查看、条件求值 |
| 改造工程 | 不生成工程、不改 `pom.xml`、不下载依赖 |

### 它做什么

| 做 | 说明 |
| --- | --- |
| 索引环境 | JDK / Maven（含 IDEA 内置 JBR 与 Maven）、运行中的 Spring Boot 进程 |
| 挑出可启动模块 | 只列含 `@SpringBootApplication` 主类的模块，自动排除 parent / aggregator / api / biz |
| 一键启动 | 选 JDK、选 Maven、选 IDEA run configuration，`Enter` 拉起 `spring-boot:run` / `bootRun` |
| 实时日志 | ring buffer + FOLLOW，可滚动、可复制（行 / 选区 / 全部） |
| 生命周期 | 停止 / 重启 / detach / 停止全部退出，Windows 杀整棵进程树 |

## 安装

Linux / macOS：

```bash
curl -fsSL https://raw.githubusercontent.com/OriginZero/tspb/main/install.sh | sh
```

Windows（PowerShell）：

```powershell
irm https://raw.githubusercontent.com/OriginZero/tspb/main/install.ps1 | iex
```

安装脚本会检测平台与架构，release 带 `SHA256SUMS.txt` 时校验哈希，装到 `~/.local/bin`（Windows 为 `%LOCALAPPDATA%\Programs\tspb`），该目录不在 `PATH` 里时会自动加上。

想手动安装也行，每个 tag 都会附带按 `tspb-<tag>-<target>` 命名的预编译包：

| 平台 | target |
| --- | --- |
| Windows x86_64 | `x86_64-pc-windows-msvc`（`.zip`） |
| Linux x86_64 | `x86_64-unknown-linux-gnu`（`.tar.gz`） |
| Linux arm64 | `aarch64-unknown-linux-gnu`（`.tar.gz`） |
| macOS Apple silicon | `aarch64-apple-darwin`（`.tar.gz`） |
| macOS Intel | `x86_64-apple-darwin`（`.tar.gz`） |

从源码安装（需要 Rust 1.88+）：

```bash
cargo install --path .
```

## 快速开始

在任意 Spring Boot 仓库里直接执行，**不需要任何参数**：

```bash
cd /path/to/your-spring-repo
tspb
```

程序会依次：

1. **索引环境** — 扫描 JDK / Maven（环境变量、PATH、常见安装目录、IDEA 内置 JBR 与 Maven、IDEA `jdk.table.xml`），以及正在运行的 Spring Boot Java 进程。
2. **定位仓库根** — 从当前目录向上回溯到 `.git` 根目录或最外层的 Maven/Gradle 聚合 pom；在任意子模块目录里执行，索引范围仍是整个仓库。
3. **挑出可启动项** — 只列出含 `@SpringBootApplication` 主类的模块，自动排除 parent / aggregator / api / biz 这类不能启动的依赖模块；读取 `<java.version>` 匹配 JDK，绑定仓库根 `.idea` 里的 IDEA 启动配置。
4. **进入 TUI 直接启动** — 开箱即聚焦 **Services** 列表（无空态层、无 prefix 组合键）：`j/k` 选模块，`Enter` 直接启动（运行中则聚焦日志），`Tab` 在 Services 与 Live Log 间切换，`p` 切 Profile/YML，`c` 打开统一运行配置抽屉，`x` 打开上下文动作菜单（含强制重编、跳过编译快启、杀端口冲突重试、Eco 模式等全部进阶动作）。

顶部标题栏的 `@<目录名>` 是本次索引的仓库根，旁边是 `[1] Services` / `[2] Running` 两个轻量标签及当前构建模式与总内存；底部状态栏实时提示当前焦点的核心快捷键。若一个启动项都没找到，会提示换目录或用 `--root`。

## 它扫什么

| 类别 | 来源 |
| --- | --- |
| JDK / JRE | `JAVA_HOME`、`JDK_HOME`、`PATH` 中的 java、`/usr/lib/jvm`、`%ProgramFiles%\Java`、`~/.sdkman`、`~/.jdks`、macOS `Contents/Home` |
| Maven | `MAVEN_HOME`/`M2_HOME`/`M3_HOME`、`PATH` 中的 mvn、`/usr/share/maven`、`~/.sdkman` |
| IDEA 内置 | 安装目录下的 `jbr`（JetBrains Runtime）、`plugins/maven-plugin/lib/maven3`（老版本 `plugins/maven/lib/maven3`）、`jdk.table.xml` 中登记的 JDK |
| Spring Boot 启动项 | 当前仓库树下的 `pom.xml` / `build.gradle(.kts)` 模块、`@SpringBootApplication` 主类、仓库根 `.idea/runConfigurations/*.xml` 与 `workspace.xml` 中的启动项 |
| 运行中的应用 | Spring Boot Java 进程（自动排除 Maven embedder、Gradle daemon、IDEA 自身） |

版本不通过执行 `java -version` / `mvn -v` 获取：JDK 读标准 `release` 文件，Maven 读 `lib/maven-core-<ver>.jar` 文件名，扫描快且无副作用。

**多模块 / Spring Cloud 特别处理：**

- 启动配置常放在**仓库根** `.idea/workspace.xml`（且是 `type="Application"` 的临时配置），扫描器会向上最多 4 层查找，并按 `MAIN_CLASS_NAME` 把配置绑定到对应模块，不会把别的模块配置串进来。
- 从当前 pom 及其父 pom 读取 `<java.version>` / `<maven.compiler.release>`，启动该模块时优先选用主版本匹配的 JDK；显式 `preferred_jdk` 或 `--jdk` 优先。
- 只收录有自定义主类的模块。若整个仓库确实一个主类都没有（Kotlin / 生成源码 / 主类在依赖 jar 中），会自动回退成「列出所有 Spring 模块」，避免空白列表。

## 构建

```bash
cargo build --release
cd /path/to/your-spring-repo
path/to/tspb.exe          # Windows；Linux/macOS 为 tspb
```

工具链说明：仓库里的 `rust-toolchain.toml` 只固定 `stable` 通道与 `rustfmt` / `clippy` 组件，各平台都用本机工具链，Windows / Linux / macOS 直接 `cargo build` 即可。

> Windows 注意：默认的 GNU 工具链（`stable-x86_64-pc-windows-gnu`）在某些机器上缺少 `dlltool.exe`，`windows-*` crate 链接时会报未解析符号。此时在本地为该目录固定 MSVC 工具链，**不要**把 host 相关的 channel 提交到仓库（会让 Linux/macOS clone 后无法构建）：
>
> ```bash
> rustup override set stable-x86_64-pc-windows-msvc
> ```

## 命令行（非交互）

| 参数 | 说明 |
| --- | --- |
| `--scan-only` | 打印扫描根、JDK / Maven / 启动项 / 运行中应用，用于排障 |
| `--root DIR [DIR...]` | 显式指定索引目录树，覆盖 cwd 自动定位 |
| `--wide` | 恢复全局发现：扫描配置的全局目录 + IDEA 最近项目（较慢，项目多） |
| `--all-modules` | 同时列出 parent / library 等不可启动模块，用于排障 |
| `--build MODE` | 统一构建策略：`auto`（默认按需增量） / `skip`（跳过编译快启） / `always`（每次完整重编） |
| `--no-build` | 等价于 `--build skip` |
| `--no-build-deps` | 启动前跳过多模块 Maven 上游依赖预构建 |
| `--eco` | 开启低内存快速启动 JVM 预设（`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1 ...`） |
| `--max-depth N` | 项目扫描深度，默认 6（适配多模块树） |
| `--launch NAME` | 按项目名/主类/路径匹配一个项目，启动并把日志实时打到 stdout |
| `--watch-seconds N` | `--launch` 的观察窗口，默认 90 秒；到时（或进程退出）停止进程树 |
| `--detach` | `--launch` 结束时保留进程继续运行 |
| `--jdk SUBSTRING` | 按名称强制指定 JDK，覆盖 pom 版本匹配 |
| `--profile PROFILES` | 激活指定 Spring Profile（如 `dev` 或 `dev,local`） |
| `--yml FILE` | 为 `--launch` 指定要切换的 YML 配置（如 `application-prod.yml` 或自定义 `.yml` 路径） |
| `--init-config` / `--help` | 生成默认配置 / 查看帮助 |
| `update` | 更新到最新 release（`--version TAG`、`--mirror URL`） |

```bash
# 最简单的用法：进目录，直接开 TUI
cd /path/to/your-spring-repo && tspb

# 先看这个仓库索引出了什么
tspb --scan-only

# 无界面启动一个模块，实时看日志（用完自动停掉进程树）
tspb --launch your-start-module --watch-seconds 180

# 想常驻：加 --detach，或直接用 TUI（q detach）
```

`--launch` 在失败时会额外打印 `diagnosis`，从日志里挑出 `Caused by:` / `CommunicationsException` / `BindException` 等根因行，而不是 Maven 的通用帮助文本。

## MCP Server（供 AI Agents 控制）

`tspb mcp` 通过标准 **MCP over stdio（JSON-RPC 2.0）** 暴露本地 Spring Boot 运行时，让 Claude Code、Cursor、Antigravity 等 AI Agent 直接发现模块、切换 Profile、启动/重启/停止服务并拉取去噪后的日志与报错根因，无需引入守护进程。

在 MCP 客户端配置中添加（默认自动读取启动目录 `cwd` 所在仓库，**无需写死路径**）：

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

> 若客户端在全局主目录启动且 `cwd` 不在项目内，AI Agent 也可在调用工具时动态传入可选参数 `root` 切换到目标仓库（或按需在 `args` 里加 `--root /path/to/repo` 固定根目录）。默认在 MCP 会话断开时 **detach 保活**（已启动服务继续运行，且实时写入 `sessions.toml`，随时打开 `tspb` TUI 即可接管查看实时日志）；若希望随会话结束自动停服，可追加 `--stop-on-exit`。

暴露的工具与资源：

| Tool / Resource | 说明 |
| --- | --- |
| `list_services` | 列出所有可启动模块、可用 Profile/YML、实时状态（`RUN`/`BUILD`/`BOOT`/`FAIL`/`STOP`）、PID、端口、内存与工具链 |
| `start_service` | 按模块名启动（支持 `profile`/`yml`/`port`/`jdk`/`build_mode`/`eco`/`kill_port_conflict`/`wait_ready_seconds`），默认等待就绪或返回根因 `diagnosis` |
| `restart_service` | 优雅停止现有实例（托管或仓库内外部进程）并按新参数重新拉起 |
| `stop_service` | 优雅停止指定服务或全部托管服务（`all: true`），作用域限定在当前仓库服务，防止误杀无关进程 |
| `get_logs` | 拉取去 ANSI 纯文本日志，支持 `level`（`all`/`warn`/`error`，自动保留异常栈）、`search`、`tail` 与增量 `since_line` |
| `resolve_port_conflict` | 识别失败日志中的 `BindException` 端口占用进程，释放端口并可选自动重拉 |
| `rescan_workspace` | 重新扫描仓库模块、工具链与运行中进程 |
| `tspb://workspace` / `tspb://services/{name}/logs` | 只读 MCP Resources，供客户端直接挂载工作区拓扑与服务日志 |

## 更新

```bash
tspb update                              # 最新版本
tspb update --version v0.1.0             # 重装指定版本
tspb update --mirror https://ghfast.top/ # 等价于 TSPB_MIRROR=...
```

`update` 会向 GitHub API 查最新 tag，下载对应 target 的压缩包，release 提供 `SHA256SUMS.txt` 时先校验哈希，然后替换当前可执行文件（Windows 上旧文件先改名成 `tspb.exe.old`，下次更新时清理）。

**镜像加速：** 默认先直连 `github.com`，失败后依次尝试 `update.rs` 里 `MIRRORS` 列出的公共镜像，适合 GitHub 慢或被墙的网络；设置 `TSPB_MIRROR`（或 `--mirror`）则只走指定的前缀，值会被原样拼在真实 URL 前面，例如 `https://ghfast.top/`。`install.sh` 与 `install.ps1` 使用同样的顺序。

## 验证

仓库自带自动化测试与静态检查，覆盖环境扫描、cwd 仓库根定位、启动项过滤与兜底、多模块 IDEA 配置绑定、按键去重、Vim 两层导航、日志复制范围与滚动条渲染、全模式渲染，以及真实进程的启动 / 日志采集 / 进程树停止：

```bash
cargo test
cargo clippy --all-targets
cargo build --release
```

CI（`.github/workflows/ci.yml`）在 Windows / macOS / Linux 上跑同样的三连。

`--scan-only` 的输出形态如下，数量与路径取决于你自己的机器：

```text
JDK <n> | Maven <n> | Projects <n> | Running <n>
scan roots: <本次索引的仓库根目录>
```

`--launch NAME --watch-seconds N` 可无界面启动单个模块并流式打印日志，到时或进程退出后自动清理进程树，适合复现和排障。

### 启动进度

扫描 IDEA 安装、机器上的多个 JDK / Maven 以及较深的多模块目录可能耗时几秒，因此界面会立即打开并显示进度页，而不是让终端看起来像卡住：

- 四个阶段依次推进、完成即打勾：`idea → toolchains → projects → processes`；
- 进度条 + 实时计数（JDK / Maven / 项目数 / 已遍历目录数）与当前正在遍历的目录；
- 扫描期间按 `Esc`（或 `q` / `ctrl+c`）可直接退出，不会启动任何东西。

扫描在工作线程中执行，inventory 就绪后立刻切到主界面。`--scan-only` / `--launch` 不显示进度页，仍同步扫描。

## 交互（现代双区 TUI 模型）

> 一次按键只产生一个动作：Windows 终端会为每次按键同时上报 key-down 与 key-up，增强终端还会在长按时上报 auto-repeat；这些伪事件在进入状态机前就被丢弃，因此 `j/k` 不会跳两格、`/` 过滤不会打重复字符、`Enter` 不会启动两个进程。

设计原则：**高频 10 键直达，低频进阶全部收进 `x` 上下文动作菜单，工具链与启动覆盖统一收进 `c` 配置抽屉**，整套键位按 `?` 一屏即可看完，无需背 40+ 个大小写字母。

### 全局键

| 键 | 动作 |
| --- | --- |
| `Tab` | 在 **Services** 与 **Live Log** 两个面板间切换焦点 |
| `1` / `2` | 切换顶部视图标签：`[1] Services`（全部服务，去重合并运行状态） / `[2] Running`（仅运行中或失败项） |
| `z` | 全屏 / 还原当前焦点面板 |
| `x` 或 `:` | 打开 **上下文动作菜单（Actions Palette）**（支持输入搜索；端口冲突修复自动置顶） |
| `?` | 打开 / 关闭一屏键位速查 |
| `q` / `Q` / `Ctrl+C` | detach 退出（进程后台保活） / 停止所有托管进程并退出 / 退出 |

### Services 列表（启动默认焦点）

| 键 | 动作 |
| --- | --- |
| `j` / `k`（`↓` / `↑`） | 上下选择服务（下方 Live Log 自动跟随切换） |
| `Enter` | 启动服务（支持批量启动已勾选服务）；若服务已在运行，则直接聚焦到它的 Live Log |
| `s` / `r` | 停止（运行中需确认） / 重启选中或已勾选服务 |
| `p` | 打开 **Profile / YML 快切弹窗**（`Enter` 仅应用，`r` 应用并立即重启，`c` 进入完整配置） |
| `c` | 打开 **统一运行配置抽屉（Run Configuration）**（整合 Profile/YML、自定义配置文件、端口、JDK、Maven、IDEA 启动配置、`build_mode`、Eco 模式、VM/Program 参数，并实时预览生效命令） |
| `/` | 实时过滤服务列表（按 `Enter` 确认，`Esc` 清空） |
| `Space` | 勾选 / 取消勾选多个服务以批量启动、重启或停止 |
| `Esc` | 清空过滤词 / 多选标记 / 全屏状态 |

### 上下文动作菜单（`x` 或 `:`）

所有低频 / 进阶能力统一收拢在可搜索的动作菜单中，零记忆负担：

- **⚡ 端口冲突修复（自动置顶）**：启动因 `BindException` 失败时，自动定位占用端口的进程并置顶 `Kill port :N & Retry`
- **强制重编译并启动**（一次性以 `always` 模式重编上游依赖） / **跳过编译极速启动**（一次性以 `skip` 模式启动）
- **在浏览器打开**当前监听地址（`http://localhost:<port>`）
- **切换 JVM Eco 省内存快速启动模式**（`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1`）
- **循环切换默认构建模式**（`auto` → `skip` → `always`）
- **切换双栏布局**（`Stacked` 上下布局 ↔ `Split` 左右分栏）
- **导出日志到 `.log` 文件** / **插空行** / **清屏** / **后台重扫仓库与工具链** / **清空多选** / **全停退出**

### Live Log（对齐 `less` / `vim` 肌肉记忆）

每个被启动的服务都有自己独立的 ring buffer（`log_capacity` 行），面板自动跟随当前选中的服务。跟随实时流时处于 `FOLLOW`，任何手动滚动自动冻结为 `SCROLL`，**复制不会把视图滚回去**，`G` 回到尾部并重新开启 `FOLLOW`。ANSI 颜色码由 [ansi-to-tui](https://crates.io/crates/ansi-to-tui) 还原为终端样式，复制到剪贴板时自动拍平为纯文本。

| 键 | 动作 |
| --- | --- |
| `j` / `k`、`h` / `l` | 逐行移动光标 / 上下翻页 |
| `g` / `G`（`End` / `F`） | 跳到首行 / 回到实时尾部并开启 `FOLLOW` |
| `/` 与 `n` / `N` | 在当前日志流内搜索关键字（忽略大小写高亮命中），`n` / `N` 跳转下一处 / 上一处 |
| `L` | 循环切换日志级别过滤（`ALL → WARN+ → ERROR`），自动保留关联的多行异常堆栈 |
| `]` / `[` | 直接跳到下一处 / 上一处 `ERROR` 或 `Exception` 行 |
| `v` / `y` / `Y` | 进入 `VISUAL` 行选 / 复制当前行或选区 / 复制全部日志 |
| `c` / `Ctrl+L` / 右键 | 清空当前日志 / 在 LOG 区域弹出 IDEA 风格右键菜单 |
| `Enter` | 在日志末尾插入空行分隔符（参考 IDEA 控制台回车空行） |
| `S` | 将当前日志流导出保存为本地纯文本 `.log` 文件 |
| `Esc` | 取消 VISUAL / 清除日志搜索 / 返回 Services 列表 |

状态标记：`● RUN` 运行中、`◐ BUILD` / `◐ BOOT` 编译或启动中、`✖ FAIL` 失败、`○ STOP` 未启动、`⊘ EXIT` 已退出。

## 启动一个应用

1. 进入项目目录执行 `tspb`，启动即聚焦 Services 列表。
2. `j/k` 或 `/` 过滤选中目标，需要换 Profile 按 `p`，需要调 JDK / Maven / 端口 / 构建模式按 `c`。
3. 按 `Enter` 直接在模块目录启动（Windows 上 `.cmd` 由 `cmd.exe /C` 包装）：

```
mvn.cmd spring-boot:run \
  -Dspring-boot.run.main-class=<IDEA 配置里的主类> \
  -Dspring-boot.run.profiles=... \
  -Dspring-boot.run.jvmArguments=... \
  -Dspring-boot.run.arguments=...
```

项目自带 `mvnw` / `mvnw.cmd` 时优先使用 wrapper。启动前注入 `JAVA_HOME`、把 `<jdk>/bin` 放到 `PATH` 最前、设置 `MAVEN_HOME`/`M2_HOME`，并移除继承的 `JAVA_TOOL_OPTIONS`/`_JAVA_OPTIONS`。若 pom 或 `.idea/misc.xml` 声明了 JDK，默认自动匹配。

4. 下方 Live Log 立即实时输出构建与启动日志；识别到 `Started ... in ... seconds` 自动把状态切为 `● RUN`。按 `Tab` 进入日志区滚动、搜索、复制。
5. `s` 停止、`r` 重启、`q` detach。托管进程的输出直接落盘至本地会话日志而非匿名管道，退出 `tspb` 后子进程不会断管；再次打开 `tspb` 无需常驻守护进程即可自动续接实时日志。

## 配置

配置文件路径由 `tspb --init-config` 打印（Windows：`%APPDATA%\tspb\config.toml`）。绝大多数场景 **零配置开箱即用**，日常仅需关注 6 个核心字段（参考 [`config.example.toml`](./config.example.toml)）：

| 字段 | 说明 |
| --- | --- |
| `scan_roots` | 项目扫描根目录；**留空（默认）= 自动定位当前目录所在的仓库**。填了路径则忽略 cwd |
| `preferred_jdk` / `preferred_maven` | 默认工具链（不填则自动从 `.idea` / `pom.xml` 匹配） |
| `build_mode` | 统一构建策略：`auto`（默认，源码改动时增量预构建上游依赖）、`skip`（跳过编译快启，缺 class 时自动回退）、`always`（每次完整重编） |
| `eco_mode` | 默认 false：低内存快速启动 JVM 预设（`-Xms64m -Xmx256m -XX:TieredStopAtLevel=1 ...`） |
| `log_capacity` | 每个托管进程内存缓冲保留的日志行数，默认 2000 |
| `extra_args` | 追加到每次启动的参数 |

> 仍完全兼容旧版 `config.toml` 中的 `build_on_launch`、`build_reactor_deps`、`max_depth`、`skip_jbr`、`color_output` 等高级字段。

## 已知限制

- **外部进程的日志无法捕获**：IDEA 或命令行启动的 JVM，stdout/stderr 属于它自己的控制台；TUI 只显示其命令行信息，可用 `s` 停止或选中对应项目重新由 TUI 启动以获得实时日志。
- **外部依赖需自行准备**：数据库、Redis、Nacos、注册中心等由项目配置决定；TUI 只负责用选中的 JDK/Maven 拉起进程并展示日志，不会判断这些依赖是否就绪。
- Windows 停止进程使用 `taskkill /PID /T /F`（杀整棵进程树，属强制终止）；Unix 向独立进程组发 `SIGTERM`。
- Maven 输出若使用系统 GBK 编码可能显示为乱码；可在 `extra_args` 中加 `-Dfile.encoding=UTF-8`，或让 Spring Boot 使用 UTF-8 日志配置。
- Gradle 项目只做基础识别与 `bootRun` 启动，IDEA Gradle run configuration 的参数解析比 Maven 简化。
- 项目扫描上限 400 个；大型 monorepo 建议调低 `max_depth` 或用 `--root` 收紧范围。
- 每 3 秒只刷新进程列表（不重扫项目）；完整重扫用 `r`。

## 代码结构

```
src/
├── main.rs           CLI（含 --launch 冒烟模式）、终端 raw mode、事件循环、panic 恢复
├── app.rs            状态机：视图/焦点/过滤/prefix/picker/确认框、JDK 版本匹配
├── event.rs          键位翻译（prefix 状态机 + 直接键 + 鼠标）
├── ui.rs             ratatui 渲染：sidebar / 列表 / 详情 / 日志 pane / overlay
├── progress.rs       启动扫描进度：共享状态、分阶段进度条、启动页
├── runner.rs         进程启动、停止、日志采集、detach
├── config.rs         TOML 配置、cwd 仓库根定位、全局目录
├── model.rs          数据结构与状态枚举
├── scan/
│   ├── env.rs        环境变量 / PATH / 安装目录
│   ├── idea.rs       IDEA 安装、内置 JBR/Maven、XML 配置
│   ├── project.rs    仓库根定位、可启动项过滤、主类、java.version、IDEA run configuration
│   └── process.rs    运行中的 Spring Boot 进程
├── clipboard.rs      系统剪贴板写入与无剪贴板时的临时文件降级
├── update.rs         tspb update：下载 GitHub release、校验哈希、替换自身
└── tests.rs          36 项测试（含真实进程启动/日志/停止、双服务日志切换、ANSI 着色、Vim 层导航、日志复制、渲染、cwd 定位、按键去重、启动进度页）
```

## 参与贡献

```bash
cargo fmt --all
cargo clippy --all-targets
cargo test
```

提交 PR 前请保证这三条本地通过；CI 会在三个平台上再跑一遍。版本变更记录见 [`CHANGELOG.md`](./CHANGELOG.md)；改动涉及键位或布局时，请一并更新 `README.md` 与 `README.zh-CN.md` 的键位表。

## 许可证

[MIT](./LICENSE)
