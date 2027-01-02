# Tool

## 单次调用

Tool 管理工具目录，向 Agent 提供名称、说明、参数结构、权限类别和并发能力。内置工具和外部工具遵循同一调用契约。

1. Tool 根据工具名称查找处理器，解析参数，向 Agent 返回操作类别和目标资源。涉及文件路径时，Tool 通过 Workspace 定位资源。
2. Agent 向 [Session 请求授权](permission.md)，根据授权结果[编排批次](agent.md#并发与记录顺序)。
3. Agent 向 Session 报告调用开始事件，收到[提交成功的确认](agent.md#权限与作用域检查)后调用 Tool 执行操作。
4. Tool 按 `ToolCallId` 报告输出、完成、超时或取消。Agent 汇总本次迭代的结果。

## 调用分发与会话操作

Agent 决定批次分组和调用顺序。Tool 通过 `ToolRegistry` 将单次调用交给对应的处理器。文件工具直接操作目标文件，技能和记忆工具通过 Guidance 读写相关内容。`config__validate` 调用 Configuration 的[独立校验接口](configuration.md#模型配置的解析与校验)，只返回校验报告。

Tool 按操作定义接口，Session 提供实现。每个处理器只取得执行本次操作所需的接口。

| 工具 | 处理器请求的操作 | Session 的职责 |
| --- | --- | --- |
| `peer__discover`、`peer__send` | 发现本机的其他主会话，向指定地址发送消息 | Session 维护本机注册信息和通信连接，按地址把消息交给目标实例 |
| `question` | 提交问题并等待答复 | [Interaction](session.md#审批与问答) 管理待处理请求，返回用户答复 |
| `context__search`、`context__expand` | 按会话、分支和游标检索历史或展开原文 | SessionManager 通过[会话查询](session.md#会话查询)取得指定范围的已提交记录和投影 |
| `shell__output`、`shell__wait`、`shell__cancel` | 读取输出、等待或取消后台命令 | [Tasks](session.md#任务归属与等待) 按 `TaskId` 定位任务，管理等待方，通过执行句柄读取输出或请求取消 |
| `agent__explore`、`agent__fixer` 等委派工具 | 提交委派请求 | 父会话登记任务，SessionManager [创建或恢复子会话](subagents.md#新建子代理任务) |
| `agent__jobs`、`agent__status`、`agent__wait`、`agent__cancel` | 查询、等待或取消委派任务 | 按调用方的可见范围和管理权限处理[任务请求](subagents.md#前后台任务与监控) |
| `agent__send` | 向同一棵 Swarm 树中的成员发送消息 | 按[会话标识](subagents.md#消息与累积上下文)投递消息，返回入队结果 |

处理器将答复或操作结果转换为工具结果，交给 Agent 按[批次规则](agent.md#并发与记录顺序)报告。需要独立寻址的任务由 Session 在执行前登记。

## 内置工具目录

系统内置以下工具：

- 基础与交互：`util__echo`、`question`；
- 工作流与辅助工具包括 `workflow__todos`、`context__search`、`context__expand` 和 `config__validate`。
- 技能加载：`skill`、`skill__resource_list`、`skill__resource_read`；
- 子代理委派：`agent__explore`、`agent__fixer`、`agent__oracle`、`agent__designer`、`agent__librarian`、`agent__general`；
- 任务池控制：`agent__jobs`、`agent__status`、`agent__wait`、`agent__cancel`、`agent__send`；
- 文件与代码：`fs__list`、`fs__read`、`fs__write`、`fs__append`、`fs__mkdir`、`edit__apply_patch`、`code__ast_search`、`code__ast_replace_preview`；
- 命令与版本库：`shell__exec`、`shell__output`、`shell__wait`、`shell__cancel`、`search__rg`、`git`；
- 网络通信：`web__fetch`、`web__search`；
- 本机会话：`peer__discover`、`peer__send`；
- 跨会话记忆：`memory__edit`、`memory__read`，仅在启用 `[memory]` 时注册，子代理不可用。

`explorer` 只读探索代码，`fixer` 实现和修复代码。`oracle` 分析根因与风险，`designer` 整理设计与接口，`librarian` 检索资料。`general` 处理限定范围的通用任务，可读取和修改文件。

`reviewer` 和 `historian` 是内部专家，不提供委派工具。任务控制工具只管理已有任务。`context__search` 与 `context__expand` 检索历史记录与事实记录，不恢复旧运行时状态。

`peer__discover` 列出配置目录中登记的其他本机主会话，`peer__send` 通过单次短连接发送文本。两个工具只注册在主会话，子代理不继承。

`ToolRegistry` 按名称统一管理工具处理器，提供 `register`、`try_register` 和 `remove` 操作。受保护的系统检查点与控制指令禁止被动态覆盖。`spec()` 方法将处理器描述转换为面向模型的结构化定义，系统根据当前调用方权限和运行环境动态筛选可见工具。

## 作用域、权限与并发控制

调用作用域分为完全访问（`FullAccess`）与只读探索（`ReadOnlyExplorer`）。只读探索包含内置只读工具，以及服务端在 `tools/list` 中声明 `annotations.readOnlyHint: true` 的 MCP 工具。Session 也依据这项声明确定[审批类别](permission.md#工具安全分类)。执行时先验证调用方作用域，再查找匹配的处理函数。未授权调用返回权限错误，未注册名称返回未知工具错误。

工具权限划分为读取（`Read`）、预览（`Preview`）、写入（`Write`）、系统命令（`Command`）和未知（`Unknown`）五类。处理器默认排他执行（exclusive），声明支持重叠调用的处理器允许并行执行（parallel）。Agent 按授权结果调度批次并汇总执行结果。

Session 的 Authorization 根据工具类别、参数、权限模式、工作区边界和会话授权作出决定。Tool 负责调用作用域和具体资源的一致性。

子代理工具额外受到规范化任务、路径作用域、独占写锁、专家策略和后台支持能力的约束。任务控制工具严格操作已存在的任务池实例，不隐式启动子任务。

## 文件操作与代码补丁

文件工具 `fs__*` 统一操作工作区内的文件与目录，强制执行路径规范化、文件大小限制、行数截断和作用域检查。`fs__write` 与 `fs__append` 在执行前先锁定目标路径；`edit__apply_patch` 预先解析补丁受影响的文件。获得用户授权后，执行引擎在真正修改前重新核验目标路径与文件特征，文件被外部篡改时立即终止。

`code__ast_search` 和 `code__ast_replace_preview` 依赖语法树分析后端。预览工具仅返回代码差异（Diff），不落盘修改文件；实际变更必须通过显式调用补丁工具完成。`git` 提供只读版本库查询，`action` 可选 `status`、`diff`、`log`、`show`、`blame` 和 `branch`，支持限定路径、查看暂存区（staged）和指定提交或分支（ref）；写操作仍需 `shell__exec`。`search__rg` 负责文本检索，支持上下文行、仅列出命中文件和按文件计数三种模式。匹配行受 `max_results` 限制，文件列表与计数返回完整结果，结果过大时折叠到本地文件并返回 `local_path`，可用 `fs__read` 分页读取，或用 `search__rg` 指向该路径继续筛选。

## 网络检索与抓取

`web__fetch` 获取公网 HTTP 或 HTTPS URL 的文本内容，限制重定向次数、响应大小与超时，拒绝私网地址和带凭据的 URL。响应体超过 64 KiB 时折叠为预览和本地副本 `local_path`，可用 `search__rg`、`fs__read` 读取完整内容。

`web__search` 不需要 API Key，使用必应中国（`bing`）、必应国际入口（`bing-global`）和 360 搜索（`so360`）检索公开网页。`engines` 为 `null` 时查询全部引擎，`max_results` 默认 10、上限 30。结果按规范化 URL 去重，被多个引擎同时命中的条目排在前面，逐条返回标题、链接、摘要和来源引擎。单个引擎失败不影响其余引擎，全部引擎失败或没有结果时返回错误。两个工具都不使用系统代理，并在解析域名后拒绝非公网地址。

## 命令执行与超时控制

`shell__exec` 在工作区的当前目录启动子进程，分别捕获标准输出和标准错误。默认超时为 120 秒，`git` 与 `search__rg` 默认 300 秒，调用方可指定的上限为 3600 秒。

对于[由 Session 管理的 Shell 任务](session.md#任务归属与等待)，Tool 提供执行句柄，负责管理子进程、捕获输出和清理资源。Session 的 Tasks 模块按 `TaskId` 查找任务记录，通过记录中的句柄读取输出或请求取消。

支持后台执行的 Shell 可直接在后台启动，也可在前台等待超时后转入后台。转入后台时沿用原进程、执行句柄和 `TaskId`，前台调用返回任务信息。前台等待超时且无法转入后台时，Tool 请求终止进程并报告原因。

| 操作 | 处理方式 |
| --- | --- |
| `shell__output` | 按字节偏移读取后台任务保留的输出。进程退出后仍可读取 |
| `shell__wait` | 等待任务结束。超时或中断只结束本次等待 |
| `shell__cancel` | 请求取消任务。Tool 确认取消后，Session 更新任务状态并通知等待方 |

用户[直接提交的 Shell](session.md#用户-shell) 由 Session 调用 Tool 执行，独立于模型回合。

其他工具由处理器负责超时和资源清理。外部服务收到的操作可能在本地等待结束后继续执行。

## MCP 外部工具扩展

Tool 通过模型上下文协议（MCP）的 `tools/list` 发现工具。各服务可以并发发现。每个服务完成发现后，Session 一并发布服务状态和可用工具。前端按配置顺序展示已完成发现的服务。主会话和子会话各自在下一回合开始时采用更新后的工具目录。

MCP 工具使用独立命名空间 `mcp__<服务名>__<工具名>`。例如，服务 `memory` 提供的 `read` 在工具目录中显示为 `mcp__memory__read`，内置记忆工具仍叫 `memory__read`。调用远端服务时，`tools/call` 使用服务端提供的原名 `read`。

服务名和工具名分别保留 ASCII 字母、数字和下划线，其他字符替换为下划线。连续下划线合并为一个，首尾下划线去除。历史记录保留调用当时的名称。

Tool 为每个主会话实例独立管理 MCP 连接。本地服务使用子进程的标准输入输出，远程服务使用 HTTP。主会话及其各级子会话访问同一服务时复用连接，同一连接上的请求串行执行。

主会话及其各级子会话都空闲后，Session 按[设置变更的顺序](session.md#mcp-服务的启用与停用)通知 Tool 启用或停用服务。启用时，Tool 开始发现该服务的工具。停用时，Tool 从目录移除该服务的工具并清理对应连接。[主会话关闭](session.md#关闭会话)时，Tool 清理该实例的全部连接。

Agent 从[当前会话的工具目录快照](session.md#启动与运行资源)读取可用定义。发起调用的 Session [独立判定每次调用的权限](permission.md#授权与交互)。MCP 工具和内置工具遵循相同的批次编排规则。

## 执行事件与调用结果

Tool 报告操作的执行状态。已执行（`Executed`）表示处理器运行过，调用是否成功还需读取结果。拒绝（`Rejected`）和超时（`TimedOut`）分别记录拒绝原因和超时信息。

调用成功时通过 `ToolResult::ok` 返回成功标识与输出内容；处理失败时返回 `ToolError` 错误详情。工具执行摘要持久化记录工具名称、产生副作用、状态码、拒绝原因和关键参数，供前端展示与后续审计。

子代理委派在前台等待完成时返回非活动标记（`active: false`），后台启动时返回运行中状态与后台标记；任务看板与控制工具直接使用结构化任务对象，不把后台状态伪装成普通工具输出。

## 源码索引

- `src/tool/registry.rs` 注册工具，按作用域提供目录，分发流式调用。
- `src/tool/handler.rs` 定义工具规格、来源、单次调用的处理接口和执行上下文。
- `src/tool/output.rs` 定义输出流和工具结果的构造方法。
- `src/tool/peer.rs` 定义本机会话发现和消息发送接口。
- `src/tool/context_history.rs` 在 SessionManager 返回的历史条目中检索和展开原文。
- `src/tool/classification.rs` 定义工具类别和调用作用域。
- `src/tool/prepare.rs` 解析调用参数，为权限判定和实际执行准备同一组目标资源。
- `src/tool/resource.rs` 根据操作和目标路径生成授权资源。
- `src/tool/writable_leaf.rs` 绑定写入目标，按平台执行文件写入。
- `src/tool/subagent.rs` 生成当前会话可用的委派和任务控制工具定义，解析调用参数。
- `src/tool/delegation.rs` 规范化委派输入，检查操作路径的作用域。
- `src/tool/fs.rs`、`src/tool/apply_patch.rs` 提供文件系统操作与代码补丁处理器。
- `src/tool/command.rs` 执行命令，捕获输出，处理超时和进程清理。
- `src/tool/background.rs` 提供 Shell 执行句柄，保存后台命令的输出窗口。
- `src/tool/workflow.rs`、`src/tool/memory.rs`、`src/tool/config_validate.rs` 实现待办事项、项目记忆与配置校验工具。
- `src/tool/code_analysis.rs`、`src/tool/search.rs` 提供代码语法树分析与文本搜索工具。
- `src/tool/git.rs`、`src/tool/web_fetch.rs`、`src/tool/question.rs` 实现版本控制、网页拉取与交互提问工具。
- `src/session/subagent/pool.rs`、`src/session/runner/subagent_delegate.rs` 管理子代理任务池与控制工具行为。
