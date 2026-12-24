# ACP 服务端

letcode 实现了 Agent Client Protocol（ACP）协议服务端。外部编辑器（如 Zed）或自动化调度中心可通过标准输入输出（stdio）直接对接 letcode，无需借助终端界面即可驱动完整会话。

通过以下命令启动 ACP 模式：

```sh
letcode acp
```

## 协议通信与事件驱动

一条 ACP 连接可以同时使用多个会话。ACP Server 按工作区定位 SessionManager，在连接内将每个 `sessionId` 关联到对应的[会话句柄](session.md#会话句柄)。协议支持的统计查询直接交给 Observability。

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

客户端按 `sessionId` 调整权限模式、模型和思考深度。权限模式支持 `safe`、`default`、`auto` 和 `yolo`。思考深度支持 `none`、`low`、`medium`、`high` 和 `max`。

ACP Server 向客户端公布可用的[斜杠命令](../architecture.md#斜杠命令)，自行解析纯文本提示中的命令和参数。驱动器通过目标会话的句柄提交 `/compact` 等操作，调用 SessionManager 处理 `/new` 和 `/resume`。带附件的输入按普通消息处理。

实例关闭时，驱动器结束该实例的订阅，移除对应的句柄。客户端断开连接时，驱动器向 SessionManager 请求[关闭该连接所属的全部实例](session.md#关闭会话)，等待资源清理完成后退出。

## 提示请求与取消

在同一条连接上，每个会话最多有一个待答复的 `session/prompt` 请求。原请求尚未答复时，驱动器对同一 `sessionId` 的新提示请求直接返回忙碌错误。驱动器只将已受理的输入提交给 Session。其他会话仍可并行处理各自的请求。

收到 `session/cancel` 后，驱动器请求 Session 取消对应的提示请求。取消期间，该请求仍处于待答复状态。取消完成后，驱动器先发送剩余的会话更新，再向原请求返回结束原因 `cancelled`。此后该会话可以受理下一条提示请求。

## 事件投影与状态同步

ACP Server 通过每个句柄[订阅初始视图和后续事件](session.md#原子订阅)，将其转换为客户端支持的更新。每条更新携带所属会话的 `sessionId`。不同会话的更新可以交错发送，同一会话的更新保持事件顺序。

- 助手回复：增量推送文本分块，客户端逐块渲染；
- 思考过程：将思考增量映射为思考块更新，支持折叠与耗时记录；
- 工具调用：实时同步工具启动、参数填充、执行状态与返回结果；
- 待办计划：将内部待办快照转换为 ACP 任务计划（Plan），按状态映射为待处理、执行中或已完成；
- 回合结束时，驱动器在原 `session/prompt` 的响应中返回结束原因。

## 人机交互与审批桥接

ACP Server 发起审批或问答时，记录协议请求与所属会话、`InteractionId` 的对应关系。收到客户端答复后，驱动器按原请求找到对应的 SessionManager，提交交互标识和答复内容。SessionManager 将答复转交给[发起请求的实例](session.md#审批与问答)。

- 权限审批：工具执行触发拦截时，驱动器发起 `session/request_permission` 请求。客户端弹窗展示工具详情与操作参数，用户可选择单次允许（`allow_once`）、始终允许（`allow_always`）或拒绝执行（`reject_once`）；
- 模型调用 `question` 时，驱动器通过 ACP 表单交互机制（Elicitation）创建输入表单。客户端不支持表单交互时，系统向模型返回相应提示。

## 当前源码入口

- `src/acp/mod.rs`：定义 ACP 服务端启动入口、生命周期参数与外部连接处理。
- `src/acp/driver.rs`：实现前台驱动器主循环，桥接协议请求与引擎命令通道。
- `src/acp/projection.rs`：将内部会话传输事件投影为 ACP 协议格式的更新。
- `src/acp/session_state.rs`：维护客户端可见的会话配置状态与模型摘要。
- `src/acp/slash.rs`：解析客户端输入中的斜杠命令并分发处理。
