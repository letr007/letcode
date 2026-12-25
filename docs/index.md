# letcode 技术文档

## 设计入口

[总体架构](architecture.md)说明组件边界、运行模型、状态归属和跨组件契约。设计章节描述目标行为，源码索引指向当前实现。命令、配置字段和公开协议见各组件的使用说明。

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
| Infrastructure | [Observability](components/observability.md) | [实时指标](components/observability.md#实时指标采集)、[用量与缓存](components/observability.md#用量与缓存) |

## 开发与验证

[测试指南](test/README.md)列出验证命令。下表按职责列出当前源码入口。

| 区域 | 入口 |
| --- | --- |
| 命令行与启动 | `src/main.rs`、`src/frontend/cli.rs` |
| Configuration | `src/configuration.rs`、`src/configuration/` |
| Workspace | `src/workspace.rs`、`src/workspace/paths.rs` |
| Guidance | `src/guidance.rs`、`src/guidance/` |
| Session | `src/session/manager.rs`、`src/session/engine.rs`、`src/session/scheduler.rs` |
| Agent | `src/agent/runtime.rs`、`src/agent/iteration.rs`、`src/agent/protocol_stream.rs` |
| Model | `src/model.rs`、`src/model/` |
| 模型请求 | `src/agent/request_builder.rs`、`src/agent/request_builder/prompt_plan.rs` |
| EventStore | `src/event_store.rs`、`src/event_store/writer.rs` |
| Projection | `src/projection.rs`、`src/projection/protocol_frames.rs` |
| 存储与持久化 | `src/event_store/writer.rs`、`src/tool/fold_artifact.rs` |
| 历史与记忆 | `src/projection/context_history.rs`、`src/guidance/memory.rs`、`src/tool/memory.rs` |
| 工具系统 | `src/tool.rs`、`src/tool/registry.rs` |
| 权限系统 | `src/session/authorization.rs`、`src/session/permission.rs` |
| 技能系统 | `src/guidance/skills.rs` |
| 子代理 | `src/session/subagent.rs`、`src/session/subagent/pool.rs` |
| ACP 协议 | `src/server/acp/` |
| HTTP / Web 服务 | `src/server/web.rs`、`src/server/web/`、`web/src/` |
| 客户端仿真 | `src/model/fake.rs` |
| TUI 界面 | `src/frontend/tui/runtime.rs`、`src/frontend/tui/timeline.rs` |
| 二进制更新 | `src/frontend/updater.rs` |
| Observability | `src/observability.rs`、`src/observability/` |
