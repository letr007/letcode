# 技能系统

[Guidance](instructions.md#guidance) 负责技能发现、注册和资源访问。Session 选择本回合使用的技能，Agent 规划技能内容，Tool 提供按需加载入口。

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

Guidance 从以下来源构建技能目录，项目目录范围由 Workspace 提供。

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

高优先级的同名技能会自动覆盖低优先级技能。工作区级别的定义始终优先于全局配置。

## 前言轻量注入与按需调用

Agent 将技能名称、用途和来源路径放入前言。用户在本回合显式选择的技能随请求载入正文。模型需要其他技能时，通过 `skill` 加载 `SKILL.md`。附属文件由 `skill__resource_list` 和 `skill__resource_read` 列举和读取。

## 上下文压缩保护

Projection 从已应用的整理结果和历史记录重建上下文。已加载的技能规范作为结构化材料保留，Agent 在后续迭代中按预算组装请求。

## 源码索引

- `src/skills.rs` 负责解析和注册技能，提供 `skill`、`skill__resource_list` 和 `skill__resource_read` 工具。
- `src/runtime_context.rs`：将技能轻量卡片转换为面向服务商的回合前言帧。
- `src/context_history.rs`：处理上下文压缩时对已物化技能内容的结构化保留。
