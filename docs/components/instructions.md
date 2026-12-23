# 工作区与项目指令

## Workspace

Workspace 提供工作区身份、文件系统访问和执行环境信息。SessionManager 绑定一个 Workspace，Tool 通过会话所属的工作区解析路径、确定工作目录。远程工作区在执行端解析路径和读取资源。

| 概念 | 用途 |
| --- | --- |
| 工作区标识 | 在同一服务内定位工作区 |
| 当前工作目录 | 解析工具调用中的相对路径 |
| 仓库根目录 | 确定当前工作树内的指令和技能搜索范围 |
| 项目标识 | 让同一仓库的多个工作树共享[项目记忆](storage.md#跨会话记忆) |

Workspace 从当前目录向上查找最近的 `.git` 文件或目录，以其所在目录为仓库根目录。位于仓库外时，项目资源的搜索范围限于当前目录。

## Guidance

Guidance 根据工作区范围和项目标识管理指令、技能和跨会话记忆。Session 选择会话资源，Agent 将选中的内容放入[请求计划](request-building.md)。

| 资源 | 提供方式 |
| --- | --- |
| 指令 | 按目录层级加载 `AGENTS.md`，形成有序指令链 |
| [技能](skills.md) | 发现内置、用户级和项目级技能，提供摘要、正文和附属资源 |
| [记忆](context-history.md#跨会话记忆) | 主会话启动或恢复时读取快照，文件修改在下次加载快照时生效 |

Tool 将技能读取和记忆读写请求交给 Guidance。记忆文件按用户或项目共享，会话授权由各自的 Session 管理。

## 指令链发现与加载顺序

1. 加载用户配置目录下的 `~/.config/letcode/AGENTS.md`。
2. 从仓库根目录到当前工作目录，依次读取沿途各级目录中的 `AGENTS.md`。
3. 按加载顺序追加指令，同一文件只加载一次。

用户级指令记录个人偏好，项目级指令记录工程约定。子目录可以补充该目录的构建、验证和审查要求。

## 高权威指令注入契约

Agent 将静态系统指令和动态会话材料分段交给 Model。Model 负责将各分段编码到目标协议对应的字段。

| 服务商协议 | 系统指令载体 |
| --- | --- |
| OpenAI Responses | 顶层 `instructions` 字段 |
| OpenAI Chat Completions | `system` 角色消息 |
| Anthropic Messages | 顶层 `system` 字段 |

静态指令包含用户和项目指令、专家角色设定及专用任务约束。技能卡片、运行环境、时间和待办事项按各自的消息角色编排。

## 当前源码入口

- `src/agent.rs` 实现 `load_instruction_files_from` 与 `load_workspace_instructions` 的路径解析与加载逻辑。
- `src/request_builder/prompt_plan.rs` 将高权威指令与动态素材按等级规划为 Prompt 计划分段。
- `src/model_runtime/projection.rs` 将计划分段映射为语义请求模型中的控制分段。
- `src/model_runtime/adapters.rs` 将控制分段编码为各服务商协议的原生高权威字段（`instructions` 或 `system`）。
- `src/tool/paths.rs` 解析文件工具的工作区路径。
- `src/memory.rs` 识别项目并读写记忆文件。
