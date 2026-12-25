# letcode 总体架构

## 总体结构

本文描述 letcode 的目标架构。各组件的设计和当前源码入口见[技术文档总览](index.md)。

letcode 采用模块化单体架构。12 个组件按职责分为 5 组。逻辑分组与源码目录相互独立。

| 逻辑分组 | 组成 | 职责 |
| --- | --- | --- |
| [Frontend](#frontend) | TUI、CLI、Web UI | 接收用户输入，呈现会话状态和执行结果 |
| [Server](#server) | Web Server、ACP Server | 对外提供会话服务，适配通信协议 |
| Core | [Session](#session)、[Agent](#agent)、[EventStore](#eventstore)、[Projection](#projection) | 调度回合，执行模型迭代，记录事件，计算业务状态和视图 |
| Runtime | [Model](#model)、[Tool](#tool)、[Workspace](#workspace)、[Guidance](#guidance) | 接入模型服务，执行工具，管理工作环境、指令、技能与记忆 |
| Infrastructure | [Configuration](#configuration)、[Observability](#observability) | 管理配置，汇总运行指标和诊断信息 |

实线箭头表示主要调用关系，虚线箭头表示实时观测数据的流向。Tool 定义[会话操作接口](components/tools.md#调用分发与会话操作)，Model 定义[响应内容还原接口](components/model-runtime.md#响应组装与交付)。Session 提供这两类接口的实现。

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
    Configuration -->|解析模型配置| Model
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
    Tool -->|校验配置文件| Configuration
    Guidance --> Workspace
    Session -.->|执行事件| Observability
```

## 组件职责

### Frontend

TUI、CLI 和 Web UI 将用户操作转换为命令或查询，各自维护选中的会话和界面状态。TUI 和 CLI 直接访问 Session、Configuration 和 Observability。Web UI 通过 Web Server 访问这些能力。

| 前端 | 输入与命令 | 结果呈现 |
| --- | --- | --- |
| [TUI](components/tui.md#斜杠命令) | 处理输入编辑、快捷键、命令补全和弹窗操作 | 更新终端时间线、侧边栏和交互弹窗 |
| [CLI](components/cli.md) | 解析启动参数和交互式命令 | 按交互式或单次执行模式输出结果 |
| [Web UI](components/server.md#web--pwa-前端功能) | 处理页面操作和斜杠命令，向 Web Server 提交 HTTP 请求 | 根据视图和 SSE 事件更新页面 |

### Server

[Web Server](components/server.md) 和 [ACP Server](components/acp.md) 负责协议适配与请求路由。Server 从工作区的 SessionManager 获取[会话句柄](components/session.md#会话句柄)，通过句柄访问目标实例。统计查询直接交给 Observability。

### Session

[Session](components/session.md) 组件按工作区和单个会话划分职责。

- SessionManager 绑定一个 Workspace，管理主会话和子会话的生命周期，提供[会话列表查询与订阅](components/session.md#会话列表)和[历史查询](components/session.md#会话查询)。
- Session 持有当前投影和运行资源，调度回合与任务，判定权限，处理交互和历史导航。每个会话同一时刻最多执行一个回合。

### Agent

[Agent](components/agent.md) 负责单次模型迭代。它根据上下文投影、指令、技能、记忆和工具定义规划请求，处理模型输出并编排工具批次。

### EventStore

[EventStore](components/transcript.md) 按会话追加事件、提交事务并分配日志序号。它支持按序号范围读取事件，负责[会话发现索引](components/storage.md#会话发现索引)、归档和格式兼容。

### Projection

[Projection](components/transcript.md#projection) 定义业务状态的演进规则。它根据已提交事件重建分支拓扑、导航位置、会话状态和工作流，并从公共对话结构生成上下文和时间线。

### Model

[Model](components/model-runtime.md) 根据配置解析模型路由，适配服务商协议，负责请求传输、响应解码和[响应组装](components/model-runtime.md#响应组装与交付)。Session 选择模型并决定路由生效时机。Agent 使用模型能力和预算规划请求。

### Tool

[Tool](components/tools.md) 提供工具目录、调用参数结构和并发能力，执行单次获准的操作。Tool 负责执行资源、超时和取消，按调用标识返回进度和结果。

### Workspace

[Workspace](components/instructions.md#workspace) 提供工作区身份、文件系统访问和执行环境。用户打开的目录是工作区根目录，Tool 以此为基准解析相对路径、启动命令。仓库根目录确定项目指令和技能的搜索范围，项目标识决定哪些工作区共享项目记忆。

### Guidance

[Guidance](components/instructions.md#guidance) 根据 Workspace 提供的项目范围，向 Session 和 Tool 提供结构化的指令、技能和记忆数据。Session 选择本次请求所需的材料，Agent 将材料格式化为提示词并编排请求。Tool 通过 Guidance 读取技能和读写记忆。

### Configuration

[Configuration](components/configuration.md#配置归属与生效) 负责配置读写、校验和变更通知。它调用 [Model 的配置解析接口](components/model-runtime.md#配置)，将返回的模型目录纳入配置快照。程序入口在进程内按配置来源创建实例，使用同一来源的工作区共享该实例。各组件决定配置变更的生效时机。

### Observability

[Observability](components/observability.md) 根据 Session 提供的[执行事件](components/observability.md#实时指标采集)计算实时指标，独立提供统计与诊断查询。查询历史用量时，Observability 根据 EventStore 提供的已提交事件更新[历史用量索引](components/observability.md#历史用量索引)。业务调度、授权和日志提交独立于观测结果。

## 运行模型

### 部署与生命周期

一个进程可以托管多个工作区。[初始化工作区](components/instructions.md#工作区初始化)时，程序入口先创建 Workspace，再依次创建 Guidance、Tool 和 SessionManager。三个组件在创建时绑定同一个 Workspace。各工作区的会话独立运行。

| 运行模式 | 会话托管方式 | 退出或关闭条件 |
| --- | --- | --- |
| TUI、CLI | 终端进程直接运行 Session | 退出交互界面或单次执行结束 |
| ACP | 编辑器通过标准输入输出连接 ACP Server，[一条连接可同时使用多个会话](components/acp.md#会话生命周期与设置) | 客户端断开连接时关闭该连接所属的会话实例 |
| 本地 Web 工作区 | Web Server 主进程为每个工作区启动一个工作进程，由进程内的 SessionManager 托管多个会话 | 关闭工作区或停止服务 |
| 远程 Web 工作区 | 本地 Web Server 转发请求，远端服务托管会话 | 远端关闭工作区或停止服务 |

浏览器断开连接后，Web 会话可以继续运行。关闭本地转发只断开本地连接。停止远程工作区需要向远端服务单独发出请求。

SessionManager 负责会话实例的生命周期。各前端独立选择查看对象，切换视图时原会话继续运行。[替换实例](components/session.md#选择与替换会话)涉及原会话资源的清理。

### 并发与取消

Session 按顺序处理同一会话的状态变更。等待模型、工具或用户答复时，Session 仍可接收输入和中断。父子会话可以并行执行。

每个任务从创建到结束都归同一个 Session 实例管理。用户[中断当前回合](components/session.md#中断与取消)时，Session 取消本回合的前台任务、待处理交互和关联的历史整理任务。已有的独立后台任务继续运行，结果只供查询。

用户主动[关闭会话](components/session.md#关闭会话)时，SessionManager 立即结束该实例的对外访问。Session 取消待处理命令，中断当前回合并请求取消全部所属任务。前端立即返回，SessionManager 负责跟进资源清理。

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
| 输入队列、待生效的设置变更、临时输出、会话授权、交互请求和任务句柄 | Session | 当前会话实例 |
| 本次模型请求、响应和前台工具批次 | Agent | 单次迭代 |
| [请求前缀状态](components/agent.md#回合级上下文) | Agent | Session 在回合内持有，Agent 在迭代中借用 |
| [连接和请求续接状态](components/model-runtime.md#回合级上下文) | Model | Session 在回合内持有，Agent 在迭代中借用 |
| 单次发送的传输状态、解码器和响应累积器 | Model | 单次传输尝试 |
| 会话选择、滚动位置和界面布局 | Frontend | 当前前端视图 |
| [输入草稿](#消息提交与草稿恢复) | Frontend | 按工作区和会话历史保存在本地，可跨运行实例恢复 |
| 待确认的提交内容 | Frontend | 关联提交时的运行实例和提交标识，直到确认受理或转为可取回的内容 |

Session 将业务状态与当前运行信息组合为会话视图（`SessionView`）。日志、附件、工具产物、记忆和脱敏映射的保存范围见[数据归属与存储](components/storage.md)。

### 标识范围

[会话标识与局部序号](components/session.md#标识范围)共同确定对象身份。一个回合可以包含多次迭代，每次迭代对应一个逻辑模型请求。传输重试沿用本次迭代的身份，流式恢复开启新迭代。日志事件由会话标识和日志序号定位。

## 组件协作

### 通信与同步

Session 接收命令（Command）、只读查询（Query）和订阅（Subscribe）。调用方通过 SessionManager 订阅当前工作区的[会话列表](components/session.md#会话列表)，通过 SessionHandle 订阅[单个运行实例](components/session.md#原子订阅)。两类订阅各自提供初始视图和后续更新。Web Server 通过[同一条 SSE 连接](components/server.md#会话列表与详情订阅)推送列表和详情更新。

Session 管理业务事件的发布顺序。Server 管理客户端连接、传输序号和断线续传。统计查询直接访问 Observability。

Agent 通过事件报告输出和工具执行进度，通过[授权接口](components/agent.md#与-session-通信)向 Session 申请授权。Tool 统一分发获准的调用。问答、任务控制和子代理委派所需的[接口](components/tools.md#调用分发与会话操作)由 Tool 定义，Session 提供实现。

### 斜杠命令

TUI 和交互式 CLI 共用终端命令解析逻辑，各自决定支持的命令和交互方式。Web UI 解析浏览器中的命令，ACP Server 解析编辑器通过协议提交的命令。各接入端负责命令名称、别名、参数语法和帮助提示。

前端直接处理界面操作，如 TUI 的 `/theme`。各接入端将会话操作转换为[结构化请求](components/session.md#命令分发与活动回合)。`/compact` 通过会话句柄请求整理历史，`/new` 和 `/resume` 交给 SessionManager 创建或恢复会话。

### 消息提交与草稿恢复

TUI 和 Web UI 各自在本地按 `(WorkspaceId, SessionId)` 保存草稿。切换会话时，前端保留原会话的草稿，显示目标会话的草稿。在同一工作区重新打开同一段历史时，前端恢复本地保留的草稿。查看只读子会话时，父会话的草稿保持不变。

同一浏览器的[同源标签页](components/server.md#多标签页草稿)各自维护输入框内容，共享每个会话最后保存的草稿。待确认的提交仍由发起操作的标签页管理。

TUI 和 Web UI 采用乐观提交。用户发送消息时，前端按目标运行实例和 `SubmissionId` 暂存文本、附件和所选技能，立即清空输入框。用户可以继续编辑下一条消息。

[Session 受理输入](components/session.md#命令分发与活动回合)后，前端释放对应的待确认内容。前端根据会话视图和事件显示排队状态和对话记录。已受理消息的回合执行失败时，前端在该回合中显示错误。

提交明确失败时，前端显示原因。若用户仍在提交时的运行实例中且草稿为空，前端自动恢复本次提交的全部内容。若已有新草稿、用户已切换会话或原实例已关闭，前端保留当前草稿，用户可在原会话手动取回提交失败的内容。

### 回合与迭代

Session 发起每次迭代。Model 交付实时事件和响应结果。Agent 编排工具执行，完成前台调用的清理后返回迭代结果。Session 结合[迭代结果](components/session.md#回合调度)、待处理输入、后台结果和剩余预算，决定继续迭代、切换输入或结束回合。

用户直接提交的 Shell 命令由 Session 调用 Tool 执行，独立于模型回合。

### 授权与交互

Tool 确定操作类别和目标资源。Agent 将调用信息交给 Session。Session 内的 [Authorization](components/permission.md) 负责权限判定。Tool 负责核对执行目标与获准资源。

SessionManager 按交互标识将答复转交给发起请求的实例。实例内的 [Interaction](components/session.md#审批与问答) 管理待处理的审批和问答请求，保管回复通道并处理答复。

### 任务管理

Session 的 [Tasks](components/session.md#任务归属与等待) 在执行前登记任务及结果接收方。前后台切换改变等待关系，任务标识与归属保持稳定。父会话决定[任务委派](components/subagents.md)，SessionManager 管理子会话实例。

## 失败与恢复

各组件报告失败阶段、原因和受影响的操作。Session 决定回合结果。Server 将错误映射为协议响应或事件，Frontend 展示错误。具体影响范围见[错误处理](components/session.md#错误处理)。

### 提交失败

提交失败时，日志序号和投影停在上次确认的位置。若日志写入、刷新或同步发生 I/O 错误，EventStore 停止追加并释放写锁。SessionManager 报告错误并[关闭受影响的实例](components/session.md#关闭会话)。

用户重新打开会话时，恢复以磁盘上的完整提交为准。日志事务的范围仅限于事件写入。缺少结果记录时，外部操作是否生效需向执行方确认。

### 异常退出

SessionManager 为原会话历史创建新实例。Projection 重建业务状态，Session 为原实例遗留的任务和回合补记中断事件。新实例根据更新后的投影和当前配置初始化运行资源。

任务取消表示执行组件已确认取消。任务中断表示原实例退出时，所属会话的日志中缺少任务结束记录。[子代理委派](components/subagents.md#委派结果与异常恢复)以父会话日志中的结果记录为准。
