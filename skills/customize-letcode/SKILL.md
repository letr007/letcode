---
name: customize-letcode
description: >
  仅在用户编辑或创建 letcode 自身配置时使用：
  letcode.toml、~/.config/letcode/ 下文件、项目 .letcode/、
  letcode 会话用的 AGENTS.md、letcode skills、MCP 服务、
  provider/model 路由、权限模式或 TUI 主题。
  不要用于用户的应用代码，也不要用于并非在配置 letcode 本身的项目。
---

<!--
  内置 skill 正文，在磁盘发现之前注册。
-->

# 定制 letcode

letcode 会校验 `letcode.toml`：字段写错，或缺少必需的
provider/model 时会拒绝启动。下面这些是合法配置面。

## 如何生效

letcode 监视 `letcode.toml`。各会话按接收顺序处理配置快照和输入。支持热重载的设置包括模型目录、路由、重试、压缩、工具超时、并发、运行中提交方式和写入脱敏。读取或校验失败时保留最近一次有效快照。

新建会话和恢复新实例时，默认权限模式取自 `permissions.mode`。新建会话时，前端可以指定继承原会话的权限模式。重新选中活动实例时保留当前权限模式。MCP、`max_iterations` 和 `max_tool_calls` 在启动时读取。通过 `/mcp` 或 Web 界面提交的开关变更进入会话队列。主会话和所有子会话都空闲后，系统按顺序保存并应用变更。

`[subagents]` 配置在创建新根会话时记录快照。热重载只影响后续新根会话；恢复会话沿用原快照。

Web 设置的“模型”页切换当前会话路由。“提供商”页编辑持久化配置，支持模型能力、生成参数、`model_override` 和凭据来源；切换协议不会改写其他协议的设置。可选字段恢复默认后会删除对应配置项，未修改字段保持原值。保存提示只表示配置已写入，运行中的会话随后热重载。修改默认提供商或默认模型只影响新会话，不切换已有会话。

“代理与策略”页在 swarm 模式下编辑 `subagents` 的并发、深度与 run 时限，并编辑 `[global.retry]`；“安全与隐私”页可把当前会话的权限模式写成 `permissions.mode` 默认值；“专家代理”面板编辑每个专家的默认路由、推理强度和 reviewer 的 `backend`。这些写入都经过同一套保存校验，非法取值不会被写入。

TUI 的 `/config` 可切换当前会话的模型、推理强度、快速模式和权限模式。界面偏好自动保存。选中已配置的字段或分组，按 `Del` 后确认移除。配置文件改动按 `Ctrl+D` 查看，按 `Ctrl+S` 保存。导入模型时，如果上游 ID 含有 `/` 等本地键名不支持的字符，编辑器会生成不重名的本地键，并用 `model_override` 保留上游 ID。

首次配置时，TUI 按 F2，Web 选择“使用 ChatGPT 登录”。已有配置可从“提供商”页登录。远程 Web 授权后，浏览器若无法打开本机回调页，把地址栏中的完整回调链接粘贴到发起登录的页面。回调链接包含一次性授权码，请勿分享。

登录后选定模型。在 Web 的提供商页选中已有的 ChatGPT 提供商，点击“从 /models 获取”可批量导入该账号的模型，保留原默认模型。Letcode 写入 `auth.type = "openai-oauth"` 和 `auth.account` 注册标识。此模式使用 `https://api.openai.com/v1` 的 Responses HTTP 流，不接收 API Key、自定义请求头、查询参数或 Responses 端点覆盖。令牌单独保存在运行 Letcode 的主机上，与配置文件同目录的 `chatgpt.json` 中。不要读取、复制或提交凭据文件。切换账号时，选择对应的提供商。退出登录会影响本机使用该注册标识的所有会话。

TUI 和 Web 配置编辑器按整份文件检查保存冲突，比较范围包含注释和空白。若其他编辑器已修改文件，保存会报错并保留草稿。先记录待合并的改动，再重新打开编辑器，基于最新文件修改。

重载失败时，运行中的会话沿用已生效的配置。下次冷启动前需要修复磁盘上的配置文件。

每次改完 `letcode.toml` 后，调用 `config__validate`（`path` 为 `null` = 默认
`~/.config/letcode/letcode.toml`）。若 `valid` 为 false，按返回的 `error` 修，
再验，直到通过。改动尽量小。

会话外：`letcode config validate [path]`（无效时 exit 1）。

CLI 与 TUI 均支持 `/lang [en|zh-CN]` 和 `/language [en|zh-CN]`。无参数时选择语言，切换后立即生效。语言偏好共用配置目录下 `tui-preferences.json` 的 `language` 字段。未设置时按系统语言选择中文或英文，其他语言使用英文。

## 文件放哪

| 范围 | 路径 |
| --- | --- |
| 全局配置 | `~/.config/letcode/letcode.toml`（必需；缺失是硬错误） |
| 全局 skills | `~/.config/letcode/skills/<name>/SKILL.md` |
| 全局 AGENTS.md | `~/.config/letcode/AGENTS.md`（用户级指令，若存在） |
| 全局主题 | `~/.config/letcode/themes/<id>.toml` |
| 会话 / 日志 | 在配置目录下，由 `global.sessions_dir` / `global.log_file` 决定（默认 `sessions`、`logs/combined.log`） |
| 项目 skills | `.letcode/skills/<name>/SKILL.md`（从 git 根到 cwd） |
| 项目 AGENTS.md | 从仓库根到 cwd 的 `AGENTS.md`（后面的追加并优先） |

上表中的 `~` 优先取非空 `HOME`，未设置或为空时回退到非空 `USERPROFILE`。新建 skill 放在上面的 letcode skill 目录里。同名 skill：后发现的根覆盖先发现的。

## 编辑器补全

仓库根目录的 `letcode.schema.json` 用 JSON Schema 描述同一配置面，编辑器据此补全和校验用户配置。改动配置面时同步更新这个文件。

## letcode.toml

未知顶层键会被拒绝。至少需要一个带至少一个 model 的 `[providers.<name>]`。
`active_provider` 默认取第一个 provider 键。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1
active_provider = "openai"

[global]
# max_iterations = 64
# max_tool_calls = 128
# tool_timeout_secs = 60
# submit_while_running = "insert"  # insert | queue
# redact = true                    # 写入时脱敏，各会话按队列生效
sessions_dir = "sessions"
log_file = "logs/combined.log"

[global.compaction]
# preserve_recent_tokens = 12000

[global.retry]
# enabled = true
# max_attempts = 50              # 包含首次请求
# max_recovery_attempts = 3
# initial_delay_secs = 1         # 固定间隔，或指数退避的初始间隔
# exponential_backoff = true
# backoff_multiplier = 2.0       # 仅 exponential_backoff = true 时使用
# jitter_secs = 1

[permissions]
mode = "default" # safe | default | auto | yolo（solo 是 yolo 的别名）

[subagents]
mode = "expert"                  # expert | swarm，默认 expert
max_depth = 3                    # swarm 最大深度，根为 0，包含上限
max_concurrent = 16              # 整树并发子代理上限（兼容别名 max_descendants）
max_pending_messages = 16        # 每会话待处理消息队列容量
max_message_bytes = 16384        # 单条消息 UTF-8 字节数上限
# run_timeout_secs = 600         # 可选的 swarm run 总时限秒数，省略则不限时

# 可选 expert 路由。省略 provider 则跟随 active_provider。
# [agents.explorer]
# follow_main = true  # 跟随主代理模型，默认关闭
# provider = "openai"
# model = "gpt-5.5"
# allowed_models = ["openai/gpt-5.5"] # 首项为专家默认路由
# 同样适用于：fixer, oracle, designer, librarian, general, reviewer, historian
#
# [agents.historian]
# fallback_to_main = false # 压缩失败时，用当前主代理模型重试一次
#
# [agents.reviewer]
# provider = "typesafe"
# model = "jev-latest"
# backend = "jev"                # chat（默认）或 jev；jev 要求 auth.type = "bearer"

[tools.parallelism]
# "fs__read" = "parallel"   # 只能收窄已经声明 Parallel 的工具
# "web__fetch" = "exclusive"

[mcp.example_local]
# enabled = true
# timeout = 5000                  # 毫秒

[mcp.example_local.local]
command = ["/path/to/mcp-server", "--stdio"]
# environment = { FOO = "bar" }   # 别名：env

[mcp.example_remote]
# enabled = true
# timeout = 10000

[mcp.example_remote.remote]
url = "https://example.com/mcp"
# headers = { Authorization = "Bearer ..." }
# oauth = false                   # true 会被拒绝（暂不支持 OAuth）

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"

# 可选的模型级覆盖。常规单模型配置不需要 models 表。
# [providers.openai.models."gpt-5.5".capabilities]
# input_images = "auto"
# input_pdf = "auto"
# [providers.openai.models."gpt-5.5".generation]
# max_output_tokens = "auto"
# reasoning_effort = "omit"
# [providers.openai.protocol_settings.responses]
# store = false

# 请求兼容模式；是否启用由会话内 /fake 决定。
# [fake.identity]
# installation_id = "00000000-0000-4000-8000-000000000000"  # 省略则生成并持久化
# agent_name = "Hypatia"                 # 省略则不上报
# account_uuid = "00000000-0000-4000-8000-000000000000"  # Claude Code 剖面上报的账号
# [fake.clock]
# timezone = "Asia/Shanghai"             # IANA 名
# date = "2026-09-12"                    # 省略则按本机时钟在该时区换算
# [fake.codex]                           # Codex Responses 剖面
# version = "0.179.0"
# app_version = "26.1215.61830"          # User-Agent 末尾括号中的版本；省略时 Codex Desktop 用内置桌面端版本，其余同 version
# originator = "Codex Desktop"
# os = "Mac OS 26.4.1"
# arch = "arm64"
# terminal = "unknown"                   # 省略时 Codex Desktop 为 unknown，其余自动探测
# beta_features = ["remote_compaction_v2"]
# sandbox = "none"
# sandbox_mode = "danger-full-access"
# auto_review_enabled = false
# node_repl_auto_review_required = false
# node_repl_disabled = false
# cwd = "/Users/me/project"
# workspace = "/Users/me/project"
# shell = "zsh"
# git_commit_hash = "1f0c3a2"
# git_remote_url = "git@github.com:owner/repo.git"
# git_has_changes = false
# [fake.codex.extra]                     # 自由键值，上限 16 项
# custom_flag = "1"
# [fake.claude]                          # Claude Code Messages 剖面
# version = "2.1.355"
# package_version = "0.128.0"
# runtime_version = "v26.12.1"
# timeout = "600"
# os = "MacOS"
# arch = "arm64"
# betas = ["claude-code-20250219"]
# [fake.antigravity]                     # Google Antigravity 剖面（用于 google 路线）
# style = "gateway"                      # gateway | ide | cli
# version = "1.2.15"

# 可选 HTTP/SSE 与 Web/PWA 服务配置（供 `letcode serve` / `letcode web` 使用，修改需重启）
# [server]
# bind = "127.0.0.1:8765"
# token_env = "LETCODE_SERVER_TOKEN"     # 与 token 二选一；均省略则启动生成随机 Token
# public_url = "https://dev.tailnet.ts.net"
# cors_origins = []
# push_enabled = true
# push_idle_delay_secs = 5               # 0–300

# 可选记忆配置（主 Agent 的用户级与项目级 MEMORY.md，修改需重启）
# [memory]
# enabled = true
# user_limit = 1000                      # 用户级 MEMORY.md 字符上限
# project_limit = 2000                   # 项目级 MEMORY.md 字符上限
```

形状说明：

- 相对路径的 `sessions_dir` / `log_file` 相对**配置文件所在目录**解析。
- `subagents.mode` 支持 `expert`（默认）与 `swarm`。`expert` 仅由父代理委派；`swarm` 允许成员继续委派，并支持同树会话消息。数值限制字段必须为正整数，且不改变 `expert` 模式的运行行为。
- `max_concurrent` 为整树共享的并发子代理上限，包含启动预约与消息恢复预约；主脑不占名额，run 结束后释放。`max_descendants` 是其兼容别名，两者不可同时填写。
- `max_pending_messages` 限制每个会话（含根会话与成员）的待处理消息队列容量。单条消息正文字节数由 `max_message_bytes` 约束。
- `run_timeout_secs` 是可选的 swarm run 总时限，请求与模板均未指定超时时使用。省略则不限时；显式配置须为正整数，且在运行时截止期限范围内。配置只影响新根会话，恢复会话沿用保存的值。
- 根表必须声明 `config_version = 1`。单模型使用 `base_url`、`api_key` 或 `api_key_env`、`model`。只有一个 `models` 表项时可省略 `model`；有多个表项时必须用 `model` 指定默认项。高级连接参数仍可写在 `auth`、`endpoints`、`transport`、`headers` 和 `query` 中，不要重复设置同一项。
- 模型与服务商均可设置 `capabilities`、`generation`、`cache` 和 `protocol_settings`。按字段取值：模型显式设置优先，其次是服务商设置、models.dev 原厂记录、内置默认值。同名模型只查原厂，不采用网关提供的不同参数。内置快照可离线使用；`letcode config update-models` 可更新配置目录里的 `model_catalog.json`。
- 可用 `metadata_model` 指定查询 ID，`model_override` 改写请求的模型 ID。总上下文、输入与输出上限分别是 `context_window`、`input_limit`、`output_limit`。
- 布尔能力接受 true、false 或 `"auto"`。`auto` 与省略均继承服务商值，再查原厂记录。`input_images` 与 `input_pdf` 分别控制用户消息和工具结果中的图像与 PDF 输入。
- 采样参数省略时不发。`generation.max_output_tokens` 默认取模型输出容量；`generation.reasoning_effort` 可取原厂默认强度；若显式 `reasoning_efforts` 列表不含该强度，则不自动指定。自动推导的档位列表包含用户指定的默认强度。模型级 `reasoning_efforts = []` 可以覆盖服务商的档位列表。两者支持 `"auto"` 和 `"omit"`；接口要求的必填参数不能省略。`generation.service_tier` 指定默认服务档位。会话按模型路由保存 `/fast` 的选择。
- `protocol` 按模型、服务商顺序取值，再默认 `completions`。其他选项为 `responses`、`anthropic`、`google`。`protocol_settings.variant` 默认按实际请求模型 ID 判断。协议和变体的设置写在 `protocol_settings` 的 `completions`、`responses`、`anthropic`、`google`、`qwen` 或 `glm` 子表。`cache.retention` 仅用于开启缓存的 Responses 路由。
- `gpt-6.3-astra` 的 Responses 路由可用 `generation.reasoning_effort = "persistent"` 启用持续推理。显式设置 `generation.reasoning_efforts` 时，列表需包含 `"persistent"` 才能在会话中选用。TUI 用 `/persistent` 切换。公开 API 使用托管时钟，ChatGPT 订阅通道使用本地时钟。
- `protocol_settings.responses.async_tools` 列出流式响应期间可提前执行的工具。模型须支持并启用 `generation.parallel_tool_calls`，工具也须允许并发。
- `protocol_settings.anthropic.anthropic_thinking.display` 可取 `summarized`、`omitted` 或 `updates`，省略时沿用服务商默认值，不能与 `mode = "disabled"` 同时使用。`summarized` 把推理摘要和进度说明都显示在思考区；`omitted` 两者都不显示；`updates` 隐藏推理，把进度说明显示为正文，并自动发送 `thinking-display-updates-2026-08-18` beta header。
- `[tools.parallelism]` 只能**收窄**已声明 `Parallel` 的工具（例如强制
  `exclusive`）。把 exclusive 工具提成 `parallel` 会被拒绝。
- MCP 工具在会话中的名称为 `mcp__<服务名>__<工具名>`。配置表使用服务名，例如 `[mcp.docs]` 中的 `search` 对应 `mcp__docs__search`。
- MCP 使用 `local` 或 `remote` 子表，二者只能选一个。本地 `local.command` 必须是字符串数组，不能是单个字符串。旧式顶层 `type`/`command`/`url` 等字段仍可读取，但新配置应使用子表。
- 内置 expert agent 键固定为：`explorer`、`fixer`、`oracle`、`designer`、
  `librarian`、`general`、`reviewer`、`historian`。其中六个可委派 expert 是 explorer/fixer/oracle/designer/librarian/general，reviewer 仅用于权限自动审查，historian 仅用于历史整理；没有自由形式的 agent map。
- 所有专家都支持 `agents.<expert>.follow_main`，默认关闭。可在 TUI 和 Web 的 `/agents` 中切换，支持热更新。开启后，新建专家会话使用根会话当前的提供商和模型。多层委派也跟随根会话，不能单次指定其他模型。原有路由和 `allowed_models` 仍需有效，关闭后恢复使用。接替已有会话时沿用记录的模型。
- `agents.historian.fallback_to_main` 仅适用于 Historian，默认关闭，支持热更新。Web 和 TUI 都可以在 `/agents` 的 Historian 面板中设置。TUI 用空格切换，Enter 保存，Esc 放弃。开启后，压缩模型调用失败或修复后仍无法生成有效摘要时，可用当前主代理模型重试一次。即使主模型不在 `allowed_models` 中也会使用，可能增加费用。两者路由相同或用户取消时不回退。下次压缩仍优先用原模型。
- `agents.<expert>.allowed_models` 仅接受 `provider/model`。首项为专家默认路由，其余项供单次委派选择；空列表沿用专家配置的路由，未配置则跟随主路由。Web 专家设置支持调整默认项。单次委派的模型选择不会写回配置。
- `permissions.mode = "auto"` 的 Ask 矩阵与 `default` 相同，但由粘性的
  `reviewer` expert 来回答审批。`agents.reviewer.backend` 选择审查传输：`chat`
  走普通模型，`jev` 调用该 provider 的 Jev 接口。provider 上的
  `reviewer = "jev"` 是旧版标记，仅用于兼容已有配置。
- `[fake.codex]`、`[fake.claude]` 与 `[fake.antigravity]` 省略的字段按真实主机或所模拟客户端的典型值推导；`fake.antigravity.style` 仅接受 `gateway`、`ide`、`cli`；`identity.installation_id` 必须是 UUID，否则会被替换；`clock.timezone` 需为 IANA 名。
- `fake.codex.git_remote_url` 显式指定请求头中的 Git 远端地址。省略时，系统从 `origin` 读取网络 URL 或 SSH 简写地址，跳过本地路径和 `file://` 地址。
- `[fake.codex.extra]` 的键不超过 64 字节且首字符为 ASCII 字母、只含字母数字与 `_` `.` `-`，值不超过 128 字节；不得使用 turn metadata 已占用的键（如 `session_id`、`thread_id`、`turn_id`、`agent_name`、`request_kind`）。
- `global.redact` 默认开启。`/redact` 修改全局配置，各会话按队列应用。正在生成回复的会话在本回合结束后处理变更。开关只影响新产生的内容。启用后在写入时用占位符替换密钥和个人信息，在回复、工具执行和本地显示时还原。系统提示、指令文件和技能正文保留原文。检测在本地执行，模型就绪后即可发送消息。
- `global.submit_while_running` 控制活动回合中新输入的处理时机，适用于本地提交与跨实例消息：`insert`（默认）在当前工具批次结束时关闭回合并作为下一回合执行，没有工具批次时在回合结束时执行，`queue` 等当前回合结束后按 FIFO 执行。
- `[providers.<name>.retry]` 从 `[global.retry]` 继承未填写字段。`enabled` 控制是否重试；`exponential_backoff = false` 时每次固定等待 `initial_delay_secs`（不叠加 jitter），`true` 时按 `backoff_multiplier` 指数增长并可叠加 `jitter_secs`。服务端有效的 `Retry-After` 仍优先。`max_attempts` 包含首次请求。
- `[server]` 用于 `letcode serve` 与 `letcode web`，修改需重启生效。`bind` 须为合法 `host:port`；`token` 与 `token_env` 互斥，优先级为 CLI 参数 > 环境变量（`LETCODE_SERVER_BIND` / `LETCODE_SERVER_TOKEN` / `LETCODE_SERVER_PUBLIC_URL`） > `[server]` > 默认值；`public_url` 与 `cors_origins` 项须以 `http://` 或 `https://` 开头；`push_idle_delay_secs` 范围为 `0`–`300`。
- `[memory]` 配置主 Agent 的记忆文件，进程启动时读取，修改后需重启 letcode 生效。用户级文件为 `<config_dir>/MEMORY.md`，项目级文件为 `<config_dir>/memory/<hash>/MEMORY.md`，`<hash>` 取自 git common dir 规范化路径的 sha256，无 `.git` 时取当前目录。MEMORY.md 的内容在每个新会话或恢复会话开始时重新读取，两份文件的快照注入主 Agent 提示。子代理不注入也不能写。`memory__read` 按工作区路径只读读取其他项目的记忆。`user_limit` 与 `project_limit` 为正整数，写入超过字符上限时拒绝，字符按 Unicode 计。

## Skills

Skill 目录里正好有一个 `SKILL.md`（普通文件，不能是符号链接），带 YAML
frontmatter：

```markdown
---
name: my-skill
description: 一句话说明这个 skill 做什么，以及何时触发。把具体关键词/文件名往前放；需要时用 "Use ONLY when..." 收窄。
---

# My Skill

说明、示例、参考。
```

- `name`：必填，小写 kebab-case，1–64 字符，必须与文件夹名一致。
- `description`：必填；这是给模型看的发现信号。
- `SKILL.md` 旁可放可选资源文件，用 `skill__resource_list` /
  `skill__resource_read` 读取。
- 新建文件放 `~/.config/letcode/skills/` 或 `.letcode/skills/`，别发明配置键——
  letcode 没有 `skills.paths` / `skills.urls`。
- 磁盘上同名 `customize-letcode` 会覆盖这个内置 skill。

## AGENTS.md

letcode 把指令 markdown 载入 agent prompt：

1. 全局文件：`<config_dir>/AGENTS.md`（通常是 `~/.config/letcode/AGENTS.md`）。
2. 工作区链：从 git 根（没有 `.git` 则从 cwd）到当前目录，每个 `AGENTS.md`
   接在全局文件后面追加。越深的文件越靠后，冲突时优先。缺文件就跳过；重载是幂等的。

## 主题

侧栏至少需要 126 列。按 `Ctrl+X` 再按 `B` 切换侧栏，或拖动分隔线调整宽度。拖到边缘松手可收起，从边缘向内拖可重新展开。双击分隔线恢复当前骨架的默认宽度。宽度随窗口比例调整，偏好自动保存在 `tui-preferences.json` 中。

自定义 TUI 主题路径为 `~/.config/letcode/themes/<id>.toml`。

- 文件名 stem 即主题 `id`，由小写 ASCII 字母、数字、`-` 和 `_` 组成。
- 保留 id（文件会被忽略，不能覆盖）：`dark`（别名 `default`）、`plain`、`glass`（别名 `transparent`）、`wireframe`、`rainbow` 和 `light`。
- 随附主题只补写缺失的文件，不覆盖已有文件。
- 用 `/theme` 查看可用主题，用 `/theme <id>` 切换。热重载会重新扫描主题目录。

`skin` 选择已编译的界面骨架，默认 `default`。复用某个主题的布局时，沿用它的 `skin` 值，主题 id 不一定是骨架名。

旁路会话默认左右分屏，至少需要 81 列。设置 `skin = "stacked"` 可上下分屏，至少需要 21 行。空间不足时只显示当前窗格。

`palette` 引用内置主题或同目录主题的 id，默认 `dark`。只继承颜色，不继承布局。文件中的颜色和样式分别覆盖所选配色和骨架。引用不能成环。

例如，保存为 `themes/reading.toml`，用 `/theme reading` 选择。`[composer]` 和 `[sidebar]` 放在所有顶层字段之后。

```toml
skin = "tidy"
palette = "light"

[composer]
accent = "#1555bb"  # 普通输入提示，默认跟随 user

[sidebar]
title = "#334488"   # 侧栏标题，默认跟随 accent
```

以下字段均为可选。颜色值必须是
`#RRGGBB`、`#RGB` 或 `"default"`（交由终端默认色）字符串：

```toml
# 元数据
label = "Sunset"                 # 选择器显示名；省略则用 id
light = false                    # 浅色系；切换代码高亮与 ANSI 输出调色板

# 表面 / 文字
root_bg = "#121212"
surface_bg = "#18181a"
element_bg = "#1e1e20"
elevated_bg = "#262628"
border = "#323236"
text = "#dcdcdc"
muted_text = "#828282"
dim_text = "#505050"

# 语义色
accent = "#50b4dc"
on_accent = "#121212"
assistant = "#64d282"
user = "#50b4dc"
success = "#64c864"
warning = "#b4b464"
error = "#dc5050"
approval = "#dcb43c"
notice = "#646464"
fake = "#e879f9"

# Diff
diff_add_bg = "#162d20"
diff_delete_bg = "#36202a"
diff_hunk_bg = "#1f283c"

# 布局与样式（省略时沿用所选骨架的样式，非法值报错）
frame_style = "none"             # none | square | rounded（消息卡、弹窗与选择器框线）
transcript_style = "classic"     # classic | cards（传统对话流或带内嵌标题的卡片、自适应用户气泡与斜体思考块）
separator_style = "dot"          # dot | space（页脚、输入区元信息与弹窗提示分隔符）
meter_style = "block"            # block | hairline（上下文用量条、页脚预算条与滚动条）
composer_layout = "standard"     # standard | compact（标准面板或紧凑无框输入区）
spinner_style = "scanner"        # scanner | ripple（页脚运行中指示器动画）
```

只写需要覆盖的键即可，例如：

```toml
label = "Sunset"
accent = "#f60"
user = "#ff8800"
```

## 提议修改时

- 保留用户没要求改的 providers、models、MCP servers、agent routes，以及首行的 `#:schema` 注释。
- 只用本 skill 里的键。未知顶层键，以及 `$schema`、`plugin`、自由形式
  `agent` map、`skills.urls`、`permission.bash` 模式映射这类形状会被拒绝。
- 长说明放进 letcode skills 目录下的 skill 文件；`letcode.toml` 没有 skill
  正文字段。
- 写完 `letcode.toml` 后跑与目标版本相同的 `config__validate`，修到 `valid` 为 true。若正在运行的是升级前旧进程，内置验证器仍可能按旧 schema 报错，此时应使用当前 working tree 的 `cargo run -- config validate <path>` 或升级后的二进制验证。仅 MCP /
  权限 / max iteration·tool caps 需要重启。
