# 模型运行时

模型运行时将内部请求转换为目标接口的请求，接收响应并输出统一事件。协议转换、网络传输和回合执行分别负责自己的状态。

## 调用边界

```mermaid
flowchart LR
    Plan[Prompt 计划] --> Input[ModelRequestInput]
    Input --> Binding[ProtocolBinding]
    Binding --> Request[PreparedHttpRequest]
    Request --> Transport[HTTP 或 WebSocket]
    Transport --> Decoder[ModelStreamDecoder]
    Decoder --> Events[ModelEvent]
    Events --> Runtime[回合执行与历史保存]
```

`ResolvedModelRoute` 保存端点、认证、有效协议设置和绑定。`ProtocolBinding` 编码控制指令、消息、工具定义、生成参数及缓存提示，并给出该接口的有效参数支持信息。

`PreparedHttpRequest` 同时记录请求数据和 `ResponseMode`。HTTP 请求按准备时确定的 JSON 或 SSE 模式解码；WebSocket 传输返回事件消息。解码器不通过失败重试猜测响应格式。

网络层负责连接、超时和取消。运行时负责重试预算、输出通知及工具执行。协议实现解释 HTTP 错误和流内错误，不自行重发请求。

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

解码器输出 `TextDelta`、`ReasoningStarted`、`ReasoningDelta`、`ReasoningDone`、`ToolStarted`、`ToolArgumentsDelta`、`ToolDone`、`Usage`、`Cache` 和 `Terminal` 等事件。工具参数片段在协议确认完整后解析为 JSON，运行时再调度工具。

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

## 源码归属

- `src/model_runtime/mod.rs` 定义内部请求、事件、绑定和路由契约。
- `src/model_runtime/adapters.rs` 注册内置协议，具体实现位于同名目录。
- `src/model_runtime/projection.rs` 将 Prompt 计划转换为内部请求。
- `src/model_runtime/runtime.rs` 执行请求、组装有序输出并协调重试。
- `src/model_runtime/websocket.rs` 管理 WebSocket 连接。
- `src/protocol_frames.rs` 定义历史内容与原生状态。
