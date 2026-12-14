use crate::agent::{REVIEW_DECISION_VOCABULARY, REVIEW_INSTRUCTIONS, REVIEW_OUTCOME_CRITERIA};
use crate::permission::{PermissionMode, ToolScope};
use crate::tool_names;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SubagentCatalogEntry {
    pub agent_name: &'static str,
    pub tool_name: &'static str,
    pub task_description: &'static str,
    pub tool_description: &'static str,
}

pub(crate) const SUBAGENT_CATALOG: &[SubagentCatalogEntry] = &[
    SubagentCatalogEntry {
        agent_name: "explorer",
        tool_name: tool_names::TOOL_AGENT_EXPLORE,
        task_description: "要在本地工作区查明的事实",
        tool_description: "委派 explorer 在本地工作区查明事实：代码位置、调用关系、git 历史和配置现状。只报告事实，不下判断。",
    },
    SubagentCatalogEntry {
        agent_name: "fixer",
        tool_name: tool_names::TOOL_AGENT_FIXER,
        task_description: "要实施的改动及其做法",
        tool_description: "委派 fixer 按给定做法实施改动并验证。做法由委派方决定。",
    },
    SubagentCatalogEntry {
        agent_name: "oracle",
        tool_name: tool_names::TOOL_AGENT_ORACLE,
        task_description: "要判断的对象和问题",
        tool_description: "委派 oracle 对现有对象下判断：诊断原因、比较给定方案、评估风险、审查改动。",
    },
    SubagentCatalogEntry {
        agent_name: "designer",
        tool_name: tool_names::TOOL_AGENT_DESIGNER,
        task_description: "需要方案的对象和约束",
        tool_description: "委派 designer 为待建或待改的部分提出方案：接口、结构、命名、改动边界或界面交互。",
    },
    SubagentCatalogEntry {
        agent_name: "librarian",
        tool_name: tool_names::TOOL_AGENT_LIBRARIAN,
        task_description: "要在工作区以外查明的事实",
        tool_description: "委派 librarian 查明工作区以外的事实：官方文档、库与框架的行为、规范和版本差异。",
    },
    SubagentCatalogEntry {
        agent_name: "general",
        tool_name: tool_names::TOOL_AGENT_GENERAL,
        task_description: "要完成的任务",
        tool_description: "委派 general 独立完成一项任务，自行调查、决定做法、实施并验证。",
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTemplate {
    pub name: String,
    pub purpose: String,
    pub system_prompt: String,
    pub tool_scope: ToolScope,
    pub permission_mode: PermissionMode,
    pub can_write: bool,
    pub can_delegate: bool,
    pub timeout_secs: Option<u64>,
    pub max_tool_calls: Option<usize>,
    pub input_expectations: String,
    pub expected_result_shape: String,
}

impl AgentTemplate {
    fn read_only(name: &str, purpose: &str, system_prompt: &str) -> Self {
        Self {
            name: name.into(),
            purpose: purpose.into(),
            system_prompt: system_prompt.into(),
            tool_scope: ToolScope::ReadOnlyExplorer,
            permission_mode: PermissionMode::Default,
            can_write: false,
            can_delegate: false,
            timeout_secs: None,
            max_tool_calls: None,
            input_expectations: "需要明确的 task。".into(),
            expected_result_shape:
                "包含 run_id、child_session_id、agent_name、status、summary 字段的 JSON 对象。"
                    .into(),
        }
    }

    pub fn explorer() -> Self {
        Self::read_only(
            "explorer",
            "本地事实调查",
            "你是 explorer 子代理，负责在本地工作区查明事实：代码位置、调用关系、git 历史和配置现状。报告查到的事实并附文件路径和行号，判断留给委派方。",
        )
    }

    pub fn fixer() -> Self {
        Self {
            name: "fixer".into(),
            purpose: "按给定做法实施改动".into(),
            system_prompt: "你是 fixer 子代理，按委派方给定的做法实现改动，只做要求的部分，完成后运行与改动相称的验证。".into(),
            tool_scope: ToolScope::FullAccess,
            permission_mode: PermissionMode::Default,
            can_write: true,
            can_delegate: false,
            timeout_secs: None,
            max_tool_calls: None,
            input_expectations: "需要明确的 task 和非空 owned_paths。".into(),
            expected_result_shape: "包含 run_id、child_session_id、agent_name、status、summary 字段的 JSON 对象。".into(),
        }
    }

    pub fn oracle() -> Self {
        Self::read_only(
            "oracle",
            "对现有对象下判断",
            "你是 oracle 子代理，负责对现有对象下判断：诊断原因、比较给定方案、评估风险、审查改动。给出结论、依据和验证方式。",
        )
    }

    pub fn designer() -> Self {
        Self::read_only(
            "designer",
            "为待建部分提出方案",
            "你是 designer 子代理，负责为待建或待改的部分提出方案：接口、结构、命名、改动边界或界面交互。方案小而具体，说明取舍。",
        )
    }

    pub fn librarian() -> Self {
        Self::read_only(
            "librarian",
            "外部事实检索",
            "你是 librarian 子代理，负责查明工作区以外的事实：官方文档、库与框架的行为、规范和版本差异。每条事实附上来源。",
        )
    }

    pub fn general() -> Self {
        Self {
            name: "general".into(),
            purpose: "独立完成指派任务".into(),
            system_prompt: "你是 general 子代理，负责独立完成委派方指派的任务：自行调查、决定做法、实施并验证。".into(),
            tool_scope: ToolScope::FullAccess,
            permission_mode: PermissionMode::Default,
            can_write: true,
            can_delegate: false,
            timeout_secs: None,
            max_tool_calls: None,
            input_expectations: "需要明确的 task 和非空 owned_paths。".into(),
            expected_result_shape:
                "包含 run_id、child_session_id、agent_name、status、summary 字段的 JSON 对象。"
                    .into(),
        }
    }

    pub fn historian() -> Self {
        let mut template = Self::read_only(
            "historian",
            "后台历史整理",
            crate::historian::HISTORIAN_PROMPT,
        );
        template.timeout_secs = Some(600);
        template.max_tool_calls = Some(0);
        template.expected_result_shape =
            "Three-tier session history JSON with source coverage".into();
        template
    }

    pub fn reviewer() -> Self {
        Self {
            name: "reviewer".into(),
            purpose: "权限自动审批".into(),
            system_prompt: format!(
                "你是 reviewer 专家，唯一职责是审批主代理提出的工具权限请求。{REVIEW_INSTRUCTIONS}\
                 \n\
                 不要假设 state 里没有给出的上下文；不要编辑文件，不要继续委派。\n\
                 只输出一个 JSON 对象，字段为 decision、risk、rationale；不要输出其它文字。\n\
                 execute：{}\n\
                 ask_user：{}\n\
                 refuse：{}",
                REVIEW_OUTCOME_CRITERIA[0].1,
                REVIEW_OUTCOME_CRITERIA[1].1,
                REVIEW_OUTCOME_CRITERIA[2].1,
            ),
            tool_scope: ToolScope::ReadOnlyExplorer,
            permission_mode: PermissionMode::Yolo,
            can_write: false,
            can_delegate: false,
            timeout_secs: Some(30),
            max_tool_calls: Some(2),
            input_expectations: "需要工具权限请求：tool、args、class、summary、用户目标摘要。"
                .into(),
            expected_result_shape: format!(
                "JSON 对象：decision 为 {REVIEW_DECISION_VOCABULARY}；risk 为 low|medium|high；rationale 为一句理由。"
            ),
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "explorer" => Some(Self::explorer()),
            "fixer" => Some(Self::fixer()),
            "oracle" => Some(Self::oracle()),
            "designer" => Some(Self::designer()),
            "librarian" => Some(Self::librarian()),
            "general" => Some(Self::general()),
            "reviewer" => Some(Self::reviewer()),
            "historian" => Some(Self::historian()),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn catalog() -> Vec<Self> {
        vec![
            Self::explorer(),
            Self::fixer(),
            Self::oracle(),
            Self::designer(),
            Self::librarian(),
            Self::general(),
            Self::reviewer(),
            Self::historian(),
        ]
    }
}

pub struct AgentFactory;

pub(crate) fn is_subagent_tool_name(name: &str) -> bool {
    agent_name_for_subagent_tool(name).is_some()
}

pub(crate) fn agent_name_for_subagent_tool(tool_name: &str) -> Option<&'static str> {
    subagent_catalog_entry_by_tool_name(tool_name).map(|entry| entry.agent_name)
}

pub(crate) fn subagent_tool_name_for_agent_name(agent_name: &str) -> Option<&'static str> {
    subagent_catalog_entry_by_agent_name(agent_name).map(|entry| entry.tool_name)
}

pub(crate) fn subagent_catalog_entry_by_tool_name(
    tool_name: &str,
) -> Option<&'static SubagentCatalogEntry> {
    SUBAGENT_CATALOG
        .iter()
        .find(|entry| entry.tool_name == tool_name)
}

pub(crate) fn subagent_catalog_entry_by_agent_name(
    agent_name: &str,
) -> Option<&'static SubagentCatalogEntry> {
    SUBAGENT_CATALOG
        .iter()
        .find(|entry| entry.agent_name == agent_name)
}

#[cfg(test)]
#[path = "../../tests/internal/agent/catalog/tests.rs"]
mod tests;
