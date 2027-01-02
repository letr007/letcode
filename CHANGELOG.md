# Changelog

本文件记录项目的重要变更。

格式参考 [Keep a Changelog](https://keepachangelog.com/en/1.1.0/)，
版本号遵循 [Semantic Versioning](https://semver.org/)。

## [Unreleased]

### Added

- 新增内置工具 `web__search`：不需要 API Key，聚合必应中国、必应国际入口和 360 搜索的公开结果，按规范化 URL 去重并按跨引擎命中排序，单引擎失败自动降级，供非 ChatGPT 路由的模型联网检索。

## [1.4.0] - 2026-12-30

### Added

- Web 支持在 Markdown 中预览工作区图片，点击可放大。

### Changed

- 在 TUI 和 Web 的 `/display result` 模式下，手动中断后保留已生成的回答，收起执行过程。
- 在 Web 的 `/display result` 模式下，其他会话和代理发来的消息随回合一起折叠。
- Web 默认预览前 120 行代码差异，可展开查看全部。

### Fixed

- 修复 Web 加载图片后停止自动滚动的问题。
- 修复 Web 侧栏出现多余空白会话的问题。
- 修复 Web 输出速率不准、切换会话后仍显示旧速率的问题。

## [1.3.0] - 2026-12-30

### Added

- TUI 和 Web 显示回合耗时，包含等待审批和用户回答的时间。在 Web 中点击时钟可查看起止时间和累计等待时长。
- 在 TUI 和 Web 的 `/display result` 模式下，点击最终回答上方的耗时行，可展开或收起本轮的思考过程和工具调用。
- TUI 和 Web 显示工具调用和子代理任务的耗时。并行工具组从第一个工具开始计时，到最后一个工具结束为止。

### Changed

- Web 统一了会话列表、输入区和设置页的布局。手机上会根据可用高度调整输入框和菜单，方便在软键盘弹出后发送消息或停止任务。
- Web 的文件读取详情默认显示文件内容，可切换查看参数和原始输出。窄屏下先显示文件名，展开后可查看完整路径。
- Web 的工具卡和审批面板按文件展示代码差异和增删行数，可开启或关闭自动换行。

### Fixed

- 修复 Web 设置页的开关在提交或排队时上下跳动的问题。

## [1.2.0] - 2026-12-28

### Added

- 主任务运行时，可在 TUI 输入 `/btw 问题` 或 `/side 问题` 打开临时旁路会话。旁路继承打开时的主会话上下文，关闭后丢弃旁路对话。
- 按 `Ctrl+X w` 可打开或关闭旁路会话。默认左右分屏，在主题文件中设置 `skin = "stacked"` 可改为上下分屏。拖动分隔线可调整窗格大小。
- 在支持 Kitty 或 Sixel 图形协议的终端中，TUI 可预览图片附件和助手用 Markdown 引用的工作区图片。
- TUI 的 `/display compact` 支持点击工具组标题展开或收起整组调用，也可单独展开某次调用的输出。
- `gpt-6.3-astra` 的 Responses 路由支持持续推理，适用于 API 和 ChatGPT 账号。在 TUI 输入 `/persistent` 开启，再次输入恢复原来的推理强度。

### Fixed

- TUI 的 `/display result` 在显示最终回答时，会一并收起会话间和代理间的中间消息。
- 在 Windows ConPTY 下，可用 `Ctrl+Enter`、`Alt+Enter` 或 `Ctrl+J` 换行。
- MCP 客户端收到匹配的 SSE 响应后立即返回，避免因等待连接关闭而超时。
- 修复 SSE 流开头的 UTF-8 BOM 或换行符跨数据块时，模型响应解析出错的问题。

## [1.1.0] - 2026-12-27

### Added

- TUI 和 Web 支持登录 ChatGPT 账号并导入模型。登录后，模型可使用 OpenAI 联网搜索。
- 在 TUI 和 Web 的 `/agents` 中可让专家跟随主代理模型。开启后，新建的专家会话都使用根会话当前的模型，已有会话保持原模型。
- TUI 新增 Folio 手记主题，输入 `/theme folio` 即可切换。点击左栏标题可在任务摘要和会话详情之间切换。
- TUI 侧栏开合时平滑过渡。拖动分隔线可调整宽度，松手后自动保存。拖到边缘可收起，从边缘拖回可展开，双击分隔线恢复默认宽度。

### Changed

- TUI 和 Web 的 `/display result` 在运行时展开文件差异，合并显示会话间的通信调用。回合成功后只显示本轮最后一条回答，失败、中断或没有回答时保留精简进度。
- TUI 的 `/config` 支持分组浏览和添加服务商。按 `Ctrl+D` 预览配置差异，按 `Ctrl+S` 保存。
- TUI 主题可用 `skin` 和 `palette` 分别指定布局和配色。新安装只随附 Folio 和 Tidy 两个主题文件，升级保留本地主题。
- 模型请求失败时，界面会用当前语言说明原因并给出处理建议。

### Fixed

- 修复使用 ChatGPT 账号时，同一会话的多次请求难以复用提示缓存的问题。
- TUI 在工具执行期间保留上次报告的缓存命中率，零命中时显示 `0.00%`。
- 修复 TUI 空闲时切换推理强度导致输入框跳动的问题。
- 修复窄终端下复杂 Mermaid 流程图退化为纯文本的问题。
- 写入会话记录时，仍可及时取消后台 Shell 任务。

## [1.0.0] - 2026-12-26

### Breaking

- 调用 Web API 发送消息、修改设置或中断回合时，需指定 `session_id`，并在 URL 中添加查询参数 `instance_id`。
- MCP 工具名新增 `mcp__` 前缀。请更新配置和指令中的引用，例如将 `docs__search` 改为 `mcp__docs__search`。
- 移除模型控制的自动继续功能。
- 移除 Langfuse 追踪导出。

### Added

- TUI 新增 Tidy 主题，输入 `/theme tidy` 即可切换。自定义主题可调整消息卡片、输入框布局和动画。
- Web 端可以关闭会话并保留历史。断线重连后可继续查看回复、工具输出和待处理的审批。
- 编辑器可通过同一条 ACP 连接并行运行多个会话。
- `[fake.codex]` 新增 `app_version`，可指定 Codex 桌面端的应用版本。

### Changed

- TUI 和 Web 按会话保留草稿。从历史树选择用户消息时，输入框会恢复原文、附件和所选技能。
- 切换模型时，会话会恢复该模型上次使用的思考深度和快速模式。
- 项目指令的修改从下一回合生效。
- 回合中切换 `/redact` 时，脱敏设置在本回合结束后生效。
- 主会话和子会话都空闲后，MCP 服务的启停设置才会生效。未声明只读的 MCP 工具在默认权限模式下需要审批。
- Swarm 成员回复后，后台委派结果仍可唤醒该成员，可能产生额外的模型请求。

### Fixed

- 配置文件被其他编辑器修改后，TUI 和 Web 会提示保存冲突并保留草稿。
- 修复中断回合时丢失已完成工具结果的问题。
- 修复请求重试或断流时漏计 Token 用量的问题。
- 修复手动整理历史失败或中断后仍显示成功的问题。

## [0.38.0] - 2026-12-21

### Added

- TUI 和 Web 端新增 `/status` 用量统计，包含每日热力图、柱状图，以及模型和工具排行。服务端同时提供 `GET /v1/usage`。
- Web 端权限审批卡片显示改动预览和申请理由。
- Web 端提问面板停靠在输入框上方，排队中的提示可以召回编辑。
- Web 端新增上传进度、手动重连和堆叠通知，Mermaid 图表可以放大查看。
- Web 端设置和专家弹窗关闭前会确认未保存的改动。

### Changed

- 许可协议改为 MIT + NO CLAUDE License（MITNC-1.0）。
- 调整自动压缩的触发和应用时机，优先采用服务商回报的输入用量。
- 更新请求伪装中 Codex 和 Claude Code 的客户端版本。
- Web 端权限审批卡片改为停靠在输入框上方的紧凑面板。
- 减小发布版二进制体积，降低 TUI 空闲轮询和流式渲染开销。

### Fixed

- 修复压缩前 token 估算偏差的问题。
- 修复 Web 端通知被弹窗遮挡、停止按钮消失、展开内容显示不全的问题。
- 修复 Web 端流式输出时丢失展开状态和滚动位置的问题。

## [0.37.0] - 2026-12-17

### Added

- Web 端在没有配置文件时显示首次运行设置页，填写服务地址、API Key 和模型后写入默认配置。
- Web 端连接远程实例后可列出该客户端的工作区，并按客户端启动、重启、停用或从远端移除工作区。
- Web 端在打开工作区对话框内直接选择目标客户端。
- TUI 转录支持单独折叠或展开每个推理块。
- 上下文占用按内置工具与 MCP 工具分别显示 token 用量，覆盖 TUI 侧边栏和 Web 状态行。
- Historian 新增 `agents.historian.fallback_to_main`，压缩失败时可用当前主代理模型重试一次，默认关闭。

### Changed

- 项目记忆改为 agent 维护的 `MEMORY.md`，用户级与项目级文件在会话开始时注入主代理提示。新增 `[memory]` 配置表。
- Historian 在大窗口下分批执行后台压缩，直到历史降到 20%。
- Web 端按客户端管理远程工作区，连接列表与相关文案随之调整。

### Removed

- 移除 SQLite 项目记忆和 `memory__recall` 工具，旧记忆库不再读取。

### Fixed

- 修复 TUI 转录中推理文本被截断、标识符丢失的问题。
- 修复 Web 端会话重新同步后助手回复重复显示的问题。
- 修复子代理正常完成时仍弹出提示的问题。
- 修复 Windows 下工作区路径显示带 verbatim 前缀的问题。
- 修复 Historian 自动压缩在时间线上产生多余条目的问题。

## [0.36.0] - 2026-12-15

### Added

- Web 端和本地 supervisor 支持连接远程 `letcode serve` / `letcode web` 工作区，可探测远端工作区列表、打开远端目录并本地断开或重连。
- Web 端提供商设置支持从上游 `/models` 接口拉取并导入模型列表。
- Web 端设置页支持编辑蜂群模式下的 `subagents` 并发与时限、`[global.retry]`、默认权限模式，以及专家代理的推理强度与 reviewer `backend`。
- Web 端和 TUI 新增“仅结果（`result`）”展示等级，运行中以单行实时替换显示当前概要或工具，开始输出正文与结束后隐藏过程内容。
- CLI 新增 `--fake` 启动参数，支持在新建 TUI、CLI、单次提问与 ACP 会话时直接指定请求伪装模式。

### Changed

- Web 端将思考过程与工具卡片显示等级合并为四档“过程显示”（`仅结果`、`精简`、`标准`、`完整`），并提供 `/display` 快捷命令。
- Web 端时间线为命令、Git、目录、多媒体读取、AST 搜索与替换预览、网页抓取、任务、询问、技能、配置校验、记忆、历史、会话发现、子代理与 MCP 等工具补充结构化参数和输出渲染。
- 精简系统提示词。子代理说明只在能委派时注入，专家模式与蜂群模式各用一套。
- 蜂群模式下子代理结果以一行标识加回复原文交给模型，不再要求结构化报告。
- 子代理读取不受委派范围限制，只读任务不加路径锁，可与写入任务并发。
- 只读子代理可使用声明 `readOnlyHint` 的 MCP 工具。
- 重新划分六个专家角色的职责：explorer 查本地事实，librarian 查外部事实，oracle 下判断，designer 出方案（含界面交互），fixer 按给定做法改动，general 独立完成指派任务。两种子代理模式共用同一套角色提示词。

### Removed

- 移除模型能力 `capabilities.structured_output`。配置中仍写有该字段时无法加载，需要删除。
- 移除按模型名注入的 Astra 和 DeepSeek 工作指引。
- 委派工具移除 `objective`、`success_criteria`、`allowed_paths`、`forbidden_paths` 参数，只保留 `task` 和 `owned_paths` 等。

### Fixed

- 修复蜂群模式下子代理中断影响非活跃分支及重复取消时状态不一致的问题。
- 修复 Web 端目录选择器、工作区切换器与模型筛选列表的展开和高度过渡动效。

## [0.35.0] - 2026-12-13

### Added

- TUI 支持通过粘贴或拖拽附加 PDF 和文本文件。
- 新增 `input_pdf` 模型能力，`fs__read` 支持读取 PDF。
- Web 支持上传文本文件。
- TUI 和 Web 输入框新增删除、撤销和重做快捷键。
- `anthropic_thinking.display` 新增 `updates` 选项。
- Web 设置页支持编辑高级配置。

### Changed

- Web 重新设计工作区切换和目录选择，移除设置页的 `letcode.toml` 源码编辑。
- 加快会话打开和恢复。
- 会话文件的附件字段改名为 `attachments`，旧版无法读取新版会话中的附件。

### Fixed

- 修复输出上限自动收缩时提示缓存失效的问题。
- 修复支持图像的模型无法通过 `fs__read` 读取图片的问题。
- 不再显示空的思考块。
- 修复 Web 无法删除唯一活动会话、子会话状态停留在运行中、输入框草稿在会话间混用等问题。

## [0.34.0] - 2026-12-08

### Added

- Web 任务托盘支持单独停止后台 Shell 和子代理任务。
- 新会话先显示从首条消息提取的临时标题，Web 端在正式标题就绪后以动画更新。

### Changed

- Swarm 子代理默认不限时。需要设限时，可在委派参数、专家模板或 `subagents.run_timeout_secs` 中指定。
- 项目记忆改为只读。`memory__recall` 仍可查询已保存的记忆。

### Fixed

- 生成标题期间，会话仍可继续写入。
- Web 时间线按顺序显示 Shell 卡片，子会话沿用主会话的显示设置。
- Web 高级配置编辑数组时，会预填实际元素。
- 修复 Shell 取消请求的错误归属校验。查询 Shell 历史和子会话消息时校验归属。
- SVG 附件改为下载，避免浏览器在 Web 同源页面中执行附件脚本。
- 修复 AST 搜索与替换预览将文件路径误识别为命令行选项的问题。
- 子代理委派工作区外路径时，按当前权限模式审批，并在审批提示中显示相关路径。
- Swarm 接管使用父会话的当前权限模式，消息唤醒使用根会话的当前权限模式。
- Windows 上 `HOME` 未设置或为空时，用 `USERPROFILE` 查找默认配置和用户级技能。

## [0.33.1] - 2026-12-07

### Changed

- `letcode web` 和 `letcode serve` 启动输出支持中英文本地化，仅在非回环地址或外部可达的 `public_url` 下显示配对二维码。
- Web 端为深色主题切换和侧边栏会话列表增加过渡动效，紧凑模式下的思考过程改为单行显示，消息编辑和重发改为在原气泡内完成。

### Fixed

- 修复切换模型时上下文用量清零或闪烁 0% 的问题，改为按目标模型窗口重新估算并同步到 TUI、Web 和 ACP。
- 修复 TUI 输出速率计算偏差，改为按单次模型请求耗时统计并设置最小统计窗口。
- 修复 Web 端新建会话未继承当前模型、推理档位、权限和 MCP 设置的问题。
- 修复 Web 端事件流恢复时重载历史、排队消息误入时间线，以及会话忙碌时仍可切换 MCP 开关的问题。
- 修复 Web 端缺少 Clipboard API 时无法复制文本，以及内联模式下无法展开工具卡片的问题。
- 修复脱敏处理在匹配与已有占位符重叠时处理异常、密码规则包含外层引号，以及 REPL 脱敏状态显示相反的问题。
- 修复 MCP 工具结果丢失 `structuredContent` 字段，以及 SSE 响应头 `Content-Type` 大小写敏感的问题。
- 修复 Langfuse 追踪未将超时工具 span 标记为错误的问题。

## [0.33.0] - 2026-12-07

### Added

- TUI、REPL 和 Web 输入框支持以 `!` 前缀直接执行本地 shell 命令，输出自动进入后续对话上下文。
- 新增 `letcode config update-models` 命令和内置官方模型元数据快照，支持离线解析模型上下文容量、最大输出 token、默认推理强度和能力字段。
- README 改为默认简体中文，并新增 9 种语言版本。

### Changed

- 配置文件升级为 `config_version = 1`（**不兼容变更**）。顶层需声明 `config_version = 1`，服务商支持简写 `base_url`、`api_key`、`api_key_env` 和 `model`，默认协议为 `completions`。能力与生成参数按模型覆盖、服务商设置、官方元数据和内置默认值的顺序解析，`max_output_tokens` 和 `reasoning_effort` 支持设为 `omit`。
- 协议变体改为按实际发送的模型 ID 自动推断，输入预算与输出容量分开计算。服务档位改由模型能力驱动，`/fast` 保留为会话内快捷切换。
- 改版 Web 设置页的提供商与模型管理界面，新增全提供商搜索、生效配置与来源表、下拉选择器、能力三态分段控件与说明，以及视图切换与列表重排的连续过渡动效。

### Fixed

- 修复 Anthropic 协议适配问题，支持完整内置工具目录，在 `max_tokens` 截断工具调用时进入长度终止，接受重复 `message_delta` 并跳过未知流事件，未配置推理强度时省略 `effort`，预算思考缺少 `max_output_tokens` 时显式报错，并重放空文本思考块。
- 修复 Google 协议适配中结构化输出 schema 字段过时，以及尾随 `thoughtSignature` 覆写思考文本、后续无签名推理块丢失 `replay` 的问题。
- 修复 OpenAI Responses 协议重放推理项时缺失必需 `summary` 字段的问题。
- 修复配额不足和 404 错误仍持续重试的问题，遇到此类错误立即停止重试。
- 修复 `git blame` 携带无效 `--no-color` 参数报错，以及工具输出按 UTF-8 字符边界截断越界的问题。
- 修复配置解析忽略推理强度覆盖和模型采样能力，以及 Web 界面无法关闭继承推理档位的问题。

## [0.32.0] - 2026-12-05

### Added

- 新增 npm 分发，支持 `npm install -g @letr/letcode` 和 `npx @letr/letcode`。安装包通过 `@letr/letcode-<platform>-<arch>` 可选依赖获取对应平台二进制，发版流程随 tag 通过 OIDC 自动发布。
- Web/PWA 新增多工作区管理和服务端目录选择器，支持在界面中增删、启动和切换多个项目工作区，各工作区独立维护会话与事件流。
- Web/PWA 支持编辑历史用户消息、重试回复和从指定节点继续对话，配置界面新增 `model_override` 和 `anthropic` 协议切换。
- CLI 新增 `--help`（`-h`）用法说明。
- 新增 `shell__wait` 工具，支持显式等待后台 shell 任务完成并引导模型避免轮询。

### Changed

- `fs__list` 改为按目录优先排序后分页返回（默认每页 200 条，上限 1000 条），并输出总条目数和下一页偏移量。
- 模型请求新增 300 秒读超时，避免服务端返回响应头后长时间无数据时回合一直挂起。

### Fixed

- 修复 `search__rg` 将 `-` 开头的模式或 glob 误解析为 ripgrep 参数的安全问题。
- 修复 `shell__exec` 流式读取时跨块多字节 UTF-8 字符出现乱码的问题。
- 修复 OpenAI Responses 协议在 HTTPS 下 WebSocket 握手失败，以及缓存键边界、拒绝回复与重放处理异常。
- 修复 OpenAI Chat Completions 协议在非流式请求中发送流式参数、掩盖 200 SSE 错误帧与截断工具调用，以及空工具调用 ID 触发中断的问题。
- 修复 Anthropic 协议适配未将缓存 token 计入用量、工具结果合并破坏前缀缓存、空文本块、`strict=false` 字段和 HTTP 错误解码问题。
- 修复 Google 协议适配中基础 URL 含 `/v1beta` 时路径重复、`thoughtSignature` 丢失、工具结果合并破坏前缀缓存、工具调用 ID 冲突和 HTTP 错误解码问题。
- 修复 `historian` 压缩失败一次后永久缩小后续读取消息上限的问题。
- 修复 Web 端历史跳转后时间线未刷新，以及菜单折叠时工作区切换入口丢失的问题。

## [0.31.0] - 2026-12-03

### Added

- 新增 `letcode serve` 与 `letcode web` 命令及 `[server]` 配置表，提供 HTTP / SSE 远程服务与内嵌 SolidJS Web/PWA 前端（支持 `--bind`、`--token`、`--public-url`、`--open` 参数与环境变量覆盖）。
- Web/PWA 界面适配桌面与移动端，支持多会话并发切换、流式 Markdown / KaTeX / Mermaid / Diff 渲染、多模态附件上传、历史树导航、撤销重做、子代理与后台任务视图，以及常用斜杠命令。
- Web 端支持 60 秒一次性扫码配对、父子代理权限与提问审批托管、在线编辑提供商 / 模型 / 专家路由 / MCP 配置，以及 VAPID Web Push 离线通知。
- 新增 `google` 协议适配器，直接对接 Gemini `generateContent` 接口，支持 `/v1beta/models` 路径、`systemInstruction`、`functionDeclarations`、`thinkingLevel` 与 `thoughtSignature` 重放。
- 新增 `[fake.antigravity]` 传输剖面，在 `google` 路线上伪装 Antigravity 客户端的 `User-Agent` 与 `X-Goog-Api-Client`。
- 交互式 REPL CLI 新增 `/lang`（`/language`）、`/rename`、`/undo`、`/redo`、`/fake`、`/tools`、`/agents`、`/mcp`、`/skill`、`/config`、`/redact` 与 `/child list` 命令，并支持中英文界面本地化（与 TUI 共用语言偏好）。

### Changed

- 交互式 REPL CLI 改为行内渲染回合状态、工具调用进度与 token 统计，支持回合中按 `Ctrl+C` 中断执行，并在非终端标准输出下自动关闭颜色与动画。
- 预编译发布包内置构建好的 Web/PWA 静态资源，解压后可直接运行 `letcode web`。

## [0.30.0] - 2026-11-26

### Added

- 新增本地敏感信息脱敏，用本地模型和规则将密钥与个人信息替换为占位符，在回复、工具执行和本地显示时还原。
- 新增 `global.redact` 配置（默认开启）与 `/redact` 命令，控制脱敏开关。
- `/fast` 新增 `fast` 与 `ultrafast` 档位选择器，支持在弹窗中切换或关闭快速模式。

### Changed

- 模型能力配置 `capabilities.priority_service` 更名为 `capabilities.service_tier`，旧字段保留为兼容别名。
- 历史事实改由历史归档统一管理，上下文用量合并计入消息统计，侧栏移除对应分类与左侧装饰线。旧会话日志仍可正常加载。
- 本地化常见错误、重试状态和 MCP 提示文案，补充排查提示并延长提示条显示时间。

### Fixed

- 修复中断执行时后台子代理未能立即终止并结算。
- 修复流式恢复后思考内容的显示顺序错乱。
- 修复提问卡片截断回答内容，以及 diff 卡片文本排版错乱。
- 修复切换会话或并发会话时，后台 shell 完成通知归属错乱。

## [0.29.1] - 2026-11-20

### Fixed

- 修复部分 OpenAI 兼容网关的流式响应差异导致回合中断。响应 id 或工具调用 id 变化、流结束后附加事件均不再判为致命错误。
- 修复 responses 与 anthropic 协议解码异常直接终止回合，改为按配置重试或恢复。
- 修复输出达到长度上限时回合失败，现在保留已生成内容并提示继续。
- 修复回合进行中执行 `/rename` 需等待回合结束。
- 修复后台任务在任务面板的终态结算与残留条目。
- 修复历史归档包含已取消工具调用时校验断言失败。

## [0.29.0] - 2026-11-13

### Added

- 新增 `/rename [title]` 重命名当前会话。
- `/config` 编辑器改为分页展示，只显示适用字段。

### Changed

- MCP 服务配置改为 `local` 与 `remote` 子表。
- 审批审查后端改由 `[agents.reviewer] backend` 选择。
- 生成参数改由协议与模型能力推导，结构化输出移至 `capabilities.structured_output`。
- 仿真客户端剖面同步到 Claude Code 2.1.322 与 Codex 0.167.2。

### Fixed

- 修复恢复会话时报 `orphan tool output` 的问题。
- 修复 diff 长行被截断。
- 修复输入法预编辑随流式输出跳动。
- 修复后台 shell 完成后任务列表残留条目。
- 修复被取消的后台子代理未在任务面板结算。

## [0.28.0] - 2026-11-04

### Added

- `shell__exec` 新增 `background` 参数，超时的命令转入后台继续运行，完成时自动回到会话。
- 新增 `shell__output` 与 `shell__cancel`，读取后台输出与终止后台任务。
- 侧栏新增任务区，列出运行中的后台命令与子代理。
- `shell__exec` 与委派工具新增 `title`，面板与卡片显示标题。

### Changed

- `shell__cancel` 归为只读工具，非安全模式下不再请求审批。
- 切换或结束会话时清理该会话的后台任务。

### Fixed

- 修复后台任务完成事件在子代理中丢弃，以及取消后仍注入报告并开启空回合。
- 修复后台任务终态重复注入与已读结果再次注入。
- 修复 `fs__read` 未校验图片内容与扩展名类型一致。

## [0.27.0] - 2026-10-30

### Added

- `search__rg` 新增 `context` 与 `mode` 参数，可选上下文行与 matches/files/count 三种结果形式。
- `git` 工具新增 `show`、`blame`、`branch` 以及按 ref 查询。

### Changed

- 只读 Git 工具合并为单个 `git` 工具，用 `action` 参数区分查询类型。
- `context__search` 与 `context__expand` 归为只读工具，不再请求审批。
- footer 的上下文占用与输出速率改为带图标显示。

### Fixed

- 修复 MCP 连接在协议协商前发送版本头导致的握手失败。
- 修复错误提前到达时回合状态不一致的问题。

## [0.26.3] - 2026-10-24

### Fixed

- 修复 Anthropic 协议模型在多轮对话中后续请求失败的问题。

## [0.26.2] - 2026-10-24

### Fixed

- 修复 Anthropic 协议模型携带内置工具时请求失败的问题。
- 修复只引用 skill 未输入文字时请求失败的问题。

## [0.26.1] - 2026-10-23

### Changed

- 长会话的转录与上下文刷新改为增量处理，滚动、恢复和持续输出更省开销。
- 流式响应解析改为单次扫描，长回复的 CPU 占用更低。
- 终端背景探测超时从 150ms 缩短到 50ms，启动等待更短。

### Fixed

- 修复 Windows 上无法编译的问题。

## [0.26.0] - 2026-10-21

### Added

- 新增 `[global] submit_while_running` 配置，可选 `insert` 和 `queue`，控制活动回合中新输入的处理方式。

### Changed

- 活动回合中的新输入默认在下一个工具批次结束后开启新回合。

## [0.25.0] - 2026-10-20

### Added

- 新增本机运行中 letcode 主会话发现与文本通信，支持会话间发送消息和回复。

### Fixed

- 修复项目记忆检索中的标点分词和奖励词覆盖问题。
- 修复 TUI 空闲提交消息时短暂显示排队标识的问题。

## [0.24.1] - 2026-10-18

### Changed

- 内置 `customize-letcode` skill 补齐 `[subagents]` 配置说明，补充 swarm 字段、快照生效与会话恢复规则。
- 中英文帮助手册修正 `expert` 与 `swarm` 模式的说明差异，明确委派限制与消息唤醒续跑行为。

### Fixed

- 配置 schema 明确限制 `max_concurrent` 与 `max_descendants` 互斥，禁止同时填写。

## [0.24.0] - 2026-10-17

### Added

- 新增可选的 `swarm` 子代理模式，支持成员继续委派、查询整树名册，以及向同树会话发送消息。默认仍为 `expert`。
- 新增 `[subagents]` 配置，可设置递归深度、子代理并发上限、待处理消息数、正文字节数与单次 run 默认超时。运行结束后释放并发名额，恢复会话保留原树配置。

### Fixed

- 委派工具显示各专家可用的完整模型路由，模型无需读取配置即可填写 `provider/model`。
- 委派路径范围支持尚不存在的文件或目录，可直接分配新文件的编辑任务。
- WebSocket 连接改由常驻任务驱动，工具执行期间也处理连接和 Ping/Pong。
- MCP 服务端启动失败时的错误信息只保留程序名，不再回显命令参数。

## [0.23.0] - 2026-10-15

### Added

- 子代理卡片展开时显示调用方设置的委派参数，包含目标、成功标准、负责路径、允许路径、禁止路径、模型及接管子会话。
- Mermaid 渲染支持含环图表的分层排版，自环与自调用消息直接在节点旁绘制，不再回退为文本源码。
- Mermaid 流程图节点 ID 支持非 ASCII 字符。

### Changed

- 输入行以 `@` 开头的文本作为普通提示词处理，专家委派统一由 `agent__*` 工具接管。

### Fixed

- 自动审查异常、凭据缺失或未完成裁决时不再由系统代行拒绝，当前回合以错误结束，并收口未完成的工具调用以保持会话可用。
- MCP 服务端在工具发现时建立长驻会话，跨工具调用保持连接与服务端状态，初始化握手仅在首次建立时执行。
- 自定义主题 ID 规范化不再重写 `tokyo-night`，正常加载同名主题文件。
- 主题不可用时的回退提示跟随界面语言显示。
- 修复了一个愚蠢的缓存失效问题。

## [0.22.0] - 2026-10-12

### Added

- `letcode config schema` 可生成配置 schema，由 `letcode config schema check` 校验。
- `/resume` 会话选择器支持删除会话及其子会话。
- 主题文件新增 `light` 字段声明浅色系。

### Changed

- historian 只接受 `<episode>` 标签块，不再兼容逐行 JSON 输出。
- 配置编辑器为省略字段预填运行时默认值，不再使用 schema 枚举的首项。
- 捆绑主题更新为 `tokyonight-night`、`tokyonight-storm`、`tokyonight-moon`、`tokyonight-day`、`catppuccin-latte`、`catppuccin-frappe`、`catppuccin-macchiato`、`catppuccin-mocha`、`github-dark`、`github-light`、`gruvbox-light`、`matrix` 和 `anthropic`。
- 主题 id 仅允许小写字母、数字、短横线和下划线，旧别名 `tokyo-night` 与 `tokyo_night` 规范化为 `tokyonight-night`。
- 主题选择器只显示主题名称，内置 `dark` 显示为 `Letcode Dark`。

### Fixed

- 配置编辑器保存时若配置文件已被外部修改，提示该修改已被覆盖。
- git 分支查询超时后不再永久冻结分支显示。
- 回合内的后台任务完成不再吞掉“更改已排队”提示。

## [0.21.0] - 2026-10-10

### Added

- shell 卡片标题在命令运行期间显示进度动画，命令结束后还原。

### Changed

- 未指定 `protocol` 的 provider 默认使用 completions 协议，`capabilities.tools` 默认开启。
- 回合进行中修改专家模型白名单时，专家列表与模型选择器立即显示待生效范围。
- 引擎提示消息跟随界面语言显示。

### Fixed

- 未指定 `context_window` 时回退值由 8K 提高到 256K，修复首个请求因输入预算不足而失败的问题。
- 排队更改的提示每个回合只出现一次。

## [0.20.1] - 2026-10-09

### Changed

- 右侧面板显示下限提高为 126 列终端宽度，宽度不足时手动打开仍隐藏。

### Fixed

- 修复主回合结束后，新输入仍因后台任务排队、终端标题持续旋转的问题。
- 修复后台任务完成后自动续跑、等待模型响应期间无法中断的问题。

## [0.20.0] - 2026-10-08

### Added

- `/help` 和 `/?` 打开内置中英文帮助手册，支持章节目录、翻页、鼠标滚动和窄屏浏览。
- `Ctrl+Backspace` 撤回队尾尚未派发的消息，保留输入草稿和当前执行。

### Changed

- `general` 专家支持限定范围的文件修改。
- 子代理最终报告由宿主直接解析，不再额外调用模型改写。

### Fixed

- 配置编辑器关闭未保存草稿时提供保存、丢弃或继续编辑选项。修复粘贴、字段搜索和无效数字输入的交互问题。
- 修复文件修改卡片展开后仍截断 diff 的问题，点击可查看完整内容。
- 修复子代理自动关闭 Fast Mode 时影响主会话设置的问题，子代理与主会话独立维护开关状态。
- 修复配置保存期间重载误报文件不存在的问题，读取会等待写入完成。
- 修复 Windows 文件替换失败时恢复文件被清理的问题，错误信息会列出恢复路径。

## [0.19.0] - 2026-10-06

### Added

- 新增 `/config` 交互式配置编辑器，以表树结构浏览、编辑并保存 `letcode.toml`。
- 启动时若配置文件解析失败，TUI 模式提供原地调用 `$EDITOR` 修复选项，修复后重新加载，避免直接退出。
- 支持在侧边栏点击会话 ID 进行复制。
- 子代理卡片输出支持流式动态打字追加。
- 新增思考显示等级，支持在三行视窗内滚动浏览。
- 新增配置 schema `letcode.schema.json`，编辑器据此为 `letcode.toml` 提供补全与结构校验。
- 新增 `[agents.<expert>].reasoning_effort`，专家可按与主模型不同的思考深度运行。
- 流式回答的尾部文字淡入显示。
- 发布产物覆盖全部受支持平台（含 Linux 与 Windows 的 ARM 目标），更新器按平台下载对应二进制。

### Changed

- 重构 transcript 滚动条并优化大输出流式 Markdown 渲染性能。
- 实时流式输出速率以折线小图展示在速率数值旁。
- `/resume` 默认只列出当前工作区的会话，`←/→` 切换到按项目分组的全部工作区。
- fake 的 Claude Code 剖面对齐 2.1.285 客户端，更新版本、beta 列表与请求路径。

### Fixed

- 新增 `Alt+V` 剪贴板粘贴快捷键，终端占用 `Ctrl+V`、`Ctrl+Shift+V` 与 `Shift+Insert` 时仍可粘贴图片。
- 粘贴从文件管理器复制的图片文件时，图片作为附件加入草稿。
- 修复中断会话时直到引擎停稳后才反馈状态的问题，改为在收到中断请求时立即更新。
- 修复引擎断连时直接退出的问题，改为提示并保留会话。
- 修复中断或超时的子代理运行不宣告结束、TUI 停在运行中且无法退出的问题。
- 修复压缩被取消时清空用量数字的问题，保留最后一次已知值。
- 修复引擎忙时后台完成延迟上报、工具卡片一直显示运行中的问题。
- 修复网关在 chunked 响应收尾前断开时，已完成的流被判为失败的问题。
- 修复 Anthropic 空 thinking 块被重放、该回合之后每个请求都失败的问题。
- 修复 fake 模式下 historian 与子代理请求缺少客户端伪装、被网关拒绝并反复重试的问题。
- 修复进入子代理视图后只显示增量、不显示在途文本的问题。
- 修复子代理卡片状态与标签未本地化的问题。
- 崩溃时把 panic 位置与内容写入配置目录。

## [0.18.0] - 2026-09-28

### Added

- 首次启动时若配置文件不存在，进入 TUI 或恢复会话会先运行配置向导，收集 base URL、API Key 与模型并写入 `letcode.toml`。
- `[fake.claude]` 新增，声明 Claude Code 剖面的客户端版本、依赖包版本、超时与能力标记。
- `[fake.identity]` 新增 `account_uuid`，声明 Claude Code 剖面上报的账号；省略时由安装 ID 派生。

### Breaking

- 移除 `/children` 与 `/parent`，子代理视图导航统一到 `/child`；`/child` 不带参数时在子代理视图与原视图之间切换，此前等同 `first`。
- `[fake]` 配置段按剖面拆分，`[fake.client]` 与 `[fake.environment]` 合并为 `[fake.codex]`，`[fake.extra]` 移入 `[fake.codex.extra]`。包含旧键的配置会被拒绝。

### Changed

- `/fake anthropic` 改为伪装 Claude Code，发送 `claude-cli/<version> (external, cli)` User-Agent、`x-app`、`anthropic-beta` 等 Claude Code 标头，并在请求体写入 2.x 形态的 `metadata.user_id`。
- Codex 与 Claude Code 剖面不再共用客户端特征，各自读取自己的参数与标头。

### Fixed

- 修复后台项目记忆在证据不足时把仍然有效的记忆判为过时而覆盖的问题，并让巩固计时在真正执行一轮之后才开始。
- 修复中文记录在项目记忆相关度打分中被低估的问题，打分改为纳入中文双字词。

## [0.17.0] - 2026-09-24

### Added

- 新增 `wireframe` 主题，采用透明卡片与矩形边框风格。
- Jev 审批后端支持在 `[providers.<name>.endpoints.jev]`（或别名 `[endpoints.reviewer]`）下配置自定义端点路径（缺省为 `/v1/systemone`），自动处理基础 URL 规范化。

### Fixed

- 修复后台项目记忆提取在未推进的记录节点上连续失败时无休止重试的问题，增加递增延迟退避并在连续失败 8 次后暂停，待会话产生新记录后再恢复。
- 识别 `server_is_overloaded` 为可重试错误；GPT 模型遇到该错误时改为按配置的固定初始间隔重试，避免指数退避导致等待过久。

## [0.16.1] - 2026-09-22

### Fixed

- 修复等待子代理时收到另一个后台子代理的完成通知后，本回合可能中断、会话随后无法恢复的问题。

## [0.16.0] - 2026-09-22

### Added

- 新增 `plain` 与 `glass` 主题。
- 主题文件的颜色字段新增 `"default"`，将该槽位交给终端，作背景时等同 SGR 49，作前景时等同 SGR 39。

### Changed

- 模型 API 默认请求改为携带 letcode 自己的 User-Agent（`letcode (<os> <arch>; <version>)`）。
- 主题选择器、伪装模式、思考显示、工具显示与推理强度的说明文字接入翻译。

### Fixed

- 修复后台子代理完成后主代理没有继续工作的问题。
- 修复中断一个正在跑的回合后，会话可能因工具调用批次未闭合而无法继续的问题。

## [0.15.0] - 2026-09-19

### Added

- 新增实验性 Jev 审批后端，`[agents.reviewer]` 指向带 `reviewer = "jev"` 标记的 provider 时，`auto` 模式改由 Typesafe Jev 判定，端点、凭据和模型都取自该 provider。
- Jev 的每次判定记录在 reviewer 子会话里，可像 chat 审查专家一样在 TUI 中查看请求与决策。
- 后台 Historian 新增项目记忆巩固，同一事实的重复项合并为一条。

### Breaking

- 旧版本 letcode 打开已升级的项目记忆库会启动失败，回退前需恢复记忆库备份。

### Changed

- `auto` 模式下审查专家的判定从放行/拒绝两档扩展为直接执行、交回请求方补充说明、或拒绝执行三档。
- 交回请求方的调用会在补充说明后重新判定，仍不明确才弹出与 `default` 模式相同的人工审批；同一调用在一个会话内只有一轮补充机会。
- 升级到用户的人工审批需要交互式前端，one-shot 等无交互入口无法回答。
- 所有命令都会进入审批，只读/低风险前缀不再直接放行。
- 人工审批提示支持左右方向键在选项间切换高亮、Enter 确认；待审批时终端标题以 `!` 提醒，与提问的 `?` 一致。
- `memory__recall` 返回项新增 `recall_count`、`last_recalled_at` 与 `curated_at_ms`。

### Fixed

- 修复项目记忆检索几乎召不回无空格中文长句的问题。

### Removed

- 移除只读/低风险命令白名单及其命令风险分类。

## [0.14.0] - 2026-09-14

### Added

- 新增 DeepSeek 工作指引策略，按模型名自动识别。
- 新增会话归档：超过 `[global.session_archive] older_than_days`（默认 7 天）未活动的会话族会在后台压缩移出磁盘，会话列表照常显示，恢复时自动还原。
- 新建会话继承当前会话的模型路由、专家路由、推理强度与请求兼容模式。
- `/agents` 专家列表逐项列出已选中的模型路由，选中项在被清除前替代配置默认。
- 专家委派未指定模型时默认使用该专家已选中允许路由中的第一条。

### Changed

- 终端窄于 84 列时不再渲染会话面板，加宽后恢复。
- 移除一处历史遗留的关键词启发式实现。

### Fixed

- 修复窄终端下会话面板透出底层文字、区域内点击和拖拽仍命中底层 transcript 的问题。
- 修复 Markdown 表格单元格超宽被截断、CJK 列被挤压后渲染为空的问题。

## [0.13.0] - 2026-09-13

### Breaking

- 移除 `capabilities.prompt_cache`；`[cache] enabled = true` 成为 prompt cache 的唯一开关，配置中的该能力行需删除。

### Fixed

- 修复未启用并行工具调用的路由仍发送 `parallel_tool_calls`，导致 Completions 路由的带工具回合在预检阶段全部失败的问题。
- 修复 Anthropic 路由配置 `reasoning_effort` / `reasoning_efforts` 却未声明 `anthropic_thinking` 时每个回合都在预检阶段失败的问题；加载配置时现在会拒绝该组合。
- 修复无法表达 reasoning effort 的路由仍列出可选档位，选中后该路由后续回合全部在预检阶段失败的问题。

## [0.12.0] - 2026-09-12

### Added

- 新增 `[fake]` 配置段，为请求兼容模式声明可变信息。
- 新增增量三层历史与内置 Historian 后台整理。
- 新增 `context__search` 和 `context__expand`。
- 新增按模型配置的异步工具，仅适用于 Astra 策略搭配 Responses 协议。
- 新增按路由声明的结构化输出。

### Breaking

- 移除 Anchored Bootstrap 实验及其 `[experiments.anchored_bootstrap]` 配置段与 `/anchored` 命令。

### Changed

- 请求兼容模式在 Codex profile 下把运行时上下文改为 `<environment_context>` user 块。
- 请求兼容模式在 Responses WebSocket 路径上附带 `OpenAI-Beta: responses_websockets=2026-02-06`。
- 项目记忆改为按工作区路径隔离的独立记忆库。
- 历史回放校验复用已发布前缀的投影状态，仅在分支路径变化时重建。
- 子代理运行状态改为只反映宿主事实。
- 请求兼容模式的选择改为记录在会话中，恢复会话时还原。
- TUI 常规偏好改为加锁的原子写入。

### Fixed

- 修复不支持图片输入的模型通过 `fs__read` 读取图片，或接收用户粘贴图片后，在后续请求/会话恢复时因 `unsupported_request_field` 失败的问题；图片会被拒绝或转换为文本占位信息。
- 修复回合或子代理运行中按 Ctrl+C 会直接退出会话并取消正在运行子代理的问题：运行中 Ctrl+C 现在与 Esc 一致，先提示确认中断，仅在空闲时直接退出。
- 修复上下文压缩后模型看不到当前 todo 列表与 auto-continue 状态的问题。
- 修复历史树投影遇到已应用的历史记录时崩溃的问题。
- 修复流式工具调用被截断时仅剩推理内容的部分回复会写入历史的问题。
- 修复声明 `json_schema` 结构化输出的路由上项目记忆抽取套用 Historian 发布 schema 的问题。
- 修复 Historian 整理结果不符合发布契约时在同一历史前缀上反复自动重发、在上下文压力压缩中长时间等待后整轮失败、以及上游以 `context_too_large` 拒绝时无法收敛的问题。
- 修复 Historian 整理失败时不留记录的问题。
- 修复 Historian 后台整理在子会话视图中不显示输出的问题。
- 修复手动 `/compact` 期间无法切换到子代理视图的问题。

## [0.11.0] - 2026-09-05

### Added

- TUI 的 Mermaid 渲染新增饼图、Git 图、用户旅程图和象限图。

### Breaking

- WebSocket 开关从 `[providers.<name>.transport]` 移至 `[providers.<name>.models.<model>.transport]`，可按模型独立启用；旧位置的 `websocket` 字段不再接受，已配置的用户需迁移。默认仍为 HTTP/SSE，WebSocket 仅用于 Responses 普通 Agent 回合。

### Changed

- 增强 Mermaid 复杂图表展示，支持流程图双向边与回环、时序图并行块与激活标记，并改进嵌套状态图、ER 图和甘特图的布局。
- `/tools` 紧凑模式保留子代理委派及控制操作的独立卡片，不再将它们合并进普通工具调用组。

### Fixed

- 修复父会话与子代理视图中思考状态换行变化时，行数缓存与实际内容不一致导致的程序异常退出。
- 修复 Responses、Anthropic 与 Chat Completions 之间切换时，历史 reasoning 转换后留下空 assistant 消息的问题；保留无明文的原生 replay 数据，并同步维护请求来源映射和缓存断点，不改写原始历史。
- 修复 Responses WebSocket 重连后的上下文续接，并让可重试的握手连接错误遵循已配置的重试策略，保留脱敏后的底层错误详情。
- 上下文压缩的摘要流失败后可按重试配置重新生成；重试前清除上次预览，避免混入失败尝试的内容，最终失败时保留原历史。
- Codex 请求兼容模式保留已配置的 reasoning effort 与 summary，避免思考摘要设置丢失。
- 手动压缩和专家委派在成功派发后正确显示运行状态，派发失败时不会残留忙碌状态。
- Windows TUI 解析终端发送的 bracketed-paste 边界，将大段文本作为一次粘贴处理，保留中文、emoji 和空行；CRLF／CR 统一为 LF，避免粘贴中的换行触发发送。
- 补齐应用收到的 Ctrl-Shift-V 和 Shift-Insert 剪贴板快捷键，支持在主输入框读取文字与图片；图片转换失败时保留草稿并显示错误，不再退出 TUI。
- Transcript 写锁在释放时显式解锁，避免 Unix 子进程继承的文件描述符导致会话关闭后短暂无法重新打开。

## [0.10.0] - 2026-09-04

### Added

- Responses 路由支持通过 `[providers.<name>.transport]` 启用普通 Agent 回合的 WebSocket transport；标题、摘要、上下文压缩等 one-shot 调用仍使用 HTTP/SSE。
- 会话恢复支持 transcript schema v1，并从 journal 记录重建当前会话状态。
- 新增 Agent、请求构建、会话、子代理、工具和 transcript 等核心组件的技术文档。

### Breaking

- Provider 与 model 配置改用结构化的 `auth`、`endpoints`、`transport`、`capabilities`、`generation`、`cache` 和 `protocol_settings`；`default_model` 必须显式引用已配置模型，省略的能力标志默认关闭，旧版 `api_key`、`base_url`、`supports_*` 等扁平字段不再接受。

### Changed

- Thoughts Level 1 将连续 thinking 的耗时累计到下一次 tool call 或 assistant 输出，并在最新标题替换时使用短暂的从左到右逐字过渡。
- `/tool-output` 更名为 `/tools`（旧命令保留为隐藏兼容别名），提供 Level 1 固定英文标题与最新调用分行展示、累计工具调用数，以及 Level 2 逐项详细显示，并持久化用户选择。
- Provider 适配层重构为统一、类型化的 `ModelRuntime` 与 `ProtocolBinding`；Responses、Completions 和 Anthropic 的 wire request、缓存、流式解码、终止校验、重试及 one-shot 执行由各协议 adapter 与公共 runtime 协作处理。
- 精简模型、主题、语言、侧栏等常规设置成功后的 TUI 状态提示，保留错误、排队和需要用户处理的状态。
- Windows shell 命令优先使用 PowerShell 7（`pwsh.exe`），不可用时依次回退到 Windows PowerShell（`powershell.exe`）和 `cmd.exe`；选定结果在进程内缓存，缓存目标消失时重新探测。

### Fixed

- TODO 在会话后续回合、回合中断和错误后保持可见，仅重置对应的自动续跑状态。
- 新建或恢复其他会话前会取消并等待当前子代理结束，避免旧会话结果进入新会话；仍在运行的当前会话不会被重复恢复。
- 上下文压缩会按摘要请求的实际 token 预算选择可安全压缩的历史前缀，避免摘要请求超限或退休未进入摘要的历史。
- Provider 请求失败时在 TUI、CLI 和 transcript 中保留经过凭据脱敏的响应详情，便于定位状态码之外的具体错误。
- Responses 请求使用与消息角色匹配的文本块，并正确序列化纯文本与图片工具结果。
- Responses reasoning summary 按 `summary_index` 分隔并逐项更新 Thoughts Level 1，避免多个阶段标题直接拼接。
- Responses WebSocket 请求被关闭码 `1009` 拒绝时保留诊断信息，并在已启用重试时将当前回合后续尝试切换到 HTTP/SSE。
- 主代理和子代理在模型重试等待期间持续显示实时倒计时，并在重试开始时立即清除通知。
- 首次打开子代理视图时加载完整 snapshot history，不再被此前收到的局部实时事件覆盖。
- 父会话与子代理视图切换时先提交待渲染输出，避免导航过程中遗漏子代理结果。
- Transcript writer 持有跨进程排他锁并在锁内重新校验序列，避免并发恢复或子会话修复造成重复写入和序号冲突。
- 配置热重载保持主会话 route catalog 与专家路由扩展隔离，避免专家模型影响当前主模型的解析。

## [0.9.0] - 2026-08-28

### Added

- 新增 Anthropic Messages 原生协议，支持流式文本与 thinking、工具调用、缓存用量统计，以及 API Key/Bearer 鉴权和模型级 beta header 配置。
- 新增 `/fake [auto|codex|anthropic|off]` 请求兼容模式；可按当前协议自动选择客户端请求特征，并持久化会话外的选择。
- Footer 新增实时输出速度显示，按当前父会话或子会话视图展示每秒输出 token 数。

### Changed

- OpenAI Responses 的静态规则改用原生 `instructions` 字段，Anthropic 使用顶层 `system`，避免将高权威指令降级为普通对话消息。
- 重试配置支持固定间隔或指数退避，并允许 provider 覆盖重试次数与等待策略；配置热重载同步更新当前运行时策略。
- 长上下文连续工具调用复用已验证的请求前缀和协议帧，减少重复构建、序列化与 transcript 扫描开销。

### Fixed

- Footer 输出速度在流式响应结束后保留最终值，并通过时间窗口平滑短时波动。
- Footer 缓存命中率在下一次请求预估用量到达时保持上一次服务商结果，直到收到新的实际缓存数据后再更新。

## [0.8.0] - 2026-08-25

### Added

- 子代理池支持同角色并发执行，并按声明的只读范围和 `fixer` 写入范围协调路径锁；互不重叠的任务可并行，路径冲突会立即返回明确错误。
- 新增 `agent__jobs`、`agent__status`、`agent__wait` 和 `agent__cancel` 控制工具，可通过稳定的 `run_id` 查询、等待或取消单个后台子代理任务。

### Changed

- 模型未显式配置 `parallel_tool_calls` 时默认允许并行工具调用；本地仅并发执行连续且明确声明安全的工具，审批、独占工具与 MCP 调用仍作为顺序屏障，显式设为 `false` 可恢复串行执行。
- `agent__wait` 会在当前时间线位置创建前台等待卡片并实时展示子代理动作，同时保留原后台委派卡片作为历史记录，不再额外显示普通等待工具卡。
- 长 transcript 的逻辑滚动位置改用不受终端坐标范围限制的行偏移；右侧会话面板引起的宽度重排与真实内容追加分开处理，手动历史位置保持稳定。

### Fixed

- 后台子代理在父回合活跃期间完成时按原顺序延后处理，不再临时覆盖用户选择的权限模式。
- 超长 transcript 在渲染行数较大时仍可完整滚动；打开右侧会话面板后不会因换行增多而提前触顶。
- transcript 宽度变化时清除已失效的渲染行选择锚点，避免点击、复制或高亮映射到重排前的位置。
- 前台启动的子代理在实时状态更新中不再误显示 `background`；后台历史卡与 `agent__wait` 前台等待卡在完成、失败、取消、中断和会话恢复后保持各自正确状态，延迟到达的事件不会改写已结束状态。
- Windows 的 `fs__write` 与 `fs__append` 使用可写文件句柄绑定授权目标，正确覆盖和追加现有文件，并拒绝授权后的路径替换、抢先创建及符号链接或重解析点目标。

## [0.7.0] - 2026-08-23

### Added

- 子代理工具新增 `background` 运行模式；只读专家可在后台继续执行，父会话立即获得运行回执，并在结果返回后自动衔接当前任务。

### Changed

- 推理强度作为会话设置按完整模型路由持久化，恢复会话、切换模型和重载配置后保持对应选择。
- 左下角状态指示跟随当前可见视图：父会话视图显示父会话状态，子代理视图显示对应子代理的运行、等待授权、完成或错误状态。

### Fixed

- 后台子代理使用会话级事件通道，父回合结束后 reasoning、工具调用和输出仍会实时更新子代理视图，并在完成时更新父级工具卡。
- 后台结果通过内部 continuation 合并回父会话，不再生成空白用户消息。
- 中断父回合时不再误取消仍在运行的后台子代理；关闭会话时仍会统一结算活动任务。

## [0.6.1] - 2026-08-22

### Added

- 会话面板新增上下文组成明细和 MCP 服务器列表，逐项展示发现、在线工具数、离线、禁用与更新状态。
- Windows 测试加入持续集成矩阵，覆盖平台专用文件写入、补丁和路径安全行为。

### Changed

- 会话面板在上下文分支与用量无法同行显示时自动换行，TODO 长文本按面板宽度完整折行，不再以省略号截断。
- 会话面板的上下文、MCP 与 TODO 区块支持点击三角箭头折叠或展开；上下文节点名称与占用明细分层展示，上下文用量以每次请求完成后的服务商返回为准。
- 会话面板内容超出可见高度时支持面板区域鼠标滚轮独立滚动；上下文明细与 MCP 列表之间保留空行。
- Windows 的 shell 命令使用 `cmd.exe` 原生命令行语义；shell 与本地 MCP 共用跨平台进程树生命周期管理。

### Fixed

- `/resume` 兼容开发期间写入的旧版 prompt composition 记录结构，避免单个旧会话导致会话列表解析失败。
- 恢复会话时立即从目标快照重建上下文组成，无需等到发送下一条消息才显示明细。
- 会话面板的上下文占用只统计实际输入上下文，不再将当前响应输出显示为独立分类；上下文组成条使用八分之一格和前景/背景双色边界，提高小分类的显示精度。
- Windows 的 `fs__write`、`fs__append` 和 `edit__apply_patch` 可正常写入，并通过目录/文件句柄约束授权后的目标变化。
- Windows 命令与本地 MCP 在取消、超时或关闭时终止完整进程树，正常结束时保留有意启动的后台进程。
- Windows 配置和会话索引支持文件锁与替换已有目标，配置更新会拒绝覆盖读取后已被替换的文件实例。

## [0.6.0] - 2026-08-21

### Added

- TUI 启动后在后台检查稳定版更新；发现新版本时通过现有 info toast 提示运行 `letcode update`，网络失败不影响启动。
- TUI 新增可选会话面板，可通过 `/panel` 或 `Ctrl-X B` 切换，展示会话、模型、权限、上下文和完整工作流 TODO 状态；宽屏使用分栏，窄屏使用覆盖布局。
- 长文本粘贴在 composer 中折叠为行数 token，提交、排队和历史恢复仍保留完整原文。
- `Ctrl-X` 前缀新增模型、权限、推理、思考、专家、上下文、MCP、skill 和帮助等常用本地命令快捷键。

### Changed

- `Ctrl-X` 前缀等待时间延长到约 3 秒，同时保留原有面板切换和子会话方向键导航。
- 流式 TUI 更新按帧限制处理量和耗时，降低高频事件下的输入与渲染阻塞。
- 自更新命令改用结构化终端流程，精确匹配平台资产，并在替换二进制前校验 GitHub Release 提供的 SHA-256 digest。
- 工作流 TODO 与自动续跑状态并入 `RuntimeSnapshot` 单一运行时权威，由 branch/leaf 对应的 transcript 事件投影恢复；移除从已压缩工具历史反推 TODO 的双状态同步路径。

### Fixed

- 子代理运行状态使用当前 TUI 语言渲染，并在 `/lang` 切换后刷新 transcript 缓存，不再固定显示系统语言。
- 上下文再次压缩时完整保留已有执行检查点，不再固定截断为前 8,000 字符，避免跨多次压缩丢失后部的下一步与关键上下文。
- 修复工作流工具调用被压缩退休后，后续压缩可能清空结构化 TODO，并错误重置当前回合验证计数的问题。

## [0.5.2] - 2026-08-20

### Fixed

- 修复一次 `edit__apply_patch` 修改多个文件时，TUI 将所有变更连续渲染在同一张 diff 卡片中的问题；现在每个文件独立显示，同一文件的多项修改保持原始顺序。

## [0.5.1] - 2026-08-20

### Added

- 新增 `--version`、`update check` 和交互式 `update` 命令，可从 GitHub Releases 检查并安装新版本；发布产物同步生成 SHA-256 校验清单。

## [0.5.0] - 2026-08-20

### Added

- 新增内置工程工作流 skills：`git`、`simplify`、`verification-planning` 和 `worktrees`，覆盖仓库操作、行为保持的代码简化、验证路径设计与隔离工作树管理。
- 新增 DeepSeek V4 请求策略，兼容 reasoning 内容、工具调用回放和流式恢复状态。
- 新增可选的 Anchored Bootstrap 实验：对配置白名单内的模型先以最小工具和提示启动，再按持久化信号恢复完整工具目录；可通过 `/anchored` 在会话内切换，并在 composer 显示启用状态。
- TUI 支持 `en` / `zh-CN` 国际化，可通过 `/language`（`/lang`）切换；未显式选择时跟随系统 locale，显式语言保存到 `tui-preferences.json`。
- 大体积 `shell__exec` 输出会写入可信临时 artifact，仅内联有界预览和 `local_path`；`fs__read` / `search__rg` 可按需读取完整内容。
- 大体积 `search__rg` 结果会折叠为包含真实文件数、匹配数、预览和 `local_path` 的摘要，避免向模型上下文注入完整结果集。
- `/agents` 专家模型二级菜单支持多选：使用 `Space` 选中或取消模型，`Enter` 保存到 `agents.<expert>.allowed_models`，`Esc` 放弃修改并返回专家列表。

### Changed

- Agent 会话内存状态统一以 `RuntimeSnapshot` 为单一事实来源，移除 history、protocol frames 等镜像状态及请求前重复投影，恢复、压缩和协议流均读取同一快照。
- 会话、transcript、subagent、tool、配置持久化和 TUI 渲染代码拆分为职责更清晰的模块，收紧模块边界并保留原有 API 兼容入口。
- Assistant 流式输出改为平滑的 typewriter 投影，并同步渲染几何信息，减少文本跳动并确保流式期间仍可滚动到 transcript 底部。
- TUI 输入与绘制职责解耦后恢复同步终端绘制路径，避免渲染任务并发修改终端状态；Git 分支轮询、模型目录和运行时辅助逻辑改为独立组件。
- 工程任务默认提示优先使用原生 LaTeX 与 Mermaid 渲染，并合并统一的工程工作流约束。
- 上下文压缩改用有界工具输出前缀、复用 transcript 分析结果和有界协议指纹，避免超大上下文下的全量序列化停顿。
- Mermaid 代码块仅在匹配的 fenced code 围栏闭合后渲染，避免流式输出期间反复解析和图表高度抖动；成功结果按源码和宽度使用有界缓存。
- Mermaid flowchart 扩展支持嵌套 `subgraph`、子图内方向声明、循环关系和带连字符的节点 ID；无法使用二维布局的循环图自动使用线性布局。
- Footer 缓存命中率提高到小数点后两位。
- `question` 工具等待用户回答时，终端标题使用 `?` 状态标记并保留当前会话标题。

### Fixed

- 修复 DeepSeek V4 流式响应中 reasoning 内容、工具回放和恢复状态丢失，避免恢复后重复执行或协议状态不一致。
- 修复 Assistant 流式渲染不平滑、卡片宽度变化和 transcript 底部不可达的问题。
- 修复补丁、文件写入 diff、搜索摘要和工具 trace 中 ANSI/控制字符破坏 TUI 布局的问题；磁盘原始内容保持不变。
- Windows 不再启用不受支持的 kitty keyboard enhancement；TUI 仅处理 key press 事件，避免按键重复输入。
- TUI 的权限、帮助、picker、composer 等界面文案完整接入国际化，语言切换后保持一致。
- 专家可选模型变更会同步当前运行时和已打开的选择器；配置热重载后不再出现勾选状态过期。
- 修改 reviewer 可选模型后会清理 sticky reviewer 会话，确保后续审批使用最新模型策略。
- Mermaid 围栏闭合检测绑定 Markdown parser 的源码范围，避免引用、嵌套列表和缩进代码造成错误的提前渲染。

### Security

- letcode 自身生成的折叠 artifact 目录仅获得受限的只读信任；其他外部路径仍遵循原有权限审批规则。

## [0.4.0] - 2026-08-13

### Added

- `shell__exec` 支持按调用设置 1–3600 秒超时，未指定时继续使用 300 秒默认值

### Fixed

- 父会话视图展示后台子代理的重试原因、等待时间与尝试次数
- Footer 的 token 使用量和压缩状态跟随当前父/子会话视图，切回父视图时保留已知用量

## [0.3.0] - 2026-08-12

### Added

- Markdown 在 TUI 中原生渲染 LaTeX 数学公式与 Mermaid 图表；支持流程图、时序图、状态图、类图、ER 图、甘特图、思维导图和时间线，并在无法渲染时保留源码回退
- 新增 `/thoughts <compact|titles|full>`，可切换思考过程的紧凑、仅标题和完整显示模式
- 专家配置新增 `allowed_models`，委派时可在允许的 `provider/model` 路由中单次选模，并在接管子会话时恢复原路由

### Changed

- Mermaid 终端布局与语法覆盖扩展：支持更多流程图方向、节点与连线样式、子图和标签，改进正交路由、箭头、时序语法及各类图表的窄屏布局
- 会话运行时与 TUI 交互收敛：活动回合中的设置变更按命令语义排队或拒绝，剪贴板粘贴可区分文本与图片，工具卡片、选择与窄终端渲染更稳定
- 思考过程和 auto-review 决策整合进时间线；审批结果支持展开理由，移除重复通知
- Footer 优先展示 token 状态，并按空间显示 Git 分支、上下文分支和帮助提示；压缩期间使用扫描动画
- 配置热重载保留当前会话的模型、专家路由和设置；已从配置目录移除的活动路由可继续用于当前会话，直到显式切换或新建会话

### Fixed

- 恢复会话时修复未正常结束的孤立回合，并清理未完成的工具调用与子代理运行状态
- auto 模式仅将需要审批的工具调用交给 reviewer，避免重复或无意义审批
- 父会话与子会话的时间线、展开状态和运行时投影相互隔离，避免切换视图后状态串扰
- 配置热重载不再覆盖会话级 Fast Mode、推理等级等运行时设置

## [0.2.0] - 2026-08-06

### Added

- 子代理目录授权：`allowed_paths` 只读、`owned_paths` 读写、`forbidden_paths` 优先；越界硬拒绝，scope 内结构化工具预授权，避免 auto 模式下逐文件重复审批
- 子代理 PermissionSession 隔离：只继承权限模式，不继承 AllowAlways grants；父子/兄弟互不影响；Shell 仍按完整命令 AllowAlways
- auto 模式下普通子代理继承 reviewer 服务；reviewer 子代理不继承，防止递归审批；并发 auto-review 串行化，避免 reviewer busy
- TUI 主题：内置部分主题，并从 `themes/*.toml` 加载可编辑主题，选择时热重载
- 内置 `customize-letcode` skill，以及 `config__validate` / `letcode config validate`
- 退出横幅打印 `letcode resume <id>`；新增同名 CLI，可直接恢复指定会话
- 已选 skill 在时间线中持续可见

### Fixed

- Windows 默认配置路径：无 `HOME` 时回退 `USERPROFILE`（修复 exe 启动即报 `HOME is not set`）
- 恢复会话时投影权限模式，避免 resume 后回落到配置默认（常为 yolo）
- 活动回合中非导航命令错误入队导致 UI 忙等卡死
- CJK IME 光标锚定与 composer 光标脉冲；shell 输出中的 VT 转义不再污染 TUI
- 用户回复卡片、running footer 扫描色与主题 token 对齐

### Changed

- `/resume` 使用 sessions sidecar 索引异步加载，避免全量扫描 transcript 阻塞 TUI
- Markdown 链接改为 Ctrl/Cmd-click 打开；精简多余 loading/toast
- 测试套件收敛，保留 fail-closed、恢复与数据安全相关契约

## [0.1.0] - 2026-08-05

首个公开版本。

### Added

- Rust 终端 Agent：Ratatui TUI 与行命令式 CLI/REPL，共用同一会话引擎
- 多 Provider 配置（API Key / Base URL / 协议），模型展示名、工具调用、并行工具请求、推理等级与文本详细度
- 专家 Agent 独立模型路由；`@` 委托探索、修复、设计、检索、综合等专家，并支持子会话浏览与回到父会话
- 权限模式 `safe` / `default` / `auto` / `yolo`：读写与命令按模式自动放行、询问或全放行；`default` / `auto` 支持会话内「始终允许」；`auto` 由 sticky reviewer 专家完成审批，并在子视图以请求/决策卡片呈现
- 内置工具：shell、文件系统读写、搜索、web fetch、git、代码 AST、工作流 todo / 自动续跑、记忆召回、skill 与 MCP 工具发现与调用
- 工具并行策略可配置；shell 输出、diff、todo、权限与子代理结果以结构化卡片展示
- 会话以追加写入的 JSONL transcript 持久化，支持恢复、历史树浏览，以及 TUI 内 undo / redo 与上下文压缩
- 运行时配置热重载；可选 Langfuse / OpenTelemetry 追踪
- TUI 主题、工具输出展开、滚动条与 `/` 本地命令补全

[Unreleased]: https://github.com/letr007/letcode/compare/v1.4.0...HEAD
[1.4.0]: https://github.com/letr007/letcode/compare/v1.3.0...v1.4.0
[1.3.0]: https://github.com/letr007/letcode/compare/v1.2.0...v1.3.0
[1.2.0]: https://github.com/letr007/letcode/compare/v1.1.0...v1.2.0
[1.1.0]: https://github.com/letr007/letcode/compare/v1.0.0...v1.1.0
[1.0.0]: https://github.com/letr007/letcode/compare/v0.38.0...v1.0.0
[0.38.0]: https://github.com/letr007/letcode/compare/v0.37.0...v0.38.0
[0.37.0]: https://github.com/letr007/letcode/compare/v0.36.0...v0.37.0
[0.36.0]: https://github.com/letr007/letcode/compare/v0.35.0...v0.36.0
[0.35.0]: https://github.com/letr007/letcode/compare/v0.34.0...v0.35.0
[0.34.0]: https://github.com/letr007/letcode/compare/v0.33.1...v0.34.0
[0.33.1]: https://github.com/letr007/letcode/compare/v0.33.0...v0.33.1
[0.33.0]: https://github.com/letr007/letcode/compare/v0.32.0...v0.33.0
[0.32.0]: https://github.com/letr007/letcode/compare/v0.31.0...v0.32.0
[0.31.0]: https://github.com/letr007/letcode/compare/v0.30.0...v0.31.0
[0.30.0]: https://github.com/letr007/letcode/compare/v0.29.1...v0.30.0
[0.29.1]: https://github.com/letr007/letcode/compare/v0.29.0...v0.29.1
[0.29.0]: https://github.com/letr007/letcode/compare/v0.28.0...v0.29.0
[0.28.0]: https://github.com/letr007/letcode/compare/v0.27.0...v0.28.0
[0.27.0]: https://github.com/letr007/letcode/compare/v0.26.3...v0.27.0
[0.26.3]: https://github.com/letr007/letcode/compare/v0.26.2...v0.26.3
[0.26.2]: https://github.com/letr007/letcode/compare/v0.26.1...v0.26.2
[0.26.1]: https://github.com/letr007/letcode/compare/v0.26.0...v0.26.1
[0.26.0]: https://github.com/letr007/letcode/compare/v0.25.0...v0.26.0
[0.25.0]: https://github.com/letr007/letcode/compare/v0.24.1...v0.25.0
[0.24.1]: https://github.com/letr007/letcode/compare/v0.24.0...v0.24.1
[0.24.0]: https://github.com/letr007/letcode/compare/v0.23.0...v0.24.0
[0.23.0]: https://github.com/letr007/letcode/compare/v0.22.0...v0.23.0
[0.22.0]: https://github.com/letr007/letcode/compare/v0.21.0...v0.22.0
[0.21.0]: https://github.com/letr007/letcode/compare/v0.20.1...v0.21.0
[0.20.1]: https://github.com/letr007/letcode/compare/v0.20.0...v0.20.1
[0.20.0]: https://github.com/letr007/letcode/compare/v0.19.0...v0.20.0
[0.19.0]: https://github.com/letr007/letcode/compare/v0.18.0...v0.19.0
[0.18.0]: https://github.com/letr007/letcode/compare/v0.17.0...v0.18.0
[0.17.0]: https://github.com/letr007/letcode/compare/v0.16.1...v0.17.0
[0.16.1]: https://github.com/letr007/letcode/compare/v0.16.0...v0.16.1
[0.16.0]: https://github.com/letr007/letcode/compare/v0.15.0...v0.16.0
[0.15.0]: https://github.com/letr007/letcode/compare/v0.14.0...v0.15.0
[0.14.0]: https://github.com/letr007/letcode/compare/v0.13.0...v0.14.0
[0.13.0]: https://github.com/letr007/letcode/compare/v0.12.0...v0.13.0
[0.12.0]: https://github.com/letr007/letcode/compare/v0.11.0...v0.12.0
[0.11.0]: https://github.com/letr007/letcode/compare/v0.10.0...v0.11.0
[0.10.0]: https://github.com/letr007/letcode/compare/v0.9.0...v0.10.0
[0.9.0]: https://github.com/letr007/letcode/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/letr007/letcode/compare/v0.7.0...v0.8.0
[0.7.0]: https://github.com/letr007/letcode/compare/v0.6.1...v0.7.0
[0.6.1]: https://github.com/letr007/letcode/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/letr007/letcode/compare/v0.5.2...v0.6.0
[0.5.2]: https://github.com/letr007/letcode/compare/v0.5.1...v0.5.2
[0.5.1]: https://github.com/letr007/letcode/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/letr007/letcode/compare/v0.4.0...v0.5.0
[0.4.0]: https://github.com/letr007/letcode/compare/v0.3.0...v0.4.0
[0.3.0]: https://github.com/letr007/letcode/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/letr007/letcode/releases/tag/v0.2.0
[0.1.0]: https://github.com/letr007/letcode/releases/tag/v0.1.0
