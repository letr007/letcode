# 存储拓扑与数据持久化

各组件按数据归属管理存储。事件溯源和运行状态的边界见[状态模型](../architecture.md#状态模型)。

## 数据归属与存储

| 数据 | 负责组件 | 保存与恢复 |
| --- | --- | --- |
| 会话日志、[会话发现索引](#会话发现索引)和归档 | EventStore | 索引可从日志重建。主会话、子会话及关联产物一起归档和恢复 |
| 会话业务状态和公共视图 | Projection | 根据已提交事件重建，Session 持有当前结果 |
| 输入队列、会话授权、回复通道和任务句柄 | Session | 生命周期限于当前会话实例 |
| 用户附件 | EventStore | 随用户消息保存。Agent 根据模型能力和预算规划本次请求 |
| 折叠的工具输出 | Tool | 先保存完整产物，再返回摘要和引用。EventStore 记录引用 |
| 用户和项目记忆 | [Guidance](instructions.md#guidance) | 按用户或项目标识管理独立的记忆文件 |
| 脱敏映射 | Session | 按会话保存占位符与原值的对应关系 |
| 配置文件 | Configuration | 保存经校验的配置。运行中的组件按各自的生效规则更新 |
| 观测指标和[历史用量索引](observability.md#历史用量索引) | Observability | 查询时根据已提交事件更新索引。仅保存在内存中的采样数据随进程退出而丢失 |

Session 按内容生成时的设置处理脱敏。切换设置只影响后续生成的内容。Agent 按历史记录中的内容规划请求。工具执行和本地展示需要还原占位符时，使用所属会话的脱敏映射。

## 磁盘目录拓扑

系统涉及的本地磁盘存储路径分布如下：

```text
~/.config/letcode/                     # 用户全局配置目录
├── letcode.toml                       # 主配置文件
├── AGENTS.md                          # 全局行为指令
├── MEMORY.md                          # 用户级记忆
├── web_push.json                      # VAPID 密钥对与 Web Push 订阅（Unix 权限 0600）
├── skills/                            # 用户全局技能目录
└── memory/                            # 项目级记忆
    └── <project_identity_sha256>/
        ├── MEMORY.md                  # 项目记忆内容
        └── workspace                  # 项目标识路径

{sessions_dir}/                        # 会话数据存储目录（默认配置同级 sessions/）
├── <session_id>.jsonl                 # 主会话日志（append-only，schema v2）
├── <session_id>.jsonl.lock            # 主会话跨进程独占写锁
├── sessions-index.json                # 会话快速发现索引（基于 mtime 派生）
├── usage-stats-index.json             # 历史用量索引，查询时更新
├── maps/                              # 会话脱敏映射
│   └── <session_id>.json
├── artifacts/                         # 会话保留的工具产物
│   └── <session_id>/
│       └── <content_sha256>           # 基于内容哈希寻址的完整文本
└── children/                          # 子代理会话存储目录
    ├── <child_session_id>.jsonl       # 子代理会话日志
    └── <child_session_id>.jsonl.lock  # 子代理写锁

{logs_dir}/                            # 系统运行日志目录
└── combined.log                       # 诊断与跟踪日志文件
```

## 在线实例登记

主会话在配置目录的 `peers/<instance-id>.json` 中登记当前会话地址、通信端点、工作目录和标题。每个实例独立更新自己的文件，正常退出时删除。异常退出可能留下登记，发现工具按需读取，发送时连接对应端点。

登记属于运行时信息。Unix socket 位于独立的短临时目录，Windows 使用本机命名管道。消息待处理队列保存在进程内，已消费消息进入会话日志。通信行为见[跨实例消息](session.md#跨实例消息)。

## 会话日志与独占写锁

EventStore 以写入模式打开会话日志时，持有该日志的独占文件锁。主会话和子会话各有自己的日志与写锁。会话关闭时释放写锁。日志格式、部分写入和事务边界见[提交规则](transcript.md#事务与落盘机制)。

## 大体积产物折叠转存

为了防止单次工具的大输出膨胀主日志，系统内置了大文本折叠保存机制：

1. 当工具输出超过安全阈值时，系统计算输出正文的 SHA-256 哈希值；
2. 完整输出正文被单独写入 `{sessions_dir}/artifacts/<session_id>/<hash>`；
3. 日志记录中仅保留输出摘要与产物文件的绝对路径；
4. 模型在后续回合中，可按需调用 `fs__read` 或 `search__rg` 读取该文件。

该机制兼顾了主日志的精简与原始事实的完整性。

## 会话发现索引

为了在启动或切换会话时快速呈现会话列表，系统在会话目录下维护 `sessions-index.json`：

- **增量扫描**：索引记录每个会话文件的最后修改时间（mtime）与文件大小（size）。系统在列举会话时比对元数据，仅对发生变动的 JSONL 执行增量重解析；
- **派生缓存属性**：该文件属于辅助派生索引。索引文件缺失或损坏时，系统会自动重新扫描目录并重建索引，不影响会话日志本身的完整性。

## 跨会话记忆

用户级记忆保存在 `~/.config/letcode/MEMORY.md`。项目级记忆保存在 `~/.config/letcode/memory/<哈希>/MEMORY.md`，同目录的 `workspace` 文件记录对应的项目路径。

哈希取自项目标识的规范化路径。在 git 仓库内，项目标识是 git common dir，同一仓库的所有 worktree 与子目录共用一份记忆。不在 git 仓库内时，项目标识是启动目录。仓库移动位置后哈希改变，原记忆不再被读取。

Guidance 按记忆文件加跨进程独占写锁。多个会话或进程通过 [`memory__edit`](context-history.md#跨会话记忆) 修改同一文件时，后续写入等待前一次编辑结束。写锁覆盖读取最新内容、应用编辑、检查字符上限和替换文件的全过程。

写锁只协调遵循同一加锁约定的写入方。外部编辑器直接保存文件时，双方的修改仍可能相互覆盖。

## 闲置归档与维护

启用 `[global.session_archive]` 后，后台维护任务按 `older_than_days` 选择闲置会话。EventStore 将主会话、关联子会话及保留的工具产物一起归档。SessionManager 恢复会话时，由 EventStore 还原对应日志和产物。会话退出或替换后清理空会话文件及伴生锁。

## 源码索引

- `src/event_store/writer.rs` 追加日志、提交事务并管理跨进程写锁。
- `src/event_store/journal.rs` 读取日志并校验封套版本、记录序号和事务结构。
- `src/event_store/session_index.rs` 维护 `sessions-index.json` 磁盘缓存与增量扫描。
- `src/tool/fold_artifact.rs` 计算工具输出的内容哈希，将折叠后的完整输出转存到文件。
- `src/guidance/memory.rs` 管理用户级和项目级记忆文件。`src/tool/memory.rs` 提供记忆读写工具。
- `src/event_store/archive.rs` 负责闲置会话的归档、恢复和删除。
