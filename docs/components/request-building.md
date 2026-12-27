# 请求构建

Agent 根据 Projection 提供的上下文和 Session 选定的材料编排请求。请求计划 `PromptPlan` 由 Agent 内部使用。Agent 将计划转换为 `ModelRequestInput`，交给 Model 按服务商协议编码。

## 请求处理流程

```mermaid
flowchart LR
    Context["上下文投影"] --> Plan["Agent 规划请求"]
    Materials["Session 选取指令、技能目录与记忆快照"] --> Format["Agent 生成提示词"]
    Format --> Plan
    Capabilities["工具定义与模型能力"] --> Plan
    Plan -->|PromptPlan| Request["Agent 构建语义输入"]
    Request -->|ModelRequestInput| Prepare["Model 编码并检查请求"]
    Prepare -->|准备好的请求| Record["Agent 更新请求前缀状态和观测数据"]
    Record -->|交回请求| Execute["Model 发送请求并处理重试"]
    Execute --> Events["响应事件"]
    Events --> Agent["Agent 处理输出"]
    Record -.->|计划用量和分段摘要| Session
    Agent -.->|传输尝试和实际用量| Session
    Session -.->|执行事件| Observability
```

Projection 决定分支和游标下的可见内容。Agent 按预算选择完整的历史单元，排列分段并保留来源。Model 编码请求、执行传输重试并解码响应。Observability 根据分段摘要和传输结果计算指标。

Model 在[请求准备阶段](model-runtime.md#请求准备与执行)封装网络请求。以 HTTP 为例，Model 内部的 `PreparedHttpRequest` 保存请求方法、目标 URL、请求头、请求体和分段溯源索引。Agent 通过 `inspection()` 读取请求形态、分段标识和缓存分析结果。

## 运行时可见性与 Prompt 规划

Agent 使用[上下文投影](transcript.md#projection)中仍然有效的历史帧。时间线和分支树分别用于展示和导航。保护边界按当前回合和上下文中的受保护内容确定。

Agent 根据 Session 提供的[结构化数据](instructions.md#guidance)生成回合前言。指令按快照顺序标注来源，技能目录列出名称、用途和来源路径。Agent 按用户级和项目级分别编排记忆内容，标明当前字符数和上限。

`PromptPlan` 是不依赖具体服务商的分段列表。每个分段记录角色、贡献者、来源标识、稳定性等级、保留策略、保护状态、Token 估算、纯文本内容和强类型数据。强类型数据支持普通文本、结构化用户内容、助手工具调用与工具输出，采用统一的内存数据结构表达，不依赖具体服务商协议。

规划器使用模型元数据、回合前言、上下文投影、工具定义和保护策略。

1. 从上下文投影中提取消息和工具调用。
2. 计算受保护边界与历史保留区间。
3. 按完整批次保留工具调用与执行结果。
4. 依序组装前言、运行时素材、受保护尾部与历史分段。
5. 生成稳定的分段标识并输出 Token 统计。

标准化排序将系统内核、运行环境、持久上下文、历史记录与当前回合排成确定顺序，并刷新缓存元数据。连续的稳定分段前缀构成可缓存前缀。`PromptPlan::stable_prefix_hash` 仅在计划层度量前缀的结构稳定性。

## 预算与历史保留

系统根据模型元数据、输出预留、有效输入上限和工具定义，计算请求的输入预算。模型不支持工具调用时，工具定义的 Token 不计入预算。当受保护内容自身超出输入预算时，系统直接报错，不会静默裁剪受保护内容。

历史保留以完整交互单元为最小边界。助手工具调用与对应的工具输出视为一个不可拆分的批次。保护边界落在批次内部时，边界会自动扩展到该批次的起点。

[技能正文](skills.md#技能加载与作用范围)随用户输入或工具结果进入上下文。Agent 保留此前分段的顺序，按正文所属的交互单元计算预算和选择保留范围。

`BuildResult.budget` 记录估算值与排序后的计划用量，包含总用量、稳定部分用量、可变部分用量、可缓存前缀用量，以及边界之后的稳定用量。系统依据这些指标判定请求内容是否超出模型的输入上限。

## 回合内复用请求前缀

Agent 在[回合级上下文](agent.md#回合级上下文)中保存上一次请求的计划、工具定义、预算报告和已纳入计划的历史位置。

同一回合内，若原有分段和工具定义保持不变，且预算允许保留原有内容，Agent 可以沿用原计划，追加完整的交互单元。例如，工具批次结束后，Agent 将助手消息及对应的工具结果追加到原计划末尾。

追加内容超出预算时，Agent 重新选取历史并规划请求。历史整理结果应用到当前上下文后，Agent 清除旧前缀。每个新回合开始时，Agent 都从当前投影构建首个请求。会话恢复后也遵循这一规则。

## 语义输入与协议绑定

Model 定义 `ModelRequestInput`。Agent 根据计划分段、工具定义和路由提供的模型能力构建输入。

| 来源 | 语义输入 |
| --- | --- |
| 系统与开发者指令 | 控制分段 |
| 用户消息、助手消息和工具输出 | `ModelMessage`，保留推理内容、工具调用和结果的原始结构 |
| 工具规格 | 工具定义 `ToolDefinition` |
| 模型元数据与路由设置 | 生成参数 `GenerationSettings` |
| 稳定前缀与模型缓存设置 | 缓存意图 `CacheIntent` |

手动选择的技能正文与用户输入的文本、附件属于同一条 `user` 消息。请求计划保留各自的内容块。模型调用 `skill` 取得的正文保留工具结果角色和调用标识。

Agent 在 `ModelRequestInput` 中保留控制分段和消息的来源标识。Model 的协议绑定按这些标识关联网络请求单元与原始分段。协议绑定随路由复用，单次调用独立保存输入状态。

每个 `ProtocolBinding` 负责提供：

- `prepare_request`：将语义输入编码为 `PreparedHttpRequest`；
- `inspect_prepared_request`：提取请求检查信息 `PreparedRequestInspection`；
- `new_decoder`：创建匹配的流式解码器 `ModelStreamDecoder`；
- `is_replay_compatible`：判断当前绑定与历史重放状态的兼容性。

各适配器按[服务商协议](model-runtime.md#协议实现)封装请求体、填写请求头、注入缓存提示、传递推理参数并解码响应。

## 缓存检查与请求遥测

缓存元数据在 `PromptPlan` 中标记稳定前缀，在 `ModelRequestInput` 中表达为缓存意图，最终由各协议绑定决定具体的网络协议字段。绑定的检查逻辑会报告是否发送了缓存提示、保留时长、本地前缀指纹与路由键。

普通回合中，Agent 根据检查结果和计划分段生成逻辑请求摘要。摘要包含请求形态、语义类别、Token 估算和字节大小，不含提示词原文。Agent 在首次发送前将摘要记录在进程内存中。传输重试沿用这份摘要。

Model 按传输尝试向 Agent 返回耗时和服务商报告的用量。Agent 将这些数据、计划用量和分段摘要随事件报告给 Session。Session 将执行事件交给 [Observability](observability.md#实时指标采集) 计算实时指标，并将需要持久化的请求事件提交给 EventStore。

## 历史分段处理

`HistoryPublished` 保存已整理的历史产物，原有的完整对话记录依然完整保留。`HistoryApplied` 确定进入当前上下文的历史段落与表述档位。新历史块作为动态会话材料放入协议消息，不提升为系统指令；Historian 自身的静态任务约束直接写入原生高权威字段。事实材料随历史产物一起维护，具体细节参见[历史整理与项目记忆](context-history.md)。

## 单次执行请求

单次文本任务沿用调用方指定的路由，关闭推理、工具调用、工具并发和快速模式。Agent 将任务输入列为受保护内容，构建语义输入后调用 Model 的 `prepare`。

预检在 `prepare` 返回后结束。例如，历史整理根据输入预算和请求准备结果确定本批可处理的历史范围。需要发送时，Agent 将准备好的请求交给 `execute`。单次文本任务只接受纯文本响应。

## 当前源码入口

- `src/agent/request_builder.rs` 提供请求构建入口、预算管理、结果组装与逻辑请求观测。
- `src/agent/request_builder/prompt_plan.rs` 定义 Prompt 计划结构、分段类型、标准排序与缓存元数据。
- `src/agent/request_builder/history_budget.rs` 计算受保护上下文边界与历史保留区间。
- `src/agent/request_builder/runtime_projection.rs` 提取面向服务商的协议运行时帧。
- `src/agent/model_request.rs` 将 Prompt 计划映射为语义请求模型。
- `src/model/protocol.rs` 和 `src/model/request.rs` 定义协议适配器、绑定契约、请求结构与检查结果。
- `src/model/adapters.rs` 实现各协议适配器、网络请求编码与流式解码。
- `src/model/runtime.rs` 提供统一运行时、物理重试、事件汇总与单次执行逻辑。
- `src/agent/protocol_stream.rs` 连接普通回合的请求准备、状态检查、遥测与驱动逻辑。
