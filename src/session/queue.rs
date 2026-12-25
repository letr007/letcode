use super::engine::SessionEngineCommand;
use crate::configuration::ConfigUpdate;
use crate::fake::FakeClient;
use crate::fast_mode::FastModeTier;
use crate::peer::PeerMessage;
use crate::permission::PermissionMode;
use crate::request_builder::ModelReasoningEffort;
use crate::user_content::UserMessageSubmission;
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
    },
}

impl SessionQueueItem {
    pub(super) fn pending(command: &SessionEngineCommand) -> Option<Self> {
        use SessionEngineCommand as Command;
        let change = match command {
            Command::Prompt(prompt) => return Some(Self::Prompt(Arc::new(prompt.clone()))),
            Command::PeerMessage(message) => return Some(Self::Peer(Arc::clone(message))),
            Command::ConfigUpdate(ConfigUpdate::Snapshot(_)) => return Some(Self::Configuration),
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
            } => SessionSetting::SetExpertAllowedModels {
                agent_name: agent_name.clone(),
                model_ids: model_ids.clone(),
                fallback_to_main: *fallback_to_main,
            },
            _ => return None,
        };
        Some(Self::Setting(Arc::new(change)))
    }

    pub(super) fn is_change(&self) -> bool {
        matches!(self, Self::Setting(_) | Self::Configuration)
    }
}
