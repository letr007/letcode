# EventStore 与 Projection

## EventStore

EventStore 按会话保存只追加的事件流。主会话使用 `<session_id>.jsonl`，子会话使用 `children/<child_session_id>.jsonl`。Session 指定事件所属的会话和分支。EventStore 按提交顺序分配日志序号，提供按序号范围读取、格式转换、索引和归档。

| 职责 | 管理内容 | 对外提供 |
| --- | --- | --- |
| 日志读写 | 会话内的事件顺序和日志序号 | 按序号范围读取已提交的事件 |
| 事务提交 | 同一事务内的事件和提交记录 | 整批事件的提交结果 |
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

`reasoning_message` 用于时间线展示和耗时统计。读取旧记录时，EventStore 将旧版助手文本、推理和工具调用转换为对应的内容分段。

## 事件分类

`TranscriptEvent` 同时承载会话内容与系统运行状态：

- 会话与模型：会话启动与标题、模型变更与思考等级；
- 回合与历史：用户输入、助手回复、流程继续、生命周期变迁与思考过程；
- 工具与权限：工具调用状态、执行摘要与权限审批结果；
- 流程管理：待办事项更新、自动继续状态与验证建议；
- 上下文演进：上下文压缩、逻辑检查点、分支创建、分支检出、历史导航与元数据更新；
- 子代理：子任务生命周期、委派输入契约与结构化结果；
- 运行观测：LLM 请求遥测指标、Token 用量、缓存统计与系统异常。

各消费方按需投影所需事件，并非所有日志事件都会在聊天界面中展示为消息。

## 事务与落盘机制

需要原子写入的一组事件使用事务封装。每个记录行携带相同的 `transaction_id`、连续递增的 `transaction_index` 和一致的总数 `transaction_count`。数据写入完毕后，必须追加一条 `journal_entry = "transaction_commit"` 提交记录，记录基础版本与结束版本。

读取器只解析已包含提交记录的完整事务。未完成提交的事务尾部对投影层不可见，也不能作为会话恢复的安全端点。

单条常规记录写入后执行 `write_all` 与 `flush`；影响恢复状态的关键事件会追加调用 `sync_data` 确保落盘。事务则在写入全部数据与提交标记后统一执行 `flush` 和 `sync_data`。

每个 `TranscriptRecorder` 在写入期间持有 `<session_id>.jsonl.lock` 独占文件锁。单个会话文件禁止多进程同时写入，只读读取不受锁影响。发生底层 I/O 错误时，记录器会被标记为损坏状态并释放文件锁，序列号与活动状态停止推进，保护文件尾部可被受控恢复。

`logical_checkpoint` 事件携带自身独立的版本号。为避免 JSON 展开后字段命名冲突，其封套字段声明为 `journal_schema_version = 2`，业务负载版本号声明为 `schema_version = 1`。

## 日志校验与会话恢复

EventStore 打开日志时取得独占写锁，在读取边界校验会话标识、封套版本、事件序号和事务完整性。恢复写入需要完整的记录分隔符和事务提交标记。修复截断的最后一行前，读取器先确认已有前缀完整。

Session 将已提交事件交给 Projection 重建状态。SessionManager 负责[准备目标会话和替换实例](session.md#选择与替换会话)。索引、产物与归档见[存储说明](storage.md)。

## Projection

Projection 定义会话业务状态的演进规则。Session 持有当前投影。增量更新和完整重放遵循[事件溯源契约](../architecture.md#状态模型)。

| 投影 | 计算内容 | 用途 |
| --- | --- | --- |
| 分支 | 父子分支关系和派生位置 | 重建分支拓扑，确定各分支继承的记录 |
| 导航 | 当前分支、游标、撤销和重做状态 | 确定当前可见范围和可选的导航目标 |
| 会话状态 | 会话设置、回合状态和已记录的任务进度 | Session 决定后续操作 |
| 工作流 | 待办事项和自动继续状态 | Session 判断任务进度 |
| 对话 | 消息顺序、工具调用及其结果的关联 | 上下文和时间线共用对话结构 |
| 上下文 | 当前可见的对话、已应用的整理结果和续接消息 | Agent 按模型预算选取请求内容 |
| 时间线 | 对话条目、工具活动和任务状态 | Frontend 按界面需求渲染 |

对话投影按调用标识关联工具调用和结果。工具批次执行期间到达的后台续接消息，在上下文投影中排在整批结果之后。日志仍保留事件的提交顺序。

正常执行时，Session 按提交顺序将新增事件交给 Projection。恢复会话时，Session 从 EventStore 读取已提交的事件，交给 Projection 重建业务状态和视图。

### 分支与导航

创建分支时，Session 分配 `BranchId`，在创建事件中记录父分支和派生位置。切换分支、撤销或重做时，Session 根据导航投影选择目标位置，并将导航事件提交给 EventStore。

Projection 根据分支创建事件重建分支拓扑，根据导航事件重建当前分支、游标和撤销、重做状态。会话级事件对所有分支生效。子分支继承父分支截至派生位置的内容，再接续本分支的记录。

游标限定分支内容的可见范围。切换分支或移动游标后，Projection 根据新的可见范围更新业务状态、对话、上下文和时间线。EventStore 始终在日志末尾追加事件。

主分支名为 `main`。`ContextBranchCreated` 用 `base_sequence` 标记派生位置。`ContextCheckout` 选择分支，显式指定 `leaf_sequence` 时固定读取位置。`HistoryNavigation` 记录目标序号和重做栈。同一会话的分支共用日志序号。

### 任务与上下文投影

对话和上下文按可见范围重建。任务恢复还需要整个会话的任务记录，以便识别其他分支上仍缺少结束记录的任务。Session 负责[补记中断](session.md#异常退出)。

[历史整理](context-history.md#准备发布与应用)改变模型可见的上下文。Frontend 依据时间线投影渲染界面，Agent 在规划模型请求时决定取舍。协议原生状态由 Model 按目标协议选择。

## 当前源码入口

- `src/transcript/journal.rs` 实现封套定义、事务校验、格式检查与文件指纹计算。
- `src/transcript/read.rs` 提供轻量读取接口，按需解析目标记录。
- `src/transcript/model.rs` 定义记录模型、助手单元与全部事件载荷。
- `src/transcript/recorder.rs` 负责日志追加、事务管理、数据规范化与日志写入。
- `src/transcript/transcript_projection.rs` 实现支持分支的运行时投影与会话状态构建。
- `src/transcript/transcript_projection/history.rs` 规范化对话历史与工具调用记录。
- `src/transcript/transcript_projection/session_tree.rs` 生成会话分支历史导航树。
- `src/transcript/session_index.rs` 维护磁盘会话发现索引。
- `src/session/restore.rs` 校验恢复数据包、检查路由可用性并执行记录器切换。
- `src/protocol_frames.rs` 定义可用于状态恢复的协议历史项。
- `src/model_runtime/mod.rs` 声明不透明重放状态与协议兼容性作用域。
