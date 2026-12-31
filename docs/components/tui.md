# 终端用户界面

letcode 提供基于 Ratatui 的终端用户界面（TUI），支持流式对话、工具调用、权限审批和配置编辑。

在项目目录启动 TUI。

```sh
letcode
```

## 会话接入

TUI 在进程内向 Session 提交命令，通过[原子订阅](session.md#原子订阅)接收初始会话视图和后续事件。界面保留本地输入、焦点和选中的会话。审批和问答按交互标识提交答复。

主会话和子会话的审批、问答按到达顺序逐条展示。当前请求结束后，TUI 显示下一条仍在等待的请求。其他请求到达时，正在填写的内容保持不变。

TUI 在进程内按[工作区和会话](../architecture.md#消息提交与草稿恢复)分别保存草稿，包括文本、附件、所选技能和 Shell 模式。在同一次 TUI 运行期间，通过 `/resume` 重开原会话时可以继续编辑草稿。查看只读子会话时保留父会话草稿。删除会话后清除对应草稿，退出 TUI 时释放全部草稿。

在 `/resume` 列表中按 `Ctrl+D` 可删除选中的会话。确认删除当前会话后，TUI 按 `/new` 的规则打开空会话，再删除原会话的历史。新会话准备失败时保留原会话。回合执行或手动整理期间，当前会话会拒绝删除请求。

## 界面布局

- 时间线显示对话记录、模型回复、思考内容、工具调用卡片、子代理卡片和委派卡片。助手文本随输出追加。
- 输入面板支持多行编辑、输入历史、命令补全。面板显示当前模型、服务商、推理强度和权限模式。
- 底部状态栏显示执行状态。Token 用量、缓存命中率、输出速率和分支信息按可用宽度显示。服务端报告缓存读取量时，缓存命中率按本次响应的缓存读取量除以输入量计算，零命中显示 `0.00%`。工具执行期间保留上一次结果。
- 侧边栏显示会话信息、上下文用量、MCP 服务状态和任务清单。先按 `Ctrl+X`，再按 `b` 切换显示。

## 队列消息

发送消息后，TUI 立即清空输入框，按[乐观提交规则](../architecture.md#消息提交与草稿恢复)保留待确认内容。Session 确认消息已入队且仍在等待执行时，TUI 将它标记为 `QUEUED`。

队列中有待生效的设置时，输入面板按接收顺序列出设置和消息预览。面板中的模型、推理强度和权限模式显示当前值。Session 逐项应用变更，每条消息使用开始执行时已生效的设置。

`global.submit_while_running` 决定[切换到下一条输入的时机](session.md#回合调度)。默认值 `"insert"` 允许在工具批次结束、模型完成回复或断流清理完成后切换。`"queue"` 等当前回合结束后再处理下一条输入。

在主输入区按 `Ctrl+Backspace`，可撤回最后一条仍在排队的本地消息。当前回合继续执行，输入框保留原草稿。按 `↑` 可从输入历史找回撤回的消息。终端需要能区分 `Ctrl+Backspace` 与普通退格。

## 富文本与图表排版

- Markdown 渲染支持标题、强调文本、列表、引用、表格和代码块。代码块支持语法高亮。
- 思考内容默认完整展开（`full`）。`/display` 统一切换过程显示等级，支持 `result`、`compact`、`standard` 和 `full`。
- `/display result` 在执行时显示精简过程。回合成功结束后，助手只显示本轮最后一条回答。回合失败、中断或没有回答时，界面保留精简过程。输入 `/display full` 可查看完整过程。
- LaTeX 排版支持行内公式 `$...$` 和独立公式 `$$...$$`，使用 Unicode 字符显示上下标、根号、分数和矩阵。
- Mermaid 渲染解析图表代码块，在终端网格中绘制节点、连线和标签。
- 工具调用卡片展示执行参数与结果摘要。`/display` 同时调整思考和工具的显示细节。
- `fs__write`、`fs__append` 和 `edit__apply_patch` 卡片默认截断较长差异。点击卡片可展开完整 diff。宽屏并排显示，窄屏单列显示。
- `agent__send` 和 `peer__send` 显示为消息卡片，收起时显示目标与正文摘要，展开后显示完整正文。

## 帮助阅读器

输入 `/help` 或 `/?` 打开内置帮助手册。
手册包含命令速查、快捷键、会话操作、专家委派和权限说明。
命令速查从现有命令定义生成。

宽屏终端同时显示目录和正文，窄屏终端按 `Tab` 切换。
按 `←` 聚焦目录，按 `→` 或 `Enter` 聚焦正文，按 `Tab` 切换焦点。
焦点在目录时，按 `↑` / `↓` 或 `k` / `j` 选择章节。
焦点在正文时，按 `↑` / `↓` 或 `k` / `j` 滚动正文。
按 `PgUp` / `PgDn` 翻页，按 `Home` / `End` 跳到首尾。
按 `Esc` 或 `q` 关闭帮助，输入草稿保持不变。

阅读帮助时，后台任务继续运行。
新的提问或审批请求到达后，帮助面板关闭，界面显示待处理请求。

## 斜杠命令

在输入框输入 `/` 打开命令补全列表。
常用命令见下表，完整用法见 `/help` 的“命令速查”。

| 命令 | 别名 | 用途 |
| --- | --- | --- |
| `/help` | `/?` | 打开帮助手册 |
| `/model` | — | 查看或切换当前模型 |
| `/permission` | `/perm` | 查看或切换权限模式 |
| `/agents` | — | 配置专家模型 |
| `/reasoning` | `/think` | 查看或切换推理强度 |
| `/display` | — | 调整思考和工具的显示方式 |
| `/tree` | — | 浏览历史树，查看节点详情或回到选中的位置 |
| `/undo`、`/redo` | — | 撤销或恢复一次回合或独立的 Shell 交互 |
| `/init` | — | 通过对话[创建或完善 `AGENTS.md`](instructions.md#制定项目指令) |
| `/compact` | — | 整理会话历史并压缩上下文 |
| `/language` | `/lang` | 查看或切换界面语言 |
| `/theme` | — | 查看或切换配色主题 |
| `/redact` | — | 切换全局写入脱敏设置，各会话按队列应用 |
| `/config` | — | 查看、编辑和保存配置 |
| `/status` | — | 查看近一年的 token 用量统计 |

`/status` 打开用量统计面板，展示 token 总量、每日热力图、近 30 天柱状图、模型和工具排行。
按 `←` / `→` 在全部工作区和当前工作区之间切换，按 `Esc` 关闭。
TUI 直接向 [Observability](observability.md#用量与缓存) 查询用量报告。统计包含子会话和已归档会话。

## 历史树

输入 `/tree` 打开历史树。按 `→` 展开选中节点的推理、工具调用或整理详情，按 `↑` 和 `↓` 滚动，按 `Esc` 返回列表。

按 `Enter` 选择用户消息后，游标回到发送前，输入框恢复原消息的文本、附件和技能。撤销这次输入编辑可找回原草稿。按 `Enter` 选择含工具调用的助手回复时，游标落在整批工具结果之后。详见[分支导航与子视图](session.md#分支导航与子视图)。

## 界面语言与主题

TUI 内置英文和简体中文。
输入 `/language en` 或 `/language zh-CN` 切换语言。
语言设置保存后，下次启动继续使用。

内置主题包括 `dark`、`plain`、`glass`、`wireframe`、`rainbow` 和 `light`。
`/theme` 打开主题选择器。
外部主题使用 `themes/*.toml` 配置前景色、背景色和强调色，并可选配置以下声明式视觉能力字段（省略时默认与 `dark` 一致）：

- `frame_style`：`none`（默认）、`square`、`rounded`，控制消息卡、弹窗与选择器的框线样式。
- `transcript_style`：`classic`（默认）、`cards`，控制对话流的传统排版或带内嵌标题栏的卡片样式（含自适应宽度用户气泡、助手卡片、斜体思考块以及错误/命令/压缩卡片，圆角或直角随 `frame_style` 生效）。
- `separator_style`：`dot`（默认）、`space`，控制页脚、输入区元信息与弹窗提示项之间的分隔符。
- `meter_style`：`block`（默认）、`hairline`，控制上下文进度条与滚动条的绘制样式。
- `composer_layout`：`standard`（默认）、`compact`，控制文本输入区的标准面板或紧凑无框布局。
- `spinner_style`：`scanner`（默认）、`ripple`，控制页脚运行中指示器的纯帧动画样式。

## 源码索引

- `src/frontend/tui/terminal.rs` 管理终端初始化、原始输入模式和终端恢复。
- `src/frontend/tui/runtime.rs` 处理事件、输入动作、弹窗和视图切换。
- `src/frontend/tui/runtime/queue.rs` 显示排队输入和待生效的设置。
- `src/frontend/tui/runtime/child.rs` 切换子会话的只读视图，接收当前子会话的实时输出。
- `src/frontend/tui/runtime/interaction.rs` 管理审批和问答的展示顺序。
- `src/frontend/tui/runtime/history_tree_dialog.rs` 展示历史树条目和节点详情。
- `src/frontend/tui/timeline.rs` 管理时间线条目和事件投影。
- `src/frontend/tui/components/transcript.rs` 负责时间线排版、卡片渲染和虚拟滚动。
- `src/frontend/tui/components/composer.rs` 渲染输入面板和模型、权限信息。
- `src/frontend/tui/components/footer.rs` 渲染执行状态、Token 用量和速率信息。
- `src/frontend/tui/components/sidebar.rs` 渲染上下文用量、MCP 状态和任务清单。
- `src/frontend/tui/help.rs` 管理手册章节和阅读状态。
- `src/frontend/tui/components/help_reader.rs` 渲染帮助面板、目录和正文。
- `src/frontend/tui/input.rs` 映射键盘、鼠标和粘贴事件。
- `src/frontend/command.rs` 定义命令元数据和参数解析。
- `src/frontend/tui/slash.rs` 匹配命令补全条目。
- `src/frontend/tui/markdown.rs`、`src/frontend/tui/math.rs` 和 `src/frontend/tui/mermaid/` 渲染 Markdown、公式和图表。
- `src/frontend/tui/i18n.rs` 提供界面翻译。
- `src/frontend/tui/theme.rs` 和 `src/frontend/tui/theme_file.rs` 管理内置与外部主题。
- `src/frontend/tui/components/delegation_card.rs` 渲染子会话的结构化委派卡片。
