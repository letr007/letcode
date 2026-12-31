# HTTP / SSE 与 Web 服务端

letcode 通过 `server` 组件提供基于 HTTP 与 SSE（Server-Sent Events）的本地服务接口，并可选挂载内嵌的 SolidJS Web/PWA（Progressive Web App）前端。桌面浏览器、手机 PWA 或外部脚本可以通过标准网络协议操控宿主机上的工作区会话。

## 启动方式

```sh
# 仅启动 HTTP / SSE 接口服务
letcode serve --bind 127.0.0.1:8765

# 启动服务并挂载内嵌 Web/PWA 前端
letcode web --bind 127.0.0.1:8765 --public-url https://dev.tailnet.ts.net --open
```

两个子命令支持以下参数。

| 参数 | 适用子命令 | 说明 |
| --- | --- | --- |
| `--bind <host:port>` | `serve`、`web` | 指定监听地址，默认 `127.0.0.1:8765` |
| `--token <token>` | `serve`、`web` | 指定访问主 Token |
| `--public-url <url>` | `serve`、`web` | 指定外部访问基址（须以 `http://` 或 `https://` 开头），用于生成终端配对链接与二维码 |
| `--open` | `web` | 启动后自动调用系统默认浏览器打开界面 |

配置读取按优先级依次为命令行参数、环境变量（`LETCODE_SERVER_BIND`、`LETCODE_SERVER_TOKEN`、`LETCODE_SERVER_PUBLIC_URL`）、`letcode.toml` 中的 `[server]` 表与内置默认值。完整配置项见[配置参考手册](configuration.md#服务端配置-server)。

## 进程边界与架构

[Web Server](../architecture.md#server) 管理认证、连接、工作区路由、协议转换和事件补发。浏览器中的 Web UI 管理界面状态。

```mermaid
flowchart LR
    UI["Web UI"] --> Server["Web Server"]
    API["HTTP 客户端"] --> Server
    Server -->|订阅列表、获取句柄、查询记录、提交答复| Manager["SessionManager"]
    Manager -->|管理实例| Session
    Server --> Handle["SessionHandle"]
    Handle -->|提交命令、订阅会话详情| Session
    Server --> Configuration
    Server -->|历史用量| Observability
```

Web Server 主进程按工作区启动本地工作进程。工作进程通过 SessionManager 获取[会话句柄](session.md#会话句柄)。配置读写和历史用量查询分别交给 Configuration 与 Observability。

Web UI 切换工作区后，Web Server 将会话请求路由到目标工作区。若请求恢复的会话属于其他工作区，服务端返回 `404 Not Found`。

Web UI 切换查看对象时，原会话继续运行。工作区没有活动会话时，Web UI 仍可查询和订阅会话列表，自行决定何时[新建或恢复会话](session.md#选择与替换会话)。

访问远程工作区时，本地服务转发请求，远端负责执行和路径解析。关闭本地转发只断开本地连接。停止远程工作区需要单独请求远端服务。

浏览器断开后，工作进程继续托管会话。服务退出时，主进程通知本地工作进程停止。工作进程请求关闭所属会话，等待清理并报告超时。

## 会话与运行实例

SessionManager 为每个运行实例分配 `instance_id`。Web Server 从 [SessionHandle](session.md#会话句柄) 取得这个标识，返回给访问该实例的客户端。实例关闭或替换后，旧标识失效。重新打开同一段历史时，`session_id` 保持不变，新实例取得新的 `instance_id`。

| 标识 | 作用范围 | 用途 |
| --- | --- | --- |
| `session_id` | 一段会话历史 | 查询历史、恢复会话、查找当前活动实例 |
| `instance_id` | 一个运行实例 | 将会话详情订阅和控制请求绑定到目标实例 |
| `seq` | 实例内的事件流 | 定位已收到的事件，供断线后补发 |

Web UI 通过 `POST /v1/sessions` 新建会话。请求体可包含五项[初始设置](session.md#启动与运行资源)，分别为 `model_id`、`reasoning_effort`、`permission_mode`、`fast_mode` 和 `fake_client`。省略的字段沿用启动默认值。`fast_mode` 和 `fake_client` 取 `null` 时关闭对应功能。初始设置在首次返回的会话快照中生效。

客户端通过 `POST /v1/sessions/{id}/resume` 打开已有会话。Web Server 先查找该工作区的活动实例。找到时返回该实例的快照，否则请求 SessionManager 从历史恢复会话。创建、恢复和读取当前视图的响应都包含 `instance_id`。

客户端按 `session_id` 查询[会话记录](session.md#会话查询)，可分页读取历史消息、查看分支树、查询 Shell 命令和子会话列表。

向运行实例提交命令时，客户端用 `session_id` 指定会话，在 URL 查询参数中传入 `instance_id`。Web Server 根据这两个标识取得会话句柄。提交或撤回输入、中断回合、执行或取消 Shell 命令、取消任务、修改会话设置、重命名和历史导航都遵循这条规则。

指定会话没有活动实例时，读取该实例的视图、订阅其事件和提交命令都返回 `404 Not Found`。同一会话已换成新实例时，针对旧实例的命令返回 `409 Conflict`。例如，迟到的中断请求只对原实例有效，新实例的回合继续运行。

调用 `DELETE /v1/prompts/{submission_id}` 时，Session 按处理请求时的队列撤回消息。撤回成功后，Web Server 返回 `202 Accepted`。消息已离开队列时返回 `409 Conflict`，当前回合继续运行。

Session 在回合执行或手动整理期间拒绝历史导航、从历史重发消息和再次整理。Web Server 返回 `409 Conflict`。

客户端通过 `POST /v1/sessions/{id}/close?instance_id=…` [关闭实例](session.md#关闭会话)。服务端停止接受该实例的命令，结束详情订阅，返回 `204 No Content`。实例在后台清理资源。客户端紧接着请求删除会话时，服务端等清理完成后再删除历史。

## 重复提交

Web Server 按[运行实例](#会话与运行实例)识别重复提交。客户端为每次新操作分配新标识。因网络中断重试同一次操作时，客户端沿用原标识。

| 操作 | 标识 | 重复提交时的处理 |
| --- | --- | --- |
| 提交新消息、重新提交历史消息 | `submission_id` | 两个入口共用去重记录。原提交已受理时，Web Server 直接返回 `202 Accepted` |
| 执行用户 Shell 命令 | `id` | 同一标识和命令已受理时返回 `202 Accepted`。同一标识对应不同命令时返回 `409 Conflict` |

Web Server 先定位目标实例，再检查提交标识。首次提交时，Web Server 按需取用暂存附件，将命令交给 Session。并发重试同一次提交时，后续请求等待原请求的受理结果。Session 确认受理后，Web Server 记录该标识并返回 `202 Accepted`。执行结果通过会话事件交付。

每个实例在内存中分别缓存最近 512 个消息提交标识和最近 512 个 Shell 命令标识。记录淘汰后，客户端再次使用旧标识可能触发新的执行。实例关闭时，Web Server 释放对应的缓存。

## 认证、配对与安全边界

- **主 Token**。未通过命令行、环境变量或 `[server]` 配置主 Token 时，进程启动随机生成 32 字节临时 Token 并打印到终端。所有 Token 与兑换码校验使用常量时间比对。
- **双通道鉴权**。除 `/v1/health`、`/v1/auth/pair` 与 `/v1/auth/login` 外，其余 `/v1/*` 接口均需鉴权。API 客户端携带 `Authorization: Bearer <token>`；浏览器登录或扫码兑换后获得 `letcode_session` Cookie（`HttpOnly`、`SameSite=Strict`，有效期 7 天并随请求滑动续期，单进程最多保留 64 个活跃会话）。检测到 `X-Forwarded-Proto: https` 或 `Forwarded: proto=https` 时，Cookie 自动附加 `Secure` 标志。
- **60 秒一次性配对**。`letcode web` 启动时打印一次性配对链接。配置了其他设备可访问的外部地址，或绑定了具体的局域网 IP 时，也会打印二维码。只监听本机时可直接打开链接。若监听所有接口，且要从其他设备扫码，请设置 `--public-url`。客户端调用 `POST /v1/auth/pair` 换取会话 Cookie 后，兑换码立即作废。
- **限流与跨源保护**。登录与兑换接口按来源 IP 限流，60 秒内失败满 10 次返回 `429 Too Many Requests`。所有 `POST`、`PUT`、`PATCH`、`DELETE` 请求校验 `Origin` 头，未在 `[server].cors_origins` 中显式放行的跨源写请求返回 `403 Forbidden`。

登录用户可直接执行 shell 命令，执行权限与服务进程一致。

## 事件同步与人机交互

### 会话列表与详情订阅

Web UI 每个标签页为当前工作区建立一条 SSE 连接。Web Server 通过这条连接推送会话列表和当前选中会话的详情。未选中会话时，连接只传输列表，即使工作区没有活动实例也可建立连接。

Web Server 通过 SessionManager 订阅[工作区会话列表](session.md#会话列表)。每次建立连接时，服务端先发送 `session_list` 初始列表，再通过 `session_status_changed` 推送列表项、标题、运行状态和待处理交互数量的变化。列表更新失去连续性时，服务端重新订阅并发送最新列表。

Web Server 通过 SessionHandle [订阅会话详情](session.md#原子订阅)，按[运行实例](#会话与运行实例)分配推送序号 `seq`。只有详情事件推进该实例的补发游标。列表更新只影响对应的列表项。推送序号和 EventStore 的日志序号各自独立。

父会话提供子任务状态、进度和待处理交互。用户打开子会话详情时，Web UI 在 SSE 请求中指定 `child_session_id`。Web Server 通过同一条连接发送 `child_session_output`，先交付子会话快照，再推送回复、推理和工具输出增量。

每个标签页独立选择子会话。子会话再次运行时会取得新的 `child_instance_id`。子会话输出保留父会话的补发游标，重连时从新的子会话快照继续显示。

### 首次连接与重连

Web UI 通过 `GET /v1/events` 建立连接。只订阅列表时，客户端省略 `session_id`、`instance_id` 和详情游标。切换会话时，Web UI 关闭旧连接，为目标会话重建连接，并用新连接的初始列表同步切换期间的变化。

选中会话时，Web UI 按以下步骤同步详情。

1. Web UI 通过 `GET /v1/state` 按 `session_id` 取得[会话视图](session.md#原子订阅)、`instance_id` 和对应的推送序号 `latest_seq`。视图包含当前回合、临时输出、排队输入、待办、活动任务、待处理交互、当前设置和待生效的变更。
2. 建立 SSE 连接时，Web UI 携带 `session_id` 和 `instance_id`。首次订阅时，`after_seq` 取视图中的 `latest_seq`。同一实例重连时，用 `Last-Event-ID` 或 `after_seq` 指定最后收到的详情序号。
3. Web Server 只补发同一实例缓冲区内的后续详情事件，再继续实时推送。实例已更换、序号超出补发范围或详情事件积压超出通道容量时，Web Server 发送 `resync_required`。
4. Web UI 发现 `instance_id` 变化或收到 `resync_required` 时，重新同步视图和历史。Web UI 用新视图替换原有的临时状态，订阅新视图对应序号之后的事件。

会话快照的 `pending_queue` 按接收顺序列出输入、设置变更和配置更新。Web UI 收到 `queue_changed` 后替换这份列表。排队的本地消息通过 `submission_id` 关联 `queued_prompts` 中的文本、技能和附件数量。跨实例消息仅列出来源会话。

取消选择或关闭最后一个实例后，Web UI 只订阅列表。若目标会话已停止运行，详情请求返回 `404 Not Found`，Web UI 重新建立仅订阅列表的连接。

缓冲区最多保留 3,000 条事件，序列化体积上限为 8 MB。文本、推理和工具输出增量按 40 ms 窗口合批。控制事件和交互事件到达时，先发出此前的增量。SSE 心跳间隔为 25 秒。

### 断线后的消息重试

消息发出后若连接中断，Web UI 保留受理结果未知的提交。重连后，Web UI 先同步目标会话的视图和事件，再按原 `instance_id` 和 `submission_id` 核对受理结果。

| 同步结果 | Web UI 的处理方式 |
| --- | --- |
| 已确认原提交入队或开始执行 | 释放待确认内容 |
| 原实例仍在运行，受理结果仍然未知 | 自动重试，沿用原 `session_id`、`instance_id`、`submission_id` 和原请求内容，包括附件标识和所选技能 |
| 原实例已关闭或更换 | 停止自动重试，保留原消息供用户取回 |

SSE 补发缓冲区和[提交去重缓存](#重复提交)分别维护。即使原事件已被淘汰，只要去重记录仍在，Web Server 就会直接返回 `202 Accepted`。若去重记录也已淘汰，重试可能导致重复执行。

若重试需要取用的暂存附件已过期，Web Server 返回 `400 Bad Request`，错误码为 `attachment_expired`。`details.attachment_id` 标明失效的附件。Web UI 提示用户重新上传，保留原消息和其他附件供取回。

### 审批、问答与任务

Web Server 用 `request_id` 标识[发起交互的实例](session.md#审批与问答)及其 `InteractionId`。客户端从父会话视图答复子会话的审批时，Web Server 仍按原请求定位子会话。SessionManager 将答复转交给发起请求的实例。

客户端重新连接到同一实例时，仍在等待答复的请求沿用原标识。实例关闭时，其请求标识随之失效。会话重开或工作进程重启后，新请求使用新的标识。Web Server 拒绝旧请求的迟到答复。

答复内容无效时返回 `400 Bad Request`，请求保持待处理状态。重复答复返回 `409 Conflict`。活动任务由 Session 的 Tasks 模块管理。Web UI 根据 `tasks_snapshot` 和后续事件更新任务列表。

## HTTP 与 SSE 接口概览

| 分组 | 端点 | 说明 |
| --- | --- | --- |
| 健康与鉴权 | `GET /v1/health`、`POST /v1/auth/pair`、`POST /v1/auth/login`、`POST /v1/auth/logout` | 服务探测、扫码配对、Token 登录与登出 |
| 状态与事件流 | `GET /v1/state`、`GET /v1/events` | 读取会话视图，通过[同一条 SSE 连接](#会话列表与详情订阅)订阅工作区列表和可选的会话详情 |
| 提示词与控制 | `POST /v1/prompts`、`POST /v1/sessions/{id}/messages/{message_id}/retry`、`DELETE /v1/prompts/{submission_id}`、`POST /v1/interrupt` | 提交提示词（支持附件与技能）、重发历史消息、撤回排队提示词、中断当前回合。网络重试见[重复提交](#重复提交) |
| Shell 命令 | `GET/POST /v1/shells`、`DELETE /v1/shells/{id}` | 查询、执行和取消用户输入的命令 |
| 人机交互 | `POST /v1/permissions/{request_id}`、`POST /v1/questions/{request_id}` | 响应权限审批或回答模型提问 |
| 附件上传 | `POST /v1/attachments`、`GET /v1/sessions/{id}/attachments/{attachment_id}` | 上传图片、音频、视频或 PDF（单文件上限 20 MB，暂存 30 分钟，最多 32 份）；读取历史附件 |
| 会话管理 | `GET/POST /v1/sessions`、`POST /v1/sessions/{id}/resume`、`POST /v1/sessions/{id}/close`、`PATCH/DELETE /v1/sessions/{id}`、`GET /v1/sessions/{id}/messages` | 列举、新建、恢复、关闭、重命名、删除会话与分页拉取消息（默认 50 条，上限 200 条） |
| 子会话与历史 | `GET /v1/sessions/{id}/children`、`GET /v1/sessions/{id}/children/{child_id}/messages`、`GET /v1/sessions/{id}/history`、`POST /v1/sessions/{id}/navigate\|undo\|redo\|compact` | 查看子代理成员与对话、浏览历史树、分支导航、撤销、重做与上下文压缩 |
| 历史树选择 | `POST /v1/sessions/{id}/history/select` | 按 `entry_id` 选择节点，提交成功后向发起请求的标签页返回草稿 |
| 设置与配置 | `PATCH /v1/settings`、`GET /v1/agents`、`PATCH /v1/agents/{name}/models`、`GET/PATCH /v1/config`、`POST /v1/config/provider-models` | 调整当前会话设置、编辑专家可用模型列表、读写 `letcode.toml` 配置、按未保存的提供商表单请求上游 `/models` |
| 用量统计 | `GET /v1/usage?utc_offset_minutes=` | 返回近 53 周的 token 用量统计，包含全部工作区和当前工作区两份，按请求方的 UTC 偏移划分日期（范围 ±14 小时） |
| Web Push | `GET /v1/push/vapid-public-key`、`POST/DELETE /v1/push/subscriptions` | 获取 VAPID 公钥、注册与注销浏览器推送订阅 |

`GET /v1/config` 和 `GET /v1/agents` 在返回编辑视图时一并返回文件内容标识 `revision`。调用 `PATCH /v1/config` 或 `PATCH /v1/agents/{name}/models` 时，请求体必须带上加载草稿时取得的 `revision`。

Configuration 按[整份文件检查冲突](configuration.md#草稿保存冲突)。保存成功后，Web UI 使用响应中的新 `revision`。文件已变更时，服务端返回 `409 Conflict`，Web UI 保留草稿并提示用户。

`POST /v1/shells` 接收 `id`、`command`、`session_id` 和 `instance_id`。
接受请求后返回 `202 Accepted`，输出和状态经 SSE 推送。
`GET /v1/shells` 查询记录，`DELETE /v1/shells/{id}` 取消命令。

## Web / PWA 前端功能

### 多标签页草稿

`GET /v1/sessions/{id}/history` 返回当前节点标识和历史树。每个条目的 `navigable` 表示能否选择该节点，`details` 包含可展开的执行详情。

选中用户消息时，`history/select` 将游标移到父节点。响应中的 `draft` 包含文本、所选技能和新分配的附件票据。其他标签页同步导航位置，各自保留原草稿。选择其他可导航节点时，`draft` 为 `null`。消息气泡的“从这里继续”通过 `navigate` 直接定位到指定消息。

Web UI 按工作区和会话分别保存草稿。浏览器本地存储保留最近 100 份草稿的文本、所选技能和 Shell 模式。每次保存只更新对应工作区和会话的草稿。

同一浏览器的同源标签页各自编辑输入框内容。多个标签页打开同一工作区的同一会话时，共享一份持久化草稿。刷新页面或重新打开会话时，Web UI 恢复最后一次保存的内容。

草稿中的附件引用仅保存在各自标签页的内存中。刷新页面或停止工作区后，用户需要重新上传附件。删除会话时，Web UI 清除对应草稿。移除工作区时，Web UI 清除该工作区的全部草稿。

提交消息时，发起提交的标签页按[乐观提交规则](../architecture.md#消息提交与草稿恢复)暂存内容并清空自己的输入框。收到 `202 Accepted` 或确认同一提交已入队或开始执行时，该标签页释放对应的待确认内容。断线后仍未确认的消息按[重试规则](#断线后的消息重试)处理。

### 界面与操作

内嵌前端位于 `web/` 目录，采用 SolidJS、TypeScript、Tailwind CSS 与 `vite-plugin-pwa` 构建，适配桌面与移动端浏览器，支持安装为独立 PWA 应用。

- **对话与富文本渲染**。支持流式 Markdown、`highlight.js` 代码高亮、`KaTeX` 数学公式、`Mermaid` 矢量图表、Diff 视图与图片附件预览，支持粘贴或拖拽上传多模态附件。
- **多会话与子代理视图**。侧边栏（移动端为会话抽屉）展示当前工作区所有会话的运行状态、未决审批提醒与空白草稿复用；提供任务托盘、待办清单、排队提示词管理、子代理活动卡片与子会话抽屉。
- **历史导航与快捷命令**。提供可视化历史树、撤销、重做与上下文压缩。输入框支持 `/new`、[`/init`](instructions.md#制定项目指令)、`/compact`、`/undo`、`/redo`、`/tree`、`/todo`、`/fake`、`/redact`、`/skills`、`/agents`、`/subagents`、`/display`、`/help`、`/settings` 与 `/status` 斜杠命令。`/status` 打开用量统计，展示热力图、近 30 天柱状图和模型、工具排行。
- **在线设置与配置管理**。设置弹窗包含六个分页（模型与推理、提供商、代理与策略、安全与隐私、工具与 MCP、外观与通用）。运行时支持切换当前会话路由、权限模式、快速模式、请求伪装、本地脱敏、MCP 开关、深浅色主题、中英文界面与 Web Push 通知，并可直接编辑 `letcode.toml` 中的服务商、模型与全局策略配置。

在空输入框输入 `!` 进入 shell 模式，按 `Enter` 执行命令。
提交后回到普通输入。按 `Esc` 退出 shell 模式，空输入时也可按 `Backspace` 退出。
点击命令旁的“取消”按钮可取消命令。

命令在服务器的工作区执行。执行环境和结果用途见 [shell 命令说明](../help/zh-CN.md#执行-shell-命令)。

## Web Push 离线通知

启用 `[server].push_enabled`（默认 `true`）时，服务端在 `<config_dir>/web_push.json`（Unix 权限 `0600`）持久化 P-256 VAPID 密钥对与浏览器订阅信息。

- 该实例没有活跃的详情订阅时，发生权限审批、模型提问或回合结束会立即发送加密 Web Push。
- 该实例有活跃的详情订阅时，普通回合结束不推离线通知。挂起的权限审批或提问在等待 `push_idle_delay_secs`（默认 5 秒，范围 `0`～`300`）仍未响应后再发送推送。
- 推送端点返回 `404` 或 `410` 时自动清理失效订阅。通知正文仅包含工作区名与简短摘要，点击通知由 Service Worker 聚焦或打开对应会话页面。

## 内嵌构建与本地开发

### 生产构建与内嵌

`web/` 目录使用 pnpm 与 Vite 打包，并在构建阶段生成 `.br` 与 `.gz` 预压缩产物至 `web/dist/`。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo build --release --locked --features embed-web
```

`build.rs` 检测到 `web/dist/index.html`（或其 `.br`/`.gz` 变体）时自动开启 `letcode_embedded_web` 条件编译并嵌入静态资源；显式传入 `--features embed-web` 但缺少 `web/dist/` 时编译报错。运行时由 `src/server/web/assets.rs` 按请求头 `Accept-Encoding` 协商返回 Brotli、Gzip 或原始资源，对 `assets/` 下的哈希产物设置长缓存，对非文件路由回退到 `index.html`。

### 前端本地热重载开发

开发前端时，先启动本地服务端，再启动 Vite 开发服务器（已配置将 `/v1` 代理至 `http://127.0.0.1:8765`）。

```sh
# 终端 1：启动后端 API 服务
cargo run -- serve --bind 127.0.0.1:8765 --token dev-token

# 终端 2：启动前端开发服务器
pnpm --dir web dev
```

前端单元测试和类型检查命令如下。

```sh
pnpm --dir web typecheck
pnpm --dir web test
```

## 当前源码入口

- `src/server/web/supervisor.rs`、`src/server/web/workspace.rs` 和 `src/server/web/worker.rs` 负责工作区路由与进程管理。
- `src/server/web/manager.rs` 维护 Web 会话连接和路由。
- `src/session/interaction.rs` 按交互标识校验答复，管理等待与取消。
- `src/server/web.rs` 定义服务启动入口、配置优先级解析、终端配对二维码输出与有序停机。
- `src/server/web/auth.rs` 实现主 Token 管理、常量时间比对、一次性扫码兑换码、会话 Cookie、Origin 校验与 IP 限流。
- `src/server/web/bridge.rs` 实现事件补发、40 ms 合批和实时快照，按交互标识更新父子会话的待答请求。
- `src/server/web/running_tasks.rs` 将活动任务映射为 Web 协议中的任务列表。
- `src/server/web/protocol.rs` 定义 `/v1` 请求响应模型、SSE 事件信封与错误响应格式。
- `src/server/web/routes.rs` 实现全部 `/v1` REST 与 SSE 路由、CORS 中间件、多模态附件暂存与历史消息投影。
- `src/server/web/push.rs` 实现 VAPID 密钥持久化、订阅管理与 Web Push 异步投递。
- `src/server/web/assets.rs` 负责内嵌预压缩静态资源与 SPA 路由回退。
- `web/src/App.tsx`、`web/src/store.ts`、`web/src/api.ts` 实现前端主界面、全局状态与 `/v1` API 客户端。
- `web/src/session/selection.ts`、`web/src/session/stream.ts` 实现会话选择状态机与 SSE 断线重连流管理。
- `web/src/sw.ts` 实现 PWA 预缓存与 Web Push 通知点击处理。
