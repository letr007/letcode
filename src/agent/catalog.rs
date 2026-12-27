use crate::session::permission::PermissionMode;
use crate::session::permission::review::{REVIEW_INSTRUCTIONS, REVIEW_OUTCOME_CRITERIA};
use crate::tool::ToolScope;
#[cfg(test)]
use crate::tool::subagent::SUBAGENT_CATALOG;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTemplate {
    pub name: String,
    pub purpose: String,
    pub system_prompt: String,
    pub tool_scope: ToolScope,
    pub permission_mode: PermissionMode,
    pub can_write: bool,
    pub timeout_secs: Option<u64>,
    pub max_tool_calls: Option<usize>,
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
            timeout_secs: None,
            max_tool_calls: None,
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
            timeout_secs: None,
            max_tool_calls: None,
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
            timeout_secs: None,
            max_tool_calls: None,
        }
    }

    pub fn historian() -> Self {
        let mut template = Self::read_only(
            "historian",
            "后台历史整理",
            crate::agent::historian::HISTORIAN_PROMPT,
        );
        template.timeout_secs = Some(600);
        template.max_tool_calls = Some(0);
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
            timeout_secs: Some(30),
            max_tool_calls: Some(2),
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

#[cfg(test)]
#[path = "../../tests/internal/agent/catalog/catalog_tests.rs"]
mod tests;
