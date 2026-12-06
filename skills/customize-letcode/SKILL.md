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

运行时会监视 `letcode.toml`。热重载成功时，只应用**支持热更新的字段**
（providers/models/routes、retry、compaction、tool timeout、tool parallelism
覆盖）。MCP、权限模式、Fast Mode，以及 `max_iterations` / `max_tool_calls`
仍需重启。

`[subagents]` 配置在创建新根会话时记录快照。热重载只影响后续新根会话；恢复会话沿用原快照。

Web 设置的“模型”页切换当前会话路由。“提供商”页编辑持久化配置，支持模型能力、生成参数、`model_override` 和凭据来源；将已配置推理强度的模型切换为 `anthropic` 协议时会自动写入 `anthropic_thinking = { mode = "adaptive" }`，切出 `anthropic` 时会清理 Anthropic 专属 `protocol_settings`。可选字段恢复默认后会删除对应配置项，未修改字段保持原值。保存提示只表示配置已写入，运行中的会话随后热重载。修改默认提供商或默认模型只影响新会话，不切换已有会话。

坏配置不会弄崩正在跑的会话（重载会保留内存里的旧配置），但磁盘上的坏文件会挡住下一次冷启动。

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

新建 skill 放在上面的 letcode skill 目录里。同名 skill：后发现的根覆盖先发现的。

## 编辑器补全

仓库根目录的 `letcode.schema.json` 用 JSON Schema 描述同一配置面，编辑器据此补全和校验用户配置。改动配置面时同步更新这个文件。

## letcode.toml

未知顶层键会被拒绝。至少需要一个带至少一个 model 的 `[providers.<name>]`。
`active_provider` 默认取第一个 provider 键。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

active_provider = "openai"
fast_mode = false

[global]
# max_iterations = 64
# max_tool_calls = 128
# tool_timeout_secs = 60
# submit_while_running = "insert"  # insert | queue
# redact = true                    # 写入时脱敏：仅对开启后产生的内容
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
run_timeout_secs = 600           # swarm run 默认超时秒数

# 可选 expert 路由。省略 provider 则跟随 active_provider。
# [agents.explorer]
# provider = "openai"
# model = "gpt-5.5"
# allowed_models = ["openai/gpt-5.5"] # 首项为专家默认路由
# 同样适用于：fixer, oracle, designer, librarian, general, reviewer, historian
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
protocol = "responses" # 可选；responses | completions | anthropic | google，默认 completions
default_model = "gpt-5.5" # 当前必需，且必须引用已配置的 model

# 可选：provider 级协议设置，被所有 model 继承。
# [providers.openai.protocol_settings]
# variant = "standard"            # 可选覆盖，通常无需填写

[providers.openai.auth]
type = "bearer" # bearer | header | query | none
credential_env = "OPENAI_API_KEY"
# credential = "YOUR_API_KEY" # 未指定 credential_env 时使用
# header/query auth 还必须设置 name，例如 name = "x-api-key"

[providers.openai.endpoints]
base_url = "https://api.openai.com/v1"
# 协议路径可省略，使用内置 adapter 默认值；也可显式覆盖：
# [providers.openai.endpoints.responses]
# path = "responses"
# query = { api_version = "2026-01-01" }
# Jev 审批后端端点缺省为 /v1/systemone，同样支持覆盖：
# [providers.openai.endpoints.jev]
# path = "decisions"

# 可选 provider 连接设置：
# [providers.openai.transport]
# connect_timeout_secs = 10
# no_proxy_loopback = true
# [providers.openai.headers]
# x-provider-version = "2026-01-01"
# [providers.openai.query]
# region = "global"

# [providers.openai.retry]        # 可选：按 provider 独立覆盖任意 retry 字段
# enabled = true
# max_attempts = 10
# initial_delay_secs = 3
# exponential_backoff = false     # false 时每次固定等待 initial_delay_secs

[providers.openai.models."gpt-5.5"]
display = "GPT-5.5"
# protocol = "completions"        # 可选：覆盖 provider protocol
# strategy = "astra"              # default | astra | deepseek；省略时按模型名自动识别
# model_override = "wire-model-id"
# context_window = 400000
# effective_input_limit_tokens = 256000

# 可选的模型传输设置，默认 HTTP/SSE。端点支持 WebSocket 时，可显式设置 websocket = true，
# 为该模型的 Responses 普通 Agent 回合启用 WS；标题生成和压缩等 one-shot 请求仍使用 HTTP/SSE。
[providers.openai.models."gpt-5.5".transport]
websocket = false

# tools 默认 true，其他 capability 默认 false；按模型实际能力配置。
[providers.openai.models."gpt-5.5".capabilities]
tools = true
parallel_tool_calls = true
reasoning = true
input_images = false
tool_result_images = false
service_tier = false
# 旧配置也可使用 priority_service = true
# structured_output = "json_schema"  # json_object | json_schema

[providers.openai.models."gpt-5.5".generation]
max_output_tokens = 128000
reasoning_effort = "medium"       # none|minimal|low|medium|high|xhigh|max|自定义字符串
reasoning_efforts = ["none", "low", "medium", "high", "max"]
reasoning_summary = "auto"        # auto|concise|detailed
text_verbosity = "medium"         # low|medium|high
parallel_tool_calls = true
# async_tools = ["web__fetch"]   # 异步工具名；仅 Astra 策略 + Responses，且需 capabilities.tools = true
# temperature = 0.2
# top_p = 1.0

[providers.openai.models."gpt-5.5".cache]
enabled = true
retention = "in_memory"           # in_memory | 24h；仅 responses 支持 retention
namespace = "my-cache"

# 协议专属设置全部可选，模型覆盖 Provider 的同名设置。
[providers.openai.models."gpt-5.5".protocol_settings]
# variant = "standard"           # 可选覆盖，通常无需填写
# store = false                  # Responses
# include = []                   # Responses 额外响应字段

# 请求兼容模式；是否启用由会话内 /fake 决定。
# [fake.identity]
# installation_id = "00000000-0000-4000-8000-000000000000"  # 省略则生成并持久化
# agent_name = "Hypatia"                 # 省略则不上报
# account_uuid = "00000000-0000-4000-8000-000000000000"  # Claude Code 剖面上报的账号
# [fake.clock]
# timezone = "Asia/Shanghai"             # IANA 名
# date = "2026-09-12"                    # 省略则按本机时钟在该时区换算
# [fake.codex]                           # Codex Responses 剖面
# version = "0.167.2"
# originator = "Codex Desktop"
# os = "Mac OS 26.4.1"
# arch = "aarch64"
# terminal = "Apple_Terminal"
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
# version = "2.1.322"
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
```

形状说明：

- 相对路径的 `sessions_dir` / `log_file` 相对**配置文件所在目录**解析。
- `subagents.mode` 支持 `expert`（默认）与 `swarm`。`expert` 仅由父代理委派；`swarm` 允许成员继续委派，并支持同树会话消息。数值限制字段必须为正整数，且不改变 `expert` 模式的运行行为。
- `max_concurrent` 为整树共享的并发子代理上限，包含启动预约与消息恢复预约；主脑不占名额，run 结束后释放。`max_descendants` 是其兼容别名，两者不可同时填写。
- `max_pending_messages` 限制每个会话（含根会话与成员）的待处理消息队列容量。单条消息正文字节数由 `max_message_bytes` 约束。
- `run_timeout_secs` 是 swarm run 在请求与模板均未指定超时时的默认秒数，取值须在运行时截止期限范围内。
- Provider 认证配置在 `[providers.<name>.auth]`。设置 `credential_env` 后只读取指定环境变量；未指定时先读取按 provider 名生成的 `<PROVIDER>_API_KEY`，非空值优先于 `credential`。endpoint 不再通过 `<PROVIDER>_BASE_URL` 覆盖，必须配置在 `[providers.<name>.endpoints]`。
- `type = "bearer"` 使用 `Authorization: Bearer ...`；`header` / `query` 必须配置合法的 `name`；`none` 不能携带 credential。
- `protocol` 可省略，model 设置优先于 provider；二者都省略时使用 OpenAI Chat Completions（`completions`）。`protocol` 支持 `responses`、`completions`、`anthropic`、`google`（Gemini `generateContent`，端点子表为 `[providers.<name>.endpoints.google]`，默认路径 `/v1beta/models`）。`protocol_settings` 可在 provider 级声明并由所有 model 继承，model 级同名键覆盖 provider 级键。`variant` 显式设置优先；省略时仅按实际发送的模型标识（`model_override` 或配置键名）匹配家族前缀：Completions 的 `deepseek-`、`qwen`（可带数字后缀）、`qwq-`、`kimi-`、`glm-`、`doubao-`、`minimax-` 分别映射已有变体，未知名称使用 `standard`；标识可带命名空间前缀，取最后一个 `/` 之后的家族标识，大小写不敏感。Responses 只有 DeepSeek 家族推导 `deepseek`，其余使用 `standard`；Anthropic 与 Google 使用 `standard`。显式 `standard` 始终覆盖推导结果。旧配置的 `flavor` 键在首次加载时迁移为对应层级的 `protocol_settings.variant`。
- capability 中 `tools` 默认 true，其他开关默认 false。`.generation` 中出现某个参数时，由协议和模型能力校验；Anthropic 非 budget 思考模式未配置 `.generation.max_output_tokens` 时请求使用 1024；reasoning 参数要求 `.capabilities.reasoning = true`，并行工具调用要求 `.capabilities.parallel_tool_calls = true`。
- `generation.reasoning_efforts` 省略时由协议适配器按实际模型和协议设置提供选项，实际模型取 `model_override` 或配置模型名。派生列表保留已配置的默认强度。显式列表覆盖默认选项，仍须符合服务端约束；未提供档位的路由不显示推理强度选择。
- `.cache.enabled = true` 是缓存的唯一开关：它同时声明该路由支持 provider-native prompt cache hint 并发送它。`.cache.retention` 仅适用于 Responses，并要求 `enabled = true`。
- `anthropic_betas` 和 `anthropic_thinking` 位于模型的 `.protocol_settings` table，仅适用于 `protocol = "anthropic"`。beta 会按配置顺序合并为 `anthropic-beta` header；thinking 支持 `disabled`、`adaptive`、`budget`，budget 模式的 `budget_tokens` 至少为 1024，且必须显式配置 `.generation.max_output_tokens`，其值须大于 `budget_tokens`。未配置 thinking 且未请求推理时保留服务端默认值。现代型号的推理请求按 adaptive 编码，Claude 4.5 使用显式 budget，不提供 effort 选项。disabled 会发送关闭指令，型号是否允许关闭以服务端契约为准。
- 可选协议设置由各协议校验。Completions 接受 `include_usage`（默认 true）、`max_tokens_field`（`max_tokens` 或 `max_completion_tokens`）、`developer_role`（`developer` 或 `system`），未设置后两项时按变体编码。Qwen 还接受 `thinking_budget`（非负，qwen4-max 须大于 0，与 reasoning_effort 互斥）和 `preserve_thinking`（默认 true），GLM 接受 `clear_thinking`（默认 false）。Responses 接受 `store`（默认 false）和 `include`（额外响应字段列表）。Anthropic 还接受 `anthropic_version`（默认 `2023-06-01`）。Google 接受 `cached_content`（已有缓存资源）、`thinking_budget`（最低 -1，与 reasoning_effort 互斥）和 `include_thoughts`。这些字段均可省略，不需要先填写才能调用模型。
- `[tools.parallelism]` 只能**收窄**已声明 `Parallel` 的工具（例如强制
  `exclusive`）。把 exclusive 工具提成 `parallel` 会被拒绝。
- MCP 使用 `local` 或 `remote` 子表，二者只能选一个。本地 `local.command` 必须是字符串数组，不能是单个字符串。旧式顶层 `type`/`command`/`url` 等字段仍可读取，但新配置应使用子表。
- 内置 expert agent 键固定为：`explorer`、`fixer`、`oracle`、`designer`、
  `librarian`、`general`、`reviewer`、`historian`。其中六个可委派 expert 是 explorer/fixer/oracle/designer/librarian/general，reviewer 仅用于权限自动审查，historian 仅用于历史整理；没有自由形式的 agent map。
- `[agents.historian]` 发布结构化 JSON 契约：优先给它声明
  `capabilities.structured_output = "json_schema"` 的路由，由上游在解码层约束 JSON 语法。声明 `json_object` 的路由只表达“输出 JSON”的意图，模型仍可能返回语法损坏的响应，宿主只能整次拒绝。
- `agents.<expert>.allowed_models` 仅接受 `provider/model`。首项为专家默认路由，其余项供单次委派选择；空列表沿用专家配置的路由，未配置则跟随主路由。Web 专家设置支持调整默认项。单次委派的模型选择不会写回配置。
- `permissions.mode = "auto"` 的 Ask 矩阵与 `default` 相同，但由粘性的
  `reviewer` expert 来回答审批。`agents.reviewer.backend` 选择审查传输：`chat`
  走普通模型，`jev` 调用该 provider 的 Jev 接口。provider 上的
  `reviewer = "jev"` 是旧版标记，仅用于兼容已有配置。
- `generation.async_tools` 列出异步工具名，需同时满足 Astra 策略、`protocol = "responses"` 与 `capabilities.tools = true`；Astra 只支持 `low` 及以上的 reasoning effort。
- `capabilities.structured_output` 声明该路由的强制能力（非布尔值）：`json_schema` 由上游在解码层约束 JSON 语法，`json_object` 只表达“输出 JSON”的意图。
- `[fake.codex]`、`[fake.claude]` 与 `[fake.antigravity]` 省略的字段按真实主机或所模拟客户端的典型值推导；`fake.antigravity.style` 仅接受 `gateway`、`ide`、`cli`；`identity.installation_id` 必须是 UUID，否则会被替换；`clock.timezone` 需为 IANA 名。
- `[fake.codex.extra]` 的键不超过 64 字节且首字符为 ASCII 字母、只含字母数字与 `_` `.` `-`，值不超过 128 字节；不得使用 turn metadata 已占用的键（如 `session_id`、`thread_id`、`turn_id`、`agent_name`、`request_kind`）。
- `global.redact` 默认开启。一段内容是否脱敏只由它产生时的开关决定：开启期间产生的内容在写入时换成占位符，回复、工具执行与本地显示时还原；关闭期间产生的内容保持原样，不追溯扫描。请求组装不做脱敏，切换开关不触发重新推理。系统提示、指令文件与 skills 不脱敏。检测只在本地。模型下载或加载期间不能发送消息。会话内用 `/redact` 切换。
- `global.submit_while_running` 控制活动回合中新输入的处理时机，适用于本地提交与跨实例消息：`insert`（默认）在当前工具批次结束时关闭回合并作为下一回合执行，没有工具批次时在回合结束时执行，`queue` 等当前回合结束后按 FIFO 执行。
- `[providers.<name>.retry]` 从 `[global.retry]` 继承未填写字段。`enabled` 控制是否重试；`exponential_backoff = false` 时每次固定等待 `initial_delay_secs`（不叠加 jitter），`true` 时按 `backoff_multiplier` 指数增长并可叠加 `jitter_secs`。服务端有效的 `Retry-After` 仍优先。`max_attempts` 包含首次请求。
- `[server]` 用于 `letcode serve` 与 `letcode web`，修改需重启生效。`bind` 须为合法 `host:port`；`token` 与 `token_env` 互斥，优先级为 CLI 参数 > 环境变量（`LETCODE_SERVER_BIND` / `LETCODE_SERVER_TOKEN` / `LETCODE_SERVER_PUBLIC_URL`） > `[server]` > 默认值；`public_url` 与 `cors_origins` 项须以 `http://` 或 `https://` 开头；`push_idle_delay_secs` 范围为 `0`–`300`。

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

自定义 TUI 主题路径为 `~/.config/letcode/themes/<id>.toml`。

- 文件名 stem 即主题 `id`，由小写 ASCII 字母、数字、`-` 和 `_` 组成。
- 保留 id（文件会被忽略，不能覆盖）：`dark`（别名 `default`）、`plain`、`glass`（别名 `transparent`）、`wireframe`、`rainbow` 和 `light`。
- 若不存在会写入捆绑主题：`tokyonight-night`、`matrix`、`github-dark`、`anthropic`、`github-light`、`gruvbox-light`、`catppuccin-latte`、`catppuccin-frappe`、`catppuccin-macchiato`、`catppuccin-mocha`、`tokyonight-storm`、`tokyonight-moon` 和 `tokyonight-day`（可修改，不会覆盖已有文件）。
- TUI 用 `/theme` 选择，热重载会重新发现主题目录。

可接受字段（均为可选；颜色未写则回退 dark 调色板）。颜色值必须是
`#RRGGBB` 或 `#RGB` 字符串：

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
  权限 / Fast Mode / max iteration·tool caps 需要重启。
