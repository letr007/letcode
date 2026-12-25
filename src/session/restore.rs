use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow, bail};

use crate::agent::Agent;
use crate::configuration::ModelRoute;
use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::guidance::memory::MemorySnapshot;
use crate::permission::PermissionMode;
use crate::projection::{
    RuntimeRestoreSnapshot, SessionContextCursor, project_recorded_runtime_restore_snapshot,
    project_runtime_restore_snapshot, resolve_branch_records,
};
use crate::session::child_view::list_child_sessions_for_parent;
use crate::session::context_scope::{apply_prepared_context_scope, prepare_context_scope};
use crate::session::lifecycle::{cleanup_replaced_empty_session, replace_live_transcript};
use crate::session::{TranscriptRecorder, sync_recorder_branch};

/// Attempts to open a transcript whose archive state may change while a
/// background archive pass is running.
const RESUME_ARCHIVE_RACE_ATTEMPTS: usize = 2;

/// Open the transcript for appending and load its records under the writer
/// lock, resolving the archive state and retrying once when a background
/// archive pass is in the way.
fn load_and_open_for_resume(
    sessions_dir: &Path,
    session_id: &str,
) -> Result<(Vec<TranscriptRecord>, TranscriptRecorder)> {
    load_and_open_for_resume_with(sessions_dir, session_id, || {})
}

fn load_and_open_for_resume_with(
    sessions_dir: &Path,
    session_id: &str,
    before_open: impl Fn(),
) -> Result<(Vec<TranscriptRecord>, TranscriptRecorder)> {
    let last_attempt = RESUME_ARCHIVE_RACE_ATTEMPTS - 1;
    for attempt in 0..RESUME_ARCHIVE_RACE_ATTEMPTS {
        before_open();
        let displaced = match TranscriptRecorder::open_existing(sessions_dir, session_id) {
            Ok(recorder) => return Ok((recorder.records().to_vec(), recorder)),
            Err(error) => error,
        };

        if attempt == last_attempt {
            return Err(displaced);
        }
        tracing::debug!(
            session_id = %session_id,
            error = %displaced,
            "session transcript was not openable while resuming; resolving its archive state and retrying"
        );
        // The family may have moved into the archive before the open, or an
        // archive pass may still hold its lock before the archive files are
        // visible; resolving here waits that pass out and restores the family.
        crate::event_store::archive::restore_session_family_for_resume(sessions_dir, session_id)?;
    }

    bail!("failed to open session {session_id} for resume")
}

/// Default cursor for resume: active branch tip (no explicit leaf cut).
pub fn default_resume_cursor() -> SessionContextCursor {
    SessionContextCursor {
        branch_id: None,
        leaf_sequence: None,
    }
}

/// Project a runtime restore snapshot, resolving child sessions under
/// `sessions_dir` from the first-pass projection records.
pub fn project_runtime_restore_snapshot_with_children(
    session_id: impl Into<String>,
    records: Vec<TranscriptRecord>,
    cursor: SessionContextCursor,
    sessions_dir: impl AsRef<Path>,
) -> Result<RuntimeRestoreSnapshot> {
    let branch_records = resolve_branch_records(&records, cursor.clone())?;
    let children = list_child_sessions_for_parent(sessions_dir.as_ref(), &branch_records);
    project_runtime_restore_snapshot(session_id.into(), records, cursor, &children)
}

fn project_recorded_resume_snapshot(
    session_id: &str,
    records: Vec<TranscriptRecord>,
    sessions_dir: &Path,
) -> Result<RuntimeRestoreSnapshot> {
    let cursor = default_resume_cursor();
    let branch_records = resolve_branch_records(&records, cursor.clone())?;
    let children = list_child_sessions_for_parent(sessions_dir, &branch_records);
    project_recorded_runtime_restore_snapshot(session_id.to_string(), records, cursor, &children)
}

/// Session-owned resume package: records + restore snapshot + open recorder
/// with legacy branch adopted. Agent restore remains the caller's job.
pub struct PreparedResume {
    pub(super) swarm: Option<crate::subagent::swarm::SwarmSnapshot>,
    pub session_id: String,
    pub subagents_policy: crate::configuration::SubagentsConfig,
    pub snapshot: RuntimeRestoreSnapshot,
    pub recorder: crate::session::TranscriptRecorder,
}

#[derive(Debug)]
pub struct ResumeInstallError {
    error: anyhow::Error,
}

impl ResumeInstallError {
    fn new(error: anyhow::Error) -> Self {
        Self { error }
    }
}

impl std::fmt::Display for ResumeInstallError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.error, formatter)
    }
}

impl std::error::Error for ResumeInstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.error.as_ref())
    }
}

/// Load records, project restore snapshot (with children), open the transcript,
/// and adopt the restored branch on the recorder.
pub fn prepare_resume_package(
    sessions_dir: impl AsRef<Path>,
    session_id: impl Into<String>,
) -> Result<PreparedResume> {
    let sessions_dir = sessions_dir.as_ref();
    let session_id = session_id.into();
    // A resume of an archived session restores its whole family first, so the
    // rest of this path only ever sees live transcripts.
    if let Some(stats) =
        crate::event_store::archive::restore_session_family_for_resume(sessions_dir, &session_id)?
    {
        tracing::debug!(
            session_id = %session_id,
            transcripts = stats.transcripts,
            original_bytes = stats.original_bytes,
            "restored an archived session family for resume"
        );
    }
    let (records, mut recorder) = load_and_open_for_resume(sessions_dir, &session_id)?;
    let subagents_policy = crate::projection::restore_subagents_policy(&records)?;
    let swarm = if subagents_policy.mode == crate::configuration::SubagentMode::Swarm {
        Some(crate::subagent::swarm::project(sessions_dir, &records)?)
    } else {
        None
    };
    let mut snapshot = project_recorded_resume_snapshot(&session_id, records, sessions_dir)?;
    recorder.adopt_legacy_linear_branch(&snapshot.branch_id)?;

    for member in swarm
        .iter()
        .flat_map(|swarm| &swarm.members_with_pending_results)
    {
        let mut parent = TranscriptRecorder::open_existing(
            crate::event_store::child_sessions_dir(sessions_dir),
            member,
        )?;
        commit_recovery(&mut parent)?;
    }
    if commit_recovery(&mut recorder)? {
        snapshot = project_recorded_resume_snapshot(
            &session_id,
            recorder.records().to_vec(),
            sessions_dir,
        )?;
    }

    Ok(PreparedResume {
        swarm,
        session_id,
        subagents_policy,
        snapshot,
        recorder,
    })
}

fn commit_recovery(recorder: &mut TranscriptRecorder) -> Result<bool> {
    let events = super::interrupt::recovery_events(recorder);
    if events.is_empty() {
        return Ok(false);
    }
    recorder.append_transaction(events)?;
    Ok(true)
}

pub(crate) enum PreparedRestoredRoute {
    Prepared {
        target_model: String,
        route: crate::agent::PreparedPrimaryRoute,
    },
    ModelOnly(String),
}

impl PreparedRestoredRoute {
    pub(crate) fn target_model(&self) -> &str {
        match self {
            Self::Prepared { target_model, .. } => target_model,
            Self::ModelOnly(model) => model,
        }
    }

    pub(crate) fn candidate_session_usage_with_composition(
        &self,
        agent: &Agent,
        runtime_snapshot: &crate::runtime_context::RuntimeSnapshot,
        memory_snapshot: Option<&MemorySnapshot>,
    ) -> Result<(
        crate::agent::TokenUsageEstimate,
        Vec<crate::agent::PromptCompositionEntry>,
    )> {
        match self {
            Self::Prepared { route, .. } => route.candidate_session_usage_with_composition(
                agent,
                runtime_snapshot,
                memory_snapshot,
            ),
            Self::ModelOnly(model) => agent.candidate_session_usage_with_composition(
                model,
                runtime_snapshot,
                memory_snapshot,
            ),
        }
    }

    pub(crate) fn apply(self, agent: &mut Agent) {
        match self {
            Self::Prepared { route, .. } => agent.apply_prepared_route(route),
            Self::ModelOnly(model) => agent.set_model(model),
        }
    }
}

pub(crate) fn prepare_restored_fast_mode(
    agent: &Agent,
    route: Option<&PreparedRestoredRoute>,
) -> Option<crate::fast_mode::PreparedFastModeDisable> {
    match route {
        Some(PreparedRestoredRoute::Prepared { route, .. }) => {
            agent.prepare_fast_disable_for_route(route.resolved_route())
        }
        Some(PreparedRestoredRoute::ModelOnly(_)) => None,
        None => {
            agent.prepare_fast_disable_for_route(agent.resolved_model_route().map(AsRef::as_ref))
        }
    }
}

pub(crate) fn prepare_restored_model_route(
    agent: &Agent,
    latest_model: Option<&str>,
    fallback_route: Option<&ModelRoute>,
) -> Option<PreparedRestoredRoute> {
    let model = latest_model?;
    let Some(active_route) = agent.primary_route().cloned() else {
        return Some(PreparedRestoredRoute::ModelOnly(model.to_string()));
    };

    if let Some((provider, model_id)) = model.split_once('/')
        && provider == active_route.provider
    {
        let candidate = ModelRoute::new(provider, model_id);
        if let Ok(route) = agent.prepare_primary_route(candidate) {
            return Some(PreparedRestoredRoute::Prepared {
                target_model: model_id.to_string(),
                route,
            });
        }
    }

    let legacy_candidate = ModelRoute::new(active_route.provider.clone(), model);
    if let Ok(route) = agent.prepare_primary_route(legacy_candidate) {
        return Some(PreparedRestoredRoute::Prepared {
            target_model: model.to_string(),
            route,
        });
    }

    if let Some((provider, model_id)) = model.split_once('/')
        && provider != active_route.provider
    {
        let candidate = ModelRoute::new(provider, model_id);
        if let Ok(route) = agent.prepare_primary_route(candidate) {
            return Some(PreparedRestoredRoute::Prepared {
                target_model: model_id.to_string(),
                route,
            });
        }
    }

    let fallback = fallback_route.unwrap_or(&active_route).clone();
    if let Ok(route) = agent.prepare_primary_route(fallback.clone()) {
        return Some(PreparedRestoredRoute::Prepared {
            target_model: fallback.model.clone(),
            route,
        });
    }

    None
}

pub(crate) fn apply_prepared_restored_route(
    agent: &mut Agent,
    route: Option<PreparedRestoredRoute>,
) {
    if let Some(route) = route {
        route.apply(agent);
    }
}

pub(crate) fn apply_restored_reasoning_effort(
    agent: &mut Agent,
    records: &[TranscriptRecord],
) -> Option<String> {
    let model_id = agent.route_display_name();
    let effort = crate::projection::restore_latest_reasoning_effort(records, &model_id)?;
    match agent.set_reasoning_effort(effort.clone()) {
        Ok(()) => None,
        Err(error) => Some(format!(
            "saved reasoning effort '{}' is unavailable for model '{}': {error}; using the model default",
            effort.as_str(),
            model_id
        )),
    }
}

#[cfg(test)]
pub(crate) fn apply_restored_model_route(
    agent: &mut Agent,
    latest_model: Option<&str>,
) -> Result<()> {
    let route = prepare_restored_model_route(agent, latest_model, None);
    apply_prepared_restored_route(agent, route);
    Ok(())
}

/// Apply prepared resume state to a provider-routed primary agent, swap the
/// live recorder, then clean a prior empty file.
pub struct PreparedRoutedResumeInstall {
    prepared: PreparedResume,
    route: Option<PreparedRestoredRoute>,
    runtime_snapshot: crate::runtime_context::RuntimeSnapshot,
    memory_snapshot: Option<MemorySnapshot>,
    token_usage: crate::session::event::TokenUsageEvent,
    prepared_scope: crate::session::context_scope::PreparedContextScope,
    prepared_fast_mode_disable: Option<crate::fast_mode::PreparedFastModeDisable>,
    old_path: std::path::PathBuf,
    new_path: std::path::PathBuf,
}

pub fn prepare_routed_resume_install(
    agent: &Agent,
    live: &Arc<Mutex<TranscriptRecorder>>,
    prepared: PreparedResume,
    fallback_route: Option<&ModelRoute>,
    memory_snapshot: Option<MemorySnapshot>,
) -> std::result::Result<PreparedRoutedResumeInstall, ResumeInstallError> {
    let route = prepare_restored_model_route(
        agent,
        prepared.snapshot.latest_model.as_deref(),
        fallback_route,
    );
    let target_model = route
        .as_ref()
        .map_or_else(|| agent.model(), PreparedRestoredRoute::target_model);
    let runtime_snapshot = agent
        .validate_runtime_snapshot_restore(prepared.snapshot.snapshot.clone())
        .map_err(ResumeInstallError::new)?;
    let (usage, prompt_composition) = match route.as_ref() {
        Some(route) => route.candidate_session_usage_with_composition(
            agent,
            &runtime_snapshot,
            memory_snapshot.as_ref(),
        ),
        None => agent.candidate_session_usage_with_composition(
            target_model,
            &runtime_snapshot,
            memory_snapshot.as_ref(),
        ),
    }
    .map_err(ResumeInstallError::new)?;
    let prepared_scope =
        prepare_context_scope(&prepared.recorder).map_err(ResumeInstallError::new)?;
    agent
        .prepare_new_session_permission_reset()
        .map_err(ResumeInstallError::new)?;
    let prepared_fast_mode_disable = prepare_restored_fast_mode(agent, route.as_ref());
    let old_path = live
        .lock()
        .map_err(|_| ResumeInstallError::new(anyhow::anyhow!("transcript recorder poisoned")))?
        .path()
        .to_path_buf();
    let new_path = prepared.recorder.path().to_path_buf();
    Ok(PreparedRoutedResumeInstall {
        prepared,
        route,
        runtime_snapshot,
        memory_snapshot,
        token_usage: restored_usage_event(usage, prompt_composition),
        prepared_scope,
        prepared_fast_mode_disable,
        old_path,
        new_path,
    })
}

impl PreparedRoutedResumeInstall {
    pub(crate) fn session(&self) -> &PreparedResume {
        &self.prepared
    }

    pub(crate) fn fast_mode_auto_disabled(&self) -> bool {
        self.prepared_fast_mode_disable.is_some()
    }

    pub(crate) fn commit(
        self,
        agent: &mut Agent,
        live: &Arc<Mutex<TranscriptRecorder>>,
        permission_mode: PermissionMode,
    ) -> (bool, crate::session::event::TokenUsageEvent) {
        let Self {
            prepared,
            route,
            runtime_snapshot,
            memory_snapshot,
            token_usage,
            prepared_scope,
            prepared_fast_mode_disable,
            old_path,
            new_path,
        } = self;
        let fast_mode_auto_disabled = prepared_fast_mode_disable.is_some();
        if let Some(prepared_fast_mode_disable) = prepared_fast_mode_disable {
            prepared_fast_mode_disable.commit();
        }
        let old_path_at_commit = replace_live_transcript(live, prepared.recorder)
            .expect("live transcript lock must remain healthy after preparation");
        debug_assert_eq!(old_path_at_commit, old_path);
        agent.clear_session_reasoning_efforts();
        apply_prepared_restored_route(agent, route);
        agent.set_permission_mode(permission_mode);
        let _ = apply_restored_reasoning_effort(agent, &prepared.snapshot.records);
        agent.set_subagents_policy(prepared.subagents_policy);
        agent.install_new_session_runtime_snapshot(runtime_snapshot, prepared.snapshot.max_turn_id);
        agent.install_memory_snapshot(memory_snapshot);
        apply_prepared_context_scope(agent, prepared_scope);
        let _ = cleanup_replaced_empty_session(old_path, &new_path);
        (fast_mode_auto_disabled, token_usage)
    }
}

#[cfg(test)]
pub fn install_prepared_routed_resume_for_agent(
    agent: &mut Agent,
    live: &Arc<Mutex<TranscriptRecorder>>,
    prepared: PreparedResume,
) -> std::result::Result<(bool, crate::session::event::TokenUsageEvent), ResumeInstallError> {
    let prepared = prepare_routed_resume_install(agent, live, prepared, None, None)?;
    Ok(prepared.commit(agent, live, PermissionMode::Default))
}

pub(crate) fn rehydrate_agent_from_transcript(
    agent: &mut Agent,
    transcript: &Arc<Mutex<TranscriptRecorder>>,
) -> Result<()> {
    let (session_id, records) = {
        let recorder = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        (
            recorder.session_id().to_owned(),
            recorder.records().to_vec(),
        )
    };
    let snapshot = project_runtime_restore_snapshot_with_children(
        &session_id,
        records,
        default_resume_cursor(),
        super::child_view::sessions_dir_from_transcript(transcript)?,
    )?;
    let branch_id = snapshot.branch_id.clone();
    let max_turn_id = snapshot.max_turn_id;
    let mut recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    agent.restore_runtime_snapshot(snapshot.snapshot)?;
    agent.restore_turn_sequence(max_turn_id);
    sync_recorder_branch(&mut recorder, &branch_id);
    Ok(())
}

pub(crate) fn session_title_from_records(records: &[TranscriptRecord]) -> Option<String> {
    let session_id = records.first().map(|record| record.session_id.as_str());
    records.iter().rev().find_map(|record| match &record.event {
        TranscriptEvent::SessionTitle { title } => Some(
            session_id
                .map(|session_id| crate::redact::restore_session_text(session_id, title))
                .unwrap_or_else(|| title.clone()),
        ),
        _ => None,
    })
}

pub(crate) fn initial_session_metadata(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
) -> Result<(String, Option<String>)> {
    let recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    Ok((
        recorder.session_id().to_string(),
        session_title_from_records(recorder.records()),
    ))
}

pub(crate) fn restored_redacted_messages(
    session_id: &str,
    frames: &[crate::protocol_frames::ProtocolFrame],
) -> Vec<crate::agent::ConversationMessage> {
    let mut messages = restored_messages_from_protocol_frames(frames);
    if let Some(values) = crate::redact::installed()
        .and_then(|redactor| crate::redact::session_restore_map(&redactor, Some(session_id)))
    {
        for message in &mut messages {
            message.content = crate::redact::restore_text(&values, &message.content);
        }
    }
    messages
}

/// Timeline-facing conversation messages restored from protocol frames.
pub fn restored_messages_from_protocol_frames(
    protocol_frames: &[crate::protocol_frames::ProtocolFrame],
) -> Vec<crate::agent::ConversationMessage> {
    crate::protocol_frames::history_items_from_frames(protocol_frames)
        .into_iter()
        .filter_map(|item| match item {
            crate::request_builder::HistoryItem::ContextSummary { text } => {
                Some(crate::agent::ConversationMessage {
                    role: crate::agent::ConversationRole::Summary,
                    content: text,
                })
            }
            crate::request_builder::HistoryItem::UserMessage { content } => {
                Some(crate::agent::ConversationMessage {
                    role: crate::agent::ConversationRole::User,
                    content: content.display_text(),
                })
            }
            crate::request_builder::HistoryItem::InternalContinuation { text } => {
                Some(crate::agent::ConversationMessage {
                    role: crate::agent::ConversationRole::User,
                    content: text,
                })
            }
            item @ crate::request_builder::HistoryItem::AssistantTurn { .. } => item
                .assistant_text()
                .map(|content| crate::agent::ConversationMessage {
                    role: crate::agent::ConversationRole::Assistant,
                    content,
                }),
            _ => None,
        })
        .collect()
}

/// Fresh token estimate for a restored session request.
///
/// Response and cache accounting are not persisted in transcripts, so they must
/// not cross a session boundary (always zeroed here).
pub fn restored_session_token_usage(
    agent: &Agent,
    model_id: &str,
    runtime_snapshot: &crate::runtime_context::RuntimeSnapshot,
) -> Result<crate::session::event::TokenUsageEvent> {
    let (usage, prompt_composition) = agent.candidate_session_usage_with_composition(
        model_id,
        runtime_snapshot,
        agent.memory_snapshot(),
    )?;
    Ok(restored_usage_event(usage, prompt_composition))
}

fn restored_usage_event(
    usage: crate::agent::TokenUsageEstimate,
    prompt_composition: Vec<crate::agent::PromptCompositionEntry>,
) -> crate::session::event::TokenUsageEvent {
    crate::session::event::TokenUsageEvent::with_breakdown(
        usage.used_tokens,
        usage.context_window_tokens,
        usage.input_tokens,
        0,
        0,
    )
    .with_prompt_composition(prompt_composition)
}

#[cfg(test)]
#[path = "../../tests/internal/session/restore/integration_tests.rs"]
mod integration_tests;
