# Tool

## 单次调用

Tool 管理工具目录，向 Agent 提供名称、说明、参数结构、权限类别和并发能力。内置工具和外部工具遵循同一调用契约。

1. Tool 解析参数，通过 Workspace 定位目标资源，向 Agent 返回操作类别和资源信息。
2. Agent 向 [Session 请求授权](permission.md)，根据授权结果[编排批次](agent.md#并发与记录顺序)。
3. Tool 执行获准的操作，按 `ToolCallId` 报告输出、完成、超时或取消。Agent 汇总本次迭代的结果。

需要独立寻址的任务由 [Session 的 Tasks 模块](session.md#任务归属与等待)在执行前登记。Tool 通过 Guidance 读取技能和编辑记忆，通过 Workspace 解析文件路径。

## 内置工具目录

系统内置以下工具：

- 基础与交互：`util__echo`、`question`；
- 工作流与辅助：`workflow__todos`、`workflow__auto_continue`、`context__search`、`context__expand`、`config__validate`；
- 技能加载：`skill`、`skill__resource_list`、`skill__resource_read`；
- 子代理委派：`agent__explore`、`agent__fixer`、`agent__oracle`、`agent__designer`、`agent__librarian`、`agent__general`；
- 任务池控制：`agent__jobs`、`agent__status`、`agent__wait`、`agent__cancel`、`agent__send`；
- 文件与代码：`fs__list`、`fs__read`、`fs__write`、`fs__append`、`fs__mkdir`、`edit__apply_patch`、`code__ast_search`、`code__ast_replace_preview`；
- 命令与版本库：`shell__exec`、`shell__output`、`shell__wait`、`shell__cancel`、`search__rg`、`git`；
- 网络通信：`web__fetch`；
- 本机会话：`peer__discover`、`peer__send`；
- 跨会话记忆：`memory__edit`、`memory__read`，仅在启用 `[memory]` 时注册，子代理不可用。

`explorer` 只读探索代码，`fixer` 实现和修复代码。`oracle` 分析根因与风险，`designer` 整理设计与接口，`librarian` 检索资料。`general` 处理限定范围的通用任务，可读取和修改文件。

`reviewer` 和 `historian` 是内部专家，不提供委派工具。任务控制工具只管理已有任务。`context__search` 与 `context__expand` 检索历史记录与事实记录，不恢复旧运行时状态。

`peer__discover` 列出配置目录中登记的其他本机主会话，`peer__send` 通过单次短连接发送文本。两个工具只注册在主会话，子代理不继承。

`ToolRegistry` 按名称统一管理工具处理器，提供 `register`、`try_register` 和 `remove` 操作。受保护的系统检查点与控制指令禁止被动态覆盖。`spec()` 方法将处理器描述转换为面向模型的结构化定义，系统根据当前调用方权限和运行环境动态筛选可见工具。

## 作用域、权限与并发控制

调用作用域分为完全访问（`FullAccess`）与只读探索（`ReadOnlyExplorer`）。只读探索包含内置只读工具，以及服务器在 `tools/list` 中声明 `annotations.readOnlyHint: true` 的 MCP 工具；该声明由服务器自报，letcode 不做校验。执行时先验证调用方作用域，再查找匹配的处理函数。未授权调用返回权限错误，未注册名称返回未知工具错误。

工具权限划分为读取（`Read`）、预览（`Preview`）、写入（`Write`）、系统命令（`Command`）和未知（`Unknown`）五类。处理器默认排他执行（exclusive），声明支持重叠调用的处理器允许并行执行（parallel）。Agent 按授权结果调度批次并汇总执行结果。

Session 的 Authorization 根据工具类别、参数、权限模式、工作区边界和会话授权作出决定。Tool 负责调用作用域和具体资源的一致性。

子代理工具额外受到规范化任务、路径作用域、独占写锁、专家策略和后台支持能力的约束。任务控制工具严格操作已存在的任务池实例，不隐式启动子任务。

## 文件操作与代码补丁

文件工具 `fs__*` 统一操作工作区内的文件与目录，强制执行路径规范化、文件大小限制、行数截断和作用域检查。`fs__write` 与 `fs__append` 在执行前先锁定目标路径；`edit__apply_patch` 预先解析补丁受影响的文件。获得用户授权后，执行引擎在真正修改前重新核验目标路径与文件特征，文件被外部篡改时立即终止。

`code__ast_search` 和 `code__ast_replace_preview` 依赖语法树分析后端。预览工具仅返回代码差异（Diff），不落盘修改文件；实际变更必须通过显式调用补丁工具完成。`git` 提供只读版本库查询，`action` 可选 `status`、`diff`、`log`、`show`、`blame` 和 `branch`，支持限定路径、查看暂存区（staged）和指定提交或分支（ref）；写操作仍需 `shell__exec`。`search__rg` 负责文本检索，支持上下文行、仅列出命中文件和按文件计数三种模式。匹配行受 `max_results` 限制，文件列表与计数返回完整结果，结果过大时折叠到本地文件并返回 `local_path`，可用 `fs__read` 分页读取，或用 `search__rg` 指向该路径继续筛选。`config__validate` 仅解析和检验指定的配置文件，不自动应用变更。

## 命令执行与超时控制

`shell__exec` 在工作区的当前目录启动子进程，分别捕获标准输出和标准错误。默认超时为 120 秒，`git` 与 `search__rg` 默认 300 秒，调用方可指定的上限为 3600 秒。

支持后台执行的 Shell 可直接在后台启动，也可在前台等待超时后转入后台。转入后台时沿用原 `TaskId`，前台调用返回任务信息。缺少后台执行能力或登记失败时，Tool 请求终止超时的前台进程并报告原因。

`shell__wait` 结束等待时，后台命令可以继续运行。`shell__cancel` 请求取消指定任务。用户直接提交的 Shell 由 Session 调用 Tool 执行，独立于模型回合。

其他工具由处理器负责超时和资源清理。外部服务收到的操作可能在本地等待结束后继续执行。

## MCP 外部工具扩展

Session 通知 Tool 启用或停用指定服务。Tool 通过模型上下文协议（MCP）的 `tools/list` 发现工具，按配置顺序合并结果，以 `<server>__<tool>` 注册。各服务可以并发发现，离线状态按服务报告。

本地服务使用子进程的标准输入输出，远程服务使用 HTTP。Tool 为同一服务复用连接，在服务停用或会话关闭时清理连接。Agent 从工具目录读取可用定义。权限判定和批次编排与内置工具一致。

## 执行事件与调用结果

Tool 报告操作的执行状态。已执行（`Executed`）表示处理器运行过，调用是否成功还需读取结果。拒绝（`Rejected`）和超时（`TimedOut`）分别记录拒绝原因和超时信息。

调用成功时通过 `ToolResult::ok` 返回成功标识与输出内容；处理失败时返回 `ToolError` 错误详情。工具执行摘要持久化记录工具名称、产生副作用、状态码、拒绝原因和关键参数，供前端展示与后续审计。

子代理委派在前台等待完成时返回非活动标记（`active: false`），后台启动时返回运行中状态与后台标记；任务看板与控制工具直接使用结构化任务对象，不把后台状态伪装成普通工具输出。

## 源码索引

- `src/tool/registry.rs`：实现工具注册表、作用域管理、规格定义与流式调用。
- `src/tool/delegation.rs`：定义专家委派模式、参数规范化与路径检查。
- `src/tool/fs.rs`、`src/tool/apply_patch.rs`：提供文件系统操作与代码补丁处理器。
- `src/tool/command.rs`：负责系统命令执行、输出流式捕获、超时监控与进程清理。
- `src/tool/workflow.rs`、`src/tool/memory.rs`、`src/tool/config_validate.rs`：实现待办事项、项目记忆与配置校验工具。
- `src/tool/code_analysis.rs`、`src/tool/search.rs`：提供代码语法树分析与文本搜索工具。
- `src/tool/git.rs`、`src/tool/web_fetch.rs`、`src/tool/question.rs`：实现版本控制、网页拉取与交互提问工具。
- `src/subagent/pool.rs`、`src/session/subagent_delegate.rs`：管理子代理任务池与控制工具行为。
