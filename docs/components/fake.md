# 客户端特征仿真

letcode 提供可选的客户端特征仿真机制（Fake / Request Disguise）。该能力主要面向特定编码服务商的兼容性要求，负责规范化封装网络传输元数据与宿主环境报告块。

用户可在 `letcode.toml` 中配置仿真参数，也可以在会话运行期间使用 `/fake` 命令开启或关闭仿真。

## 仿真边界与设计原则

仿真机制严格约束在网络传输的外围契约中：

- 仅修饰请求传输元数据（如请求头、客户端标识、会话安装 ID）；
- 仅提供服务商协议约定的环境报告块（如终端环境、Git 状态与工作区路径）与客户端自述块；
- Agent 自身系统提示词保持原样，置于客户端自述块之后；
- 不篡改 Agent 的核心系统提示词；
- 不篡改工具目录的真实定义与安全参数。

## 传输剖面

系统支持三种面向主流协议的传输剖面，各自模仿一个真实的编码客户端。

1. **Codex 剖面**：面向基于 Responses 协议的服务商，构造匹配的客户端版本标头与回合扩展元数据；
2. **Claude Code 剖面**：面向 Anthropic Messages 协议，构造匹配的 Claude Code 客户端标头与 `/messages?beta=true` 端点形态，在系统块首位报告客户端归属行 `x-anthropic-billing-header` 与客户端声明行 `You are a Claude agent, built on Anthropic's Claude Agent SDK.`，并在请求体的 `metadata.user_id` 中报告当前会话。
3. **Antigravity 剖面**：面向 Gemini `google` 协议，构造被模仿客户端的 `User-Agent` 与 `X-Goog-Api-Client`，不修改请求体与地址。`style` 决定 User-Agent 形态：`gateway` 为 `antigravity/<version> (aidev_client; auth_method=gateway)`，`ide` 为 `antigravity/ide/<version> <os>/<arch>`，`cli` 为 `antigravity/cli/<version> (aidev_client; os_type=<os>; arch=<arch>; auth_method=<method>)`。

三个剖面模仿的客户端不同，可配置项各成一段。Codex 剖面读取 `[fake.codex]`，Claude Code 剖面读取 `[fake.claude]`，Antigravity 剖面读取 `[fake.antigravity]`。`auto` 模式下，系统按当前激活的服务商协议选择剖面。

## 宿主环境探测机制

系统从本机读取以下信息。

- 操作系统名称、版本和 CPU 架构。
- 当前终端和登录 Shell。Codex 仿真优先使用配置中的 `terminal`。省略时，`Codex Desktop` 报告 `unknown`，其他来源使用检测到的终端名。
- 工作区绝对路径、Git 提交哈希和工作区变更状态。
- 系统时钟和 IANA 时区。

Codex 仿真分别读取 `[fake.codex]` 下的 `workspace`、`cwd` 和 `git_remote_url`。显式设置 `git_remote_url` 时，请求头使用指定值。省略时，系统读取 Git 的 `origin`，仅写入网络 URL 或 SSH 简写地址（如 `git@example.com:org/repo.git`）。本地路径和 `file://` 地址会省略。

部分服务商的网关只接受携带客户端自述块（归属行与 Agent 声明行）且附带 `metadata.user_id` 的请求，缺少任一项时以 `Service Unavailable` 类响应退回；主轮次与 helper 请求在仿真开启时都发送这两项。

无法从本机确认的属性取自被模仿客户端的典型值，如客户端版本、依赖包版本和能力标记。这些值描述同一个已发布客户端：标头的 `claude-cli/<version>`、归属行的 `cc_version=<version>.<build>`、`x-stainless-package-version`、`x-stainless-runtime-version` 与 `anthropic-beta` 列表随被模仿客户端发版整体变化，需要同步更新。针对特定服务商专有的沙箱标记（如 `sandbox_mode` 与 `node_repl_disabled`），系统填充规范的默认值。用户也可以在配置文件的 `[fake.codex.extra]` 中添加自定义键值对，最多允许配置 16 项。

## 运行与动态切换

客户端仿真默认关闭。仿真模式按会话保存，所有模型路由和历史分支共用。切换模型或执行历史导航时，Session 保留当前选择。重新打开会话时，Session 恢复最后生效的模式，包括明确关闭的状态。

用户在 `letcode.toml` 中配置各剖面的参数，在 TUI 中通过 `/fake` 选择模式。回合执行期间提交的变更按[会话设置的生效顺序](session.md#命令分发与活动回合)处理。

`auto` 模式按当前模型的协议选择剖面。手动指定的剖面只在兼容的协议上生效。仿真关闭或协议不匹配时，请求使用标准协议格式。

## 源码索引

- `src/model/fake.rs` 实现客户端特征仿真模型、宿主环境检测与请求元数据添加。
- `src/agent/protocol_stream.rs` 在普通回合请求准备流程中连接装饰器。
- `src/frontend/command.rs` 解析 `/fake` 命令，`src/session/command.rs` 定义会话命令及其处理时机。
- `src/configuration/fake.rs` 解析 `[fake]` 配置。
