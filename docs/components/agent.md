# Agent

## 迭代边界

[Session](session.md#回合调度) 发起每次迭代，保留回合预算和调度权。Agent 接收上下文投影、模型路由、工具目录和剩余预算，负责一次逻辑请求及其产生的工具批次。

| 职责 | 输入 | 产出 |
| --- | --- | --- |
| 请求规划 | 上下文投影、指令、技能、记忆快照、工具定义和模型预算 | 协议无关的[请求计划](request-building.md) |
| 响应处理 | Model 解码后的事件流 | 实时增量、助手消息和工具调用 |
| 批次编排 | 调用顺序、模型限制、工具并发能力和授权结果 | 调用分组、逐项执行结果和批次完成通知 |
| 迭代结果汇总 | 响应结束原因、已产生的输出和工具执行情况 | 执行状态、进度、资源用量、续接内容和清理错误 |

Agent 按[请求规划规则](request-building.md)选取历史时，将同一条助手消息中的工具调用及其结果视为一个整体。受保护内容超出输入预算时，Agent 向 Session 报告预算不足。

## 单次迭代的执行流程

```mermaid
sequenceDiagram
    participant S as Session
    participant A as Agent
    participant M as Model
    participant T as Tool
    S->>A: 发起一次迭代
    A->>M: 请求计划与模型路由
    M-->>A: 响应事件
    A-->>S: 报告助手消息或工具调用
    opt 模型发起工具调用
        A->>T: 准备调用
        T-->>A: 操作类别与目标资源
        A->>S: 请求授权
        S-->>A: 授权结果
        opt 调用获准
            A->>T: 执行操作
            T-->>A: 进度与结果
        end
        A-->>S: 报告调用结果
    end
    A-->>S: 返回迭代结果与资源用量
```

Agent 按响应顺序汇总文本、推理和调用信息。已有输出通过事件交给 Session。Session 负责提交事件，决定继续生成、处理新输入或结束回合。

## 工具执行与记录

### 权限与作用域检查

[Tool](tools.md) 解析参数并提供操作类别和目标资源。Agent 将调用信息交给 Session 的 [Authorization](permission.md)。需要人工答复时，Interaction 持有等待请求。Agent 收到判定后执行获准的调用，或把拒绝原因作为调用结果上报。

### 并发与记录顺序

Tool 声明每种工具的并发能力。Agent 按模型给出的调用顺序分组。模型允许并发时，Agent 可将相邻且支持并发的普通工具调用编为一组。组内调用须符合工具作用域且已获授权。排他调用单独成组，按顺序执行。

普通工具并行执行时，Agent 按调用顺序报告结果。子代理工具并发执行时，Agent 按完成顺序报告结果。流式响应期间提前启动的工具也属于本批次。所有前台调用结束后，Agent 才报告批次完成。

普通工具的并行组只包含可直接放行的调用。启动前若整组依赖的授权失效，Agent 取消尚未执行的调用。子代理的任务归属和等待方式见[子代理](subagents.md#前后台任务与监控)。

### 批次等待与历史写入

工具结果保留调用标识、文本和图片。Session 按 Agent 报告的顺序提交事件。[Projection](transcript.md#projection) 将同一批次的调用和结果配对。后台任务的前台调用在取得任务标识后结束。

## 迭代结束

正常完成、流式中断、执行失败和用户取消共用同一套清理规则。Agent 汇总已有输出和前台工具结果，取消尚未执行的调用。Model 释放本次请求占用的传输资源，Interaction 关闭该迭代遗留的交互请求。

本次迭代的前台调用结束后，Agent 将迭代结果和清理错误一并报告给 Session。若中断时前台调用正在等待后台任务，Session 只结束这次等待，后台任务继续运行。

## 错误处理与恢复边界

[Model](model-runtime.md#事件与错误) 管理同一次逻辑请求内的传输尝试。流式响应中断后，Agent 保留已经收到的内容，报告中断原因和工具处理结果。Session 根据错误类别和恢复预算决定是否开启新迭代。用户主动中断遵循[回合取消规则](session.md#中断与取消)。

## 单次辅助调用

摘要生成和历史整理使用单次纯文本请求。调用方提供已解析的路由，Model 复用协议适配和传输能力。辅助请求只返回文本或错误。由发起方决定如何记录和应用结果。

## 当前源码入口

当前实现由 `src/agent/protocol_stream.rs` 中的 `ResolvedTurnDriver` 与 `src/model_runtime/runtime.rs` 中的 `TurnOrchestrator` 共同驱动回合。目标设计将跨迭代调度交给 Session。

- `src/agent.rs` 提供非流式、流式和带交互的执行入口。
- `src/agent/tool_execution.rs` 处理普通工具和子代理的批次执行。
- `src/agent/event_journal.rs` 将需要保存的执行事件映射为会话记录。
- `src/agent/protocol_stream.rs` 还提供单次文本调用和部分输出恢复逻辑。
