use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Result, anyhow};

use crate::event_store::{
    ChildSessionSummary, TranscriptRecord, read_child_session_records_allow_partial_tail,
    read_records,
};
use crate::projection::runtime_context::RuntimeActiveContext;
use crate::projection::{
    RuntimeRestoreSnapshot, SessionContextCursor, project_runtime_restore_snapshot,
};
use crate::session::restore::{
    default_resume_cursor, project_runtime_restore_snapshot_with_children,
};
use crate::session::runner::SessionTransportEventSender;
use crate::session::subagent::SubagentPool;
use crate::session::{
    ChildNavigation, ErrorEvent, NoticeEvent, NoticeId, SessionTransportEvent, TranscriptRecorder,
};

/// Streaming assistant text of a child session that is still in flight.
///
/// The journal only holds durable messages, so a child view projection reads
/// this buffer to include the child's current, unpersisted answer.
#[derive(Clone, Default)]
pub(crate) struct ChildLiveText {
    inner: Arc<Mutex<HashMap<String, String>>>,
}

impl ChildLiveText {
    pub(crate) fn append(&self, child_session_id: &str, delta: &str) {
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner
            .entry(child_session_id.to_string())
            .or_default()
            .push_str(delta);
    }

    pub(crate) fn get(&self, child_session_id: &str) -> Option<String> {
        self.inner.lock().ok()?.get(child_session_id).cloned()
    }

    pub(crate) fn clear(&self, child_session_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.remove(child_session_id);
        }
    }
}

/// Parent-session view projection (frontend maps this to SessionResumed-like UI).
pub struct ParentViewProjection {
    pub snapshot: RuntimeRestoreSnapshot,
    pub runtime_context: RuntimeActiveContext,
}

/// Child-session view projection (frontend maps this to ChildSessionViewed).
pub struct ChildViewProjection {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub index: usize,
    pub total: usize,
    pub pool_ordinal: u32,
    pub records: Vec<TranscriptRecord>,
    pub runtime_context: RuntimeActiveContext,
    pub in_progress_assistant_text: Option<String>,
}

/// Resolve which child index to open for a navigation command.
pub fn select_child_navigation_index(
    children: &[ChildSessionSummary],
    navigation: ChildNavigation,
    anchor_child_session_id: Option<&str>,
) -> Option<usize> {
    if children.is_empty() {
        return None;
    }
    let current_index = anchor_child_session_id.and_then(|child_session_id| {
        children
            .iter()
            .position(|child| child.child_session_id == child_session_id)
    });
    Some(match navigation {
        ChildNavigation::List => return None,
        ChildNavigation::Session(session_id) => {
            return children
                .iter()
                .position(|child| child.child_session_id == session_id);
        }
        ChildNavigation::Toggle | ChildNavigation::First => 0,
        ChildNavigation::Next => current_index
            .map(|index| (index + 1) % children.len())
            .unwrap_or(0),
        ChildNavigation::Prev => current_index
            .map(|index| {
                if index == 0 {
                    children.len() - 1
                } else {
                    index - 1
                }
            })
            .unwrap_or(children.len() - 1),
    })
}

/// Sessions directory for a live transcript recorder (parent of the jsonl path).
pub fn sessions_dir_from_transcript(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
) -> Result<std::path::PathBuf> {
    let recorder = transcript
        .lock()
        .map_err(|_| anyhow!("transcript recorder poisoned"))?;
    recorder
        .path()
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| anyhow!("transcript path has no parent directory"))
}

/// Project the current live transcript as a parent/root view restore package.
pub fn project_parent_session_view(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    sessions_dir: impl AsRef<Path>,
) -> Result<ParentViewProjection> {
    let (session_id, records, branch_id) = {
        let recorder = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        (
            recorder.session_id().to_string(),
            read_records(recorder.path())?,
            recorder.current_context_branch_id().map(str::to_string),
        )
    };
    let snapshot = project_runtime_restore_snapshot_with_children(
        session_id,
        records,
        SessionContextCursor {
            branch_id,
            leaf_sequence: None,
        },
        sessions_dir,
    )?;
    let runtime_context = RuntimeActiveContext::try_from(&snapshot.snapshot)?;
    Ok(ParentViewProjection {
        snapshot,
        runtime_context,
    })
}

pub fn project_child_session_view_from_file(
    sessions_dir: impl AsRef<Path>,
    parent_session_id: impl Into<String>,
    navigation: ChildNavigation,
    anchor_child_session_id: Option<&str>,
    live_text: &ChildLiveText,
) -> Result<Option<ChildViewProjection>> {
    let sessions_dir = sessions_dir.as_ref();
    let parent_session_id = parent_session_id.into();
    let children = project_session_members(sessions_dir, &parent_session_id)?;
    project_child_session_view_with_children(
        sessions_dir,
        parent_session_id,
        &children,
        navigation,
        anchor_child_session_id,
        live_text,
    )
}

pub(crate) fn list_child_sessions_for_parent(
    base_dir: impl AsRef<Path>,
    parent_records: &[TranscriptRecord],
) -> Vec<ChildSessionSummary> {
    let base_dir = base_dir.as_ref();
    let mut children = crate::projection::project_child_session_summaries(parent_records);
    children.retain(|child| {
        crate::event_store::child_session_exists(base_dir, &child.child_session_id)
    });
    children
}

pub(crate) fn project_session_members(
    sessions_dir: &Path,
    root_session_id: &str,
) -> Result<Vec<ChildSessionSummary>> {
    let records = crate::event_store::read_main_session_records_allow_partial_tail(
        sessions_dir,
        root_session_id,
    )?;
    project_members_from_records(sessions_dir, &records)
}

pub(crate) fn project_members_from_records(
    sessions_dir: &Path,
    records: &[TranscriptRecord],
) -> Result<Vec<ChildSessionSummary>> {
    if crate::projection::restore_subagents_policy(records)?.mode
        == crate::configuration::SubagentMode::Swarm
    {
        let snapshot = crate::session::subagent::swarm::project(sessions_dir, records)?;
        return Ok(snapshot
            .latest_jobs()
            .into_iter()
            .filter_map(|job| {
                Some(ChildSessionSummary {
                    parent_session_id: job.parent_session_id?,
                    parent_run_id: job.run_id?,
                    child_session_id: job.child_session_id?,
                    agent_name: job.role,
                    status: job.status,
                    summary: String::new(),
                    timestamp_ms: 0,
                    pool_ordinal: job.pool_ordinal?,
                })
            })
            .collect());
    }
    Ok(SubagentPool::child_sessions(sessions_dir, records))
}

fn project_child_session_view_with_children(
    sessions_dir: &Path,
    parent_session_id: String,
    children: &[ChildSessionSummary],
    navigation: ChildNavigation,
    anchor_child_session_id: Option<&str>,
    live_text: &ChildLiveText,
) -> Result<Option<ChildViewProjection>> {
    let Some(index) = select_child_navigation_index(children, navigation, anchor_child_session_id)
    else {
        return Ok(None);
    };
    let child = &children[index];
    let records =
        read_child_session_records_allow_partial_tail(sessions_dir, &child.child_session_id)?;
    let snapshot = project_runtime_restore_snapshot(
        child.child_session_id.clone(),
        records,
        default_resume_cursor(),
        &[],
    )?;
    let runtime_context = RuntimeActiveContext::try_from(&snapshot.snapshot)?;
    let records = snapshot.records;
    Ok(Some(ChildViewProjection {
        parent_session_id,
        child_session_id: child.child_session_id.clone(),
        agent_name: child.agent_name.clone(),
        index,
        total: children.len(),
        pool_ordinal: child.pool_ordinal,
        records,
        runtime_context,
        in_progress_assistant_text: if child.status == "running" {
            live_text.get(&child.child_session_id)
        } else {
            live_text.clear(&child.child_session_id);
            None
        },
    }))
}

pub(super) struct ChildView {
    transcript: Arc<Mutex<TranscriptRecorder>>,
    events: SessionTransportEventSender,
    sessions_dir: PathBuf,
    pub(super) live_text: ChildLiveText,
    selected: Option<Selection>,
    refresh: tokio::time::Interval,
}

pub(super) struct Selection {
    parent_id: String,
    child_id: String,
    shown: Position,
    journals: Option<Journals>,
}

#[derive(PartialEq, Eq)]
struct Position {
    last_sequence: Option<u64>,
    index: usize,
    total: usize,
}

#[derive(PartialEq, Eq)]
struct Journals {
    parent: Option<JournalFingerprint>,
    members: HashMap<String, Option<JournalFingerprint>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JournalFingerprint {
    len: u64,
    modified: Option<std::time::SystemTime>,
}

fn journal_fingerprint(path: &Path) -> Option<JournalFingerprint> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(JournalFingerprint {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

impl ChildView {
    pub(super) fn new(
        transcript: &Arc<Mutex<TranscriptRecorder>>,
        events: &SessionTransportEventSender,
        sessions_dir: &Path,
        live_text: ChildLiveText,
    ) -> Self {
        let mut refresh = tokio::time::interval(std::time::Duration::from_millis(250));
        refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        Self {
            transcript: Arc::clone(transcript),
            events: events.clone(),
            sessions_dir: sessions_dir.to_owned(),
            live_text,
            selected: None,
            refresh,
        }
    }

    pub(super) fn child(&mut self, navigation: ChildNavigation, anchor: Option<&str>) {
        if navigation == ChildNavigation::Toggle && self.selected.is_some() {
            return self.parent();
        }
        if let Some(selected) = emit_view_child(
            &self.transcript,
            &self.events,
            Some(&self.sessions_dir),
            navigation,
            anchor,
            &self.live_text,
        ) {
            self.selected = Some(selected);
        }
    }

    pub(super) fn parent(&mut self) {
        emit_view_parent(&self.transcript, &self.events, Some(&self.sessions_dir));
        self.selected = None;
    }

    pub(super) fn reset(&mut self) {
        self.selected = None;
        if let Ok(mut pending) = self.live_text.inner.lock() {
            pending.clear();
        }
    }

    pub(super) async fn refresh_when_due(&mut self) {
        if self.selected.is_none() {
            return std::future::pending().await;
        }
        self.refresh.tick().await;
        if let Err(error) = self.refresh() {
            let _ = self
                .events
                .send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                    "failed to refresh child transcript: {error}"
                ))));
        }
    }

    fn refresh(&mut self) -> Result<()> {
        let Some(selected) = self.selected.as_mut() else {
            return Ok(());
        };
        let recorder = self
            .transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?;
        let parent = journal_fingerprint(recorder.path());
        drop(recorder);
        let members = selected
            .journals
            .iter()
            .flat_map(|journals| journals.members.keys())
            .map(|id| {
                let path = crate::event_store::child_session_path(&self.sessions_dir, id);
                (id.clone(), journal_fingerprint(&path))
            })
            .collect();
        let mut journals = Journals { parent, members };
        if selected.journals.as_ref() == Some(&journals) {
            return Ok(());
        }
        let children = project_session_members(&self.sessions_dir, &selected.parent_id)?;
        let Some(view) = project_child_session_view_with_children(
            &self.sessions_dir,
            selected.parent_id.clone(),
            &children,
            ChildNavigation::Session(selected.child_id.clone()),
            None,
            &self.live_text,
        )?
        else {
            return Ok(());
        };
        let position = view.position();
        if position != selected.shown {
            view.send(&self.events);
            selected.shown = position;
        }
        let members = children
            .into_iter()
            .map(|child| {
                let id = child.child_session_id;
                let fingerprint = journals.members.remove(&id).flatten();
                (id, fingerprint)
            })
            .collect();
        journals.members = members;
        selected.journals = Some(journals);
        Ok(())
    }
}

impl ChildViewProjection {
    fn position(&self) -> Position {
        Position {
            last_sequence: self.records.last().map(|record| record.sequence),
            index: self.index,
            total: self.total,
        }
    }

    fn send(self, events: &SessionTransportEventSender) {
        let _ = events.send(SessionTransportEvent::ChildSessionViewed {
            parent_session_id: self.parent_session_id,
            child_session_id: self.child_session_id,
            agent_name: self.agent_name,
            index: self.index,
            total: self.total,
            pool_ordinal: self.pool_ordinal,
            records: self.records,
            runtime_context: self.runtime_context,
            in_progress_assistant_text: self.in_progress_assistant_text,
        });
    }
}

pub(super) fn emit_view_parent(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    event_tx: &SessionTransportEventSender,
    sessions_dir: Option<&Path>,
) {
    let dir = match sessions_dir.map(Path::to_path_buf) {
        Some(dir) => Ok(dir),
        None => sessions_dir_from_transcript(transcript),
    };
    match dir.and_then(|dir| project_parent_session_view(transcript, dir)) {
        Ok(projected) => {
            let snapshot = projected.snapshot;
            let _ = event_tx.send(SessionTransportEvent::ParentSessionViewed {
                session_id: snapshot.session_id,
                branch_id: snapshot.branch_id,
                records: snapshot.records,
                model_id: snapshot.latest_model,
                token_usage: None,
                runtime_context: projected.runtime_context,
            });
        }
        Err(error) => {
            let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                "failed to view parent transcript: {error}"
            ))));
        }
    }
}

pub(super) fn emit_view_child(
    transcript: &Arc<Mutex<TranscriptRecorder>>,
    event_tx: &SessionTransportEventSender,
    sessions_dir: Option<&Path>,
    navigation: ChildNavigation,
    anchor_child_session_id: Option<&str>,
    live_text: &ChildLiveText,
) -> Option<Selection> {
    let dir = match sessions_dir.map(Path::to_path_buf) {
        Some(dir) => Ok(dir),
        None => sessions_dir_from_transcript(transcript),
    };
    match dir.and_then(|dir| {
        let parent_session_id = transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?
            .session_id()
            .to_string();
        project_child_session_view_from_file(
            dir,
            parent_session_id,
            navigation,
            anchor_child_session_id,
            live_text,
        )
    }) {
        Ok(None) => {
            let _ = event_tx.send(SessionTransportEvent::Notice(
                NoticeEvent::info("No child subagent transcripts for this session")
                    .with_message_id(NoticeId::NoChildTranscripts),
            ));
            None
        }
        Ok(Some(view)) => {
            let selected = Selection {
                parent_id: view.parent_session_id.clone(),
                child_id: view.child_session_id.clone(),
                shown: view.position(),
                journals: None,
            };
            view.send(event_tx);
            Some(selected)
        }
        Err(error) => {
            let _ = event_tx.send(SessionTransportEvent::Error(ErrorEvent::new(format!(
                "failed to view child transcript: {error}"
            ))));
            None
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/session/child_view/child_view_integration_tests.rs"]
mod integration_tests;
