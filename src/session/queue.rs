use super::engine::SessionEngineCommand;
use crate::agent::request_builder::ModelReasoningEffort;
use crate::configuration::ConfigUpdate;
use crate::model::fake::FakeClient;
use crate::model::service_tier::FastModeTier;
use crate::projection::user_content::UserMessageSubmission;
use crate::session::peer::PeerMessage;
use crate::session::permission::PermissionMode;
use std::sync::Arc;

pub(crate) type SessionQueue = Arc<Vec<SessionQueueItem>>;

#[derive(Clone, Debug)]
pub(crate) enum SessionQueueItem {
    Prompt(Arc<UserMessageSubmission>),
    Setting(Arc<SessionSetting>),
    Configuration,
    Peer(Arc<PeerMessage>),
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionSetting {
    SetModel(String),
    SetPermissionMode(PermissionMode),
    SetReasoningEffort(ModelReasoningEffort),
    SetFastMode(Option<FastModeTier>),
    SetFakeClient(Option<FakeClient>),
    ToggleFastMode,
    ToggleMcpServer(String),
    SetExpertAllowedModels {
        agent_name: String,
        model_ids: Vec<String>,
        fallback_to_main: Option<bool>,
        follow_main: Option<bool>,
    },
}

impl SessionQueueItem {
    pub(super) fn pending(command: &SessionEngineCommand) -> Option<Self> {
        use super::SessionCommand as Command;
        let request = match command {
            SessionEngineCommand::PeerMessage(message) => {
                return Some(Self::Peer(Arc::clone(message)));
            }
            SessionEngineCommand::ConfigUpdate(ConfigUpdate::Snapshot(_)) => {
                return Some(Self::Configuration);
            }
            SessionEngineCommand::Request(request) => request,
            _ => return None,
        };
        let change = match request {
            Command::SubmitPrompt(prompt) => return Some(Self::Prompt(Arc::new(prompt.clone()))),
            Command::SetModel(id) => SessionSetting::SetModel(id.clone()),
            Command::SetPermissionMode(mode) => SessionSetting::SetPermissionMode(*mode),
            Command::SetReasoningEffort(effort) => {
                SessionSetting::SetReasoningEffort(effort.clone())
            }
            Command::SetFastMode(tier) => SessionSetting::SetFastMode(*tier),
            Command::SetFakeClient(client) => SessionSetting::SetFakeClient(*client),
            Command::ToggleFastMode => SessionSetting::ToggleFastMode,
            Command::ToggleMcpServer(name) => SessionSetting::ToggleMcpServer(name.clone()),
            Command::SetExpertAllowedModels {
                agent_name,
                model_ids,
                fallback_to_main,
                follow_main,
            } => SessionSetting::SetExpertAllowedModels {
                agent_name: agent_name.clone(),
                model_ids: model_ids.clone(),
                fallback_to_main: *fallback_to_main,
                follow_main: *follow_main,
            },
            _ => return None,
        };
        Some(Self::Setting(Arc::new(change)))
    }

    pub(super) fn is_change(&self) -> bool {
        matches!(self, Self::Setting(_) | Self::Configuration)
    }
}
