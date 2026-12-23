# letcode 技术文档

## 设计入口

[总体架构](architecture.md)定义组件边界、运行模型、状态归属和跨组件契约。重构按文档先行的方式推进。设计章节描述目标行为，源码索引指向当前实现。具体命令、配置字段和公开协议见各组件的使用说明。

## 组件导航

| 分组 | 组件 | 设计与参考 |
| --- | --- | --- |
| Frontend | [Frontend](architecture.md#frontend) | [TUI](components/tui.md)、[CLI](components/cli.md)、[Web UI](components/server.md#web--pwa-前端功能) |
| Server | [Server](architecture.md#server) | [Web Server](components/server.md)、[ACP Server](components/acp.md) |
| Core | [Session](components/session.md) | [权限判定](components/permission.md)、[子会话与任务](components/subagents.md)、[历史整理](components/context-history.md) |
| Core | [Agent](components/agent.md) | [请求规划](components/request-building.md)、[工具批次](components/agent.md#工具执行与记录) |
| Core | [EventStore](components/transcript.md) | [日志格式与事务](components/transcript.md#事务与落盘机制)、[数据归属与存储](components/storage.md) |
| Core | [Projection](components/transcript.md#projection) | [分支与导航](components/transcript.md#分支与导航)、[上下文整理](components/context-history.md#准备发布与应用) |
| Runtime | [Model](components/model-runtime.md) | [请求与传输](components/model-runtime.md#调用边界)、[客户端特征仿真](components/fake.md) |
| Runtime | [Tool](components/tools.md) | [工具目录](components/tools.md#内置工具目录)、[MCP](components/tools.md#mcp-外部工具扩展) |
| Runtime | [Workspace](components/instructions.md#workspace) | [工作区与项目身份](components/storage.md#跨会话记忆)、[远程工作区](components/server.md#进程边界与架构) |
| Runtime | [Guidance](components/instructions.md#guidance) | [项目指令](components/instructions.md)、[技能](components/skills.md)、[记忆](components/context-history.md#跨会话记忆) |
| Infrastructure | [Configuration](components/configuration.md) | [配置热重载](components/session.md#配置热重载) |
| Infrastructure | [Observability](components/observability.md) | [用量与缓存](components/observability.md#用量与缓存) |

## 开发与验证

[测试指南](test/README.md)列出验证命令。下表按目标职责列出当前源码入口。同一职责在迁移期间可能涉及多个目录。

| 区域 | 入口 |
| --- | --- |
| 命令行与启动 | `src/main.rs`、`src/cli.rs` |
| 配置管理 | `src/config.rs`、`src/config/` |
| Workspace | `src/server/workspace.rs`、`src/tool/paths.rs` |
| Guidance | `src/agent.rs`（`load_workspace_instructions`）、`src/skills.rs`、`src/memory.rs` |
| Session | `src/session/engine.rs`、`src/session/runner.rs` |
| Agent | `src/agent.rs`、`src/agent/protocol_stream.rs` |
| 模型运行时 | `src/model_runtime/`（`ModelRuntime`、`ProtocolBinding`、`ResolvedProviderTransport`） |
| 模型请求 | `src/request_builder.rs`、`src/request_builder/prompt_plan.rs` |
| EventStore | `src/transcript.rs`、`src/transcript/recorder.rs` |
| Projection | `src/transcript/transcript_projection.rs`、`src/protocol_frames.rs` |
| 存储与持久化 | `src/transcript/recorder.rs`、`src/tool/fold_artifact.rs` |
| 历史与记忆 | `src/context_history.rs`、`src/memory.rs`、`src/tool/memory.rs` |
| 工具系统 | `src/tool.rs`、`src/tool/registry.rs` |
| 权限系统 | `src/permission.rs` |
| 技能系统 | `src/skills.rs` |
| 子代理 | `src/subagent.rs`、`src/subagent/pool.rs` |
| ACP 协议 | `src/acp/` |
| HTTP / Web 服务 | `src/server.rs`、`src/server/`、`web/src/` |
| 客户端仿真 | `src/fake.rs` |
| TUI 界面 | `src/tui/runtime.rs`、`src/tui/timeline.rs` |
| 二进制更新 | `src/updater.rs` |
| Observability | `src/transcript/usage_stats.rs`、`src/agent/events.rs`、`src/langfuse_trace.rs` |
