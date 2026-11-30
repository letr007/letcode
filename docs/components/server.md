# HTTP / SSE 与 Web 服务端

`letcode` 通过 `server` 前端组件对外暴露基于 HTTP 与 SSE（Server-Sent Events）的本地服务接口，并可选挂载内嵌的 SolidJS Web/PWA（Progressive Web App）前端。浏览器、手机 PWA 或外部脚本可以通过标准网络协议远程操控宿主机上的会话。

通过以下命令启动服务。

```sh
letcode serve --bind 127.0.0.1:8765
letcode web   --bind 127.0.0.1:8765 --public-url https://dev.tailnet.ts.net
```

## 进程边界与架构

一个服务进程固定绑定启动目录对应的工作区，不内置内网穿透或公网中继。默认只监听 `127.0.0.1:8765`，跨网访问与 HTTPS 加密交由 Tailscale Serve、SSH 隧道或反向代理提供。

```mermaid
flowchart LR
    Web["Web / PWA (SolidJS)"] -->|"Cookie / HTTPS"| Routes["Axum Routes & Auth"]
    Client["API 客户端"] -->|"Bearer Token"| Routes
    Routes -->|"REST / SSE"| Bridge["ServerBridge"]
    Bridge <-->|"SessionCommand / SessionTransportEvent"| Engine["SessionEngine"]
    Bridge -->|"VAPID Web Push"| Push["FCM / APNs"]
```

`ServerBridge` 独占 `SessionEngine` 的命令入口与事件接收端。所有客户端断开连接时，引擎保持运行，直到进程收到退出信号。

## 认证与扫码配对

- **主 Token**。配置优先级依次为命令行参数 `--token`、环境变量 `LETCODE_SERVER_TOKEN`、`letcode.toml` 中的 `[server]`（`token` 或 `token_env`）。均未设置时，进程启动生成 32 字节随机临时 Token，校验采用常量时间比对。
- **双通道鉴权**。API 调用使用 `Authorization: Bearer <token>`；浏览器登录或扫码兑换后获得 `HttpOnly`、`SameSite=Strict` 会话 Cookie（HTTPS 或 `X-Forwarded-Proto: https` 下附带 `Secure`）。
- **60 秒一次性扫码配对**。`letcode web` 启动时生成单次消费、有效期 60 秒的兑换码并在终端打印配对链接与二维码。手机扫码后调用 `POST /v1/auth/pair` 换取会话 Cookie 并立即作废兑换码。
- **基础防护**。登录与兑换接口按来源 IP 限流；未配置 `cors_origins` 时拒绝跨源状态变更请求。

## 事件同步与人机交互

- **定序缓冲与合批**。`ServerBridge` 为外发事件分配单调递增序号 `seq`，环形缓冲保留最近 3,000 条（总序列化体积上限 8 MB）。流式增量（`assistant_delta`、`reasoning_delta`、`tool_output_delta`）按 40 ms 合批，遇到控制或交互事件时立即冲刷，保持顺序严格一致。
- **断线恢复**。`GET /v1/events` 支持 `Last-Event-ID` 请求头或 `after_seq` 参数补发遗漏事件；游标落出缓冲时下发 `resync_required`，客户端拉取 `GET /v1/state`（含进行中轮次快照）与历史消息恢复画面。
- **父子代理审批托管**。主会话与子代理的权限请求及提问请求统一在 `ServerBridge` 中分配 `request_id` 并托管 `oneshot` 句柄。客户端断线重连后仍可从快照看到未决项，重复提交返回 `409 Conflict`。

## Web Push 离线通知

启用 `[server].push_enabled`（默认 `true`）时，服务端在 `<config_dir>/web_push.json`（Unix 权限 `0600`）持久化 P-256 VAPID 密钥对与浏览器订阅信息。

- 无活跃 SSE 客户端时，在权限请求、提问请求或轮次结束时立即投递加密 Web Push。
- 存在活跃 SSE 客户端时，普通轮次结束不推离线通知；挂起的权限或提问等待 `push_idle_delay_secs`（默认 5 秒）仍未响应再推。
- 推送端点返回 `404` 或 `410` 时自动清理失效订阅。通知正文只包含工作区名与简短摘要。

## 内嵌前端与构建

`web/` 目录采用 pnpm、Vite、SolidJS、TypeScript、Tailwind CSS 与 `vite-plugin-pwa`。构建阶段输出 `.br` 与 `.gz` 预压缩产物至 `web/dist/`，`build.rs` 在检测到 `web/dist/` 或开启 `embed-web` feature 时将静态资源嵌入二进制，`src/server/assets.rs` 按 `Accept-Encoding` 协商返回。

## 源码索引

- `src/server.rs` 定义服务启动入口、配置优先级解析、终端配对二维码输出与有序停机。
- `src/server/auth.rs` 实现主 Token 管理、常量时间比对、一次性扫码兑换码、会话 Cookie 与限流。
- `src/server/bridge.rs` 实现 `ServerBridge`、事件环形缓冲、40 ms 合批、实时快照与父子代理交互托管。
- `src/server/protocol.rs` 定义 `/v1` 请求响应模型、SSE 事件信封与错误响应格式。
- `src/server/routes.rs` 实现全部 `/v1` REST 与 SSE 路由、CORS 与 Origin 校验、图片附件暂存与历史消息投影。
- `src/server/push.rs` 实现 VAPID 密钥持久化、订阅管理与 Web Push 异步投递。
- `src/server/assets.rs` 负责内嵌预压缩静态资源与 SPA 路由回退。
