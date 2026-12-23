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

Web Server 管理认证、连接、工作区路由、协议转换和事件补发。浏览器中的 Web UI 管理界面状态。目标职责见[总体架构](../architecture.md#server)。

```mermaid
flowchart LR
    UI["Web UI"] --> Server["Web Server"]
    API["HTTP 客户端"] --> Server
    Server --> Manager["SessionManager"]
    Manager --> Session
    Server --> Configuration
    Server --> Observability
```

Web Server 主进程按工作区启动本地工作进程。每个工作区由一个 SessionManager 管理主会话和子会话。请求先定位工作区，再按 `session_id` 选择会话。配置读写和统计查询分别交给 Configuration 与 Observability。

Web UI 切换查看对象时，原会话继续运行。新建、恢复和选择会话的区别见[会话管理](session.md#选择与替换会话)。服务端通过 `session_status_changed` 通知客户端更新会话列表、运行状态、标题和待审批计数。

访问远程工作区时，本地服务转发请求，远端负责执行和路径解析。关闭本地转发只断开本地连接。停止远程工作区需要单独请求远端服务。

浏览器断开后，工作进程继续托管会话。服务退出时，主进程通知本地工作进程停止。工作进程请求关闭所属会话，等待清理并报告超时。

## 认证、配对与安全边界

- **主 Token**。未通过命令行、环境变量或 `[server]` 配置主 Token 时，进程启动随机生成 32 字节临时 Token 并打印到终端。所有 Token 与兑换码校验使用常量时间比对。
- **双通道鉴权**。除 `/v1/health`、`/v1/auth/pair` 与 `/v1/auth/login` 外，其余 `/v1/*` 接口均需鉴权。API 客户端携带 `Authorization: Bearer <token>`；浏览器登录或扫码兑换后获得 `letcode_session` Cookie（`HttpOnly`、`SameSite=Strict`，有效期 7 天并随请求滑动续期，单进程最多保留 64 个活跃会话）。检测到 `X-Forwarded-Proto: https` 或 `Forwarded: proto=https` 时，Cookie 自动附加 `Secure` 标志。
- **60 秒一次性配对**。`letcode web` 启动时打印一次性配对链接。配置了其他设备可访问的外部地址，或绑定了具体的局域网 IP 时，也会打印二维码。只监听本机时可直接打开链接。若监听所有接口，且要从其他设备扫码，请设置 `--public-url`。客户端调用 `POST /v1/auth/pair` 换取会话 Cookie 后，兑换码立即作废。
- **限流与跨源保护**。登录与兑换接口按来源 IP 限流，60 秒内失败满 10 次返回 `429 Too Many Requests`。所有 `POST`、`PUT`、`PATCH`、`DELETE` 请求校验 `Origin` 头，未在 `[server].cors_origins` 中显式放行的跨源写请求返回 `403 Forbidden`。

登录用户可直接执行 shell 命令，执行权限与服务进程一致。

## 事件同步与人机交互

Web Server 使用 Session 的[原子订阅](session.md#原子订阅)，将初始视图和后续事件转换为 HTTP 响应与 SSE 推送。Web Server 按会话分配推送序号 `seq`。推送序号和 EventStore 的日志序号各自独立。

### 首次连接与重连

1. Web UI 通过 `GET /v1/state` 取得会话视图及其对应的推送序号。视图包含当前回合、排队输入、待办、活动任务和待处理的交互。
2. Web UI 通过 `GET /v1/events` 接收该序号之后的事件。重连时用 `Last-Event-ID` 或 `after_seq` 指定最后收到的序号。
3. Web Server 先补发缓冲区内的后续事件，再继续实时推送。序号超出缓冲范围或底层会话订阅失效时，服务端发送 `resync_required`。Web UI 重新获取视图、推送序号和历史。

缓冲区最多保留 3,000 条事件，序列化体积上限为 8 MB。文本、推理和工具输出增量按 40 ms 窗口合批。控制事件和交互事件到达时，先发出此前的增量。SSE 心跳间隔为 25 秒。

### 审批、问答与任务

Session 的 Interaction 模块持有请求来源和一次性回复通道。Web Server 将 `InteractionId` 映射到协议字段 `request_id`，按标识转交答复。子会话的请求可在父会话中展示。重连后，仍在等待答复的请求沿用原标识。

答复内容无效时返回 `400 Bad Request`，请求保持待处理状态。重复答复返回 `409 Conflict`。活动任务由 Session 的 Tasks 模块管理。Web UI 根据 `tasks_snapshot` 和后续事件更新任务列表。

## HTTP 与 SSE 接口概览

| 分组 | 端点 | 说明 |
| --- | --- | --- |
| 健康与鉴权 | `GET /v1/health`、`POST /v1/auth/pair`、`POST /v1/auth/login`、`POST /v1/auth/logout` | 服务探测、扫码配对、Token 登录与登出 |
| 状态与事件流 | `GET /v1/state`、`GET /v1/events` | 读取会话视图和推送序号，建立 SSE 实时事件流（支持 `session_id` 与 `after_seq`） |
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

## 当前源码入口

当前实现由 `src/server/manager.rs` 管理服务端会话，`ServerBridge` 持有待处理请求的回复通道。目标设计将实例管理与交互状态归入 Session。

- `src/server/supervisor.rs`、`src/server/workspace.rs` 和 `src/server/worker.rs` 负责工作区路由与进程管理。

- `src/server.rs` 定义服务启动入口、配置优先级解析、终端配对二维码输出与有序停机。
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
