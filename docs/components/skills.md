# 技能系统

[Guidance](instructions.md#guidance) 负责技能发现、注册和资源访问。Session 将技能正文记入会话历史。Agent 按[普通历史的保留规则](request-building.md#预算与历史保留)将正文纳入请求。

## 技能结构与规范

每个技能以独立目录形式组织，核心入口文件为 `SKILL.md`：

```text
my-skill/
├── SKILL.md
└── references/
    └── guide.md
```

`SKILL.md` 开头必须包含 YAML 元数据标头（Frontmatter）：

```markdown
---
name: my-skill
description: 描述该技能的具体应用场景与触发时机
---

# 技能正文

这里是详细的操作指南与约束规则……
```

格式约束如下：

- 技能名称 `name`：限制在 64 字符以内，由小写字母、数字与连字符组成；
- 触发说明 `description`：明确该技能的专长与调用条件，供模型在前言阶段识别匹配；
- 资源文件大小：单个 Markdown 文件或资源文件大小不超过 1 MB，目录深度不超过 4 层。

## 发现机制与加载优先级

工作区初始化时，Guidance 加载内置技能，按 Workspace 提供的范围发现用户级和项目级技能。Guidance 逐个读取并校验 `SKILL.md`，返回可用技能目录和[加载错误](#单个技能加载失败)。同一工作区的会话共享这份目录，其中包含每个可用技能的元数据和正文。

```mermaid
flowchart TD
    Builtin["内置技能（Built-in，5 个）"]
      --> User["用户全局目录（~/.config/.../skills）"]
    User --> Workspace["工作区目录（.letcode/skills 等）"]
    Workspace --> Registry["最终技能注册表 SkillRegistry"]
```

优先级从低到高排列如下：

1. **内置技能**：系统内嵌的 `customize-letcode`、`git`、`verification-planning`、`worktrees` 和 `simplify`；
2. **用户全局技能**：依次扫描 `~/.config/opencode/skills`、`~/.agents/skills`、`~/.claude/skills` 与 `~/.config/letcode/skills`；
3. **工作区项目技能**：从当前目录向上递归扫描至包含 `.git` 的根目录，识别其中的 `.agents/skills`、`.claude/skills`、`.opencode/skills` 和 `.letcode/skills`。

多个同名技能加载成功时，Guidance 保留优先级最高的定义。

## 单个技能加载失败

某个 `SKILL.md` 读取失败、格式无效或大小超限时，Guidance 跳过该文件，继续加载其他技能。工作区可以正常启动。前端逐项显示出错的文件路径和原因。

例如，技能目录名与 `name` 不一致时，前端会提示名称不匹配。修正文件后，Guidance 在工作区下次初始化时重新加载。新增、删除和修改技能也在此时生效。

## 技能加载与作用范围

Agent 将技能名称、用途和来源路径放入前言。加载技能时，Session 在当前对话位置追加正文。只要对应的原始记录仍在请求上下文中，后续回合就能继续使用全文。

| 加载方式 | 正文来源 | 在历史中的位置 |
| --- | --- | --- |
| 用户手动选择技能 | Session 开始处理输入时从技能目录取得的正文 | 该条用户消息中的独立内容块 |
| 用户重新提交历史消息 | 原消息实际保存的技能内容 | 新用户消息中的对应内容块 |
| 模型调用 `skill` | 工具成功返回的正文 | 对应的工具调用结果 |

用户选择多个技能时，每个技能的正文各占一个内容块。只选择技能时，这些内容块组成一条用户消息。

原样重发历史消息或仅修改消息文本时，Session 沿用原消息中的技能内容。原消息只记录了技能名称时，重发也只保留名称。编辑时新选的技能从当前工作区的技能目录加载。

会话历史保留每次成功加载的正文。Projection 根据[分支和游标](transcript.md#分支与导航)确定可见记录。手动选择和工具加载遵循同一规则，同名技能以最后一条可见的加载记录为准。

子分支继承父分支在分支点可见的历史。游标退回到某次加载之前时，Projection 按该位置的历史和整理结果重建上下文。

父子会话共享工作区的技能目录，各自按需加载正文。接管已有子会话或唤醒空闲成员时，Projection 从该子会话自身的历史和整理结果恢复上下文。

附属资源按需访问。`skill__resource_list` 列出指定技能的附属文件，`skill__resource_read` 读取文件的当前内容。

## 历史整理与会话恢复

技能正文随对应的用户输入或工具结果一起整理。整理结果应用后，后续请求只包含该段选定的表述。恢复会话时，Projection 根据同一份整理结果重建上下文。

会话日志保留各次加载时的原文。模型再次需要完整正文时，可通过 `skill` 加载当前工作区技能目录中的版本。

## 源码索引

- `src/guidance/skills.rs` 负责解析和注册技能。
- `src/tool/skill.rs` 提供 `skill`、`skill__resource_list` 和 `skill__resource_read` 工具。
- `src/projection/runtime_context.rs` 将技能轻量卡片转换为面向服务商的回合前言帧。
- `src/agent/request_builder/prompt_plan.rs` 负责组装请求中的技能材料。
