# Observability

## 查询与采集

Session 通过[会话事件](session.md#原子订阅)发布当前回合的进度和实时用量。TUI、CLI 和 Server 的历史统计查询直接交给 Observability。当前用量报告提供 TUI 和 Web UI 两个入口，Web UI 通过 Web Server 获取报告。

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

Observability 按会话和时间记录用量，再按工作区汇总。当前报告覆盖本周和此前 52 周，按调用方提供的时区偏移划分日期。报告包含同一存储内全部工作区的用量。调用方指定工作区时，报告同时提供该工作区的统计。历史统计涵盖已归档的会话，所有会话关闭后仍可查询。

Observability 按[迭代标识](session.md#标识范围)关联同一逻辑请求的各次传输尝试。传输重试只递增 `Attempt`，流式恢复开启新的 `Iteration`。按工作区汇总时，子会话用量计入主会话所属的工作区。

Token 用量按[服务商返回的数据](model-runtime.md#响应组装与交付)记录。同一次传输尝试中多次上报的累计用量只计一次。失败、断流或取消时，保留已收到的用量，缺失的部分标为未知。

报告中的请求数按已结束的传输尝试统计。模型已返回响应、工具批次超出预算时，报告仍计入这次请求和已收到的用量。服务商提供输入用量但缺少缓存明细时，报告将这部分输入列为缓存状态未知。

实际费用以服务商账单为准。只有服务商明确列为收费的 Token 才计入计费用量。若只有请求状态或响应中的 Token 数，该次尝试是否收费仍属未知。服务商只提供汇总账单时，费用只能按账单提供的范围统计。

实时统计与历史报告按相同规则读取每次传输的终态记录。合并统计时，按 `EventId` 识别同一条已提交记录。当前历史报告直接汇总会话日志，前端显示的上下文占用量用于判断剩余空间。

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
