# Model

## 调用边界

Session 选择模型并决定路由何时生效。Model 根据模型标识与服务商配置解析路由，向 Agent 提供模型能力和输入限制。

Model 定义请求的[语义输入](request-building.md#语义输入与协议绑定) `ModelRequestInput`。Agent 根据请求计划构建这份输入，分两步调用 Model。

| 职责 | 管理内容 |
| --- | --- |
| 路由解析 | 端点、认证、有效协议设置、模型能力与请求限制 |
| 协议适配 | 消息和工具定义的编码、缓存提示、响应解码、协议错误和结束原因 |
| 响应组装 | 内容顺序、消息边界、协议原生状态、工具调用参数和中断时的部分响应 |
| 网络传输 | 连接、发送、超时、取消和同一请求内的传输重试 |

协议绑定按路由配置准备 HTTP 或 WebSocket 请求，按指定的 JSON、SSE 或 WebSocket 消息格式解码响应。Model 负责解释服务商的结束原因。Agent 据此处理本次迭代的结果。

## 请求准备与执行

1. Agent 调用 `prepare`，传入语义输入和已解析的路由。Model 编码并检查请求，返回准备好的请求。Agent 可以读取[检查结果](request-building.md#缓存检查与请求遥测)。协议请求头和请求体由 Model 封装。
2. Agent 根据检查结果更新请求前缀状态，记录本次逻辑请求的观测数据，随后调用 `execute`，将请求交回 Model。Model 负责发送请求、处理传输重试并交付响应。

准备或记录失败时，Agent 结束本次迭代，请求尚未发送。同一逻辑请求的所有传输尝试共用一份准备好的请求。Agent 只在首次发送前更新一次前缀状态和观测数据。Model 分别统计每次传输尝试的用量。

## 回合级上下文

Model 提供回合级上下文，Session 在回合开始时取得并持有它。每次迭代中，Agent 借用这份上下文调用 Model。Model 管理其中的连接和请求续接状态。

使用 ChatGPT OAuth 时，Model 根据账号和会话生成 `session-id` 请求头。同一会话跨回合复用这个标识。Model 保存本回合收到的首个非空 `x-codex-turn-state`，只在本回合的后续请求和重试中回传。

以 Responses WebSocket 为例，同一回合内的后续请求可以复用连接。满足续接条件时，Model 使用上次响应的标识发送增量输入。流式响应中断后，Model 清除本次续接状态。若 Session 决定恢复，下一次迭代发送完整输入。

回合正常结束、失败或取消时，Session 在迭代清理完成后释放回合级上下文。关闭会话时，Session 按同一流程清理当前回合。

## 响应组装与交付

Model 为每次传输尝试创建响应累积器。累积器按协议解码后的顺序组织消息边界、文本、推理和工具调用，保留各内容项的协议原生状态。实时事件在消费后即可释放。调用方从结构化响应中直接取得最终内容和统计信息。

会话有[脱敏映射](storage.md#数据归属与存储)时，Session 提供本次请求使用的还原接口。Model 分别缓存正文和各条推理流末尾尚未收齐的占位符，在交付增量前还原完整内容。工具参数收齐后，Model 只还原其中的字符串值。

| 交付时机 | Model 交付的内容 | Agent 的处理方式 |
| --- | --- | --- |
| 接收响应期间 | 文本和推理增量、工具调用进度、用量等事件 | 转发实时输出，收到完整调用参数后判断能否[提前执行工具](agent.md#流式响应期间提前执行工具) |
| 正常结束 | 组装好的助手消息、工具调用和结束原因 | 按调用标识关联已启动的工具，编排剩余调用 |
| 流式响应中断 | 失败原因、部分响应和按原顺序排列的工具调用 | 结合工具执行情况清理前台调用，生成[迭代结果和续接消息](agent.md#错误处理与恢复边界) |
| 调用方处理事件失败 | 原始错误和已组装的部分响应 | 清理前台调用，向 Session 报告[迭代失败](agent.md#错误处理与恢复边界) |

Model 按调用首次出现的顺序保留调用标识、工具名称和已接收的参数，并标明参数是否完整。Agent 按调用标识关联实际执行状态，区分已启动、已完成和待取消的调用。

Model 按传输尝试保留服务商报告的用量和缓存统计。单次文本调用发生重试时，调用方仍可取得此前尝试已报告的统计。缺失的用量和缓存数据标为未知。

## 重试与恢复

模型请求在产生文本、推理片段或工具调用前失败时，Model 按错误类别和[重试配置](configuration.md#物理重试策略-globalretry)决定是否重发。每次发送递增 `Attempt`，沿用同一个逻辑请求标识。解码器的状态限于本次传输尝试。

若调用方处理响应事件失败，Model 立即结束本次传输，交还原始错误和部分响应。此类错误不触发传输重试或断流恢复。

流式响应中断后，Model 返回已收到的内容、调用信息和失败原因。Agent 负责[结束本次迭代](agent.md#迭代结束)。Session 根据中断原因、剩余预算和输入策略[决定是否恢复当前回合](session.md#回合调度)。用户主动取消时，Session 结束回合。

## 协议实现

| 接口 | 请求与响应 |
| --- | --- |
| Chat Completions | `messages`、嵌套函数定义、按索引组装工具参数；包含标准、DeepSeek、Qwen、Kimi、GLM、豆包和 MiniMax 的接口映射 |
| Responses | `input` 内容项、扁平函数定义、reasoning 原生状态；支持 HTTP 和 WebSocket |
| Anthropic Messages | 顶层 `system`、有序内容块、`tool_use` 与 `tool_result`、签名 thinking |
| Gemini generateContent | `contents` 与有序 `parts`、`functionCall` 与 `functionResponse`、thought signature |

各协议分别定义请求编码、响应解码和原生数据回传规则。协议适配器将服务商事件转换为统一的响应事件，交给 Model 的响应累积器组装。

协议行为以官方文档为依据，SDK 用于辅助理解实现。自定义端点按照所选协议处理，不能保证覆盖未声明的接口差异。

## 配置

Model 定义[配置解析接口](configuration.md#模型配置的解析与校验)的输入、模型目录和错误类型。接口接收结构化的服务商和模型设置。Model 根据协议规则解析端点、认证方式、模型能力和请求限制，按服务商和模型标识组织路由。Session 从模型目录中选择路由。

`protocol` 可省略，模型设置优先于 Provider；二者都省略时使用 OpenAI Chat Completions（`completions`）。`base_url` 或 `endpoints.base_url` 必填，协议端点的 `path` 可省略。Provider 和模型的 `protocol_settings` 均可省略，模型设置覆盖 Provider 的同名设置。

`protocol_settings.variant` 的显式设置优先，模型设置覆盖 Provider 设置；省略时仅按实际发送的模型标识（`model_override` 或配置键名）匹配家族前缀。Completions 中 `deepseek-`、`qwen`（可带数字后缀）、`qwq-`、`kimi-`、`glm-`、`doubao-`、`minimax-` 分别映射已有变体，未知名称使用 `standard`。模型标识可带命名空间前缀，取最后一个 `/` 之后的家族标识，大小写不敏感。Responses 只有 DeepSeek 家族推导 `deepseek`，其余使用 `standard`；Anthropic 与 Google 使用 `standard`。显式 `standard` 始终覆盖推导结果。其余设置由对应协议解释。协议字段写入各自的子表，例如 `protocol_settings.responses.store`。

模型策略负责提示词与交互偏好，不决定接口字段的含义。有效生成参数支持信息由协议绑定提供，路由和请求准备使用同一个结果。

## 消息与原生状态

助手历史使用有序内容项保存消息边界、文本、推理和工具调用。Responses 的消息边界携带 `phase`，历史恢复后按边界分别回传；其他接口只省略边界元数据，保留文本。`OpaqueReplayState` 附在对应内容项上，保留协议来源和回传所需数据；展示文本可以汇总，模型历史保留内容项和关联。

切换接口时，编码器转换目标接口能够表达的历史，省略无法表达的内容。不兼容的签名和加密数据不回传，也不转换成普通文本。省略请求内容不会删除历史原件。

旧会话记录在读取边界转换为当前内容结构，保留阅读能力。旧格式已经丢失的信息无法恢复，不保证旧会话能够继续原生续接。

## 事件与错误

解码器输出 `TextDelta`、`ReasoningStarted`、`ReasoningDelta`、`ReasoningDone`、`ToolStarted`、`ToolArgumentsDelta`、`ToolDone`、`Usage`、`Cache` 和 `Terminal` 等事件。工具参数片段在协议确认完整后解析为 JSON，Agent 根据完整调用编排工具批次。

终态由具体接口解释。HTTP 断流与模型声明的正常结束分别处理。确定的协议格式错误不会仅因发生在解码阶段就自动重试；服务端瞬态错误和连接中断沿用运行时的重试与恢复边界。

## 官方接口依据

- [OpenAI Chat Completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create)
- [OpenAI Responses](https://developers.openai.com/api/reference/resources/responses/methods/create)
- [DeepSeek Chat Completions](https://api-docs.deepseek.com/api/create-chat-completion)
- [DeepSeek thinking 与工具回传](https://api-docs.deepseek.com/guides/thinking_mode)
- [Anthropic 流式消息](https://platform.claude.com/docs/en/build-with-claude/streaming)
- [Anthropic 结构化输出](https://platform.claude.com/docs/en/build-with-claude/structured-outputs)
- [Gemini generateContent](https://ai.google.dev/api/generate-content)
- [通义千问兼容接口](https://help.aliyun.com/zh/model-studio/qwen-api-via-openai-chat-completions)
- [Kimi Chat Completions](https://platform.kimi.com/docs/api/chat)
- [GLM 对话补全](https://docs.bigmodel.cn/api-reference/%E6%A8%A1%E5%9E%8B-api/%E5%AF%B9%E8%AF%9D%E8%A1%A5%E5%85%A8)
- [豆包 Chat API](https://docs.volcengine.com/docs/ark/chat-api?lang=zh)
- [MiniMax Chat Completions](https://platform.minimax.io/docs/api-reference/text-chat-openai)

## 当前源码入口

- `src/model/protocol.rs` 定义协议绑定和流式解码接口。
- `src/model/request.rs` 和 `src/model/event.rs` 定义请求和响应事件。
- `src/model/route.rs` 解析路由并创建模型目录。
- `src/model/settings.rs` 解析服务商设置、模型能力和默认值。
- `src/model/service_tier.rs` 将快速模式映射到协议支持的服务档位。
- `src/model/metadata.rs` 根据已解析的路由生成服务商和模型信息。
- `src/model/adapters.rs` 注册内置协议，具体实现位于同名目录。
- `src/agent/model_request.rs` 将 Prompt 计划转换为内部请求。
- `src/model/runtime.rs` 执行请求、组装有序输出并协调重试。
- `src/model/runtime/context.rs` 保存回合内的传输状态，确定增量输入的起点。
- `src/model/websocket.rs` 管理 WebSocket 连接。
- `src/projection/protocol_frames.rs` 定义历史内容与原生状态。
