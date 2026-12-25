# 配置参考手册

letcode 从用户主目录下的 TOML 文件读取系统配置：

```text
~/.config/letcode/letcode.toml
```

配置文件支持使用环境变量，也可以使用命令脱机验证格式：

```sh
letcode config validate
```

## 配置归属与生效

Configuration 管理配置文件的读取、校验、保存和变更通知。同一进程内，使用同一配置来源的工作区和会话共享一个 Configuration 实例。不同配置来源各有独立的实例。每个进程自行监听配置文件。

每个 Configuration 实例管理一个文件监听器，保留最近一次校验通过的配置快照。各会话独立订阅该实例，分别管理待应用的快照和已生效的设置。关闭一个会话时，其他会话的订阅继续有效。

TUI 和 Web UI 各自维护编辑草稿，Web UI 通过 Web Server 访问配置。前端在配置文件写入完成后显示保存成功。此时运行中的会话可能仍在使用旧配置。

内置编辑器和外部编辑器对 `letcode.toml` 的修改都通过文件监听触发重载。Configuration 合并文件变更通知，重新读取文件，校验通过后向订阅方发布配置快照。短时间内连续保存多次，可能只发布一份快照。

热重载时，若文件读取或校验失败，Configuration 保留最近一次有效快照，前端显示失败原因。SessionManager 用这份快照[创建或恢复会话实例](session.md#启动与运行资源)。首次加载失败时还没有有效快照，按[启动异常处理规则](#启动异常修复)处理。

各组件按字段的生效范围应用快照。[Session](session.md#配置热重载) 按收到快照和输入的先后顺序处理。启动时读取的设置见对应字段说明。

## 模型配置的解析与校验

Configuration 解析 TOML，通过 [Model 的配置解析接口](model-runtime.md#配置)传入服务商和模型设置。解析成功时，Configuration 根据返回的模型目录核对专家路由引用的模型，并将目录纳入配置快照。解析失败时，Model 返回相关配置项和错误原因。

启动、保存前校验、热重载和 `letcode config validate` 共用这套解析规则。配置检查可以独立运行。会话使用哪个模型、何时切换路由，由 [Session](session.md#模型路由与配置) 决定。

## 草稿保存冲突

TUI 和 Web UI 加载草稿时，以当时的 `letcode.toml` 全文为保存基准。注释和空白也参与比较。保存时，Configuration 取得文件写锁，重新读取磁盘内容并与基准比较。

如果内容一致，Configuration 校验修改后的完整配置，写入成功后以新内容作为下次保存的基准。如果内容不同，Configuration 返回冲突错误，保留磁盘上的文件。前端提示冲突并保留未保存的草稿。

即使两个编辑器修改了不同字段，后保存的草稿也会遇到冲突。外部编辑器若在 letcode 写入期间绕过文件锁直接保存，双方的修改仍可能相互覆盖。

## 编辑器补全与校验

仓库根目录的 `letcode.schema.json` 使用 JSON Schema（draft-07）描述配置结构。在 `letcode.toml` 首行加入注释指令，编辑器即可识别并提供补全与校验：

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json
```

Taplo、VS Code 的 Even Better TOML 与 Zed 等编辑器均支持该指令，也可指向本地文件路径。letcode 解析配置时会自动忽略注释。首次启动生成的默认配置已自带该声明。

Schema 检查字段名称、类型、枚举值与必填项，并拒绝未声明的未知字段。

## 交互式配置编辑器（/config）

会话运行期间，在终端输入 `/config` 打开内置的交互式配置编辑器。

### 浏览与搜索

- 编辑器按表逐层显示字段。按 `Enter` 或 `→` 进入子表，按 `Esc` 返回上一级。
- 在字段浏览列表中输入文字，可搜索整个配置中的字段路径。按 `Backspace` 删减搜索词。
- 选中字段后显示当前值、操作提示和本地化说明。凭据字段（如 `credential`）在列表中脱敏显示。

### 字段编辑与列表操作

- 文本和数字字段按 `Enter` 进入编辑，修改后按 `Enter` 确认，按 `Esc` 取消。数字格式错误时保留输入供继续修改。
- 布尔字段按 `Enter` 切换值。枚举和推理强度字段按 `Enter` 展开选项，用 `↑` / `↓` 选择，再按 `Enter` 确认。
- 数组字段（如 `allowed_models`、`command`）按 `Enter` 展开，用 `a` 追加元素，用 `d` 或 `Delete` 删除选中元素。按 `←` 或 `Esc` 收起列表。
- `providers`、`models` 和 `mcp` 等表提供新增条目选项。输入名称后生成新条目的初始字段。

### 草稿保存与配置重载

- 字段修改保留在内存草稿中。关闭有未保存改动的编辑器时，可选择保存、丢弃或继续编辑。
- 未编辑字段时，按 `Ctrl+S` 保存。保存前校验整个配置，写回时保留 TOML 注释。
- 配置读取和保存共用文件锁，读取会等待写入完成。遇到[保存冲突](#草稿保存冲突)时，编辑器保留草稿并显示错误。
- Windows 文件替换失败时保留恢复文件，并在错误中列出临时文件和备份目录路径。替换成功后，备份清理失败只记录警告。
- 保存后的重载流程见[配置归属与生效](#配置归属与生效)。

### 启动异常修复

当 `letcode.toml` 存在语法错误或非法字段时，TUI 模式在启动阶段进入原地修复流程，输出错误原因并提示按 `Enter` 调用环境变量 `$EDITOR` 打开文件，修复保存后重新载入；输入 `q` 则安全退出。非交互模式（如 `--cli`、`-p` 批处理与 `acp`）保持快速失败并输出错误。

## 顶层配置

| 配置项 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `active_provider` | 字符串 | `[providers]` 下首个服务商 | 当前会话默认使用的模型服务商名称 |
| `config_version` | 整数 | 必填 | 当前格式为 `1` |

## 全局配置 `[global]`

控制运行环境、文件路径与执行限制：

```toml
[global]
sessions_dir = "sessions"
log_file = "logs/combined.log"
tool_timeout_secs = 60
submit_while_running = "insert"
# redact = true
# max_iterations = 64
# max_tool_calls = 128
```

- `sessions_dir`：会话记录存储目录，相对路径按配置文件所在目录解析。
- `log_file`：运行日志输出文件，相对路径按配置文件所在目录解析。
- `tool_timeout_secs`：常规工具默认超时秒数。`shell__exec` 内部保持独立默认值 120 秒，`git` 与 `search__rg` 默认超时为 300 秒。
- `submit_while_running`：活动回合中新输入的处理方式，适用于本地提交与跨实例消息。`insert`（默认）在下一个工具批次结束时关闭回合并执行该消息，没有工具批次时在回合结束时执行；`queue` 等当前回合结束后执行。
- `max_iterations`：单个交互回合内允许的最大循环轮数。省略表示不设限制。
- `max_tool_calls`：单个交互回合内允许调用的工具总次数。省略表示不设限制。
- `redact` 默认开启。启用后，letcode 写入会话内容时会将密钥和个人信息替换为占位符，显示内容、执行工具和检索历史时再还原。系统提示、指令文件和技能正文保留原文。
  - `/redact` 修改全局配置。每个会话按[自己的队列](session.md#配置热重载)应用变更。若会话正在生成回复，本回合沿用原设置。切换开关后，已有内容保持原样。
  - 占位符形如 `{|>EMAIL:xxxxxxxx<|}`。映射表保存在 `sessions/maps/<session_id>.json`，随会话删除。
  - 检测在本地执行。首次启用时，letcode 将模型下载到 `models/astrlink-guard/`。模型下载或加载期间需等待准备完成后再发送消息。
  - 检测失败时，letcode 报告错误并停止写入该内容。请保留 `redact.key`。密钥丢失时，letcode 拒绝重建密钥，以便用户从备份中恢复原密钥。

### 上下文保留 `[global.compaction]`

```toml
[global.compaction]
preserve_recent_tokens = 12000
```

- `preserve_recent_tokens`：执行上下文压缩时，在历史末尾强制保留的 Token 预算。省略时根据当前模型的有效输入上限动态计算。

### 物理重试策略 `[global.retry]`

```toml
[global.retry]
enabled = true
max_attempts = 50
max_recovery_attempts = 3
initial_delay_secs = 1
exponential_backoff = true
backoff_multiplier = 2.0
jitter_secs = 1
```

- `enabled`：是否开启物理网络请求重试。
- `max_attempts`：未产生可观察副作用前允许的最大网络重试次数，计入首次请求。
- `max_recovery_attempts`：模型产生部分输出后，受控恢复迭代的最大重试次数。
- `initial_delay_secs`：首次重试前的初始等待秒数；在 `exponential_backoff = false` 时作为固定等待间隔。
- `exponential_backoff`：是否使用指数退避算法增加等待时间。
- `backoff_multiplier`：指数退避乘数。
- `jitter_secs`：退避时间的随机抖动范围秒数。

### 会话自动归档 `[global.session_archive]`

```toml
[global.session_archive]
enabled = true
older_than_days = 7
```

- `enabled`：是否在后台归档长期闲置的历史会话。
- `older_than_days`：判定会话闲置的天数阈值。归档会话仍可在列表中检索，在执行恢复时自动解压载入。

## 权限控制 `[permissions]`

设置系统执行外部操作时的默认授权级别。

```toml
[permissions]
mode = "default" # safe | default | auto | yolo
```

- `mode` 设置运行模式，支持四种级别。
  - `safe` 为安全模式。每次调用工具前均弹窗请求用户确认。
  - `default` 为默认模式。只读操作直接放行，写入与外部变更请求确认。
  - `auto` 为智能审查模式。由内置的安全审查专家自动裁决操作安全性。
  - `yolo` 为全自动模式。直接执行所有工具调用。

## 工具并发控制 `[tools.parallelism]`

限制特定工具的并发执行策略：

```toml
[tools.parallelism]
"fs__read" = "parallel"
"web__fetch" = "exclusive"
```

- 可选值包括 `parallel`（允许在同批次中重叠并发执行）与 `exclusive`（必须排他单线程执行）。该配置只能收窄工具自身声明的能力，不能强制并发未支持的工具。

## MCP 外部服务配置 `[mcp.<name>]`

letcode 在主会话启动时读取 MCP 服务配置。`enabled` 默认为 `true`。通过 `/mcp` 或 Web UI 提交的开关变更进入[会话队列](session.md#mcp-服务的启用与停用)。主会话及其各级子会话都空闲后，Session 按顺序保存并应用变更。

### 本地子进程服务

```toml
[mcp.local_server]
enabled = true
timeout = 5000

[mcp.local_server.local]
command = ["/path/to/server", "--stdio"]
environment = { ENV_VAR = "value" }
```

- `local.command`：可执行程序路径及参数列表。必填。
- `local.environment`：传递给子进程的环境变量键值对。别名为 `env`。
- `timeout`：服务响应与方法调用的超时毫秒数，默认为 5000 毫秒。
- `type` 与顶层 `command`/`environment` 是旧式扁平写法，仅用于兼容已有配置。

### 远程网络服务

```toml
[mcp.remote_server]
enabled = true
timeout = 10000

[mcp.remote_server.remote]
url = "https://example.com/mcp"
headers = { Authorization = "Bearer YOUR_TOKEN" }
```

- `remote.url`：远程服务 HTTP/SSE 端点地址。必填。
- `remote.headers`：请求时附带的自定义标头。
- `timeout`：网络请求超时毫秒数。
- `remote.oauth`：远程 MCP 暂不支持 OAuth 授权，必须保持为 `false`。
- `type` 与顶层 `url`/`headers`/`oauth` 是旧式扁平写法，仅用于兼容已有配置。

## 服务商配置 `[providers.<name>]`

单模型只需指定基础地址、凭据来源和模型 ID。以下示例显式选择 Responses。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

模型与服务商均可设置 `capabilities`、`generation`、`cache` 和 `protocol_settings`。按字段取值：模型显式设置优先，其次是服务商设置、models.dev 原厂记录、内置默认值。同名模型只查原厂，不采用网关提供的不同参数。内置快照可离线使用；`letcode config update-models` 可更新配置目录里的 `model_catalog.json`。

- `protocol`：传输协议类型，支持 `responses`、`completions`、`anthropic` 与 `google`。`google` 使用 Gemini `generateContent` 原生接口。模型设置优先于服务商设置；两处都省略时使用 OpenAI Chat Completions（`completions`）。
- `protocol_settings`：可选协议设置，模型继承 Provider 的设置并覆盖同名键。
- `model`：没有 `models` 表时，同时声明唯一模型。有且仅有一个表项时可省略；有多个表项时必须指定默认模型。
- `reviewer`：旧版 Jev 标记，仅用于兼容已有配置。新配置改用 `[agents.reviewer] backend`。
- `headers`：附加的固定请求头映射表。
- `query`：附加的固定 URL 查询参数映射表。

### 连接与传输 `[providers.<name>.transport]`

```toml
[providers.openai.transport]
connect_timeout_secs = 10
no_proxy_loopback = true
```

- `connect_timeout_secs`：TCP 与 TLS 握手建连超时秒数。
- `no_proxy_loopback`：回环地址（如 `127.0.0.1`）是否强制绕过代理。

### 服务商级重试 `[providers.<name>.retry]`

可选配置。继承 `[global.retry]` 的未声明字段，用于单独调整特定服务商的重试频率与上限。

### 认证配置 `[providers.<name>.auth]`

```toml
[providers.openai.auth]
type = "bearer"
credential_env = "OPENAI_API_KEY"
```

- `type`：认证方案，支持 `bearer`、`header`、`query` 与 `none`。
- `credential_env`：存储 API 密钥的环境变量名。默认值为 `<PROVIDER>_API_KEY`。
- `credential`：明文 API 密钥。优先读取 `credential_env` 指定的环境变量；环境变量为空时才使用该明文。
- `name`：当 `type` 为 `header` 或 `query` 时，携带凭据的标头名或查询参数键名。

### 端点地址与重写 `[providers.<name>.endpoints]`

```toml
[providers.openai.endpoints]
base_url = "https://api.openai.com/v1"

[providers.openai.endpoints.responses]
path = "responses"
query = { api_version = "2026-01-01" }
```

- `base_url`：必填，服务商 API 基础网关地址。协议端点的 `path` 可省略。
- 子表重写：支持配置 `responses`、`completions`、`anthropic`、`google` 与 `jev` 子表。Gemini 路径把模型名写在地址里，`google` 子表的 `path` 只需给到模型集合（默认 `/v1beta/models`）；`base_url` 以 `/v1` 结尾时，`v1beta` 路径会落在主机根上。每个子表支持 `path`（覆盖默认协议路径，可为绝对路径）与 `query`（追加查询参数）。

## 模型配置 `[providers.<name>.models."<model>"]`

以下字段用于覆盖模型的原厂数据，在模型表中按需填写。

| 字段 | 用途 |
| --- | --- |
| `display` | 模型菜单中的显示名称 |
| `model_override` | 实际发送给接口的模型 ID |
| `metadata_model` | 查询元数据的原厂 ID；不会改写请求中的模型 ID |
| `context_window`、`input_limit`、`output_limit` | 总窗口、最大输入容量、最大输出容量，单位均为 token |
| `effective_input_limit_tokens` | 本地输入预算上限 |
| `transport.websocket` | 使用 Responses WebSocket 传输 |

### 能力与生成参数

布尔能力字段接受 `true`、`false` 或 `"auto"`。省略和 `"auto"` 都会继承服务商设置，然后查原厂数据。显式 `false` 优先于自动值。`input_images` 同时适用于用户图片和工具结果图片。

采样参数如 `temperature`、`top_p` 没有显式值时不发送。`generation.max_output_tokens` 缺省时取输出容量，实际额度还受剩余窗口限制；`generation.reasoning_effort` 缺省时取适用的原厂默认强度。这两项允许 `"omit"`，要求不填充该字段。接口本身要求必填参数时不能用 `"omit"` 绕过，例如 Anthropic 的 `max_tokens`。

模型省略 `generation.reasoning_efforts` 时，先继承服务商列表；没有配置列表时从原厂记录或协议推导，并保留显式默认强度。模型写 `reasoning_efforts = []` 不继承服务商列表。`generation.service_tier` 指定路由的默认服务档位。会话按模型路由保存 `/fast` 的选择。

`protocol_settings.responses.async_tools` 列出 Responses 流式响应期间可提前执行的工具。启用 `generation.parallel_tool_calls` 后，Agent 按[工具并发规则](agent.md#流式响应期间提前执行工具)决定哪些调用可以提前启动。

### 提示词缓存 `[cache]`

```toml
[providers.openai.models."gpt-5.5".cache]
enabled = true
retention = "in_memory" # in_memory | 24h
namespace = "openai"
```

- `enabled`：是否启用服务商原生 Prompt 缓存。
- `retention`：缓存保留策略，`24h` 仅部分服务商的 Responses 协议支持。
- `namespace`：缓存命名空间划分。

### 协议专属选项 `[protocol_settings]`

这些设置均可省略。Provider 可以声明默认设置，模型覆盖同名键。`variant` 直接放在 `protocol_settings` 下。其他字段放在 `completions`、`responses`、`anthropic`、`google`、`qwen` 或 `glm` 子表中，例如 `protocol_settings.responses.store`。

```toml
[providers.deepseek.protocol_settings]
variant = "deepseek"
```

`variant` 显式设置优先，模型设置覆盖服务商设置。省略时按实际发送的模型标识（`model_override` 或配置键名）匹配家族前缀：`deepseek-`、`qwen`（可带数字后缀）、`qwq-`、`kimi-`、`glm-`、`doubao-`、`minimax-` 分别选择已有变体。标识可带命名空间前缀，取最后一个 `/` 之后的家族标识，大小写不敏感；其他名称使用 `standard`。Responses 仅 DeepSeek 家族选择 `deepseek`，其余使用 `standard`。Anthropic 与 Google 使用 `standard`。显式 `standard` 始终覆盖推导结果。

| 协议 | 可选设置 |
| --- | --- |
| Completions | `include_usage` 默认 true；`max_tokens_field` 可选 `max_tokens` 或 `max_completion_tokens`；`developer_role` 可选 `developer` 或 `system`。后两项缺省时使用所选变体的规则。Qwen 还接受 `thinking_budget`（与推理强度互斥，qwen4-max 须大于 0）、`preserve_thinking`（默认 true），GLM 接受 `clear_thinking`（默认 false）。 |
| Responses | `store` 默认 false；`include` 为额外响应字段列表，与原生推理回传所需字段合并。 |
| Anthropic | `anthropic_version` 默认 `2023-06-01`；`anthropic_betas` 为 Beta 请求头数组；`anthropic_thinking` 可显式选择 `disabled`、`adaptive` 或 `budget`。未配置且未请求推理时保留服务端默认值。Claude 4.5 使用 budget，不提供 effort 选项；现代型号的推理请求使用 adaptive。显式 disabled 会发送关闭指令。 |
| Google | `cached_content` 引用已有缓存资源；`thinking_budget` 与推理强度互斥，同时配置时报错；`include_thoughts` 覆盖是否输出思考摘要。 |

## 子代理配置 `[subagents]`

```toml
[subagents]
mode = "swarm" # expert | swarm，默认 expert
max_depth = 3
max_concurrent = 16
max_pending_messages = 16
max_message_bytes = 16384
# run_timeout_secs = 600 # 可选，省略则不限时
```

| 配置项 | 默认值 | 说明 |
| --- | --- | --- |
| `mode` | `"expert"` | `expert` 由父代理委派，子代理不再委派；`swarm` 支持成员继续委派与同树消息 |
| `max_depth` | `3` | swarm 最大深度，根为 0，包含上限 |
| `max_concurrent` | `16` | 同一根会话的子代理并发上限，包含启动预约、执行中和消息恢复预约；结束后释放名额 |
| `max_pending_messages` | `16` | 每会话待处理消息数上限，跨 run 交接保留 |
| `max_message_bytes` | `16,384` | 单条消息正文的 UTF-8 字节数上限 |
| `run_timeout_secs` | 不限时 | 可选的 swarm 子 run 总时限秒数，请求与模板均未指定超时时使用 |

数值字段必须为正整数，超时还须在运行时可表示的期限范围内。非法模式、未知字段与无效数值会报错。swarm 限制不改变 `expert` 的运行行为。

配置在新根会话创建时记录，配置重载只影响后续新根会话。恢复使用保存的上限，历史成员不占并发名额。旧字段 `max_descendants` 兼容读取为 `max_concurrent`，两者不可同时填写。消息接纳、权限与取消规则见[子代理组件](subagents.md#swarm-模式)。

## 专家路由配置 `[agents.<expert>]`

为特定内置专家指定独立的服务商与模型。配置专家时必须同时填写 `provider` 与 `model`：

```toml
[agents.explorer]
provider = "openai"
model = "gpt-5.5"
allowed_models = ["openai/gpt-5.5"]
reasoning_effort = "medium"
```

支持配置以下 8 个内置专家：

1. `explorer`：代码库只读检索与探索专家。
2. `fixer`：代码实现与故障修复专家。
3. `oracle`：根因分析与风险审查专家。
4. `designer`：系统方案与交互设计专家。
5. `librarian`：技术资料与上下文归档专家。
6. `general`：通用任务辅助专家。
7. `reviewer` 是权限安全审查内部专家。
8. `historian`：会话历史整理与上下文压缩内部专家。

- `allowed_models`：该专家允许使用的路由列表，格式为 `provider/model`。列表第一项作为默认路由；后续项限定单次 `agent__*` 委派时可通过参数覆盖的目标模型范围。未配置专家路由时，系统自动回退至全局默认模型。
- `reasoning_effort`：该专家每次运行使用的思考强度。所选模型必须支持该档位。
- `backend`：仅 `reviewer` 使用。`chat` 走普通模型审查；`jev` 调用该 provider 的 Jev 接口，要求 `auth.type = "bearer"`。

## 仿真伪装配置 `[fake]`

在开启 `/fake` 时伪装请求元数据特征，模拟特定开发工具环境：

```toml
[fake.identity]
# installation_id = "..."
# agent_name = "Hypatia"

[fake.clock]
timezone = "Asia/Shanghai"

[fake.codex]
version = "0.179.0"
app_version = "26.1215.61830"
originator = "Codex Desktop"
sandbox = "none"
sandbox_mode = "danger-full-access"
shell = "zsh"

[fake.claude]
version = "2.1.355"
package_version = "0.128.0"
runtime_version = "v26.12.1"
timeout = "600"

[fake.antigravity]
style = "gateway" # gateway | ide | cli
version = "1.2.15"
```

- `[fake.identity]`：客户端安装 ID 与代理标识。
- `[fake.clock]`：请求模拟使用的 IANA 时区名称。
- `[fake.codex]`：Codex 桌面端环境剖面参数。`app_version` 是 User-Agent 末尾括号中的应用版本，省略时 `Codex Desktop` 使用内置的桌面端版本，其他 `originator` 与 `version` 相同。`[fake.codex.extra]` 支持最多 16 个额外的请求元数据键。
- `[fake.claude]`：Claude Code 命令行工具剖面参数。
- `[fake.antigravity]`：Google Antigravity 客户端剖面参数，用于 Gemini `google` 协议路线的请求头伪装。

未声明的字段由系统在运行时自动检测当前主机的真实环境补充。详细规范参见[客户端特征仿真](fake.md)。

## 服务端配置 `[server]`

配置 `letcode serve` 与 `letcode web` 的 HTTP / SSE 监听、鉴权、跨源和 Web Push 选项。该表不支持热重载，修改后需重启服务进程生效。

```toml
[server]
bind = "127.0.0.1:8765"
token_env = "LETCODE_SERVER_TOKEN"
# token = "your-static-token"
# public_url = "https://dev.tailnet.ts.net"
# cors_origins = ["https://app.example.com"]
push_enabled = true
push_idle_delay_secs = 5
```

| 配置项 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `bind` | 字符串 | `"127.0.0.1:8765"` | 监听地址，须为合法 `host:port` 套接字地址 |
| `token` | 字符串 | 省略 | 静态访问主 Token，不可与 `token_env` 同时设置 |
| `token_env` | 字符串 | 省略 | 存放访问主 Token 的环境变量名，不可与 `token` 同时设置 |
| `public_url` | 字符串 | 省略 | 外部访问基址，须以 `http://` 或 `https://` 开头，用于生成扫码配对链接 |
| `cors_origins` | 字符串数组 | `[]` | 允许跨源访问的浏览器源列表，每项须以 `http://` 或 `https://` 开头；为空时拒绝跨源写请求 |
| `push_enabled` | 布尔值 | `true` | 是否启用 VAPID Web Push 订阅与离线通知 |
| `push_idle_delay_secs` | 整数 | `5` | 存在活跃 SSE 客户端时，挂起的权限或提问通知延迟推送秒数，范围 `0`～`300` |

`bind`、`token` 与 `public_url` 的生效优先级依次为命令行参数、环境变量（`LETCODE_SERVER_BIND`、`LETCODE_SERVER_TOKEN`、`LETCODE_SERVER_PUBLIC_URL`）、`[server]` 配置表与内置默认值。`token` 与 `token_env` 均未提供时，服务启动生成 32 字节随机临时 Token。服务端架构与接口说明见 [HTTP / SSE 与 Web 服务端](server.md)。

## 记忆配置 `[memory]`

配置主 Agent 的用户级与项目级记忆文件。该表在进程启动时读取，修改后需重启 letcode 生效。MEMORY.md 的内容在每个新会话或恢复会话开始时重新读取。

```toml
[memory]
enabled = true
user_limit = 1000
project_limit = 2000
```

| 配置项 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `enabled` | 布尔值 | `true` | 是否注入记忆快照并提供记忆工具 |
| `user_limit` | 整数 | `1000` | 用户级 MEMORY.md 的字符上限，至少为 `1` |
| `project_limit` | 整数 | `2000` | 项目级 MEMORY.md 的字符上限，至少为 `1` |

用户级文件为 `~/.config/letcode/MEMORY.md`，项目级文件为 `~/.config/letcode/memory/<hash>/MEMORY.md`。`<hash>` 取自 git common dir 规范化路径的 sha256，无 `.git` 时取当前目录。两份文件的快照在会话开始时注入主 Agent 提示，子代理不注入也不能写。写入超过字符上限时拒绝，字符按 Unicode 计。

## 最小可用示例

导出 `OPENAI_API_KEY` 后，将以下配置保存为 `~/.config/letcode/letcode.toml`。

```toml
#:schema https://raw.githubusercontent.com/letr007/letcode/main/letcode.schema.json

config_version = 1

[providers.openai]
base_url = "https://api.openai.com/v1"
api_key_env = "OPENAI_API_KEY"
model = "gpt-5.5"
protocol = "responses"
```

## 源码索引

- `src/configuration/document.rs` 解析和校验 TOML 文档。
- `src/configuration/snapshot.rs` 提供配置快照和路由查询。
- `src/configuration/model.rs` 选择默认服务商并请求模型目录。
- `src/configuration/agents.rs` 核对专家路由和审核模型的配置引用。
- `src/configuration/persistence.rs` 负责保留文件格式、检查保存冲突和原子替换。
- `src/configuration/watcher.rs` 合并文件通知，向各会话发布最近一次有效快照或加载错误。
- `src/configuration/schema.rs` 解析内置 JSON Schema，提供字段信息。
- `src/frontend/tui/runtime/config.rs` 处理终端配置编辑器的交互和草稿。
- `src/frontend/tui/recover.rs` 提供启动时的配置修复入口。
