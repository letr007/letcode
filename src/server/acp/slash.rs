use agent_client_protocol::schema::v1::{
    AvailableCommand, AvailableCommandInput, AvailableCommandsUpdate, SessionUpdate,
    UnstructuredCommandInput,
};

use super::session_state::parse_reasoning_effort;
use crate::model::ModelReasoningEffort;
use crate::model::service_tier::FastModeTier;
use crate::session::SessionCommand;
use crate::session::permission::PermissionMode;

struct SlashCommand {
    name: &'static str,
    description: &'static str,
    hint: Option<&'static str>,
}

const COMMANDS: [SlashCommand; 10] = [
    SlashCommand {
        name: "permission",
        description: "Set the session permission mode",
        hint: Some("safe|default|auto|yolo"),
    },
    SlashCommand {
        name: "model",
        description: "Switch the model the session runs with",
        hint: Some("model id"),
    },
    SlashCommand {
        name: "reasoning",
        description: "Set the reasoning effort of the model the session runs with",
        hint: Some("off|none|minimal|low|medium|high|xhigh|max|persistent"),
    },
    SlashCommand {
        name: "init",
        description: "Create or refine AGENTS.md through a conversation",
        hint: None,
    },
    SlashCommand {
        name: "compact",
        description: "Compact the session context",
        hint: None,
    },
    SlashCommand {
        name: "fast",
        description: "Set the Fast service tier",
        hint: Some("fast|ultrafast|off"),
    },
    SlashCommand {
        name: "new",
        description: "Start a new session",
        hint: None,
    },
    SlashCommand {
        name: "resume",
        description: "Resume a session by id",
        hint: Some("session id"),
    },
    SlashCommand {
        name: "undo",
        description: "Undo the last turn",
        hint: None,
    },
    SlashCommand {
        name: "redo",
        description: "Redo the last undone turn",
        hint: None,
    },
];

pub(super) fn update() -> SessionUpdate {
    SessionUpdate::AvailableCommandsUpdate(AvailableCommandsUpdate::new(
        COMMANDS
            .iter()
            .map(|command| {
                let advertised = AvailableCommand::new(command.name, command.description);
                match command.hint {
                    Some(hint) => advertised.input(AvailableCommandInput::Unstructured(
                        UnstructuredCommandInput::new(hint),
                    )),
                    None => advertised,
                }
            })
            .collect(),
    ))
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum SlashRequest {
    Prompt,
    Init,
    Command(SessionCommand),
    Rejected(String),
}

pub(super) fn request(text: &str) -> SlashRequest {
    let mut words = text.split_whitespace();
    let Some(name) = words.next().and_then(|word| word.strip_prefix('/')) else {
        return SlashRequest::Prompt;
    };
    let Some(command) = COMMANDS.iter().find(|command| command.name == name) else {
        return match name {
            "help" | "?" | "exit" | "quit" | "perm" | "language" | "lang" | "agents" | "think"
            | "display" | "tools" | "tool-output" | "scrollbar" | "panel" | "theme" | "fake"
            | "redact" | "tree" | "rename" | "context" | "mcp" | "skill" | "config" | "status"
            | "child" | "btw" | "side" => {
                SlashRequest::Rejected(format!("/{name} is not available over ACP"))
            }
            _ => SlashRequest::Prompt,
        };
    };
    let parsed = match (name, words.next(), words.next()) {
        ("init", None, None) => return SlashRequest::Init,
        ("compact", None, None) => Some(SessionCommand::Compact),
        ("new", None, None) => Some(SessionCommand::NewSession),
        ("undo", None, None) => Some(SessionCommand::Undo),
        ("redo", None, None) => Some(SessionCommand::Redo),
        ("model", Some(id), None) => Some(SessionCommand::SetModel(id.into())),
        ("resume", Some(id), None) => Some(SessionCommand::ResumeSession(id.into())),
        ("permission", Some(mode), None) => {
            PermissionMode::parse(mode).map(SessionCommand::SetPermissionMode)
        }
        ("reasoning", Some(value), None) => match parse_reasoning_effort(value) {
            ModelReasoningEffort::Custom(ref name) if name != "persistent" => None,
            effort => Some(SessionCommand::SetReasoningEffort(effort)),
        },
        ("fast", Some(tier), None) if tier.eq_ignore_ascii_case("off") => {
            Some(SessionCommand::SetFastMode(None))
        }
        ("fast", Some(tier), None) => {
            FastModeTier::parse(tier).map(|tier| SessionCommand::SetFastMode(Some(tier)))
        }
        _ => None,
    };
    match parsed {
        Some(command) => SlashRequest::Command(command),
        None => SlashRequest::Rejected(usage(command)),
    }
}

fn usage(command: &SlashCommand) -> String {
    match (command.name, command.hint) {
        ("model", _) => "Usage: /model <id>".into(),
        ("resume", _) => "Usage: /resume <session_id>".into(),
        ("fast", Some(tiers)) => format!("Usage: /fast [{tiers}]"),
        (name, Some(values)) => format!("Usage: /{name} <{values}>"),
        (name, None) => format!("Usage: /{name}"),
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/server/acp/slash/slash_tests.rs"]
mod tests;
