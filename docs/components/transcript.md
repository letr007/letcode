# EventStore 与 Projection

## EventStore

EventStore 按会话保存只追加的事件流。主会话使用 `<session_id>.jsonl`，子会话使用 `children/<child_session_id>.jsonl`。Session 指定事件所属的会话和分支。EventStore 按提交顺序分配日志序号，提供按序号范围读取、格式转换、索引和归档。

| 职责 | 管理内容 | 对外提供 |
| --- | --- | --- |
| 日志读写 | 会话内的事件顺序和日志序号 | 按序号范围读取已提交的事件 |
| 事务提交 | 同一事务内的事件和提交记录 | 向 Session 返回按日志序号排列的整批已提交记录 |
| 索引与归档 | 会话索引、主子会话日志和关联产物 | 会话检索、归档和恢复 |
| 格式兼容 | 历史日志的版本差异 | 将兼容的旧记录转换为当前事件格式 |

日志格式称为 Transcript。新记录使用 schema 2。读取 schema 1 封套时，EventStore 在内存中将旧版助手消息转换为 `AssistantTurn`。原始文件保留，后续追加使用 schema 2。更早的无封套格式仅供离线读取和检索。

## 记录结构与封套

普通的日志记录行由封套结构 `JournalRecordEnvelope`、记录元数据 `TranscriptRecord` 与具体事件 `TranscriptEvent` 扁平化序列化为一个 JSON 对象：

```rust
pub struct JournalRecordEnvelope {
    schema_version: u32,
    event_id: String,
    scope: JournalScope,
    base_revision: u64,
    resulting_revision: u64,
    transaction_id: Option<String>,
    transaction_index: Option<usize>,
    transaction_count: Option<usize>,
    record: TranscriptRecord,
}

pub struct TranscriptRecord {
    session_id: String,
    sequence: u64,
    timestamp_ms: u128,
    context_branch_id: Option<String>,
    event: TranscriptEvent,
}
```

`record` 和 `event` 均通过 `serde(flatten)` 展开序列化，事件类型以 `kind` 字段作为标签。实际的 JSON 记录不包含嵌套的 `record` 或 `event` 外层键名：

```json
{
  "schema_version": 2,
  "event_id": "session-01:2",
  "scope": "global",
  "base_revision": 1,
  "resulting_revision": 2,
  "session_id": "session-01",
  "sequence": 2,
  "timestamp_ms": 1788277074123,
  "kind": "user_message",
  "content": {
    "parts": [{ "kind": "text", "text": "检查当前修改" }]
  }
}
```

`event_id` 固定由 `<session_id>:<sequence>` 拼接生成。`sequence` 在单个会话内严格单调递增，`resulting_revision` 等同于当前序列号，`base_revision` 对应上一条记录的版本号。

`scope` 字段标识封套层面的作用域：当记录包含 `context_branch_id` 时为 `branch`，否则为 `global`。默认主分支 `main` 的常规消息不单独标注分支 ID；分支拓扑、检出状态等元数据通过事件体、关联游标与投影规则解析。

## 助手历史单元

schema 2 的 `assistant_turn` 用有序的 `parts` 保存消息边界、文本、推理和工具调用。

```rust
pub struct TranscriptAssistantTurn {
    pub parts: Vec<AssistantPart>,
}
```

纯文本回复包含一个文本分段。

```json
{
  "schema_version": 2,
  "event_id": "session-01:7",
  "scope": "global",
  "base_revision": 6,
  "resulting_revision": 7,
  "session_id": "session-01",
  "sequence": 7,
  "timestamp_ms": 1788277079205,
  "kind": "assistant_turn",
  "parts": [{ "kind": "text", "text": "检查完成。" }]
}
```

工具调用分段保留调用标识、名称和参数。推理分段可携带协议原生状态 `replay`，由 [Model](model-runtime.md#消息与原生状态) 判断能否回传给目标服务商。

`reasoning_message` 用于时间线展示、历史树中的迭代详情和耗时统计。读取旧记录时，EventStore 将旧版助手文本、推理和工具调用转换为对应的内容分段。

## 事件分类

`TranscriptEvent` 记录会话内容和运行状态。

| 类别 | 记录内容 |
| --- | --- |
| 会话与模型 | 会话启动、标题、模型路由和思考深度 |
| 回合与历史 | 用户输入、助手回复、推理内容、内部续接消息和回合状态 |
| 工具与权限 | 工具调用状态、执行摘要、审批结果、用户 Shell 和后台 Shell 的启动与结束记录 |
| 工作流 | 待办事项和验证建议 |
| 上下文 | 历史整理、逻辑检查点、分支创建与检出、历史导航和元数据更新 |
| 子代理 | 委派输入、任务状态和结构化结果 |
| 观测 | 请求遥测、Token 用量、缓存统计和运行错误 |

EventStore 将请求遥测与业务事件写入同一份会话日志。遥测记录随所属会话日志一起归档、恢复和删除。各组件按需使用已提交的事件。[Observability](observability.md#用量与缓存) 汇总历史用量，前端通过时间线投影展示对话。

## 事务与落盘机制

Session 将触发新回合的消息和回合开始事件（`TurnStarted`）交给 EventStore，在同一事务中提交。用户从分支中途续写时，分支创建和检出也在这笔事务中完成。

| 回合来源 | 事务内的事件顺序 |
| --- | --- |
| 在分支末尾提交输入 | `UserMessage` → `TurnStarted` |
| 从分支中途提交输入 | `ContextBranchCreated` → `ContextCheckout` → `UserMessage` → `TurnStarted` |
| 后台结果唤醒空闲会话 | `InternalContinuation` → `TurnStarted` |

用户手动选择的[技能正文](skills.md#技能加载与作用范围)随 `UserMessage` 保存。创建子分支时，用户消息和新回合都归入子分支。若日志末尾只有未提交的事务，恢复时沿用此前已提交的分支和游标位置。

用户从分支中途[执行 Shell 命令](session.md#用户-shell)时，Session 在同一事务中依次提交 `ContextBranchCreated`、`ContextCheckout` 和 `UserShellStarted`。命令启动记录归入新分支。命令结束时，Session 在同一分支单独提交 `UserShellFinished`。

模型发起的 Shell 任务进入后台时，Session 提交 `BackgroundShellStarted`，记录任务标识和命令。任务结束时，Session 在启动分支上提交 `BackgroundShellFinished`。启动失败时记录原因。进程退出或终止时记录退出码或终止原因、执行耗时、输出字节数和摘要。恢复时，Session 为缺少结束记录的任务补记中断。

在分支中途手动整理历史时，首次提交的 `HistoryPublished` 或 `HistoryApplied` 与分支创建、检出一起写入。后续整理记录沿用新分支。重做栈保留原有顺序。

Session 单独记录后台任务的执行结果。每个回合只记录一次 `TurnStarted`。在当前回合交付后台结果时，续接消息归入该回合。

助手消息（`AssistantTurn`）与回合结束事件（`TurnFinalized`）分别提交。Session 先提交助手消息，再按[回合调度规则](session.md#回合调度)决定是否继续迭代。回合正常结束时，Session 单独提交 `TurnFinalized`。

回合失败或用户中断时，Session 向调用方报告失败原因或中断状态。若日志仍可写，Session 在同一事务中先记录挂起调用的取消事件，再提交 `TurnInterrupted`。恢复时，Session 只为缺少结束记录的回合补记中断。

[异常恢复](session.md#异常退出)时，EventStore 按会话提交补记事件。同一会话内各分支的任务、工具调用和回合中断事件在同一事务中生效。父子会话各自提交到自己的日志。

需要原子写入的一组事件使用事务封装。每个记录行携带相同的 `transaction_id`、连续递增的 `transaction_index` 和一致的总数 `transaction_count`。数据写入完毕后，必须追加一条 `journal_entry = "transaction_commit"` 提交记录，记录基础版本与结束版本。

EventStore 根据记录对会话恢复的影响选择提交方式。完成对应的写入和同步操作后，EventStore 才向 Session 确认提交成功。

| 提交方式 | 适用范围 | 写入顺序 |
| --- | --- | --- |
| 普通提交 | 单独写入的请求遥测和辅助诊断记录 | `write_all`、`flush` |
| 持久化提交 | 恢复会话状态所需的关键事件和所有事务 | `write_all`、`flush`、`sync_data` |

关键事件包括回合开始、正常结束（`TurnFinalized`）和中断，以及用户输入、助手消息、工具调用及其结果。事务写入全部事件和提交标记后，统一执行一次 `flush` 和 `sync_data`。系统突然断电时，尚未同步的普通记录可能丢失。

每个 `EventWriter` 在写入期间持有 `<session_id>.jsonl.lock` 独占文件锁，其他进程仍可只读访问。普通提交和持久化提交遵循相同的[写入失败规则](../architecture.md#提交失败)。写入、刷新或同步发生 I/O 错误时，记录器停止追加并释放文件锁。日志序号和活动状态停在上次确认的位置。

`logical_checkpoint` 事件携带自身独立的版本号。为避免 JSON 展开后字段命名冲突，其封套字段声明为 `journal_schema_version = 2`，业务负载版本号声明为 `schema_version = 1`。

## 提交与投影更新

EventStore 提交成功后，将本次写入的记录返回给 Session。记录包含日志序号、时间戳、分支信息和写入日志的事件内容。单条提交返回一条记录，事务提交按日志顺序返回全部记录。事务提交标记由 EventStore 处理。

Session 将返回的记录按顺序交给 Projection。整批记录生效后，Session 才对外发布这次提交引起的状态变化，并根据更新后的投影决定下一步操作。

| 进程退出时点 | 恢复结果 |
| --- | --- |
| 事务提交标记尚未写完 | 重放此前已提交的记录，按[日志恢复规则](#日志校验与会话恢复)处理未提交的尾部 |
| 日志中已有完整提交，投影尚未更新或只更新了一部分 | 从日志重放整批记录，重建本次提交后的状态 |
| 投影已更新，订阅方尚未收到变化 | 新实例从日志重建投影，订阅方从[初始视图](session.md#原子订阅)取得恢复后的状态 |

## 日志校验与会话恢复

EventStore 读取日志时校验会话标识、封套版本、事件序号和事务结构。只读查询忽略日志末尾未提交的事务，保留原文件。

恢复写入时，EventStore 先取得独占写锁，确认已提交的记录完整。若末尾事务的记录连续、结构有效且缺少提交标记，EventStore 从该事务的第一条记录起截断文件。后续写入从上一次提交的位置继续。

修复截断的最后一行前，EventStore 先确认此前的记录完整。若日志中间损坏、事务记录顺序异常或提交标记与记录不符，EventStore 保留原文件并报告错误。

Session 将已提交事件交给 Projection 重建状态。SessionManager 负责[准备目标会话和替换实例](session.md#选择与替换会话)。索引、产物与归档见[存储说明](storage.md)。

## Projection

Projection 定义会话业务状态的演进规则。Session 持有当前投影。增量更新和完整重放遵循[事件溯源契约](../architecture.md#状态模型)。

| 投影 | 计算内容 | 用途 |
| --- | --- | --- |
| 分支 | 父子分支关系和派生位置 | 重建分支拓扑，确定各分支继承的记录 |
| 导航 | 当前分支、游标、撤销和重做状态 | 确定当前可见范围和可选的导航目标 |
| 会话状态 | 会话设置、回合状态和已记录的任务进度 | Session 决定后续操作 |
| 工作流 | 当前分支的待办列表 | 会话视图展示待办事项，历史整理后重申未完成的事项 |
| 对话 | 消息顺序、工具调用及其结果的关联 | 上下文和时间线共用对话结构 |
| 上下文 | 当前可见的对话、已应用的整理结果和续接消息 | Agent 按模型预算选取请求内容 |
| 时间线 | 对话条目、工具活动和任务状态 | Frontend 按界面需求渲染 |

对话投影按调用标识关联工具调用和结果。工具批次执行期间到达的后台续接消息和用户 Shell 结果，在上下文投影中排在整批工具结果之后。日志仍保留事件的提交顺序。

[技能正文](skills.md#技能加载与作用范围)随对应的用户输入或工具结果进入上下文投影。同名技能以当前分支和游标下最后一次可见的加载记录为准。历史整理和会话恢复沿用所属记录的可见范围和表述档位。

正常执行时，Projection 按[提交顺序](#提交与投影更新)增量更新。从历史恢复新实例时，Session 从 EventStore 读取该会话全部已提交的记录。Projection 按相同的规则和日志顺序完整重放，根据分支和游标重建业务状态和视图。

### 分支与导航

Session 根据导航投影选择目标分支和游标位置，并将导航事件提交给 EventStore。Projection 从导航事件重建当前分支、游标和重做栈。若关闭会话时游标停在分支中途，重新打开会话时仍停在该位置。

通过 `/tree` 选择用户消息时，导航目标是该消息的父节点。若消息位于对话起点，游标回到第一条消息之前。前端从选中的用户消息恢复[输入草稿](session.md#分支导航与子视图)。

Projection 按[完整交互单元](request-building.md#预算与历史保留)构建历史树。对于包含工具调用的助手消息，Projection 按调用标识关联整批调用和结果。各次调用作为节点详情展示，整批前台调用结束后才提供该节点的导航位置。Session 仍按[报告顺序逐项提交结果](agent.md#批次等待与历史写入)。

Projection 将推理记录归入同一次模型迭代的助手节点详情。若只有推理记录，Projection 保留该次迭代的执行详情。推理记录本身只供查看。

Projection 将 `HistoryApplied` 投影为[历史整理标记](session.md#分支导航与子视图)。标记只用于查看详情。标记前后的对话节点保持原有的父子关系。

Projection 根据当前路径上的回合开始和结束记录确定回合边界。回合内交付后台结果的续接消息属于当前回合。

Projection 按命令标识关联 `UserShellStarted` 和 `UserShellFinished`，将命令和结果合为一个历史节点。`UserShellStarted` 确定所属分支，`UserShellFinished` 在该分支上的日志序号决定节点的撤销范围。

撤销时，Session 将当前游标压入重做栈。撤销回合时，游标退到[触发该回合的消息](#事务与落盘机制)之前。回合内的用户 Shell 节点随回合一起撤销。位于回合之间的用户 Shell 节点可单独撤销，游标退到该节点之前。重做时，Session 取出栈顶位置并恢复游标。

通过 `/tree` 跳转时，Session 在导航事件中记录空的重做栈。Projection 在跳转事件、新回合的开始事务或 `UserShellStarted` 提交后清空重做栈。若操作未提交，恢复时沿用此前的游标和重做栈。

从分支中途写入新对话时，Session 创建子分支，记录父分支和游标所在的派生位置。从分支末尾续写时，Session 沿用当前分支。EventStore 始终在日志末尾追加事件。

Projection 根据分支创建事件重建分支拓扑。会话级事件对所有分支生效。子分支继承父分支截至派生位置的内容，再接续本分支的记录。切换分支或移动游标后，Projection 根据新的可见范围更新业务状态、对话、上下文和时间线。

主会话的模型选择、客户端仿真、思考深度和快速模式适用于所有分支。[历史导航](session.md#分支导航与子视图)保留当前设置。恢复新实例时，Projection 按整个会话的日志顺序读取已提交的事件。

- `SessionStarted` 和 `ModelChanged` 确定最后生效的模型。
- `FakeClientChanged` 的最后一条记录确定整个会话的[客户端仿真模式](fake.md#运行与动态切换)，包括关闭状态。
- `ReasoningEffortChanged` 按 `provider/model` 分组，每条路由取最后一次记录的思考深度。
- `FastModeChanged` 按 `provider/model` 分组，每条路由取最后一次记录的档位。`tier` 为 `null` 表示用户明确关闭了快速模式。

主分支名为 `main`。同一会话的分支共用日志序号。`ContextBranchCreated` 用 `base_sequence` 标记派生位置。

历史导航在同一事务中提交 `ContextCheckout` 和 `HistoryNavigation`。前者记录分支与实际读取位置 `leaf_sequence`，后者记录目标节点的序号和重做栈。例如，助手在第 5 条记录里发起工具调用，整批调用在第 9 条记录结束。选择 `entry-5` 时，读取位置为 9。

### 任务与上下文投影

对话和上下文按可见范围重建。任务恢复还需要整个会话的任务记录，以便识别其他分支上仍缺少结束记录的任务。Session 负责[补记中断](session.md#异常退出)。

查询子会话时，SessionManager 通过 EventStore 读取父会话的委派记录，按需读取关联子会话的已提交记录。Projection 按子会话标识汇总会话摘要，按[任务标识](subagents.md#新建子代理任务)关联每次委派。

父会话的任务看板依据父日志中的[委派结果与中断记录](subagents.md#委派结果与异常恢复)重建。子会话详情依据子日志展示执行状态和工具调用。SessionManager 将历史摘要和当前实例的运行信息合并后返回。

[历史整理](context-history.md#准备发布与应用)改变模型可见的上下文。Frontend 依据时间线投影渲染界面，Agent 在规划模型请求时决定取舍。协议原生状态由 Model 按目标协议选择。

## 当前源码入口

- `src/event_store/journal.rs` 解析日志封套，校验事务并确定可修复的文件尾部。
- `src/event_store/read.rs` 提供轻量读取接口，按需解析目标记录。
- `src/event_store/record.rs` 定义记录模型、助手单元与全部事件载荷。
- `src/event_store/writer.rs` 管理日志序号和写锁，提交单条记录或事务。
- `src/event_store/session_index.rs` 维护磁盘会话发现索引。
- `src/projection/branch.rs` 解析分支关系和游标范围。
- `src/projection/snapshot.rs` 根据可见记录构建会话快照。
- `src/projection/history.rs` 规范化对话历史与工具调用记录。
- `src/projection/session_tree.rs` 生成会话分支历史导航树。
- `src/projection/turn.rs` 按分支跟踪活动回合和待完成的工具调用。
- `src/projection/job_board.rs` 按委派标识重建任务看板，按子会话标识汇总摘要。
- `src/session/restore.rs` 校验恢复数据包、检查路由可用性并执行记录器切换。
- `src/projection/protocol_frames.rs` 定义协议历史项、不透明重放状态和协议兼容性作用域。
