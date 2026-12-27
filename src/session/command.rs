use crate::agent::request_builder::ModelReasoningEffort;
use crate::model::service_tier::FastModeTier;
use crate::projection::user_content::UserMessageSubmission;
use crate::session::permission::PermissionMode;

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
        follow_main: Option<bool>,
    },
    ToggleFastMode,
    SetFastMode(Option<FastModeTier>),
    SetReasoningEffort(ModelReasoningEffort),
    SetFakeClient(Option<crate::model::fake::FakeClient>),
    ResumeSession(String),
    RenameSession(String),
    NewSession,
    ToggleMcpServer(String),
    Interrupt,
}

impl SessionCommand {
    pub(crate) fn active_turn_disposition(&self) -> ActiveTurnCommandDisposition {
        use ActiveTurnCommandDisposition as Disposition;
        match self {
            Self::SubmitPrompt(_) => Disposition::QueuePrompt,
            Self::Interrupt => Disposition::Interrupt,
            Self::ViewChild { .. }
            | Self::ViewParent
            | Self::CancelQueuedPrompt(_)
            | Self::RunShell { .. }
            | Self::CancelShell { .. }
            | Self::RenameSession(_) => Disposition::Immediate,
            Self::SetPermissionMode(_)
            | Self::ToggleFastMode
            | Self::SetFastMode(_)
            | Self::SetReasoningEffort(_)
            | Self::SetFakeClient(_)
            | Self::SetModel(_)
            | Self::SetExpertAllowedModels { .. }
            | Self::ToggleMcpServer(_) => Disposition::Defer,
            Self::Compact
            | Self::ResumeSession(_)
            | Self::NewSession
            | Self::SubmitPromptFromHistory { .. }
            | Self::ShowHistoryTree
            | Self::SelectHistoryEntry { .. }
            | Self::Undo
            | Self::Redo
            | Self::NavigateHistory { .. } => Disposition::Reject,
        }
    }
}
