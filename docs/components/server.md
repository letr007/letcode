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

一个服务进程固定绑定启动目录对应的工作区，不内置内网穿透或公网中继。默认只监听回环地址 `127.0.0.1:8765`，跨设备访问与 HTTPS 加密交由 Tailscale Serve、SSH 隧道或反向代理提供。

```mermaid
flowchart LR
    Web["Web / PWA (SolidJS)"] -->|"Cookie / HTTPS"| Routes["Axum Routes & Auth"]
    Client["API 客户端"] -->|"Bearer Token"| Routes
    Routes -->|"REST / SSE"| Manager["SessionManager"]
    Manager -->|"按会话路由"| Bridge["ServerBridge (per session)"]
    Bridge <-->|"SessionCommand / SessionTransportEvent"| Engine["SessionEngine"]
    Bridge -->|"状态变更广播"| Manager
    Bridge -->|"VAPID Web Push"| Push["FCM / APNs"]
```

`SessionManager` 在同一工作区内同时托管多个活跃会话，每个已加载会话拥有独立的 `SessionEngine` 与 `ServerBridge`。

- 新建或恢复会话不会中止其他正在运行的会话，前端可通过 `session_id` 参数切换查看不同会话。
- 全局广播通道向所有 SSE 连接推送 `session_status_changed` 事件，用于同步会话列表中的运行状态、标题、待审批计数与删除状态。
- 所有客户端断开连接时，后台会话保持运行，直到进程收到 `SIGINT` 或 `SIGTERM` 执行有序停机（超时 3 秒）。

## 认证、配对与安全边界

- **主 Token**。未通过命令行、环境变量或 `[server]` 配置主 Token 时，进程启动随机生成 32 字节临时 Token 并打印到终端。所有 Token 与兑换码校验使用常量时间比对。
- **双通道鉴权**。除 `/v1/health`、`/v1/auth/pair` 与 `/v1/auth/login` 外，其余 `/v1/*` 接口均需鉴权。API 客户端携带 `Authorization: Bearer <token>`；浏览器登录或扫码兑换后获得 `letcode_session` Cookie（`HttpOnly`、`SameSite=Strict`，有效期 7 天并随请求滑动续期，单进程最多保留 64 个活跃会话）。检测到 `X-Forwarded-Proto: https` 或 `Forwarded: proto=https` 时，Cookie 自动附加 `Secure` 标志。
- **60 秒一次性配对**。`letcode web` 启动时打印一次性配对链接。配置了其他设备可访问的外部地址，或绑定了具体的局域网 IP 时，也会打印二维码。只监听本机时可直接打开链接。若监听所有接口，且要从其他设备扫码，请设置 `--public-url`。客户端调用 `POST /v1/auth/pair` 换取会话 Cookie 后，兑换码立即作废。
- **限流与跨源保护**。登录与兑换接口按来源 IP 限流，60 秒内失败满 10 次返回 `429 Too Many Requests`。所有 `POST`、`PUT`、`PATCH`、`DELETE` 请求校验 `Origin` 头，未在 `[server].cors_origins` 中显式放行的跨源写请求返回 `403 Forbidden`。

登录用户可直接执行 shell 命令，执行权限与服务进程一致。

## 事件同步与人机交互

- **定序缓冲与合批**。每个 `ServerBridge` 为本会话外发事件分配单调递增序号 `seq`，环形缓冲保留最近 3,000 条（序列化体积上限 8 MB）。流式增量（`assistant_delta`、`reasoning_delta`、`tool_output_delta`）按 40 ms 窗口合批；遇到控制或交互事件时立即冲刷，保持事件严格有序。
- **断线恢复与心跳**。`GET /v1/events` 每 25 秒发送 SSE 心跳，支持 `Last-Event-ID` 请求头或 `after_seq` 查询参数补发遗漏事件。游标落出环形缓冲时下发 `resync_required`，客户端重新拉取 `GET /v1/state`（含进行中轮次、队列、待办、活跃任务与未决审批快照）和历史消息恢复视图。
- **父子代理审批托管**。主会话与子代理的权限审批和提问统一由 `ServerBridge` 分配跨会话唯一 `request_id` 并托管 `oneshot` 响应通道。客户端断线重连后仍可从快照读取未决项，重复提交返回 `409 Conflict`。
- **活跃任务追踪**。`RunningTasks` 根据工具与子会话事件维护进行中的子代理与后台 Shell 列表，通过快照和 `tasks_snapshot` 事件同步到前端任务托盘。

## HTTP 与 SSE 接口概览

| 分组 | 端点 | 说明 |
| --- | --- | --- |
| 健康与鉴权 | `GET /v1/health`、`POST /v1/auth/pair`、`POST /v1/auth/login`、`POST /v1/auth/logout` | 服务探测、扫码配对、Token 登录与登出 |
| 状态与事件流 | `GET /v1/state`、`GET /v1/events` | 拉取当前会话快照；建立 SSE 实时事件流（支持 `session_id` 与 `after_seq`） |
| 提示词与控制 | `POST /v1/prompts`、`DELETE /v1/prompts/{submission_id}`、`POST /v1/interrupt` | 提交提示词（支持附件与技能）、撤回排队提示词、中断当前回合 |
| Shell 命令 | `GET/POST /v1/shells`、`DELETE /v1/shells/{id}` | 查询、执行和取消用户输入的命令 |
| 人机交互 | `POST /v1/permissions/{request_id}`、`POST /v1/questions/{request_id}` | 响应权限审批或回答模型提问 |
| 附件上传 | `POST /v1/attachments`、`GET /v1/sessions/{id}/attachments/{attachment_id}` | 上传图片、音频、视频或 PDF（单文件上限 20 MB，暂存 30 分钟，最多 32 份）；读取历史附件 |
| 会话管理 | `GET/POST /v1/sessions`、`POST /v1/sessions/{id}/resume`、`PATCH/DELETE /v1/sessions/{id}`、`GET /v1/sessions/{id}/messages` | 列举、新建、恢复、重命名、删除会话与分页拉取消息（默认 50 条，上限 200 条） |
| 子会话与历史 | `GET /v1/sessions/{id}/children`、`GET /v1/sessions/{id}/children/{child_id}/messages`、`GET /v1/sessions/{id}/history`、`POST /v1/sessions/{id}/navigate\|undo\|redo\|compact` | 查看子代理成员与对话、浏览历史树、分支导航、撤销、重做与上下文压缩 |
| 设置与配置 | `PATCH /v1/settings`、`GET /v1/agents`、`PATCH /v1/agents/{name}/models`、`GET/PATCH /v1/config`、`POST /v1/config/provider-models` | 调整当前会话设置、编辑专家可用模型列表、读写 `letcode.toml` 配置、按未保存的提供商表单请求上游 `/models` |
| 用量统计 | `GET /v1/usage?utc_offset_minutes=` | 返回近 53 周的 token 用量统计，包含全部工作区和当前工作区两份，按请求方的 UTC 偏移划分日期（范围 ±14 小时） |
| Web Push | `GET /v1/push/vapid-public-key`、`POST/DELETE /v1/push/subscriptions` | 获取 VAPID 公钥、注册与注销浏览器推送订阅 |

`POST /v1/shells` 接收 `id`、`command` 和可选的 `session_id`。
接受请求后返回 `202 Accepted`，输出和状态经 SSE 推送。
`GET /v1/shells` 查询记录，`DELETE /v1/shells/{id}` 取消命令。

## Web / PWA 前端功能

内嵌前端位于 `web/` 目录，采用 SolidJS、TypeScript、Tailwind CSS 与 `vite-plugin-pwa` 构建，适配桌面与移动端浏览器，支持安装为独立 PWA 应用。

- **对话与富文本渲染**。支持流式 Markdown、`highlight.js` 代码高亮、`KaTeX` 数学公式、`Mermaid` 矢量图表、Diff 视图与图片附件预览，支持粘贴或拖拽上传多模态附件。
- **多会话与子代理视图**。侧边栏（移动端为会话抽屉）展示当前工作区所有会话的运行状态、未决审批提醒与空白草稿复用；提供任务托盘、待办清单、排队提示词管理、子代理活动卡片与子会话抽屉。
- **历史导航与快捷命令**。提供可视化历史树、撤销、重做与上下文压缩。输入框支持 `/new`、`/compact`、`/undo`、`/redo`、`/tree`、`/todo`、`/fake`、`/redact`、`/skills`、`/agents`、`/subagents`、`/display`、`/diff`、`/help`、`/settings` 与 `/status` 斜杠命令。`/status` 打开用量统计，展示热力图、近 30 天柱状图和模型、工具排行。
- **在线设置与配置管理**。设置弹窗包含六个分页（模型与推理、提供商、代理与策略、安全与隐私、工具与 MCP、外观与通用）。运行时支持切换当前会话路由、权限模式、快速模式、请求伪装、本地脱敏、MCP 开关、深浅色主题、中英文界面与 Web Push 通知，并可直接编辑 `letcode.toml` 中的服务商、模型与全局策略配置。

在空输入框输入 `!` 进入 shell 模式，按 `Enter` 执行命令。
提交后回到普通输入。按 `Esc` 退出 shell 模式，空输入时也可按 `Backspace` 退出。
点击命令旁的“取消”按钮可取消命令。

命令在服务器的工作区执行。执行环境和结果用途见 [shell 命令说明](../help/zh-CN.md#执行-shell-命令)。

## Web Push 离线通知

启用 `[server].push_enabled`（默认 `true`）时，服务端在 `<config_dir>/web_push.json`（Unix 权限 `0600`）持久化 P-256 VAPID 密钥对与浏览器订阅信息。

- 当前会话没有活跃 SSE 连接时，发生权限审批、模型提问或回合结束会立即发送加密 Web Push。
- 存在活跃 SSE 连接时，普通回合结束不推离线通知；挂起的权限审批或提问在等待 `push_idle_delay_secs`（默认 5 秒，范围 `0`～`300`）仍未响应后再发送推送。
- 推送端点返回 `404` 或 `410` 时自动清理失效订阅。通知正文仅包含工作区名与简短摘要，点击通知由 Service Worker 聚焦或打开对应会话页面。

## 内嵌构建与本地开发

### 生产构建与内嵌

`web/` 目录使用 pnpm 与 Vite 打包，并在构建阶段生成 `.br` 与 `.gz` 预压缩产物至 `web/dist/`。

```sh
pnpm --dir web install --frozen-lockfile
pnpm --dir web build
cargo build --release --locked --features embed-web
```

`build.rs` 检测到 `web/dist/index.html`（或其 `.br`/`.gz` 变体）时自动开启 `letcode_embedded_web` 条件编译并嵌入静态资源；显式传入 `--features embed-web` 但缺少 `web/dist/` 时编译报错。运行时由 `src/server/assets.rs` 按请求头 `Accept-Encoding` 协商返回 Brotli、Gzip 或原始资源，对 `assets/` 下的哈希产物设置长缓存，对非文件路由回退到 `index.html`。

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

## 源码索引

- `src/server.rs` 定义服务启动入口、配置优先级解析、终端配对二维码输出与有序停机。
- `src/server/manager.rs` 实现 `SessionManager`，负责多会话并发托管、生命周期切换与全局状态广播。
- `src/server/auth.rs` 实现主 Token 管理、常量时间比对、一次性扫码兑换码、会话 Cookie、Origin 校验与 IP 限流。
- `src/server/bridge.rs` 实现 `ServerBridge`、事件环形缓冲、40 ms 合批、实时快照与父子代理审批托管。
- `src/server/running_tasks.rs` 维护活跃子代理与后台 Shell 任务快照。
- `src/server/protocol.rs` 定义 `/v1` 请求响应模型、SSE 事件信封与错误响应格式。
- `src/server/routes.rs` 实现全部 `/v1` REST 与 SSE 路由、CORS 中间件、多模态附件暂存与历史消息投影。
- `src/server/push.rs` 实现 VAPID 密钥持久化、订阅管理与 Web Push 异步投递。
- `src/server/assets.rs` 负责内嵌预压缩静态资源与 SPA 路由回退。
- `web/src/App.tsx`、`web/src/store.ts`、`web/src/api.ts` 实现前端主界面、全局状态与 `/v1` API 客户端。
- `web/src/session/selection.ts`、`web/src/session/stream.ts` 实现会话选择状态机与 SSE 断线重连流管理。
- `web/src/sw.ts` 实现 PWA 预缓存与 Web Push 通知点击处理。
