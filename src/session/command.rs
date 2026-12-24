//! Inbound commands from any frontend into the session backend.
//!
//! Keep this enum free of presentation types (no ratatui, no layout). CLI, TUI,
//! and future GUI should all map user intent onto these variants.

use crate::command::ChildNavigation;
use crate::fast_mode::FastModeTier;
use crate::permission::PermissionMode;
use crate::request_builder::ModelReasoningEffort;
use crate::user_content::UserMessageSubmission;

/// A frontend request to mutate or query the active session.
///
/// This is the stable FE→BE command surface. TUI historically called the same
/// shape `RuntimeCommand`; that name remains as a compatibility alias.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActiveTurnCommandDisposition {
    QueuePrompt,
    Immediate,
    Defer,
    Reject,
    Interrupt,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionCommand {
    SubmitPrompt(UserMessageSubmission),
    RunShell {
        id: String,
        command: String,
    },
    CancelShell {
        id: String,
    },
    SubmitPromptFromHistory {
        target_entry_id: String,
        prompt: UserMessageSubmission,
    },
    CancelQueuedPrompt(String),
    Compact,
    ShowHistoryTree,
    SelectHistoryEntry {
        entry_id: String,
    },
    Undo,
    Redo,
    NavigateHistory {
        target_entry_id: String,
    },
    ViewChild {
        navigation: ChildNavigation,
        /// Optional anchor for next/prev navigation within the child list.
        anchor_child_session_id: Option<String>,
    },
    ViewParent,
    SetPermissionMode(PermissionMode),
    SetModel(String),
    SetExpertAllowedModels {
        agent_name: String,
        model_ids: Vec<String>,
        fallback_to_main: Option<bool>,
    },
    ToggleFastMode,
    SetFastMode(Option<FastModeTier>),
    SetReasoningEffort(ModelReasoningEffort),
    SetFakeClient(Option<crate::fake::FakeClient>),
    ResumeSession(String),
    RenameSession(String),
    NewSession,
    ToggleMcpServer(String),
    Interrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CommandSchedule {
    pub(crate) idle: bool,
    pub(crate) active_turn: ActiveTurnCommandDisposition,
}

impl SessionCommand {
    pub(crate) fn schedule(&self) -> CommandSchedule {
        let (idle, active_turn) = match self {
            Self::SubmitPrompt(_) => (false, ActiveTurnCommandDisposition::QueuePrompt),
            Self::SubmitPromptFromHistory { .. } => (false, ActiveTurnCommandDisposition::Reject),
            Self::ViewChild { .. } | Self::ViewParent => {
                (true, ActiveTurnCommandDisposition::Immediate)
            }
            Self::CancelQueuedPrompt(_) | Self::RunShell { .. } | Self::CancelShell { .. } => {
                (false, ActiveTurnCommandDisposition::Immediate)
            }
            Self::SetPermissionMode(_)
            | Self::ToggleFastMode
            | Self::SetFastMode(_)
            | Self::SetReasoningEffort(_)
            | Self::SetFakeClient(_) => (true, ActiveTurnCommandDisposition::Defer),
            Self::RenameSession(_) => (true, ActiveTurnCommandDisposition::Immediate),
            Self::SetModel(_) | Self::SetExpertAllowedModels { .. } | Self::ToggleMcpServer(_) => {
                (false, ActiveTurnCommandDisposition::Defer)
            }
            Self::Interrupt => (false, ActiveTurnCommandDisposition::Interrupt),
            Self::Compact | Self::ResumeSession(_) | Self::NewSession => {
                (false, ActiveTurnCommandDisposition::Reject)
            }
            Self::ShowHistoryTree
            | Self::SelectHistoryEntry { .. }
            | Self::Undo
            | Self::Redo
            | Self::NavigateHistory { .. } => (true, ActiveTurnCommandDisposition::Reject),
        };
        CommandSchedule { idle, active_turn }
    }

    pub(crate) fn active_turn_disposition(&self) -> ActiveTurnCommandDisposition {
        self.schedule().active_turn
    }

    /// Map a shared slash/line [`crate::command::CommandIntent`] into a session
    /// command when the intent is backend-owned. Presentation-only intents
    /// (`Help`, browse UIs, local display toggles) return `None`.
    pub fn from_command_intent(intent: crate::command::CommandIntent) -> Option<Self> {
        use crate::command::CommandIntent;
        use crate::user_content::UserMessageSubmission;

        match intent {
            CommandIntent::Language(_) => None,
            CommandIntent::Prompt(text) => {
                // Stable FE→BE shape: id + content (text/attachments live on content).
                let id = format!(
                    "cmd-prompt-{}",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                );
                Some(Self::SubmitPrompt(UserMessageSubmission::new(
                    id,
                    crate::user_content::UserMessageContent::from(text),
                )))
            }
            CommandIntent::Compact => Some(Self::Compact),
            CommandIntent::Tree => Some(Self::ShowHistoryTree),
            CommandIntent::Undo => Some(Self::Undo),
            CommandIntent::Redo => Some(Self::Redo),
            CommandIntent::Child(nav) => Some(Self::ViewChild {
                navigation: nav,
                anchor_child_session_id: None,
            }),
            CommandIntent::PermissionSet(mode) => Some(Self::SetPermissionMode(mode)),
            CommandIntent::ModelSet(model) => Some(Self::SetModel(model)),
            CommandIntent::FastSet(tier) => Some(Self::SetFastMode(tier)),
            CommandIntent::ReasoningSet(effort) => Some(Self::SetReasoningEffort(effort)),
            CommandIntent::Fake(crate::command::FakeCommand::Set(client)) => {
                Some(Self::SetFakeClient(client))
            }
            CommandIntent::Resume(id) => Some(Self::ResumeSession(id)),
            CommandIntent::Rename(Some(title)) => Some(Self::RenameSession(title)),
            CommandIntent::Rename(None) => None,
            CommandIntent::NewSession => Some(Self::NewSession),
            CommandIntent::Help
            | CommandIntent::Exit
            | CommandIntent::PermissionShow
            | CommandIntent::ModelShow
            | CommandIntent::AgentsShow
            | CommandIntent::FastShow
            | CommandIntent::ReasoningShow
            | CommandIntent::DisplayShow
            | CommandIntent::DisplaySet(_)
            | CommandIntent::ToolsShow
            | CommandIntent::ToolsSet(_)
            | CommandIntent::TranscriptScrollbarSet(_)
            | CommandIntent::PanelSet(_)
            | CommandIntent::Theme(_)
            | CommandIntent::ToggleRedact
            | CommandIntent::Fake(crate::command::FakeCommand::Show)
            | CommandIntent::ResumeShow
            | CommandIntent::ContextBrowse
            | CommandIntent::McpBrowse
            | CommandIntent::SkillBrowse
            | CommandIntent::ConfigShow
            | CommandIntent::UsageStats => None,
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/command/tests.rs"]
mod tests;
