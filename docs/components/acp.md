# ACP 服务端

编辑器和自动化客户端通过标准输入输出（stdio）与 letcode 的 Agent Client Protocol（ACP）服务端通信。

在工作区目录启动服务端。

```sh
letcode acp
```

## 协议通信与事件驱动

一条 ACP 连接可以同时使用多个会话。ACP Server 按工作区定位 SessionManager，在连接内将每个 `sessionId` 关联到对应的[会话句柄](session.md#会话句柄)。

ACP 使用标准输入输出通信。协议回调只转交请求。驱动器在回调外等待答复，按会话分别维护订阅、协议更新状态和待答复的请求。一个会话等待模型、工具或用户答复时，其他会话可以继续执行。

## 会话生命周期与设置

各会话独立调度回合。每个会话同一时刻最多执行一个回合。新建、加载或切换对话时，其他会话的回合、后台任务和订阅保持不变。

| 请求或通知 | 处理方式 |
| --- | --- |
| `session/new` | 请求 SessionManager 创建会话，保存句柄并返回会话标识 |
| `session/load` | 按 `sessionId` 复用活动实例或从历史恢复实例，将句柄绑定到当前连接，向客户端回放会话历史 |
| `session/list` | 通过 SessionManager 分页列举当前工作区的会话 |
| `session/prompt` | 将文本和 Base64 编码的图片附件提交给指定会话，向原请求返回回合结果 |
| `session/cancel` | 按 `sessionId` 取消目标会话正在处理的提示请求。没有对应请求时忽略该通知 |

客户端要继续使用尚未绑定的历史会话时，先调用 `session/load`，再发送提示或修改设置。即使 `session/list` 已列出该会话，客户端仍需加载它。重新连接后也遵循这一规则。

根据 [ACP 的未知会话规则](https://agentclientprotocol.com/protocol/v1/error#unknown-sessions)，以下请求返回错误码 `-32002`，错误中的 `data.sessionId` 沿用请求指定的标识。

- `session/prompt`、`session/set_mode` 或 `session/set_config_option` 指向当前连接尚未绑定的会话。
- `session/load` 指定的会话不存在。

`session/list` 每页最多返回 100 个会话。响应包含 `nextCursor` 时，客户端用它作为下一次请求的 `cursor`。新建会话或显式加载会话后，客户端可按 `sessionId` 调整设置。

权限模式支持 `safe`、`default`、`auto` 和 `yolo`。当前模型决定可选的思考深度。驱动器在切换模型后更新可用选项。

ACP Server 向客户端公布可用的[斜杠命令](../architecture.md#斜杠命令)，自行解析纯文本提示中的命令和参数。驱动器通过目标会话的句柄提交 `/compact` 等操作，调用 SessionManager 处理 `/new` 和 `/resume`。[`/init`](instructions.md#制定项目指令) 通过普通用户回合启动访谈。带附件的输入按普通消息处理。

实例关闭时，驱动器结束该实例的订阅，移除对应的句柄。客户端断开连接时，驱动器向 SessionManager 请求[关闭该连接所属的全部实例](session.md#关闭会话)，等待资源清理完成后退出。

## 提示请求与取消

在同一条连接上，每个会话最多有一个待答复的 `session/prompt` 请求。原请求尚未答复时，驱动器对同一 `sessionId` 的新提示请求直接返回忙碌错误。驱动器只将已受理的输入提交给 Session。其他会话仍可并行处理各自的请求。

收到 `session/cancel` 后，驱动器请求 Session 取消对应的提示请求。取消期间，该请求仍处于待答复状态。取消完成后，驱动器先发送剩余的会话更新，再向原请求返回结束原因 `cancelled`。此后该会话可以受理下一条提示请求。

## 事件投影与状态同步

ACP Server 通过每个句柄[订阅初始视图和后续事件](session.md#原子订阅)，将其转换为客户端支持的更新。每条更新携带所属会话的 `sessionId`。不同会话的更新可以交错发送，同一会话的更新保持事件顺序。

驱动器逐块发送助手回复和思考内容。上下文窗口容量已知时，驱动器通过 `UsageUpdate` 发送已用 Token 数和窗口容量。

工具更新包含调用参数、执行状态和返回结果。待办列表映射为 ACP 任务计划（Plan），各项状态为待处理、执行中或已完成。回合结束时，驱动器在原 `session/prompt` 的响应中返回结束原因。

## 人机交互与审批桥接

ACP Server 发起审批或问答时，记录协议请求与所属会话、`InteractionId` 的对应关系。收到客户端答复后，驱动器按原请求找到对应的 SessionManager，提交交互标识和答复内容。SessionManager 将答复转交给[发起请求的实例](session.md#审批与问答)。

工具调用需要审批时，驱动器发起 `session/request_permission` 请求。用户可以单次允许（`allow_once`）或拒绝（`reject_once`）。当次请求允许授予会话权限时，客户端还会收到始终允许（`allow_always`）选项。

模型调用 `question` 时，驱动器通过 ACP 表单交互机制（Elicitation）创建输入表单。客户端未声明表单能力时，驱动器向模型报告表单不可用。

## 当前源码入口

- `src/server/acp.rs` 启动 ACP 服务端，接收客户端请求和通知。
- `src/server/acp/driver/connection.rs` 按会话标识分发请求，轮询各会话的订阅和交互答复，在断开连接时关闭实例。
- `src/server/acp/driver.rs` 跟踪单个会话的提示请求、取消和命令答复。
- `src/server/acp/projection.rs` 将会话事件转换为 ACP 更新。
- `src/server/acp/session_state.rs` 维护客户端可见的设置和模型摘要。
- `src/server/acp/slash.rs` 解析客户端输入中的斜杠命令。
