# 工作区与项目指令

## Workspace

用户打开的目录经规范化后，既是工作区根目录，也是工具的工作目录。终端默认使用启动目录。远程工作区在执行端解析路径和读取资源。

### 目录与标识

| 概念 | 用途 |
| --- | --- |
| 工作区标识 | 在同一服务内定位工作区 |
| 工作区根目录 | 解析相对路径、启动 Shell 命令，判定文件工具的目标是否位于工作区内 |
| 仓库根目录 | 确定当前工作树内[项目指令](#指令链发现与加载顺序)和[技能](skills.md#发现机制与加载优先级)的搜索范围 |
| 项目标识 | 确定哪些工作区共享[项目记忆](storage.md#跨会话记忆) |

Workspace 从工作区根目录向上查找最近的 `.git` 文件或目录，以其所在目录为仓库根目录。项目标识取 Git 公共目录（git common dir）的规范化路径。

例如，分别打开仓库中的 `project/backend/` 和 `project/frontend/` 会得到两个工作区。在 `backend/` 工作区，Guidance 依次加载 `project/AGENTS.md` 和 `project/backend/AGENTS.md`。文件工具访问 `../frontend/` 时，Session 按[工作区外访问](permission.md#授权与交互)判定权限。

这两个工作区共享项目记忆。为同一仓库另建 Git 工作树（worktree）并打开后，新工作区也共享这份记忆，指令和技能则从各自的工作树加载。

在 Git 仓库外，Workspace 使用工作区根目录作为项目标识。Guidance 只在该目录内查找项目指令和项目技能。

### 工作区初始化

程序入口打开 Workspace，按工作区范围加载 Guidance，并用 Workspace 和[会话存储目录](storage.md#磁盘目录拓扑)创建 [SessionManager](session.md#会话与实例)。多个工作区可以共用同一存储目录。

同一工作区的会话共享 Guidance 提供的[技能目录](skills.md#发现机制与加载优先级)。[启动主会话](session.md#启动与运行资源)时，Session 根据配置快照和工作区资源准备工具目录。文件工具以工作区根目录解析相对路径。Shell 和本地 MCP 服务从该目录启动。各主会话分别管理 [MCP 连接](tools.md#mcp-外部工具扩展)。

## Guidance

Guidance 按资源类型提供结构化数据。Session 选择当前会话使用的材料，Agent 据此[构建提示词](request-building.md#运行时可见性与-prompt-规划)。

| 模块 | 提供的数据 | 加载时机 |
| --- | --- | --- |
| 指令（Instructions） | 按加载顺序排列的指令正文和来源路径 | 主会话每个回合开始时加载。子会话按[本次执行的启动方式](#指令链发现与加载顺序)取得快照 |
| [技能](skills.md#技能加载与作用范围)（Skills） | 可用技能的名称、用途、来源路径、正文和附属资源，以及[加载失败的文件路径和原因](skills.md#单个技能加载失败) | 工作区初始化时加载目录和正文。附属资源按需读取 |
| [记忆](context-history.md#跨会话记忆)（Memory） | 可用的记忆内容、字符上限和各文件的读取错误 | 主会话创建或恢复时分别读取用户级和项目级记忆。文件修改在下次加载快照时生效 |

用户手动选择技能时，Session 从 Guidance 取得正文，随用户消息写入历史。模型调用 `skill` 时，Tool 从 Guidance 取得正文，组装工具结果。Tool 也通过 Guidance 读取附属资源和读写记忆。

## 制定项目指令

在 TUI、交互式 CLI、Web 或 ACP 中单独输入 `/init`，与 Agent 讨论项目的长期要求和工作规范。可以跳过问题，也可以直接给出要求。Agent 会在新建时展示完整草稿，修改时展示差异。访谈提示词要求 Agent 等你确认后再写入工作区根目录的 `AGENTS.md`。文件操作沿用当前会话的权限设置。

接入端把 `/init` 和 Agent 提供的访谈提示词作为同一条用户消息提交。时间线显示命令，模型请求和历史回放使用提交时保存的提示词。

## 指令链发现与加载顺序

1. 加载用户配置目录下的 `~/.config/letcode/AGENTS.md`。
2. 从仓库根目录到当前工作目录，依次读取沿途各级目录中的 `AGENTS.md`。
3. 按加载顺序将每份指令的路径和正文保存到快照中。同一文件只加载一次。

若某一级没有 `AGENTS.md`，Guidance 继续查找下一级。若文件因权限、编码或 I/O 错误无法读取，Guidance 返回文件路径和失败原因。Session [将当前回合标记为失败](session.md#错误处理)，保留会话。主会话在下一回合开始时重新加载指令。

主会话持有本回合的指令快照。Agent 在同一回合的所有迭代中使用这份快照，包括断流后的恢复迭代。回合期间新增、修改或删除的指令文件在主会话的下一回合生效。

父会话[委派任务](subagents.md#新建子代理任务)时，将当前回合的指令快照交给子会话。子会话在本次任务结束前沿用这份快照。子会话继续委派时，后代沿用同一份快照。

[消息或后台委派结果唤醒 Swarm 成员](subagents.md#消息与累积上下文)时，Guidance 重新加载用户级和成员所在工作区的 `AGENTS.md`。成员在本次执行期间使用这份新快照。

用户级指令记录个人偏好，项目级指令记录工程约定。子目录可以补充该目录的构建、验证和审查要求。

## 高权威指令注入契约

Agent 为指令正文标注来源，确定消息角色和分段顺序，再将[语义输入](request-building.md#语义输入与协议绑定)交给 Model。Model 按服务商协议编码各分段。

| 服务商协议 | 系统指令载体 |
| --- | --- |
| OpenAI Responses | 顶层 `instructions` 字段 |
| OpenAI Chat Completions | `system` 角色消息 |
| Anthropic Messages | 顶层 `system` 字段 |

静态指令包含用户和项目指令、专家角色设定及专用任务约束。技能卡片、运行环境、时间和待办事项按各自的消息角色编排。

## 当前源码入口

- `src/workspace/paths.rs` 提供工作区根目录、仓库根目录和项目标识。
- `src/guidance/instructions.rs` 按目录顺序读取指令并按规范路径去重。
- `src/agent/instructions.rs` 根据指令快照生成带来源标记的前言。
- `src/agent/request_builder/prompt_plan.rs` 将高权威指令与动态素材按等级规划为 Prompt 计划分段。
- `src/agent/model_request.rs` 将计划分段映射为语义请求模型中的控制分段。
- `src/model/adapters.rs` 将控制分段编码为各服务商协议的原生高权威字段（`instructions` 或 `system`）。
- `src/tool/paths.rs` 解析文件工具的工作区路径。
- `src/guidance/memory.rs` 根据项目标识读写记忆文件。
