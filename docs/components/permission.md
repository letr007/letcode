# 权限模型与安全审批

## 授权与交互

| 阶段 | 职责 |
| --- | --- |
| 准备 | Tool 解析参数，借助 Workspace 定位目标资源。Agent 通过[授权请求接口](agent.md#与-session-通信)将操作类别、参数和目标资源交给 Session |
| 授权 | Authorization 根据权限模式、工作区范围、调用信息和会话授权判定是否需要审批。自动审查由 Authorization 发起，人工审批由 Interaction 转交用户 |
| 执行 | Agent 安排获准的调用，向模型报告拒绝结果。Tool 在调用方的作用域内执行操作 |

单次授权绑定具体操作、参数和目标资源。会话授权只适用于所属会话内匹配的资源。子会话可以继承父会话的权限模式。父子会话各自维护授权。

切换权限模式或重置会话时，Authorization 清除已有授权。审批答复只适用于发起请求时的授权范围。并行批次启动前若授权已失效，Agent 取消该批次中尚未执行的调用。

Tool 在准备调用时解析目标路径。人工审批和自动审查使用同一份目标信息。文件读取、目录列举、文本检索和语法树分析在执行前重新解析路径。若符号链接已指向其他目标，调用会返回错误。路径核对结束后，文件系统仍可能变化。

创建目录时，Tool 从已定位的现有目录向下创建缺少的层级。写入文件或应用补丁前，Tool 核对实际目标与获准目标。子代理的文件写入范围限于委派路径。

模型发起的 Shell 调用按命令权限规则审批。MCP 调用由外部服务执行。本地取消等待后，远端操作可能仍在运行。

[Session](session.md#审批与问答) 管理待处理的审批请求。Interaction 按交互标识将答复送回原调用，Authorization 解释答复并管理会话授权。

## 运行模式

在 `letcode.toml` 中配置权限模式，也可在 TUI 中用 `/permission`（或 `/perm`）切换。

从历史恢复主会话时，新实例采用当前配置中的 `permissions.mode`。历史中的权限模式变更记录用于审计。重新选中活动实例或执行[历史导航](session.md#分支导航与子视图)时，Session 保持当前权限模式。

```toml
[permissions]
mode = "default" # safe | default | auto | yolo
```

系统提供四种运行模式。

- `safe`（安全模式）。常规工具与外部工具调用均弹出人工审批。
- `default`（默认开发模式）。放行工作区内的安全读取和差异预览，文件修改、命令执行与网络请求弹出人工审批。
- `auto`（自动化审查模式）。沿用 `default` 的工具分类，待审批调用交由审查器判定。审查器支持放行、要求补充理由、转人工审批或拒绝。
- `yolo`（全自动模式）。直接放行工具调用，保持工具作用域与子代理路径限制。

## 工具安全分类

系统按工具声明的安全属性分类处理调用。

| 安全类别 | 代表工具 | 默认模式策略 |
| --- | --- | --- |
| `Read`（安全读取） | `fs__list`、`fs__read`、`search__rg` 和 `git` | 放行 |
| `Preview`（只读预览） | `code__ast_replace_preview` | 放行 |
| `Write`（写入修改） | `fs__write`、`fs__append`、`fs__mkdir` 和 `edit__apply_patch` | 审批 |
| `Command`（命令执行） | `shell__exec` | 审批 |
| `Unknown`（未知分类） | 未声明只读的 MCP 工具与未分类的扩展 | 审批 |

MCP 服务在 `tools/list` 中声明 `annotations.readOnlyHint: true` 时，Session 按 `Read` 处理该工具。其他 MCP 工具归为 `Unknown`，在 `default` 模式下请求人工审批，在 `auto` 模式下交给审查器。只读属性由服务端自报，letcode 无法据此验证远端操作的实际影响。

系统内部工具（`question`、`workflow__todos`、`skill`、`peer__discover` 和 `peer__send`）直接放行执行。

## 会话级授权

在 `default` 模式下，用户可通过审批弹窗指定处理策略。

1. `Deny`（拒绝）。取消本次工具执行，把拒绝原因返回给模型。
2. `AllowOnce`（允许一次）。放行本次特定参数调用。
3. `AllowAlways`（始终允许）。在当前会话内，对匹配相同参数特征的调用自动放行。

Session 在内存中保存授权规则。工作区路径改变、权限模式切换或会话重置时，Authorization 清除已有授权。

## 自动审查

在 `auto` 模式下，主会话和子会话共用审查服务。发起工具调用的会话先将放行或拒绝的裁决写入自己的日志，再发布审批结果。

```mermaid
flowchart TD
    ToolCall[工具调用请求] --> Policy[Authorization 判定]
    Policy -->|允许| Allow[放行执行]
    Policy -->|拒绝| Reject[拒绝执行]
    Policy -->|需要人工审批| User[Interaction]
    Policy -->|需要自动审查| Reviewer[审查器]
    Reviewer --> Decision{审查裁定结果}
    Decision -->|execute| Allow[放行执行]
    Decision -->|ask_user| Prompt[退回说明 / 升级人工审批]
    Decision -->|refuse| Reject[直接拒绝]
    Reviewer -.->|不可用| Failed[结束当前 turn]
```

系统支持两种审查后端。

- **Typesafe Jev**。在配置中声明 `reviewer = "jev"` 的专用模型路由。审查时向接口发送 choice 评估请求，由后端返回安全概率值，依据放行阈值判定。
- **内置 `reviewer` 专家**使用独立的专家模型路由，输出 `execute`、`ask_user` 或 `refuse` 的结构化裁决。判定为 `ask_user` 时，系统先让请求方补充理由。仍不明确时转人工审批。

审查服务异常或响应损坏时，当前回合以错误结束。Agent 汇总已启动调用的结果，Session 处理后续输入。单次 CLI 遇到需要人工审批的调用时返回失败。

## 子代理权限继承与路径隔离

子会话默认继承父会话的权限模式。专家模板可指定权限模式。各会话独立管理授权。

只读专家（`explorer` 和 `oracle`）提供只读与分析工具。`fixer` 与 `general` 须声明 `owned_paths` 获取独占写锁。结构化文件工具按规范化路径校验范围，在所有权路径内执行写入。

`shell__exec` 走独立的命令审批流程。任务完成后的范围审计以日志中的变更记录与文件清单为准。

## 源码索引

- `src/session/authorization.rs` 根据调用信息、权限模式和会话授权作出判定，发起人工审批或自动审查。
- `src/session/permission.rs` 定义审批请求和答复。
- `src/tool/resource.rs` 描述调用的目标资源和工作区外的访问范围。
- `src/tool/classification.rs` 定义工具类别、作用域和操作类型。
- `src/tool/prepare.rs` 解析调用参数，确定授权目标和执行时使用的文件或补丁。
- `src/session/runner.rs` 处理运行时工具拦截、异步审批等待与交互事件分发。
- `src/tool/bound_path.rs` 保存准备阶段选定的路径和目录信息。
- `src/session/subagent/pool.rs` 管理子代理独占路径锁与操作权限范围。
