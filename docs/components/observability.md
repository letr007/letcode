# Observability

## 查询与采集

Session 通过[会话事件](session.md#原子订阅)发布当前回合的进度和用量。TUI 的 [`/status`](tui.md#斜杠命令) 和 Web UI 的用量面板提供历史报告。TUI 直接查询 Observability，Web UI 通过 [Web Server](server.md#http-与-sse-接口概览) 查询。

Session 将请求遥测和业务事件提交到[同一份会话日志](transcript.md#事件分类)。写入遥测时发生日志 I/O 错误，SessionManager 按[日志提交失败规则](../architecture.md#提交失败)关闭该实例。统计查询失败时，Observability 直接向调用方报告错误，当前回合继续执行。

## 实时指标采集

Agent 把模型用量、工具结果和耗时随[执行事件](agent.md#与-session-通信)报告给 Session。Session 在提交成功后将新增记录交给 Observability。恢复会话时，重放的历史记录只参与状态重建。

设置 `RUST_LOG=letcode::observability=debug` 后，本地运行日志按会话和日志序号记录下列指标。

| 记录 | 内容 |
| --- | --- |
| `model attempt` | 回合、迭代、传输尝试、结束状态、耗时和服务商报告的用量 |
| `session turn` | 回合耗时、请求数、用量、工具调用数、失败数和取消事件数 |
| `session task` | 任务标识、开始或结束时间、状态及关联的子会话标识 |

工具执行记录还包含单次调用的耗时。普通工具并行执行时，Agent 在每次调用结束时计时，按[调用顺序](agent.md#并发与记录顺序)报告结果。

## 用量与缓存

历史报告覆盖本周和此前 52 周，按调用方提供的时区偏移划分日期。所有会话关闭后仍可查询，统计范围包括已归档的会话。

报告汇总同一存储内全部工作区的用量。调用方指定工作区时，报告同时提供该工作区的统计。子会话的用量计入主会话所属的工作区。

实时指标和历史报告都按已结束的[传输尝试](model-runtime.md#重试与恢复)统计请求数。成功、失败和中断的尝试各计一次。例如，首次发送失败，重试两次后成功，报告共计 3 次请求。

Token 用量取自[服务商返回的数据](model-runtime.md#响应组装与交付)。同一次尝试中多次上报的累计用量只计一次。失败或中断时，报告保留已收到的用量。实际费用以服务商账单为准。

服务商既未报告输入用量也未报告输出用量时，报告将这次请求计入 `unreported_requests`。已知输入用量但缺少缓存明细时，报告将这部分输入计入 `unknown_cache_input_tokens`。

相邻请求的结构可比时，Agent 比较分段摘要，定位公共前缀结束的位置。可缓存前缀长度由本地估算。实际缓存命中量以服务商报告为准，缺失时标为未知。

## 历史用量索引

Observability 在查询历史用量时更新 `usage-stats-index.json`。索引按会话缓存每小时的统计结果。首次查询或索引需要重建时，Observability 从 EventStore 读取活动日志和归档日志中的已提交事件。

后续查询按日志大小和修改时间判断能否复用缓存。对于新增或检测到变化的日志，Observability 重新读取整份日志中的已提交事件，替换对应的统计结果。已删除的日志从索引中移除。

归档或恢复后，下一次查询按日志的当前位置更新索引。同一会话同时有活动副本和归档副本时，只统计活动副本。

## 观测数据归属

Agent 管理请求计划、预算和工具批次，Model 管理传输尝试，Tool 报告单次执行结果。Observability 关联这些数据并计算统计指标。历史指标可从已提交事件重算，进程内采样数据的生命周期限于本次运行。

逻辑请求观测保留分段类别、摘要、字节数和 Token 估算。工具调用记录包含名称、参数大小、执行耗时和结果状态。请求原文和工具参数的处理遵循[会话脱敏规则](configuration.md#全局配置-global)。

## 当前源码入口

- `src/observability/log.rs` 配置本地运行日志。
- `src/observability/live.rs` 汇总当前回合的用量与工具执行情况，记录传输耗时和任务状态。
- `src/observability/tool.rs` 定义工具执行记录，按调用标识记录工具状态和耗时。
- `src/observability/cache.rs` 保存请求前缀估算和服务商报告的缓存命中量。
- `src/agent/events.rs` 定义迭代期间的用量、重试和工具调用事件。
- `src/agent/request_builder.rs` 生成无 Prompt 文本的逻辑请求观测 `LogicalRequestObservation`。
- `src/agent/protocol_stream.rs` 在普通回合中组装并派发 `LlmRequestTelemetry`。
- `src/session/recorder.rs` 向 Observability 交付已提交的事件。
- `src/session/runner/feedback.rs` 向订阅方发布当前用量和请求估算。
- `src/event_store/catalog.rs` 列举主会话和子会话的活动日志与归档日志。
- `src/observability/usage.rs` 更新用量索引，按时间和工作区汇总用量。
