use super::{
    SessionQueue, SessionQueueItem, SessionSetting, TuiRuntime, UserMessageSubmission,
    reasoning_effort_status_label,
};
use crate::frontend::tui::components::semantic_spans::truncate_display_width;
use crate::frontend::tui::state::DialogKind;

impl TuiRuntime {
    pub(super) fn preview_queued_prompt(&mut self, prompt: UserMessageSubmission) {
        if !self
            .queued_prompts
            .iter()
            .any(|queued| queued.id == prompt.id)
        {
            self.queued_prompts.push_back(prompt.clone());
            self.state.push_queued_user_message_preview(prompt);
        }
    }

    pub(super) fn apply_queue(&mut self, queue: SessionQueue) {
        let previous = self.state.dialog().and_then(|dialog| match &dialog.kind {
            DialogKind::ExpertModelPicker(name) => Some((
                name.clone(),
                self.queued_expert_models(name)
                    .map(|models| models.to_vec()),
                self.queued_expert_follow_main(name),
            )),
            _ => None,
        });
        self.state.pending_queue = self.queue_label(&queue);
        self.queue = queue;
        if let Some((name, old_models, old_follow_model)) = previous
            && (old_models.as_deref() != self.queued_expert_models(&name)
                || old_follow_model != self.queued_expert_follow_main(&name))
        {
            self.sync_open_expert_model_picker(&name);
        }
        self.refresh_open_agent_picker();
    }

    pub(super) fn queued_settings(&self) -> impl Iterator<Item = &SessionSetting> {
        self.queue.iter().rev().filter_map(|item| match item {
            SessionQueueItem::Setting(command) => Some(command.as_ref()),
            _ => None,
        })
    }

    pub(super) fn selected_model_id(&self) -> &str {
        self.queued_settings()
            .find_map(|command| match command {
                SessionSetting::SetModel(id) => Some(id.as_str()),
                _ => None,
            })
            .unwrap_or(&self.state.model_id)
    }

    pub(super) fn queued_expert_models(&self, name: &str) -> Option<&[String]> {
        self.queued_settings().find_map(|command| match command {
            SessionSetting::SetExpertAllowedModels {
                agent_name,
                model_ids,
                ..
            } if agent_name == name => Some(model_ids.as_slice()),
            _ => None,
        })
    }

    pub(super) fn queued_expert_follow_main(&self, name: &str) -> Option<bool> {
        self.queued_settings().find_map(|command| match command {
            SessionSetting::SetExpertAllowedModels {
                agent_name,
                follow_main,
                ..
            } if agent_name == name => *follow_main,
            _ => None,
        })
    }

    fn queue_label(&self, queue: &[SessionQueueItem]) -> String {
        if self.queue.is_empty()
            && !self.engine_turn_is_active()
            && let [SessionQueueItem::Setting(setting)] = queue
            && matches!(setting.as_ref(), SessionSetting::SetReasoningEffort(_))
        {
            return String::new();
        }
        if !queue.iter().any(|item| {
            matches!(
                item,
                SessionQueueItem::Setting(_) | SessionQueueItem::Configuration
            )
        }) {
            return String::new();
        }
        let labels = queue
            .iter()
            .map(|item| match item {
                SessionQueueItem::Configuration => "/config".into(),
                SessionQueueItem::Peer(message) => format!("@{}", preview(&message.message)),
                SessionQueueItem::Prompt(prompt) => {
                    let content = &prompt.content;
                    let text = if !content.text.is_empty() {
                        content.text.as_str()
                    } else if let Some(name) = content.selected_skills.first() {
                        name
                    } else {
                        content
                            .attachments
                            .first()
                            .map(|file| file.label.as_str())
                            .unwrap_or_default()
                    };
                    preview(text)
                }
                SessionQueueItem::Setting(command) => match command.as_ref() {
                    SessionSetting::SetModel(id) => {
                        let label = self
                            .available_models
                            .iter()
                            .find(|model| model.id == *id)
                            .map(|model| model.label.as_str())
                            .unwrap_or(id);
                        format!("/model {label}")
                    }
                    SessionSetting::SetPermissionMode(mode) => format!("/permission {mode}"),
                    SessionSetting::SetReasoningEffort(effort) => format!(
                        "/reasoning {}",
                        reasoning_effort_status_label(Some(effort.clone()))
                    ),
                    SessionSetting::SetFakeClient(client) => format!(
                        "/fake {}",
                        client.map(|client| client.as_str()).unwrap_or("off")
                    ),
                    SessionSetting::SetFastMode(tier) => {
                        format!("/fast {}", tier.map(|tier| tier.as_str()).unwrap_or("off"))
                    }
                    SessionSetting::ToggleFastMode => "/fast".into(),
                    SessionSetting::ToggleMcpServer(name) => format!("/mcp {name}"),
                    SessionSetting::SetExpertAllowedModels {
                        agent_name,
                        model_ids,
                        fallback_to_main,
                        follow_main,
                    } => {
                        let models = if *follow_main == Some(true) {
                            self.state.t("ui.follow_main")
                        } else {
                            model_ids.join(", ")
                        };
                        let detail = fallback_to_main
                            .map(|enabled| format!(" fallback_to_main={enabled}"))
                            .unwrap_or_default();
                        format!("/agents {agent_name} {models}{detail}")
                    }
                },
            })
            .collect::<Vec<_>>();
        format!("{} · {}", self.state.t("status.queued"), labels.join(" → "))
    }
}

fn preview(text: &str) -> String {
    format!(
        "“{}”",
        truncate_display_width(text.lines().next().unwrap_or_default(), 20)
    )
}
