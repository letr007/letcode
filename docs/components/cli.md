# CLI 命令行与批处理指南

letcode 提供多种命令行运行方式。除默认的图形化终端界面（TUI）外，系统支持交互式 REPL、单次批处理调用、会话恢复、配置脱机校验、在线二进制更新以及外部协议服务。

## 会话接入

交互式 CLI 和单次执行在进程内调用 [Session](session.md)。交互式 CLI 通过原子订阅更新输出，按交互标识答复审批和问答。单次执行遇到需要人工审批的调用时返回失败。配置检查直接调用 Configuration，统计查询直接访问 Observability。

## 运行模式汇总

```sh
letcode [子命令 / 参数]
```

| 命令形态 | 运行模式 | 交互形式 | 适用场景 |
| --- | --- | --- | --- |
| `letcode` / `letcode --tui` | 默认 TUI 模式 | 全屏终端界面 | 交互式日常开发与复杂编程任务 |
| `letcode --cli` / `letcode repl` | 交互式 REPL 模式 | 逐行提示符输入 | 简易终端、SSH 会话或资源受限环境 |
| `letcode -p "..."` | 单次批处理模式 | 非交互单回合运行 | 脚本化调用、自动化任务与管道处理 |
| `letcode resume <id>` | 会话恢复模式 | 进入 TUI 恢复指定会话 | 恢复中断的工作或切换历史上下文 |
| `letcode acp` | ACP 服务端模式 | stdio 协议通信 | 供 Zed、VS Code 或外部控制中心接入 |
| `letcode web` | Web / PWA 服务模式 | 浏览器与移动端界面 | 远程操控工作区会话、审批与在线配置 |
| `letcode serve` | HTTP / SSE 接口模式 | REST 与 SSE 接口 | 供外部脚本或自定义客户端接入 |
| `letcode config validate` | 配置校验命令 | 命令行输出校验结果 | 检查 `letcode.toml` 语法与模型配置 |
| `letcode update` | 自动更新命令 | 交互式更新提示 | 检查并升级 GitHub Release 二进制文件 |

## 命令行选项

### 1. 启动交互式终端

默认情况下，直接执行 `letcode` 进入全屏 TUI 模式。需要显式指定时：

```sh
letcode --tui
```

在纯文本终端或简单终端下工作时，可以启动交互式 REPL：

```sh
letcode --cli
# 或使用等价别名
letcode repl
```

在 REPL 模式下，你直接输入提示词与模型对话。输出按行追加到终端，不进入全屏界面。

回合开始时显示思考状态。工具调用先显示状态行，命令和文件输出按行缩进。没有流式输出的调用以成功或失败标记和耗时结束。回合结束后打印上下文用量和输入、输出 token 数。

回合运行中按 `Ctrl+C` 中断当前回合，终端回到提示符。需要退出时输入 `/exit` 或按 `Ctrl+D`。标准输出不是终端时，关闭颜色和动画，只输出文本。

REPL 支持与 TUI 相同的会话命令：`/model`、`/permission`、`/reasoning`、`/fast`、`/compact`、`/tree`、`/resume`、`/new`。

以下命令使用行式流程：

- `/lang [en|zh-CN]`、`/language [en|zh-CN]`：切换界面语言，无参数时显示编号选择。
- `/rename [title]`：无参数时提示输入标题。
- `/undo`、`/redo`：按回合回退或恢复历史。
- `/fake [auto|codex|anthropic|antigravity|off]`：查看或切换请求伪装。
- `/tools [compact|detailed]`：控制后续工具输出是否展开。
- `/agents`：先选专家，再输入模型编号列表；不输入编号表示恢复默认路由。
- `/mcp`：选择服务器并切换启用状态。
- `/skill`：列出可用技能。
- `/config`：输出配置文件、当前模型、权限模式、会话与 MCP 概况。
- `/redact`：切换请求脱敏。
- `/child list`：列出子会话。

语言切换立即生效，并与 TUI 共用已保存的语言偏好。未设置时跟随系统语言，其他语言使用英文。模型回复、工具输出和原始诊断保留原文。

仍只在 TUI 中提供：`/thoughts`、`/scrollbar`、`/panel`、`/theme`、`/context`、`/status`，以及 `/child first|next|prev|<id>`。

输入 `!git status` 执行单条命令。
单独输入 `!` 进入 `shell>` 模式，之后每行执行一条命令。
空行退出 shell 模式，`Ctrl+C` 取消正在执行的命令。

执行环境和结果用途见 [shell 命令说明](../help/zh-CN.md#执行-shell-命令)。

### 2. 单次批处理执行

使用 `-p` 或 `--prompt` 可以直接发起单次非交互调用。执行完毕后系统自动退出，适合与 Shell 管道或自动化脚本集成：

```sh
letcode -p "审查当前 git diff 并给出修改建议"
```

配合 `--json` 参数可以将输出转换为结构化 JSON 流：

```sh
letcode -p "分析当前代码复杂度" --json
```

在 JSON 输出模式下，标准输出逐行打印序列化的事件对象，包含思考片段、工具执行过程与最终生成的响应文本。

### 启动时开启请求伪装（`--fake`）

新会话入口（默认 TUI、`--cli` / `repl`、`-p` 单次模式与 `acp`）均支持通过 `--fake <mode>` 指定初始请求伪装：

```sh
letcode --fake auto -p "审查当前 git diff"
letcode --fake codex --cli
letcode acp --fake auto
```

可选值为 `auto`、`codex`、`anthropic`、`antigravity`、`off`（未传时默认关闭；`auto` 按当前请求协议自动匹配兼容 profile）。所选模式会写入该新会话的 transcript，供后续 `/new` 继承和 `resume` 恢复。`resume`、`serve`、`web` 以及 `config` / `update` 等工具子命令不接受 `--fake`。

### 3. 会话恢复（Resume）

系统支持根据会话 ID 快速恢复既有上下文：

```sh
letcode resume session-20260925-102400
```

SessionManager 恢复指定会话，Projection 根据已提交事件重建业务状态和分支视图。TUI 订阅会话后展示恢复结果。

### 4. 配置文件脱机校验

在调整 `letcode.toml` 后，无需启动完整会话即可校验配置合法性：

```sh
# 校验默认路径 ~/.config/letcode/letcode.toml
letcode config validate

# 校验指定路径的配置文件
letcode config validate ./my-custom-config.toml
```

校验器会检查 TOML 语法、必填字段、服务商协议、模型配置引用以及专家路由中的 `provider` 与 `model`。专家配置缺少 `provider` 时校验失败。存在错误时，命令输出排查提示并返回非零状态码。

### 5. 版本检查与自动升级

letcode 内置基于 GitHub Release 的安全升级机制：

```sh
# 仅检查是否有新版本可用
letcode update check

# 检查、下载并自动替换当前二进制文件
letcode update
```

升级流程会自动检测当前操作系统的平台架构（如 `x86_64` 或 `aarch64`），下载对应的打包产物，校验 SHA-256 哈希值，对当前运行的文件执行备份，并完成原地原子替换。

### 6. HTTP / SSE 与 Web 服务

`letcode serve` 启动当前工作区的 HTTP / SSE 服务。`letcode web` 还会提供内嵌 Web/PWA 界面，并打印有效期 60 秒的一次性配对链接。有供其他设备访问的地址时，终端也会显示二维码。

```sh
# 仅启动 API 服务
letcode serve --bind 127.0.0.1:8765

# 启动 Web/PWA 服务并自动打开浏览器
letcode web --bind 127.0.0.1:8765 --public-url https://dev.tailnet.ts.net --open
```

支持以下参数。

- `--bind <host:port>` 指定监听地址，默认 `127.0.0.1:8765`。
- `--token <token>` 指定访问主 Token。未配置时启动随机生成临时 Token。
- `--public-url <url>` 指定外部访问基址（须以 `http://` 或 `https://` 开头），用于生成终端配对链接。
- `--open` 仅适用于 `letcode web`，启动后自动打开系统默认浏览器。

服务默认只监听回环地址，远程访问与 HTTPS 加密交由 Tailscale Serve、SSH 隧道或反向代理提供。架构、接口与认证细则参见 [HTTP / SSE 与 Web 服务端](server.md)。

## 环境变量参考

letcode 在启动时读取以下环境变量：

| 环境变量 | 作用说明 |
| --- | --- |
| `HOME` / `USERPROFILE` | 定位用户主目录，用于解析默认配置文件与全局技能路径；优先读取非空 `HOME`，未设置或为空时回退到非空 `USERPROFILE` |
| `OPENAI_API_KEY` | OpenAI 服务商默认读取的凭据变量（可在配置中自定义） |
| `ANTHROPIC_API_KEY` | Anthropic 服务商默认读取的凭据变量 |
| `LETCODE_SERVER_BIND` | 覆盖 `[server].bind` 的默认监听地址 |
| `LETCODE_SERVER_TOKEN` | 覆盖 `[server]` 中的主访问 Token |
| `LETCODE_SERVER_PUBLIC_URL` | 覆盖 `[server].public_url` 的外部访问基址 |
| `LETCODE_LANGFUSE_ENABLED` | 设置为 `true` 开启 Langfuse / OpenTelemetry 调用遥测 |
| `LANGFUSE_PUBLIC_KEY` | Langfuse 遥测公钥 |
| `LANGFUSE_SECRET_KEY` | Langfuse 遥测私钥 |
| `LANGFUSE_HOST` | 自定义 Langfuse 服务端地址，默认连接官方云服务 |

## 源码索引

- `src/main.rs`：负责解析命令行入参、匹配 `EntryMode` 并分发到具体前端。
- `src/cli.rs`：实现交互式 REPL 与单次批处理调用的执行逻辑。
- `src/updater.rs`：实现 GitHub Release 检查、平台包匹配、哈希校验与原子更新。
- `src/config.rs`：实现配置校验器 `run_config_validate`。
- `src/acp/mod.rs`：处理 `acp` 子命令启动。
- `src/server.rs`：处理 `serve` 与 `web` 子命令启动与配置解析。
