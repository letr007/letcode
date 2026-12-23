# Model

## 调用边界

Session 选择模型并决定路由何时生效。Model 根据模型标识与服务商配置解析路由，向 Agent 提供模型能力和输入限制。Agent 将[请求计划](request-building.md)交给 Model，接收统一的响应事件。

| 职责 | 管理内容 |
| --- | --- |
| 路由解析 | 端点、认证、有效协议设置、模型能力与请求限制 |
| 协议适配 | 消息和工具定义的编码、缓存提示、响应解码、协议错误和结束原因 |
| 网络传输 | 连接、发送、超时、取消和同一请求内的传输重试 |

协议绑定按路由配置准备 HTTP 或 WebSocket 请求，按指定的 JSON、SSE 或 WebSocket 消息格式解码响应。Model 负责解释服务商的结束原因。Agent 据此处理本次迭代的结果。

## 重试与恢复

请求在产生文本、推理片段或工具调用前失败时，Model 按错误类别和[重试配置](configuration.md#物理重试策略-globalretry)决定是否重发。每次发送递增 `Attempt`，沿用同一个逻辑请求标识。解码器的状态限于本次传输尝试。

流式响应中断后，Model 返回已收到的内容、调用信息和失败原因。Agent 负责[结束本次迭代](agent.md#迭代结束)。Session 按恢复预算决定是否发起新迭代。用户主动取消时，Session 结束回合。

## 协议实现

| 接口 | 请求与响应 |
| --- | --- |
| Chat Completions | `messages`、嵌套函数定义、按索引组装工具参数；包含标准、DeepSeek、Qwen、Kimi、GLM、豆包和 MiniMax 的接口映射 |
| Responses | `input` 内容项、扁平函数定义、reasoning 原生状态；支持 HTTP 和 WebSocket |
| Anthropic Messages | 顶层 `system`、有序内容块、`tool_use` 与 `tool_result`、签名 thinking |
| Gemini generateContent | `contents` 与有序 `parts`、`functionCall` 与 `functionResponse`、thought signature |

各接口拥有请求类型、编码逻辑、响应状态和原生数据回传规则。字段差异使用协议内的局部设置；消息结构和事件语义不同的部分分别实现。公共代码只处理共享的分帧、请求检查等操作。

协议行为以官方文档为依据，SDK 用于辅助理解实现。自定义端点按照所选协议处理，不能保证覆盖未声明的接口差异。

## 配置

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

- `src/model_runtime/mod.rs` 定义内部请求、事件、绑定和路由契约。
- `src/model_runtime/adapters.rs` 注册内置协议，具体实现位于同名目录。
- `src/model_runtime/projection.rs` 将 Prompt 计划转换为内部请求。
- `src/model_runtime/runtime.rs` 执行请求、组装有序输出并协调重试。
- `src/model_runtime/websocket.rs` 管理 WebSocket 连接。
- `src/protocol_frames.rs` 定义历史内容与原生状态。
