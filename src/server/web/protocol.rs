use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::fake::FakeClient;
use crate::model::service_tier::FastModeTier;
use crate::session::permission::PermissionMode;
use crate::session::settings::SessionInitialSettings;
use crate::session::subagent::StructuredSubagentResult;
use crate::session::{SessionListItem, SessionQueueItem, SessionSetting, SessionStatus};
use crate::tool::QuestionSpec;

pub(crate) const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ApiErrorEnvelope {
    pub error: ApiErrorBody,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ApiErrorBody {
    pub code: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Value>,
}

#[derive(Debug, Clone)]
pub(crate) struct ApiError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: String,
    pub details: Option<Value>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
        }
    }

    pub(crate) fn with_details(mut self, details: Value) -> Self {
        self.details = Some(details);
        self
    }

    pub(crate) fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "invalid_request", message)
    }

    pub(crate) fn unauthorized(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized", message)
    }

    pub(crate) fn forbidden(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", message)
    }

    pub(crate) fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", message)
    }

    pub(crate) fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, "conflict", message)
    }

    pub(crate) fn rate_limited(message: impl Into<String>) -> Self {
        Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited", message)
    }

    pub(crate) fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal_error", message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ApiErrorEnvelope {
                error: ApiErrorBody {
                    code: self.code,
                    message: self.message,
                    details: self.details,
                },
            }),
        )
            .into_response()
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HealthResponse {
    pub ok: bool,
    pub version: &'static str,
    pub protocol_version: u32,
    pub web_enabled: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PairExchangeRequest {
    pub code: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct LoginRequest {
    pub token: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AttachmentUploadResponse {
    pub attachment_id: String,
    pub label: String,
    pub mime: String,
    pub size_bytes: usize,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SubmitPromptRequest {
    pub submission_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub attachment_ids: Vec<String>,
    #[serde(default)]
    pub selected_skills: Vec<String>,
    pub history_skills: Option<HistorySkills>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct HistorySkills {
    pub entry_id: String,
    pub names: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SubmitShellRequest {
    pub id: String,
    pub command: String,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RetryMessageRequest {
    pub submission_id: String,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RenameSessionRequest {
    pub title: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PermissionDecisionRequest {
    pub decision: PermissionDecisionKind,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PermissionDecisionKind {
    AllowOnce,
    AllowAlways,
    Deny,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(crate) enum QuestionAnswerRequest {
    Answer { answers: Vec<Vec<String>> },
    Cancel { reason: Option<String> },
}

fn deserialize_some_option<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateSettingsRequest {
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub model_id: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub permission_mode: Option<String>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub fast_mode: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub fake_client: Option<Option<String>>,
    #[serde(default)]
    pub redact_enabled: Option<bool>,
    #[serde(default)]
    pub toggle_mcp_server: Option<String>,
}

impl UpdateSettingsRequest {
    pub(super) fn session_settings(self) -> Result<SessionInitialSettings, ApiError> {
        let mut settings = SessionInitialSettings {
            reasoning_effort: self.reasoning_effort.map(Into::into),
            ..Default::default()
        };
        if let Some(model_id) = self.model_id {
            let model_id = model_id.trim().to_string();
            if model_id.is_empty() {
                return Err(ApiError::bad_request("model_id must not be empty"));
            }
            settings.model_id = Some(model_id);
        }
        if let Some(mode_raw) = self.permission_mode {
            let mode = PermissionMode::parse(&mode_raw).ok_or_else(|| {
                ApiError::bad_request(format!("unknown permission_mode: {mode_raw}"))
            })?;
            settings.permission_mode = Some(mode);
        }
        if let Some(fast_opt) = self.fast_mode {
            let tier = match fast_opt.as_deref().map(str::trim) {
                None | Some("") | Some("off") => None,
                Some(other) => Some(FastModeTier::parse(other).ok_or_else(|| {
                    ApiError::bad_request(format!("unknown fast_mode tier: {other}"))
                })?),
            };
            settings.fast_mode = Some(tier);
        }
        if let Some(fake_opt) = self.fake_client {
            let client = match fake_opt.as_deref().map(str::trim) {
                None | Some("") | Some("off") => None,
                Some(other) => Some(FakeClient::parse(other).ok_or_else(|| {
                    ApiError::bad_request(format!("unknown fake_client: {other}"))
                })?),
            };
            settings.fake_client = Some(client);
        }
        Ok(settings)
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct VapidPublicKeyResponse {
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub public_key: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PushSubscriptionRequest {
    pub endpoint: String,
    pub keys: PushSubscriptionKeys,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PushSubscriptionKeys {
    pub p256dh: String,
    pub auth: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct PushUnsubscribeRequest {
    pub endpoint: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SessionRunStatus {
    Idle,
    Running,
    Compacting,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionMetaView {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub status: SessionRunStatus,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ModelOptionView {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_window_tokens: Option<u64>,
    pub supports_input_images: bool,
    pub supports_input_pdf: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_reasoning_effort: Option<String>,
    pub reasoning_efforts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct McpToolView {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct McpServerView {
    pub name: String,
    pub enabled: bool,
    pub status: String,
    pub tool_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub updating: bool,
    pub tools: Vec<McpToolView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SkillCardView {
    pub name: String,
    pub description: String,
    pub location: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SettingsSnapshotView {
    pub model_id: String,
    pub model_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub permission_mode: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fast_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fake_client: Option<String>,
    pub redact_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub redact_status: Option<String>,
    pub mcp_servers: Vec<McpServerView>,
    pub skills: Vec<SkillCardView>,
    pub models: Vec<ModelOptionView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ActiveToolView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub call_id: String,
    pub name: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    pub status: String,
    #[serde(serialize_with = "serialize_tool_output")]
    pub output: crate::session::output::OutputWindow,
}

fn serialize_tool_output<S: serde::Serializer>(
    window: &crate::session::output::OutputWindow,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&window.chunks().map(|(_, chunk)| chunk).collect::<String>())
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct ActiveTurnStepView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_seq: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_item_id: Option<String>,
    pub reasoning: String,
    pub reasoning_done: bool,
    pub assistant_text: String,
    pub tools: Vec<ActiveToolView>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct ActiveTurnView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<crate::projection::timing::TurnTiming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_message_id: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subagent_run_ids: Vec<String>,
    pub steps: Vec<ActiveTurnStepView>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum QueuedSettingView {
    ModelId(String),
    PermissionMode(&'static str),
    ReasoningEffort(String),
    FastMode(Option<&'static str>),
    FakeClient(Option<&'static str>),
    ToggleFastMode(()),
    ToggleMcpServer(String),
    ExpertAllowedModels {
        agent_name: String,
        model_ids: Vec<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        fallback_to_main: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        follow_main: Option<bool>,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum QueueItemView {
    Prompt { submission_id: String },
    Setting { setting: QueuedSettingView },
    Configuration,
    Peer { from_session_id: String },
}

impl QueueItemView {
    pub(super) fn project(item: &SessionQueueItem) -> Self {
        match item {
            SessionQueueItem::Prompt(prompt) => Self::Prompt {
                submission_id: prompt.id.clone(),
            },
            SessionQueueItem::Peer(message) => Self::Peer {
                from_session_id: message.from.session_id.clone(),
            },
            SessionQueueItem::Configuration => Self::Configuration,
            SessionQueueItem::Setting(command) => Self::Setting {
                setting: match command.as_ref() {
                    SessionSetting::SetModel(id) => QueuedSettingView::ModelId(id.clone()),
                    SessionSetting::SetPermissionMode(mode) => {
                        QueuedSettingView::PermissionMode(mode.as_str())
                    }
                    SessionSetting::SetReasoningEffort(effort) => {
                        QueuedSettingView::ReasoningEffort(effort.as_str().to_owned())
                    }
                    SessionSetting::SetFastMode(tier) => {
                        QueuedSettingView::FastMode(tier.map(FastModeTier::as_str))
                    }
                    SessionSetting::SetFakeClient(client) => {
                        QueuedSettingView::FakeClient(client.map(FakeClient::as_str))
                    }
                    SessionSetting::ToggleFastMode => QueuedSettingView::ToggleFastMode(()),
                    SessionSetting::ToggleMcpServer(name) => {
                        QueuedSettingView::ToggleMcpServer(name.clone())
                    }
                    SessionSetting::SetExpertAllowedModels {
                        agent_name,
                        model_ids,
                        fallback_to_main,
                        follow_main,
                    } => QueuedSettingView::ExpertAllowedModels {
                        agent_name: agent_name.clone(),
                        model_ids: model_ids.clone(),
                        fallback_to_main: *fallback_to_main,
                        follow_main: *follow_main,
                    },
                },
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct QueuedPromptView {
    pub submission_id: String,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selected_skills: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_skills: Option<HistorySkills>,
    pub attachment_count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TodoItemView {
    pub id: String,
    pub content: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PromptCompositionView {
    pub category: String,
    pub estimated_tokens: u64,
    pub segments: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TokenUsageView {
    pub used_tokens: u64,
    pub context_window_tokens: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cached_tokens: u64,
    pub prompt_composition: Vec<PromptCompositionView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PendingPermissionView {
    pub request_id: String,
    pub call_id: String,
    pub tool_name: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rationale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin_label: Option<String>,
    pub can_allow_always: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub grant_summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PendingQuestionView {
    pub request_id: String,
    pub questions: Vec<QuestionSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunningTaskKind {
    Subagent,
    Shell,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RunningTaskStatus {
    Running,
    Stopping,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RunningTaskView {
    pub id: String,
    pub started_at_ms: u64,
    pub kind: RunningTaskKind,
    pub status: RunningTaskStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stop_id: Option<String>,
    pub name: String,
    pub title: String,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub child_session_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum ShellStatus {
    Running,
    Finished,
    Cancelled,
    Error,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ShellView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event_seq: Option<u64>,
    pub id: String,
    pub session_id: String,
    pub command: String,
    pub status: ShellStatus,
    pub stdout: String,
    pub stderr: String,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ShellListResponse {
    pub session_id: String,
    pub shells: Vec<ShellView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ServerSnapshot {
    pub instance_id: String,
    pub protocol_version: u32,
    pub latest_seq: u64,
    pub oldest_seq: u64,
    pub workspace_dir: String,
    pub workspace_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub git_branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_branch: Option<String>,
    pub session: SessionMetaView,
    pub settings: SettingsSnapshotView,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_turn: Option<ActiveTurnView>,
    pub pending_queue: Vec<QueueItemView>,
    pub queued_prompts: Vec<QueuedPromptView>,
    pub shells: Vec<ShellView>,
    pub todos: Vec<TodoItemView>,
    pub tasks: Vec<RunningTaskView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_usage: Option<TokenUsageView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_token_rate: Option<u64>,
    pub pending_permissions: Vec<PendingPermissionView>,
    pub pending_questions: Vec<PendingQuestionView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ServerEventEnvelope {
    pub instance_id: String,
    pub seq: u64,
    pub ts_ms: u64,
    pub session_id: String,
    #[serde(rename = "type")]
    pub event_type: String,
    pub payload: Value,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionSummaryView {
    pub id: String,
    pub is_empty_draft: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_root: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at_ms: Option<u64>,
    pub archived: bool,
    pub status: SessionRunStatus,
    pub pending_permissions_count: usize,
    pub pending_questions_count: usize,
    pub active: bool,
}

impl From<&SessionListItem> for SessionSummaryView {
    fn from(item: &SessionListItem) -> Self {
        let summary = &item.summary;
        let active = item.active.as_ref();
        let title = summary.title.as_ref().map(|title| {
            if active.is_some() {
                title.clone()
            } else {
                crate::session::redact::restore_session_text(&summary.session_id, title)
            }
        });
        Self {
            id: summary.session_id.clone(),
            title,
            model: summary.model.clone(),
            workspace_root: summary.workspace.clone(),
            updated_at_ms: summary.last_timestamp_ms.map(|timestamp| timestamp as u64),
            archived: item.archived,
            status: match active.map(|activity| activity.status) {
                None | Some(SessionStatus::Idle) => SessionRunStatus::Idle,
                Some(SessionStatus::Running) => SessionRunStatus::Running,
                Some(SessionStatus::Compacting) => SessionRunStatus::Compacting,
            },
            pending_permissions_count: active
                .map_or(0, |activity| activity.pending_permissions_count),
            pending_questions_count: active.map_or(0, |activity| activity.pending_questions_count),
            active: active.is_some(),
            is_empty_draft: active.is_some_and(|activity| activity.is_empty_draft),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionActivatedResponse {
    pub instance_id: String,
    pub session_id: String,
    pub snapshot: ServerSnapshot,
}

impl From<ServerSnapshot> for SessionActivatedResponse {
    fn from(snapshot: ServerSnapshot) -> Self {
        Self {
            instance_id: snapshot.instance_id.clone(),
            session_id: snapshot.session.id.clone(),
            snapshot,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionStatusChange {
    pub session_id: String,
    pub status: SessionRunStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub pending_permissions_count: usize,
    pub pending_questions_count: usize,
    pub active: bool,
    pub deleted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<SessionSummaryView>,
}

impl SessionStatusChange {
    pub(super) fn changed(item: &SessionListItem) -> Self {
        let session = SessionSummaryView::from(item);
        Self {
            session_id: session.id.clone(),
            status: session.status,
            title: session.title.clone(),
            pending_permissions_count: session.pending_permissions_count,
            pending_questions_count: session.pending_questions_count,
            active: session.active,
            deleted: false,
            session: Some(session),
        }
    }

    pub(super) fn inactive(session_id: String, deleted: bool) -> Self {
        Self {
            session_id,
            status: SessionRunStatus::Idle,
            title: None,
            pending_permissions_count: 0,
            pending_questions_count: 0,
            active: false,
            deleted,
            session: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionListResponse {
    pub sessions: Vec<SessionSummaryView>,
}

impl From<Vec<SessionListItem>> for SessionListResponse {
    fn from(items: Vec<SessionListItem>) -> Self {
        Self {
            sessions: items.iter().map(SessionSummaryView::from).collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HistoryAttachmentView {
    pub id: String,
    pub label: String,
    pub mime: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HistoryToolView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    pub call_id: String,
    pub name: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SubagentResultView {
    pub run_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub status: String,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_result: Option<StructuredSubagentResult>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum TurnRow {
    Process,
    Answer {
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TurnEndView {
    pub id: String,
    pub outcome: crate::session::TurnOutcome,
    pub recovered: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HistoryMessageView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_end: Option<TurnEndView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_timing: Option<crate::projection::timing::TurnTiming>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn_row: Option<TurnRow>,
    pub sequence: u64,
    pub id: String,
    pub role: String,
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selected_skills: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning: Option<String>,
    pub attachments: Vec<HistoryAttachmentView>,
    pub tools: Vec<HistoryToolView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_result: Option<SubagentResultView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct HistoryEntryView {
    pub id: String,
    pub parent_id: Option<String>,
    pub sequence: u64,
    pub branch_id: String,
    pub kind: &'static str,
    pub label: String,
    pub navigable: bool,
    pub details: Vec<crate::projection::SessionHistoryDetail>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionHistoryResponse {
    pub session_id: String,
    pub entries: Vec<HistoryEntryView>,
    pub current_entry_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct SelectHistoryRequest {
    pub entry_id: String,
}

#[derive(Debug, Serialize)]
pub(crate) struct HistoryDraft {
    pub text: String,
    pub selected_skills: Vec<String>,
    pub attachments: Vec<AttachmentUploadResponse>,
}

#[derive(Debug, Serialize)]
pub(crate) struct SelectHistoryResponse {
    pub session_id: String,
    pub draft: Option<HistoryDraft>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct NavigateHistoryRequest {
    pub target_entry_id: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SessionMessagesResponse {
    pub session_id: String,
    pub messages: Vec<HistoryMessageView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_before: Option<usize>,
    pub total: usize,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChildSessionView {
    pub child_session_id: String,
    pub agent_name: String,
    pub status: String,
    pub summary: String,
    pub timestamp_ms: u64,
    pub pool_ordinal: u32,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChildSessionsResponse {
    pub session_id: String,
    pub children: Vec<ChildSessionView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChildSessionMessagesResponse {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub messages: Vec<HistoryMessageView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_turn: Option<ActiveTurnView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ExpertAgentView {
    pub agent_name: String,
    pub route_id: String,
    pub allowed_models: Vec<String>,
    pub follow_main: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub reasoning_efforts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fallback_to_main: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct AgentsCatalogResponse {
    pub revision: String,
    pub experts: Vec<ExpertAgentView>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateExpertModelsRequest {
    pub revision: String,
    pub model_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ProviderModelConfigView {
    pub id: String,
    pub label: String,
    pub display_name: Option<String>,
    pub model_override: Option<String>,
    pub protocol: Option<String>,
    pub context_window: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_output_tokens: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    pub reasoning_efforts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_tools: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_reasoning: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_input_images: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports_input_pdf: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parallel_tool_calls: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thinking_display: Option<String>,
    #[serde(default)]
    pub advanced: serde_json::Value,
    pub resolved: serde_json::Value,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ProviderConfigView {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub chatgpt_account: Option<String>,
    pub name: String,
    pub protocol: Option<String>,
    pub base_url: String,
    pub has_credential: bool,
    pub credential_env: Option<String>,
    pub has_stored_credential: bool,
    pub credential_source: String,
    pub default_credential_env: String,
    pub default_model: String,
    #[serde(default)]
    pub advanced: serde_json::Value,
    pub models: Vec<ProviderModelConfigView>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ConfigEntryView {
    pub path: Vec<String>,
    pub section: String,
    pub label: String,
    pub display: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edit_value: Option<String>,
    pub kind: String,
    pub sensitive: bool,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ConfigSnapshotResponse {
    pub revision: String,
    pub config_path: String,
    pub active_provider: String,
    pub subagents_mode: String,
    pub submit_while_running: String,
    pub providers: Vec<ProviderConfigView>,
    pub entries: Vec<ConfigEntryView>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ConfigEntryUpdate {
    pub path: Vec<String>,
    pub kind: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub delete: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpsertProviderRequest {
    pub name: String,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub protocol: Option<Option<String>>,
    pub base_url: String,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub api_key: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub credential_env: Option<Option<String>>,
    pub default_model: String,
    #[serde(default)]
    pub advanced: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub import_models: Vec<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct RemoteModelView {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
}

#[derive(Debug, Serialize)]
pub(crate) struct ProviderModelsResponse {
    pub models: Vec<RemoteModelView>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpsertModelRequest {
    pub provider: String,
    pub model_id: String,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub display_name: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub model_override: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub protocol: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub context_window: Option<Option<u64>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub max_output_tokens: Option<Option<serde_json::Value>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub reasoning_effort: Option<Option<String>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub reasoning_efforts: Option<Option<Vec<String>>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub supports_tools: Option<Option<serde_json::Value>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub supports_reasoning: Option<Option<serde_json::Value>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub supports_input_images: Option<Option<serde_json::Value>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub supports_input_pdf: Option<Option<serde_json::Value>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub parallel_tool_calls: Option<Option<bool>>,
    #[serde(default, deserialize_with = "deserialize_some_option")]
    pub thinking_display: Option<Option<String>>,
    #[serde(default)]
    pub advanced: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(default)]
    pub set_default: bool,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DeleteModelRequest {
    pub provider: String,
    pub model_id: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct UpdateConfigRequest {
    pub revision: String,
    #[serde(flatten)]
    pub edits: ConfigEdits,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChatGptProviderRequest {
    pub account: String,
    pub model: String,
}

#[derive(Debug, Default, Deserialize)]
pub(crate) struct ConfigEdits {
    pub add_chatgpt: Option<ChatGptProviderRequest>,
    #[serde(default)]
    pub active_provider: Option<String>,
    #[serde(default)]
    pub subagents_mode: Option<String>,
    #[serde(default)]
    pub submit_while_running: Option<String>,
    #[serde(default)]
    pub set_entry: Option<ConfigEntryUpdate>,
    #[serde(default)]
    pub set_entries: Vec<ConfigEntryUpdate>,
    #[serde(default)]
    pub upsert_provider: Option<UpsertProviderRequest>,
    #[serde(default)]
    pub delete_provider: Option<String>,
    #[serde(default)]
    pub upsert_model: Option<UpsertModelRequest>,
    #[serde(default)]
    pub delete_model: Option<DeleteModelRequest>,
}
