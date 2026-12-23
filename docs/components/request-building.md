# 请求构建

Agent 根据 Projection 提供的上下文和 Session 选定的材料编排请求。Model 将请求计划转换为服务商协议。

## 请求处理流程

```mermaid
flowchart LR
    Context["上下文投影"] --> Plan["Agent 规划请求"]
    Materials["指令、技能与记忆快照"] --> Plan
    Capabilities["工具定义与模型能力"] --> Plan
    Plan --> Request["请求计划与预算报告"]
    Request --> Model["Model 编码与发送"]
    Model --> Events["响应事件"]
    Events --> Agent["Agent 处理输出"]
    Plan -.-> Observability
    Model -.-> Observability
```

Projection 决定分支和游标下的可见内容。Agent 按预算选择完整的历史单元，排列分段并保留来源。Model 编码请求、执行传输重试并解码响应。Observability 根据分段摘要和传输结果计算指标。

`PreparedHttpRequest` 包含 HTTP 请求方法、目标 URL、协议请求头、请求体数据以及分段溯源索引。`PreparedRequestInspection` 包含请求形态特征、分段语义标识和缓存分析结果。请求构建层只消费结构化的检查数据，不反向解析协议请求体。

## 运行时可见性与 Prompt 规划

Agent 使用[上下文投影](transcript.md#projection)中仍然有效的历史帧。时间线和分支树分别用于展示和导航。保护边界按当前回合和上下文中的受保护内容确定。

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

`BuildResult.budget` 记录估算值与排序后的计划用量，包含总用量、稳定部分用量、可变部分用量、可缓存前缀用量，以及边界之后的稳定用量。系统依据这些指标判定请求内容是否超出模型的输入上限。

## 语义输入与协议绑定

`src/model_runtime/projection.rs` 中的 `model_request_from_prompt_plan` 将计划分段映射为语义输入对象：

- 系统与开发者指令映射为控制分段；
- 用户、助手与工具输出映射为强类型消息 `ModelMessage`；
- 助手的思考过程、工具调用与结果保持原始结构；
- 工具规格转换为服务商中立的 `ToolDefinition`；
- 模型元数据与路由配置生成请求设置 `GenerationSettings`；
- 稳定前缀特征与模型缓存开关生成缓存意图 `CacheIntent`。

`ModelRequestInput` 同时记录消息与分段的溯源关系，便于协议绑定将生成的网络请求单元映射回原始计划。绑定属于不可变的路由组件，它不保存单次调用的输入状态，也不将服务商私有字段暴露给请求构建层。

每个 `ProtocolBinding` 负责提供：

- `prepare_request`：将语义输入编码为 `PreparedHttpRequest`；
- `inspect_prepared_request`：提取请求检查信息 `PreparedRequestInspection`；
- `new_decoder`：创建匹配的流式解码器 `ModelStreamDecoder`；
- `is_replay_compatible`：判断当前绑定与历史重放状态的兼容性。

各适配器按[服务商协议](model-runtime.md#协议实现)封装请求体、填写请求头、注入缓存提示、传递推理参数并解码响应。

## 缓存检查与请求遥测

缓存元数据在 `PromptPlan` 中标记稳定前缀，在 `ModelRequestInput` 中表达为缓存意图，最终由各协议绑定决定具体的网络协议字段。绑定的检查逻辑会报告是否发送了缓存提示、保留时长、本地前缀指纹与路由键。

普通回合在准备好网络请求后调用检查逻辑。`observe_prepared_model_request` 提取请求单元与分段信息，生成进程内的逻辑请求观测 `LogicalRequestObservation`。它记录请求形态摘要、语义类别、Token 估算和字节大小，不保留原始 Prompt 文本，也不会持久化到会话日志中。

Agent 报告计划用量和分段摘要，Model 报告请求尝试与服务商实际用量。Session 将需要持久化的请求事件提交给 EventStore。[Observability](observability.md#用量与缓存) 负责比较公共前缀和汇总用量。

## 历史分段处理

`HistoryPublished` 保存已整理的历史产物，原有的完整对话记录依然完整保留。`HistoryApplied` 确定进入当前上下文的历史段落与表述档位。新历史块作为动态会话材料放入协议消息，不提升为系统指令；Historian 自身的静态任务约束直接写入原生高权威字段。事实材料随历史产物一起维护，具体细节参见[历史整理与项目记忆](context-history.md)。

## 单次执行请求

上下文压缩等单次纯文本任务通过 `build_oneshot_text_request` 生成仅包含受保护用户输入的最小计划，同时禁用思考过程、工具调用、工具并发和快速模式。构建后的对象同样按照统一流程转换并发起调用：

```text
PromptPlan -> ModelRequestInput -> ProtocolBinding -> ModelRuntime
```

`preflight_resolved_oneshot_text_request` 负责校验计划构建与请求准备。流式调用由 `ModelRuntime::execute_text_oneshot` 执行，要求响应必须是纯文本，不得包含工具调用。单次调用直接沿用调用方指定的已解析路由，复用其协议绑定、传输层与解码器。

## 当前源码入口

- `src/request_builder.rs`：提供请求构建入口、预算管理、结果组装与逻辑请求观测。
- `src/request_builder/prompt_plan.rs`：定义 Prompt 计划结构、分段类型、标准排序与缓存元数据。
- `src/request_builder/history_budget.rs`：计算受保护上下文边界与历史保留区间。
- `src/request_builder/runtime_projection.rs`：提取面向服务商的协议运行时帧。
- `src/model_runtime/projection.rs`：将 Prompt 计划映射为语义请求模型。
- `src/model_runtime/mod.rs`：定义协议适配器、绑定契约、请求结构与检查模型。
- `src/model_runtime/adapters.rs`：实现各协议适配器、网络请求编码与流式解码。
- `src/model_runtime/runtime.rs`：提供统一运行时、物理重试、事件汇总与单次执行逻辑。
- `src/agent/protocol_stream.rs`：连接普通回合的请求准备、状态检查、遥测与驱动逻辑。
