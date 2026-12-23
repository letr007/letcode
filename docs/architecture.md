# letcode 总体架构

## 总体结构

本文定义重构的目标架构。各组件的设计和当前源码入口见[技术文档总览](index.md)。

letcode 采用模块化单体架构。12 个组件按职责分为 5 组。逻辑分组与源码目录相互独立。

| 逻辑分组 | 组成 | 职责 |
| --- | --- | --- |
| [Frontend](#frontend) | TUI、CLI、Web UI | 接收用户输入，呈现会话状态和执行结果 |
| [Server](#server) | Web Server、ACP Server | 对外提供会话服务，适配通信协议 |
| Core | [Session](#session)、[Agent](#agent)、[EventStore](#eventstore)、[Projection](#projection) | 调度回合，执行模型迭代，记录事件，计算业务状态和视图 |
| Runtime | [Model](#model)、[Tool](#tool)、[Workspace](#workspace)、[Guidance](#guidance) | 接入模型服务，执行工具，管理工作环境、指令、技能与记忆 |
| Infrastructure | [Configuration](#configuration)、[Observability](#observability) | 管理配置，汇总运行指标和诊断信息 |

实线箭头从调用方指向它依赖的组件，虚线箭头表示实时观测数据的流向。

```mermaid
flowchart TD
    subgraph Frontend
        TUI
        CLI
        WebUI["Web UI"]
    end
    subgraph Server
        WebServer["Web Server"]
        ACPServer["ACP Server"]
    end
    subgraph Core
        Session
        Agent
        EventStore
        Projection
    end
    subgraph Runtime
        Model
        Tool
        Workspace
        Guidance
    end
    subgraph Infrastructure
        Configuration
        Observability
    end
    WebUI --> WebServer
    TUI --> Session
    CLI --> Session
    WebServer --> Session
    ACPServer --> Session
    TUI --> Configuration
    CLI --> Configuration
    WebServer --> Configuration
    Session --> Configuration
    Session --> Agent
    Session --> EventStore
    Session --> Projection
    Session --> Model
    Session --> Tool
    Session --> Workspace
    Session --> Guidance
    TUI --> Observability
    CLI --> Observability
    WebServer --> Observability
    ACPServer --> Observability
    Observability -->|读取已提交事件| EventStore
    Agent --> Model
    Agent --> Tool
    Tool --> Workspace
    Tool --> Guidance
    Guidance --> Workspace
    Session -.-> Observability
    Agent -.-> Observability
    Model -.-> Observability
    Tool -.-> Observability
```

## 组件职责

### Frontend

TUI、CLI 和 Web UI 将用户操作转换为命令或查询，各自维护选中的会话和界面状态。TUI 和 CLI 直接访问 Session、Configuration 和 Observability。Web UI 通过 Web Server 访问这些能力。

### Server

[Web Server](components/server.md) 和 [ACP Server](components/acp.md) 负责协议适配与请求路由。会话请求按工作区交给 SessionManager，统计查询直接交给 Observability。

### Session

[Session](components/session.md) 组件按工作区和单个会话划分职责。

- SessionManager 绑定一个 Workspace，管理主会话和子会话的创建、查找、恢复、关闭与删除。
- Session 持有当前投影和运行资源，调度回合与任务，判定权限，处理交互和历史导航。每个会话同一时刻最多执行一个回合。

### Agent

[Agent](components/agent.md) 负责单次模型迭代。它根据上下文投影、指令、技能、记忆和工具定义规划请求，处理模型输出并编排工具批次。

### EventStore

[EventStore](components/transcript.md) 按会话追加事件、提交事务并分配日志序号。它支持按序号范围读取事件，负责索引、归档和格式兼容。

### Projection

[Projection](components/transcript.md#projection) 定义业务状态的演进规则。它根据已提交事件重建分支拓扑、导航位置、会话状态和工作流，并从公共对话结构生成上下文和时间线。

### Model

[Model](components/model-runtime.md) 根据配置解析模型路由，适配服务商协议，负责请求传输和响应解码。Session 选择模型并决定路由生效时机。Agent 使用模型能力和预算规划请求。

### Tool

[Tool](components/tools.md) 提供工具目录、调用参数结构和并发能力，执行单次获准的操作。Tool 负责执行资源、超时和取消，按调用标识返回进度和结果。

### Workspace

[Workspace](components/instructions.md#workspace) 提供工作区身份、目录范围、项目标识和执行环境。路径解析与工具执行使用会话所属的工作区。

### Guidance

[Guidance](components/instructions.md#guidance) 管理指令、技能和跨会话记忆。Workspace 提供项目范围，Session 选择会话资源，Agent 将资源纳入请求计划。Tool 调用 Guidance 读取技能和读写记忆。

### Configuration

[Configuration](components/configuration.md) 负责配置读写、校验和变更通知。程序入口在启动时分发配置，各组件决定变更的生效时机。

### Observability

[Observability](components/observability.md) 从运行事件计算实时指标，从 EventStore 的已提交事件计算历史指标。它独立提供统计与诊断查询。业务调度、授权和日志提交独立于观测结果。

## 运行模型

### 部署与生命周期

一个进程可以托管多个工作区。每个工作区各有一个 SessionManager，工作区内的会话独立运行。

| 运行模式 | 会话托管方式 | 退出或关闭条件 |
| --- | --- | --- |
| TUI、CLI | 终端进程直接运行 Session | 退出交互界面或单次执行结束 |
| ACP | 编辑器通过标准输入输出连接 ACP Server，服务进程运行 Session | 客户端断开连接 |
| 本地 Web 工作区 | Web Server 主进程为每个工作区启动一个工作进程，由进程内的 SessionManager 托管多个会话 | 关闭工作区或停止服务 |
| 远程 Web 工作区 | 本地 Web Server 转发请求，远端服务托管会话 | 远端关闭工作区或停止服务 |

浏览器断开连接后，Web 会话可以继续运行。关闭本地转发只断开本地连接。停止远程工作区需要向远端服务单独发出请求。

SessionManager 负责会话实例的生命周期。各前端独立选择查看对象，切换视图时原会话继续运行。[替换实例](components/session.md#选择与替换会话)涉及原会话资源的清理。

### 并发与取消

Session 按顺序处理同一会话的状态变更。等待模型、工具或用户答复时，Session 仍可接收输入和中断。父子会话可以并行执行。

每个任务从创建到结束都归同一个 Session 实例管理。中断回合时，Session 取消前台任务、待处理的交互和关联的历史整理任务。独立后台任务继续运行。关闭会话时，Session 请求取消所属任务，等待清理并记录结果。

## 状态模型

### 事件溯源

[会话日志](components/transcript.md)中已提交的事件是会话历史的唯一事实源。Session 根据命令和执行结果生成事件。EventStore 提交后，Session 按提交顺序将事件交给 Projection，再依据更新后的业务状态决策。

- 日志只追加事件。导航、撤销、重做和历史整理均保留原始记录。
- 持久化业务状态只随已提交的事件演进。同一事务中的事件一起生效。
- 正常执行和恢复共用同一套投影规则。给定相同的事件流、分支、游标和规则，增量更新与完整重放得到相同的投影。
- 重放只重建业务状态和公共视图。

### 状态归属

| 状态 | 负责组件 | 生命周期 |
| --- | --- | --- |
| 业务状态与公共视图 | Projection | 由已提交事件重建，Session 持有当前结果 |
| 输入队列、会话授权、交互请求和任务句柄 | Session | 当前会话实例 |
| 模型请求和前台工具批次 | Agent | 单次迭代 |
| 传输状态和解码器 | Model | 单次传输尝试 |
| 会话选择、输入草稿和界面布局 | Frontend | 当前前端实例 |

Session 将业务状态与当前运行信息组合为会话视图（`SessionView`）。日志、附件、工具产物、记忆和脱敏映射的保存范围见[数据归属与存储](components/storage.md)。

### 标识范围

[会话标识与局部序号](components/session.md#标识范围)共同确定对象身份。一个回合可以包含多次迭代，每次迭代对应一个逻辑模型请求。传输重试沿用本次迭代的身份，流式恢复开启新迭代。日志事件由会话标识和日志序号定位。

## 组件协作

### 通信与同步

Session 接收命令（Command）、只读查询（Query）和订阅（Subscribe）。[原子订阅](components/session.md#原子订阅)在同一逻辑时点确定初始视图和后续事件流。订阅失效后，订阅方以新订阅的视图为起点重新同步。

Session 管理业务事件的发布顺序。Server 管理客户端连接、传输序号和断线续传。统计查询直接访问 Observability。

### 回合与迭代

Session 发起每次迭代。Agent 汇总模型输出和工具结果，完成前台调用的清理后交还控制权。Session 结合[迭代结果](components/session.md#回合调度)、输入队列、工作流状态、后台结果和剩余预算，决定继续迭代、切换输入或结束回合。

用户直接提交的 Shell 命令由 Session 调用 Tool 执行，独立于模型回合。

### 授权与交互

Tool 确定操作类别和目标资源。Agent 将调用信息交给 Session。Session 内的 [Authorization](components/permission.md) 负责权限判定，Interaction 管理人工审批和问答。前端按交互标识答复。Tool 负责核对执行目标与获准资源。

### 任务管理

Session 的 [Tasks](components/session.md#任务归属与等待) 在执行前登记任务及结果接收方。前后台切换改变等待关系，任务标识与归属保持稳定。父会话决定[任务委派](components/subagents.md)，SessionManager 管理子会话实例。

## 失败与恢复

各组件报告失败阶段、原因和受影响的操作。Session 决定回合结果。Server 将错误映射为协议响应或事件，Frontend 展示错误。具体影响范围见[错误处理](components/session.md#错误处理)。

### 提交失败

EventStore 保留上次确认的日志序号，Session 保留对应投影。重新打开日志时，以磁盘上的完整提交为准。日志事务的范围仅限于事件写入。缺少结果记录时，外部操作是否生效需向执行方确认。

### 异常退出

SessionManager 为原会话历史创建新实例。Projection 重建业务状态，Session 为原实例遗留的任务和回合补记中断事件。新实例根据更新后的投影和当前配置初始化运行资源。任务取消表示执行组件已确认取消，任务中断表示原实例退出时最终结果未知。
