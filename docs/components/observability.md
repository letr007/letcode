# Observability

## 查询与采集

TUI、CLI 和 Server 直接查询 Observability。Web UI 通过 Web Server 查询。Session 通过会话事件发布当前回合的进度和实时用量。

| 数据来源 | 提供的数据 | 分析结果 |
| --- | --- | --- |
| Session | 回合和任务的起止时间、父子关系 | 回合耗时和子任务执行时间线 |
| Agent | 请求分段摘要、输入预算、工具批次起止时间 | 上下文构成、预算占用和批次耗时 |
| Model | 每次请求尝试的起止时间、结束原因和用量 | 请求耗时、重试次数、用量和缓存命中量 |
| Tool | 调用标识、起止时间和执行状态 | 工具耗时、失败和取消统计 |
| EventStore | 已提交的会话事件 | 历史用量汇总和回合诊断 |

运行事件提供实时指标。Session 将需要持久化的请求阶段和执行结果提交给 EventStore。Observability 读取已提交事件生成历史报告。两种统计共用指标定义，回合调度、权限判定和日志提交独立于分析结果。

## 用量与缓存

调用方可以按时间查询单个会话、指定工作区或全部工作区的用量。Observability 从 EventStore 读取范围内的已提交事件，汇总后直接返回报告。历史统计可在所有会话关闭后执行，也涵盖已归档的会话。

Observability 按[迭代标识](session.md#标识范围)关联同一逻辑请求的各次传输尝试。传输重试只递增 `Attempt`，流式恢复开启新的 `Iteration`。按工作区汇总时，子会话用量计入主会话所属的工作区。

历史统计依据已提交事件的类型和内容计数。实时统计与历史统计合并时，依据 `EventId` 识别同一条已提交事件。各组件在本地日志中记录失败阶段、原因和相关的会话、迭代或调用标识。

相邻请求的结构可比时，Observability 比较 Agent 提供的分段摘要，定位公共前缀结束的位置。可缓存前缀长度由本地估算。实际缓存命中量以服务商报告为准，缺失时标为未知。

本地用量索引 `usage-stats-index.json` 缓存按时间分组的结果。首次查询扫描日志，后续查询更新发生变化的条目。同一会话同时有活动副本和归档副本时只统计一次。

## 观测数据归属

Agent 管理请求计划和预算，Model 管理传输尝试，Tool 管理执行记录。Observability 关联这些数据并计算统计指标。历史指标可从已提交事件重算，进程内采样数据的生命周期限于本次运行。

逻辑请求观测保留分段类别、摘要、字节数和 Token 估算。工具追踪记录名称、参数大小、执行耗时和结果状态。请求原文和工具参数的处理遵循[会话脱敏规则](configuration.md#全局配置-global)。

## 当前实现与源码入口

当前版本还支持通过 OpenTelemetry 向 Langfuse 导出追踪。以下设置用于当前版本的外部追踪。

```sh
export LETCODE_LANGFUSE_ENABLED=true
export LANGFUSE_PUBLIC_KEY="pk-lf-..."
export LANGFUSE_SECRET_KEY="sk-lf-..."
# 必填：Langfuse 服务地址（使用官方云端须显式设为 https://cloud.langfuse.com）
export LANGFUSE_HOST="https://cloud.langfuse.com"
```

当前实现按会话、回合、模型请求和工具调用组织追踪。配置缺失时，外部追踪保持关闭。

- `src/langfuse_trace.rs` 实现基于 tracing 的 Langfuse 跨度映射、缓存元数据投影与工具调用追踪。
- `src/request_builder.rs` 生成无 Prompt 文本的逻辑请求观测 `LogicalRequestObservation`。
- `src/agent/protocol_stream.rs` 在普通回合中组装并派发 `LlmRequestTelemetry`。
- `src/session/runner.rs` 将遥测事件转换为日志条目与传输层事件。
- `src/transcript/usage_stats.rs` 汇总活动日志和归档日志的用量。
