use crate::agent::request_builder::ModelReasoningEffort;
use crate::configuration::PermissionMode;
use crate::model::service_tier::FastModeTier;
use crate::projection::user_content::{UserMessageContent, UserMessageSubmission};
use crate::session::{ChildNavigation, SessionCommand};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandMetadata {
    pub name: &'static str,
    pub insert_text: &'static str,
    pub description_key: &'static str,
    pub usage: &'static str,
    pub visible_in_slash: bool,
    pub visible_in_help: bool,
    pub visible_in_summary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DisplayMode {
    Result,
    Compact,
    Standard,
    #[default]
    Full,
}

impl DisplayMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Result => "result",
            Self::Compact => "compact",
            Self::Standard => "standard",
            Self::Full => "full",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "0" | "result" | "minimal" | "live" => Some(Self::Result),
            "1" | "compact" => Some(Self::Compact),
            "2" | "standard" | "normal" => Some(Self::Standard),
            "3" | "full" | "detailed" | "expanded" => Some(Self::Full),
            _ => None,
        }
    }

    pub const fn thoughts(self) -> ThoughtsDisplayMode {
        match self {
            Self::Result => ThoughtsDisplayMode::Result,
            Self::Compact => ThoughtsDisplayMode::Compact,
            Self::Standard => ThoughtsDisplayMode::Scroll,
            Self::Full => ThoughtsDisplayMode::Full,
        }
    }

    pub const fn tools(self) -> ToolsDisplayMode {
        match self {
            Self::Result => ToolsDisplayMode::Result,
            Self::Compact => ToolsDisplayMode::Compact,
            Self::Standard | Self::Full => ToolsDisplayMode::Detailed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ToolsDisplayMode {
    Result,
    Compact,
    #[default]
    Detailed,
}

impl ToolsDisplayMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Result => "result",
            Self::Compact => "compact",
            Self::Detailed => "detailed",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "0" | "result" | "live" | "minimal" => Some(Self::Result),
            "1" | "compact" | "collapsed" | "off" | "truncated" => Some(Self::Compact),
            "2" | "detailed" | "full" | "expanded" | "on" => Some(Self::Detailed),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscriptScrollbarMode {
    Toggle,
    Visible,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelMode {
    Toggle,
    Visible,
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThoughtsDisplayMode {
    Result,
    Compact,
    Titles,
    Scroll,
    #[default]
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[derive(Default)]
pub enum ThemeName {
    #[default]
    Dark,
    Plain,
    Glass,
    Wireframe,
    Rainbow,
    Light,
}

impl ThemeName {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "dark",
            Self::Plain => "plain",
            Self::Glass => "glass",
            Self::Wireframe => "wireframe",
            Self::Rainbow => "rainbow",
            Self::Light => "light",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "dark" | "default" => Some(Self::Dark),
            "plain" => Some(Self::Plain),
            "glass" | "transparent" => Some(Self::Glass),
            "wireframe" => Some(Self::Wireframe),
            "rainbow" => Some(Self::Rainbow),
            "light" => Some(Self::Light),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeCommand {
    Show,
    Set(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FakeCommand {
    Show,
    Set(Option<crate::model::fake::FakeClient>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandIntent {
    Prompt(String),
    Init,
    Language(Option<String>),
    Help,
    Exit,
    PermissionShow,
    PermissionSet(PermissionMode),
    ModelShow,
    ModelSet(String),
    AgentsShow,
    FastShow,
    FastSet(Option<FastModeTier>),
    ReasoningShow,
    ReasoningSet(ModelReasoningEffort),
    TogglePersistent,
    DisplayShow,
    DisplaySet(DisplayMode),
    ToolsShow,
    ToolsSet(ToolsDisplayMode),
    TranscriptScrollbarSet(TranscriptScrollbarMode),
    PanelSet(PanelMode),
    Theme(ThemeCommand),
    Fake(FakeCommand),
    ToggleRedact,
    Compact,
    Tree,
    Undo,
    Redo,
    ResumeShow,
    Resume(String),
    Rename(Option<String>),
    NewSession,
    ContextBrowse,
    Side(String),
    McpBrowse,
    SkillBrowse,
    ConfigShow,
    UsageStats,
    Child(ChildNavigation),
}

impl CommandIntent {
    pub(crate) fn into_session_command(self) -> Option<SessionCommand> {
        let submit = |content| {
            let id = format!(
                "cmd-prompt-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            );
            Some(SessionCommand::SubmitPrompt(UserMessageSubmission::new(
                id, content,
            )))
        };
        match self {
            Self::Prompt(text) => submit(UserMessageContent::from(text)),
            Self::Init => submit(crate::agent::init_message()),
            Self::Compact => Some(SessionCommand::Compact),
            Self::Tree => Some(SessionCommand::ShowHistoryTree),
            Self::Undo => Some(SessionCommand::Undo),
            Self::Redo => Some(SessionCommand::Redo),
            Self::Child(nav) => Some(SessionCommand::ViewChild {
                navigation: nav,
                anchor_child_session_id: None,
            }),
            Self::PermissionSet(mode) => Some(SessionCommand::SetPermissionMode(mode)),
            Self::ModelSet(model) => Some(SessionCommand::SetModel(model)),
            Self::FastSet(tier) => Some(SessionCommand::SetFastMode(tier)),
            Self::ReasoningSet(effort) => Some(SessionCommand::SetReasoningEffort(effort)),
            Self::Fake(FakeCommand::Set(client)) => Some(SessionCommand::SetFakeClient(client)),
            Self::Resume(id) => Some(SessionCommand::ResumeSession(id)),
            Self::Rename(Some(title)) => Some(SessionCommand::RenameSession(title)),
            Self::NewSession => Some(SessionCommand::NewSession),
            Self::Language(_)
            | Self::Help
            | Self::Exit
            | Self::PermissionShow
            | Self::ModelShow
            | Self::AgentsShow
            | Self::FastShow
            | Self::ReasoningShow
            | Self::TogglePersistent
            | Self::DisplayShow
            | Self::DisplaySet(_)
            | Self::ToolsShow
            | Self::ToolsSet(_)
            | Self::TranscriptScrollbarSet(_)
            | Self::PanelSet(_)
            | Self::Theme(_)
            | Self::ToggleRedact
            | Self::Fake(FakeCommand::Show)
            | Self::ResumeShow
            | Self::Rename(None)
            | Self::ContextBrowse
            | Self::Side(_)
            | Self::McpBrowse
            | Self::SkillBrowse
            | Self::ConfigShow
            | Self::UsageStats => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandParseError {
    key: String,
    args: Vec<(String, String)>,
}

impl CommandParseError {
    fn new(message: impl Into<String>) -> Self {
        let message = message.into();
        if let Some(command) = message
            .strip_prefix("Unknown command: ")
            .and_then(|value| value.strip_suffix(". Type /help for available local commands."))
        {
            return Self::unknown_command(command);
        }
        if let Some(usage) = message.strip_prefix("Usage: ") {
            return Self::usage(usage);
        }
        Self::with_args("parse.literal", [("message", message.as_str())])
    }

    fn unknown_command(command: &str) -> Self {
        Self::with_args("parse.unknown_command", [("command", command)])
    }

    fn usage(usage: &str) -> Self {
        Self::with_args("parse.usage", [("usage", usage)])
    }

    fn with_args<const N: usize>(key: &str, args: [(&str, &str); N]) -> Self {
        Self {
            key: key.to_string(),
            args: args
                .into_iter()
                .map(|(name, value)| (name.to_string(), value.to_string()))
                .collect(),
        }
    }

    #[cfg(test)]
    pub fn key(&self) -> &str {
        &self.key
    }

    #[cfg(test)]
    pub fn args(&self) -> &[(String, String)] {
        &self.args
    }

    pub fn render_with(&self, format: impl Fn(&str, &[(&str, &str)]) -> String) -> String {
        let args = self
            .args
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect::<Vec<_>>();
        format(&self.key, &args)
    }
}

const COMMANDS: &[CommandMetadata] = &[
    CommandMetadata {
        name: "/help",
        insert_text: "/help",
        description_key: "command.help",
        usage: "/help",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/?",
        insert_text: "/?",
        description_key: "command.help",
        usage: "/?",
        visible_in_slash: false,
        visible_in_help: true,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/exit",
        insert_text: "/exit",
        description_key: "command.exit",
        usage: "/exit",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/quit",
        insert_text: "/quit",
        description_key: "command.exit",
        usage: "/quit",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/permission",
        insert_text: "/permission ",
        description_key: "command.permission",
        usage: "/permission <safe|default|auto|yolo>",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/perm",
        insert_text: "/perm ",
        description_key: "command.permission",
        usage: "/perm <safe|default|auto|yolo>",
        visible_in_slash: false,
        visible_in_help: true,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/language",
        insert_text: "/language ",
        description_key: "command.language",
        usage: "/language [en|zh-CN]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/lang",
        insert_text: "/lang ",
        description_key: "command.language",
        usage: "/lang [en|zh-CN]",
        visible_in_slash: false,
        visible_in_help: true,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/model",
        insert_text: "/model ",
        description_key: "command.model",
        usage: "/model <id>",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/agents",
        insert_text: "/agents",
        description_key: "command.agents",
        usage: "/agents",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/fast",
        insert_text: "/fast",
        description_key: "command.fast",
        usage: "/fast [fast|ultrafast|off]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/persistent",
        insert_text: "/persistent",
        description_key: "command.persistent",
        usage: "/persistent",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/reasoning",
        insert_text: "/reasoning ",
        description_key: "command.reasoning",
        usage: "/reasoning <off|none|minimal|low|medium|high|xhigh|max|persistent>",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/think",
        insert_text: "/think ",
        description_key: "command.reasoning",
        usage: "/think <off|none|minimal|low|medium|high|xhigh|max|persistent>",
        visible_in_slash: false,
        visible_in_help: true,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/display",
        insert_text: "/display ",
        description_key: "command.display",
        usage: "/display [result|compact|standard|full]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/tools",
        insert_text: "/tools",
        description_key: "command.tools",
        usage: "/tools <result|compact|detailed>",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/tool-output",
        insert_text: "/tool-output",
        description_key: "command.tools",
        usage: "/tool-output <compact|detailed>",
        visible_in_slash: false,
        visible_in_help: false,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/scrollbar",
        insert_text: "/scrollbar ",
        description_key: "command.scrollbar",
        usage: "/scrollbar [on|off]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/panel",
        insert_text: "/panel ",
        description_key: "command.panel",
        usage: "/panel [on|off]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/theme",
        insert_text: "/theme ",
        description_key: "command.theme",
        usage: "/theme [dark|plain|glass|wireframe|rainbow|light|<themes/*.toml>]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/fake",
        insert_text: "/fake ",
        description_key: "command.fake",
        usage: "/fake [auto|codex|anthropic|antigravity|off]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/redact",
        insert_text: "/redact",
        description_key: "command.redact",
        usage: "/redact",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/compact",
        insert_text: "/compact",
        description_key: "command.compact",
        usage: "/compact",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/tree",
        insert_text: "/tree",
        description_key: "command.tree",
        usage: "/tree",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/undo",
        insert_text: "/undo",
        description_key: "command.undo",
        usage: "/undo",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/redo",
        insert_text: "/redo",
        description_key: "command.redo",
        usage: "/redo",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/resume",
        insert_text: "/resume ",
        description_key: "command.resume",
        usage: "/resume <session_id>",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/rename",
        insert_text: "/rename ",
        description_key: "command.rename",
        usage: "/rename [title]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/init",
        insert_text: "/init",
        description_key: "command.init",
        usage: "/init",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/new",
        insert_text: "/new",
        description_key: "command.new",
        usage: "/new",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/context",
        insert_text: "/context",
        description_key: "command.context",
        usage: "/context",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/mcp",
        insert_text: "/mcp",
        description_key: "command.mcp",
        usage: "/mcp",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/skill",
        insert_text: "/skill",
        description_key: "command.skill",
        usage: "/skill",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/config",
        insert_text: "/config",
        description_key: "command.config",
        usage: "/config",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/status",
        insert_text: "/status",
        description_key: "command.status",
        usage: "/status",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
    CommandMetadata {
        name: "/btw",
        insert_text: "/btw ",
        description_key: "command.btw",
        usage: "/btw [question]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/side",
        insert_text: "/side ",
        description_key: "command.btw",
        usage: "/side [question]",
        visible_in_slash: true,
        visible_in_help: false,
        visible_in_summary: false,
    },
    CommandMetadata {
        name: "/child",
        insert_text: "/child",
        description_key: "command.child",
        usage: "/child [list|first|next|prev|session_id]",
        visible_in_slash: true,
        visible_in_help: true,
        visible_in_summary: true,
    },
];

pub fn command_metadata() -> &'static [CommandMetadata] {
    COMMANDS
}

pub fn visible_in_tui(command: &CommandMetadata) -> bool {
    !matches!(command.name, "/tools" | "/tool-output")
}

pub fn parse_command(input: &str) -> Result<CommandIntent, CommandParseError> {
    let trimmed = input.trim();

    if trimmed.is_empty() {
        return Ok(CommandIntent::Prompt(String::new()));
    }

    if trimmed.eq_ignore_ascii_case("exit") || trimmed.eq_ignore_ascii_case("quit") {
        return Ok(CommandIntent::Exit);
    }

    if !trimmed.starts_with('/') {
        return Ok(CommandIntent::Prompt(trimmed.to_string()));
    }

    let parts = trimmed.split_whitespace().collect::<Vec<_>>();
    let Some(name) = parts.first().copied() else {
        return Ok(CommandIntent::Prompt(String::new()));
    };
    let name = name.to_ascii_lowercase();

    if parts[0] != name {
        return Err(CommandParseError::unknown_command(parts[0]));
    }

    match name.as_str() {
        "/help" | "/?" => expect_no_extra_args(&parts, name.as_str(), CommandIntent::Help),
        "/language" | "/lang" => parse_language(&parts),
        "/exit" | "/quit" => expect_no_extra_args(&parts, name.as_str(), CommandIntent::Exit),
        "/permission" | "/perm" => parse_permission(&parts),
        "/model" => parse_model(&parts),
        "/agents" => expect_no_extra_args(&parts, "/agents", CommandIntent::AgentsShow),
        "/fast" => parse_fast(&parts),
        "/persistent" => {
            expect_no_extra_args(&parts, "/persistent", CommandIntent::TogglePersistent)
        }
        "/reasoning" | "/think" => parse_reasoning(&parts),
        "/display" => parse_display(&parts),
        "/tools" | "/tool-output" => parse_tools(&parts),
        "/scrollbar" => parse_transcript_scrollbar(&parts),
        "/panel" => parse_panel(&parts),
        "/theme" => parse_theme(&parts),
        "/fake" => parse_fake(&parts),
        "/redact" => expect_no_extra_args(&parts, "/redact", CommandIntent::ToggleRedact),
        "/compact" => expect_no_extra_args(&parts, "/compact", CommandIntent::Compact),
        "/tree" => expect_no_extra_args(&parts, "/tree", CommandIntent::Tree),
        "/undo" => expect_no_extra_args(&parts, "/undo", CommandIntent::Undo),
        "/redo" => expect_no_extra_args(&parts, "/redo", CommandIntent::Redo),
        "/resume" => parse_resume(&parts),
        "/rename" => parse_rename(&parts),
        "/init" => expect_no_extra_args(&parts, "/init", CommandIntent::Init),
        "/new" => expect_no_extra_args(&parts, "/new", CommandIntent::NewSession),
        "/context" => expect_no_extra_args(&parts, "/context", CommandIntent::ContextBrowse),
        "/mcp" => expect_no_extra_args(&parts, "/mcp", CommandIntent::McpBrowse),
        "/skill" => expect_no_extra_args(&parts, "/skill", CommandIntent::SkillBrowse),
        "/config" => expect_no_extra_args(&parts, "/config", CommandIntent::ConfigShow),
        "/status" => expect_no_extra_args(&parts, "/status", CommandIntent::UsageStats),
        "/btw" | "/side" => Ok(CommandIntent::Side(
            trimmed[name.len()..].trim_start().to_owned(),
        )),
        "/child" => parse_child_navigation(&parts),
        _ => Err(CommandParseError::unknown_command(parts[0])),
    }
}

fn parse_language(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/language"] | ["/lang"] => Ok(CommandIntent::Language(None)),
        ["/language", value] | ["/lang", value] => {
            Ok(CommandIntent::Language(Some((*value).to_string())))
        }
        [name, ..] => Err(CommandParseError::usage(&format!("{name} [en|zh-CN]"))),
        _ => unreachable!(),
    }
}

fn expect_no_extra_args(
    parts: &[&str],
    usage: &str,
    intent: CommandIntent,
) -> Result<CommandIntent, CommandParseError> {
    if parts.len() == 1 {
        Ok(intent)
    } else {
        Err(CommandParseError::usage(usage))
    }
}

fn parse_permission(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/permission"] | ["/perm"] => Ok(CommandIntent::PermissionShow),
        ["/permission", mode] | ["/perm", mode] => match parse_permission_mode(mode) {
            Some(mode) => Ok(CommandIntent::PermissionSet(mode)),
            None => Err(CommandParseError::with_args(
                "parse.unknown_permission_mode",
                [("mode", mode)],
            )),
        },
        ["/permission", ..] => Err(CommandParseError::new(
            "Usage: /permission <safe|default|auto|yolo>",
        )),
        ["/perm", ..] => Err(CommandParseError::new(
            "Usage: /perm <safe|default|auto|yolo>",
        )),
        _ => unreachable!(),
    }
}

fn parse_model(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/model"] => Ok(CommandIntent::ModelShow),
        ["/model", model_id] => Ok(CommandIntent::ModelSet((*model_id).to_string())),
        ["/model", ..] => Err(CommandParseError::new("Usage: /model <id>")),
        _ => unreachable!(),
    }
}

fn parse_fast(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/fast"] => Ok(CommandIntent::FastShow),
        ["/fast", value] => match value.trim().to_ascii_lowercase().as_str() {
            "off" => Ok(CommandIntent::FastSet(None)),
            _ => FastModeTier::parse(value).map_or_else(
                || {
                    Err(CommandParseError::with_args(
                        "parse.unknown_fast_tier",
                        [("tier", value)],
                    ))
                },
                |tier| Ok(CommandIntent::FastSet(Some(tier))),
            ),
        },
        ["/fast", ..] => Err(CommandParseError::new("Usage: /fast [fast|ultrafast|off]")),
        _ => unreachable!(),
    }
}

fn parse_reasoning(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/reasoning"] | ["/think"] => Ok(CommandIntent::ReasoningShow),
        ["/reasoning", value] | ["/think", value] => match parse_reasoning_effort(value) {
            Some(effort) => Ok(CommandIntent::ReasoningSet(effort)),
            None => Err(CommandParseError::with_args(
                "parse.unknown_reasoning_effort",
                [("value", value.trim())],
            )),
        },
        ["/reasoning", ..] => Err(CommandParseError::new(
            "Usage: /reasoning <off|none|minimal|low|medium|high|xhigh|max|persistent>",
        )),
        ["/think", ..] => Err(CommandParseError::new(
            "Usage: /think <off|none|minimal|low|medium|high|xhigh|max|persistent>",
        )),
        _ => unreachable!(),
    }
}

fn parse_display(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/display"] => Ok(CommandIntent::DisplayShow),
        ["/display", value] => match DisplayMode::parse(value) {
            Some(mode) => Ok(CommandIntent::DisplaySet(mode)),
            None => Err(CommandParseError::new(
                "Usage: /display <result|compact|standard|full>",
            )),
        },
        ["/display", ..] => Err(CommandParseError::new(
            "Usage: /display <result|compact|standard|full>",
        )),
        _ => unreachable!(),
    }
}

fn parse_tools(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/tools" | "/tool-output"] => Ok(CommandIntent::ToolsShow),
        ["/tools" | "/tool-output", value] => match ToolsDisplayMode::parse(value) {
            Some(mode) => Ok(CommandIntent::ToolsSet(mode)),
            None => Err(CommandParseError::with_args("parse.unknown_tools", [])),
        },
        ["/tools", ..] => Err(CommandParseError::new(
            "Usage: /tools <result|compact|detailed>",
        )),
        ["/tool-output", ..] => Err(CommandParseError::new(
            "Usage: /tool-output <compact|detailed>",
        )),
        _ => unreachable!(),
    }
}

fn parse_transcript_scrollbar(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/scrollbar"] => Ok(CommandIntent::TranscriptScrollbarSet(
            TranscriptScrollbarMode::Toggle,
        )),
        ["/scrollbar", value] => match parse_transcript_scrollbar_mode(value) {
            Some(mode) => Ok(CommandIntent::TranscriptScrollbarSet(mode)),
            None => Err(CommandParseError::with_args("parse.unknown_scrollbar", [])),
        },
        ["/scrollbar", ..] => Err(CommandParseError::new("Usage: /scrollbar [on|off]")),
        _ => unreachable!(),
    }
}

fn parse_panel(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/panel"] => Ok(CommandIntent::PanelSet(PanelMode::Toggle)),
        ["/panel", value] => match value.to_ascii_lowercase().as_str() {
            "on" | "show" | "visible" => Ok(CommandIntent::PanelSet(PanelMode::Visible)),
            "off" | "hide" | "hidden" => Ok(CommandIntent::PanelSet(PanelMode::Hidden)),
            _ => Err(CommandParseError::with_args("parse.unknown_panel", [])),
        },
        ["/panel", ..] => Err(CommandParseError::new("Usage: /panel [on|off]")),
        _ => unreachable!(),
    }
}

fn parse_theme(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/theme"] => Ok(CommandIntent::Theme(ThemeCommand::Show)),
        ["/theme", value] => match normalize_theme_command_id(value) {
            Some(theme) => Ok(CommandIntent::Theme(ThemeCommand::Set(theme))),
            None => Err(CommandParseError::with_args("parse.unknown_theme", [])),
        },
        ["/theme", ..] => Err(CommandParseError::new(
            "Usage: /theme <dark|plain|glass|wireframe|rainbow|light|<themes/*.toml>>",
        )),
        _ => unreachable!(),
    }
}

fn normalize_theme_command_id(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(builtin) = ThemeName::parse(trimmed) {
        return Some(builtin.as_str().to_string());
    }
    let id = trimmed.to_ascii_lowercase();
    let id = match id.as_str() {
        "tokyo-night" | "tokyo_night" => "tokyonight-night".to_string(),
        _ => id,
    };
    if id
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        Some(id)
    } else {
        None
    }
}

fn parse_fake(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/fake"] => Ok(CommandIntent::Fake(FakeCommand::Show)),
        ["/fake", value] => match crate::model::fake::FakeClient::parse_setting(value) {
            Some(client) => Ok(CommandIntent::Fake(FakeCommand::Set(client))),
            None => Err(CommandParseError::with_args(
                "parse.unknown_fake",
                [("value", *value)],
            )),
        },
        ["/fake", ..] => Err(CommandParseError::new(format!(
            "Usage: /fake [{}]",
            crate::model::fake::FakeClient::MODE_VALUES
        ))),
        _ => unreachable!(),
    }
}

fn parse_resume(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/resume"] => Ok(CommandIntent::ResumeShow),
        ["/resume", session_id] => Ok(CommandIntent::Resume((*session_id).to_string())),
        ["/resume", ..] => Err(CommandParseError::new("Usage: /resume <session_id>")),
        _ => unreachable!(),
    }
}

fn parse_rename(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/rename"] => Ok(CommandIntent::Rename(None)),
        ["/rename", title @ ..] => Ok(CommandIntent::Rename(Some(title.join(" ")))),
        _ => unreachable!(),
    }
}

fn parse_child_navigation(parts: &[&str]) -> Result<CommandIntent, CommandParseError> {
    match parts {
        ["/child"] => Ok(CommandIntent::Child(ChildNavigation::Toggle)),
        ["/child", value] => match value.to_ascii_lowercase().as_str() {
            "first" => Ok(CommandIntent::Child(ChildNavigation::First)),
            "next" => Ok(CommandIntent::Child(ChildNavigation::Next)),
            "prev" | "previous" => Ok(CommandIntent::Child(ChildNavigation::Prev)),
            "list" => Ok(CommandIntent::Child(ChildNavigation::List)),
            _ => Ok(CommandIntent::Child(ChildNavigation::Session(
                (*value).into(),
            ))),
        },
        ["/child", ..] => Err(CommandParseError::new(
            "Usage: /child [list|first|next|prev|session_id]",
        )),
        _ => unreachable!(),
    }
}

fn parse_permission_mode(value: &str) -> Option<PermissionMode> {
    PermissionMode::parse(value)
}

pub fn parse_reasoning_effort(value: &str) -> Option<ModelReasoningEffort> {
    match value.trim().to_ascii_lowercase().as_str() {
        "off" | "none" => Some(ModelReasoningEffort::None),
        "minimal" => Some(ModelReasoningEffort::Minimal),
        "low" => Some(ModelReasoningEffort::Low),
        "medium" => Some(ModelReasoningEffort::Medium),
        "high" => Some(ModelReasoningEffort::High),
        "xhigh" | "x-high" | "extra-high" => Some(ModelReasoningEffort::Xhigh),
        "max" => Some(ModelReasoningEffort::Max),
        "persistent" => Some(ModelReasoningEffort::Custom("persistent".into())),
        _ => None,
    }
}

fn parse_transcript_scrollbar_mode(value: &str) -> Option<TranscriptScrollbarMode> {
    if value.eq_ignore_ascii_case("on")
        || value.eq_ignore_ascii_case("show")
        || value.eq_ignore_ascii_case("visible")
    {
        Some(TranscriptScrollbarMode::Visible)
    } else if value.eq_ignore_ascii_case("off")
        || value.eq_ignore_ascii_case("hide")
        || value.eq_ignore_ascii_case("hidden")
    {
        Some(TranscriptScrollbarMode::Hidden)
    } else {
        None
    }
}

#[cfg(test)]
#[path = "../../tests/internal/frontend/command/command_tests.rs"]
mod tests;
