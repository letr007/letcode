use anyhow::{Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    NormalizedSubagentInput, ToolEffectKind, ToolRegistry, normalize_subagent_input,
    subagent_parameters_schema, tool_class,
};
use crate::configuration::{ModelRoute, SubagentMode};
use crate::request_builder::ToolSpec;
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentInvocation {
    pub input: NormalizedSubagentInput,
    pub model: Option<ModelRoute>,
    pub prompt: String,
    /// Stable identity of the parent subagent tool call, when launched by a tool.
    /// Direct slash delegation intentionally has no parent call.
    pub parent_tool_call_id: Option<String>,
}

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

impl ToolRegistry {
    pub(crate) fn visible_delegates(
        &self,
        mode: SubagentMode,
    ) -> impl Iterator<Item = &'static SubagentCatalogEntry> + '_ {
        SUBAGENT_CATALOG
            .iter()
            .filter(move |entry| self.allows_delegation(entry.tool_name, mode))
    }

    pub(super) fn allows_delegation(&self, name: &str, mode: SubagentMode) -> bool {
        self.allows(name)
            || (mode == SubagentMode::Swarm
                && tool_class(name).is_some_and(|class| class.effect == ToolEffectKind::Read))
    }

    pub(crate) fn specs_with_subagents<'a>(
        &self,
        mode: Option<SubagentMode>,
        allowed_models: impl Fn(&str) -> &'a [ModelRoute],
    ) -> Vec<ToolSpec> {
        let mut specs = self.specs();
        specs.retain(|spec| {
            !is_subagent_tool_name(&spec.name) && !is_subagent_control_tool_name(&spec.name)
        });
        let Some(mode) = mode else { return specs };
        specs.extend(self.visible_delegates(mode).map(|entry| {
                let mut parameters = subagent_parameters_schema(entry.task_description);
                let allowed_models = allowed_models(entry.agent_name);
                let routes_description = if allowed_models.is_empty() {
                    "省略或传 null 使用默认路由。该专家的 allowed_models 为空，不能显式覆盖 model。"
                        .to_string()
                } else {
                    format!(
                        "省略或传 null 使用默认路由。仅可显式选择该专家的以下 provider/model 路由，首项为默认路由。\n{}",
                        allowed_models
                            .iter()
                            .map(ModelRoute::display_name)
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                };
                let description = &mut parameters["properties"]["model"]["description"];
                *description = Value::String(format!(
                    "{} {routes_description}",
                    description.as_str().expect("model description is a string")
                ));
                ToolSpec {
                    name: entry.tool_name.to_string(),
                    description: entry.tool_description.to_string(),
                    parameters,
                    strict: true,
                    origin: crate::request_builder::ToolOrigin::Builtin,
                }
            }));
        specs.extend(subagent_control_tool_specs(mode));
        specs
    }
}

pub(crate) enum ToolSubagentCall {
    Launch {
        agent_name: &'static str,
        invocation: SubagentInvocation,
    },
    Control(ToolSubagentControl),
    Send {
        session_id: String,
        message: String,
    },
}

impl ToolSubagentCall {
    pub(super) fn prepare(
        name: &str,
        args: &Value,
        mode: SubagentMode,
        parent_tool_call_id: Option<String>,
    ) -> Result<Self> {
        if let Some(agent_name) = agent_name_for_subagent_tool(name) {
            let input = normalize_subagent_input(name, args)?;
            let prompt = input.render_for_delegate(name);
            let model = input.model.as_deref().map(ModelRoute::parse).transpose()?;
            return Ok(Self::Launch {
                agent_name,
                invocation: SubagentInvocation {
                    input,
                    model,
                    prompt,
                    parent_tool_call_id,
                },
            });
        }
        if name == tool_names::TOOL_AGENT_SEND {
            let object = args
                .as_object()
                .ok_or_else(|| anyhow!("agent__send requires an object"))?;
            anyhow::ensure!(
                object.len() == 2,
                "agent__send requires session_id and message"
            );
            let session_id = args["session_id"]
                .as_str()
                .filter(|target| !target.trim().is_empty())
                .ok_or_else(|| anyhow!("session_id must not be empty"))?;
            let message = args["message"]
                .as_str()
                .ok_or_else(|| anyhow!("message must be a string"))?;
            return Ok(Self::Send {
                session_id: session_id.to_owned(),
                message: message.to_owned(),
            });
        }
        ToolSubagentControl::parse(name, args, mode).map(Self::Control)
    }
}

pub enum ToolSubagentControl {
    Jobs,
    StatusRun(String),
    StatusSession(String),
    Wait(String),
    Cancel(String),
}

impl ToolSubagentControl {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::Jobs => tool_names::TOOL_AGENT_JOBS,
            Self::StatusRun(_) | Self::StatusSession(_) => tool_names::TOOL_AGENT_STATUS,
            Self::Wait(_) => tool_names::TOOL_AGENT_WAIT,
            Self::Cancel(_) => tool_names::TOOL_AGENT_CANCEL,
        }
    }

    pub(crate) fn parse(name: &str, args: &Value, mode: SubagentMode) -> Result<Self> {
        match name {
            tool_names::TOOL_AGENT_JOBS => Ok(Self::Jobs),
            tool_names::TOOL_AGENT_STATUS if mode == SubagentMode::Swarm => {
                let (key, value) = swarm_status_selector(args)?;
                Ok(if key == "run_id" {
                    Self::StatusRun(value.to_owned())
                } else {
                    Self::StatusSession(value.to_owned())
                })
            }
            tool_names::TOOL_AGENT_STATUS => {
                Ok(Self::StatusRun(control_run_id(name, args)?.into()))
            }
            tool_names::TOOL_AGENT_WAIT => Ok(Self::Wait(control_run_id(name, args)?.into())),
            tool_names::TOOL_AGENT_CANCEL => Ok(Self::Cancel(control_run_id(name, args)?.into())),
            _ => bail!("unknown subagent control tool: {name}"),
        }
    }
}

fn control_run_id<'a>(tool_name: &str, args: &'a serde_json::Value) -> Result<&'a str> {
    args.get("run_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|run_id| !run_id.is_empty())
        .ok_or_else(|| anyhow!("{tool_name} requires non-empty run_id"))
}

fn swarm_status_selector(args: &serde_json::Value) -> Result<(&str, &str)> {
    let object = args
        .as_object()
        .ok_or_else(|| anyhow!("agent__status requires an object"))?;
    anyhow::ensure!(
        object.len() == 1,
        "agent__status requires exactly one of run_id or session_id"
    );
    let (key, value) = object.iter().next().expect("one selector");
    anyhow::ensure!(
        key == "run_id" || key == "session_id",
        "agent__status requires run_id or session_id"
    );
    let value = value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("agent__status requires a non-empty {key}"))?;
    Ok((key, value))
}

pub(crate) fn is_subagent_control_tool_name(name: &str) -> bool {
    matches!(
        name,
        tool_names::TOOL_AGENT_JOBS
            | tool_names::TOOL_AGENT_STATUS
            | tool_names::TOOL_AGENT_WAIT
            | tool_names::TOOL_AGENT_CANCEL
            | tool_names::TOOL_AGENT_SEND
    )
}

fn subagent_control_tool_specs(mode: SubagentMode) -> Vec<ToolSpec> {
    let mut specs = vec![
        ToolSpec {
            name: tool_names::TOOL_AGENT_JOBS.into(),
            description: if mode == SubagentMode::Swarm {
                "List root and all-depth swarm member identities and latest statuses."
            } else {
                "List subagent jobs for the current parent session, including active and terminal runs."
            }.into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }),
            strict: true,
            origin: crate::request_builder::ToolOrigin::Builtin,
        },
        ToolSpec {
            name: tool_names::TOOL_AGENT_STATUS.into(),
            description: if mode == SubagentMode::Swarm {
                "Get identity and status for a historical run_id or the latest state for a session_id, including the root. Supply exactly one selector."
            } else {
                "Get one existing subagent run by run_id without starting or taking over work."
            }.into(),
            parameters: if mode == SubagentMode::Swarm {
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "run_id": {"type": "string", "minLength": 1, "pattern": "\\S"},
                        "session_id": {"type": "string", "minLength": 1, "pattern": "\\S"}
                    },
                    "additionalProperties": false
                })
            } else {
                subagent_run_id_schema()
            },
            strict: mode != SubagentMode::Swarm,
            origin: crate::request_builder::ToolOrigin::Builtin,
        },
        ToolSpec {
            name: tool_names::TOOL_AGENT_WAIT.into(),
            description: "Bring one active background subagent run to the foreground and block until it reaches a terminal state.".into(),
            parameters: subagent_run_id_schema(),
            strict: true,
            origin: crate::request_builder::ToolOrigin::Builtin,
        },
        ToolSpec {
            name: tool_names::TOOL_AGENT_CANCEL.into(),
            description: "Request cancellation of one active subagent run by run_id.".into(),
            parameters: subagent_run_id_schema(),
            strict: true,
            origin: crate::request_builder::ToolOrigin::Builtin,
        },
    ];
    if mode == SubagentMode::Swarm {
        specs.push(ToolSpec {
            name: tool_names::TOOL_AGENT_SEND.into(),
            description: "Queue a message for a session_id in this swarm. Accepted means queued, not processed.".into(),
            parameters: serde_json::json!({"type":"object","properties":{
                "session_id":{"type":"string","minLength":1},
                "message":{"type":"string","minLength":1}
            },"required":["session_id","message"],"additionalProperties":false}),
            strict: true,
            origin: crate::request_builder::ToolOrigin::Builtin,
        });
    }
    specs
}

fn subagent_run_id_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "run_id": {"type": "string", "minLength": 1}
        },
        "required": ["run_id"],
        "additionalProperties": false
    })
}
