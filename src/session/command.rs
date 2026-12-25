//! Inbound commands from any frontend into the session backend.
//!
//! Keep this enum free of presentation types (no ratatui, no layout). CLI, TUI,
//! and future GUI should all map user intent onto these variants.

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
pub enum ChildNavigation {
    Toggle,
    First,
    Next,
    Prev,
    List,
    Session(String),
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
}

#[cfg(test)]
#[path = "../../tests/internal/session/command/tests.rs"]
mod tests;
