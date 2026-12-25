use super::subscription::SessionView;
use super::{SessionManager, SessionTransportEvent};
use crate::event_store::SessionSummary;
use crate::event_store::archive::{merged_session_summaries, session_is_archived};
use anyhow::Result;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionScope {
    Workspace,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SessionStatus {
    Idle,
    Running,
    Compacting,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionActivity {
    pub status: SessionStatus,
    pub pending_permissions_count: usize,
    pub pending_questions_count: usize,
    pub is_empty_draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SessionListItem {
    pub summary: SessionSummary,
    pub active: Option<SessionActivity>,
    pub archived: bool,
}

#[derive(Clone, Debug)]
pub(crate) enum SessionListUpdate {
    Changed(Arc<SessionListItem>),
    Inactive { session_id: String, deleted: bool },
    Refresh,
}

pub(crate) struct SessionListSubscription {
    pub items: Vec<SessionListItem>,
    pub changes: broadcast::Receiver<SessionListUpdate>,
}

#[derive(Clone)]
pub(super) struct Directory(Arc<Mutex<State>>);

struct State {
    workspace: String,
    active: BTreeMap<String, Arc<SessionListItem>>,
    changes: broadcast::Sender<SessionListUpdate>,
    history_revision: u64,
}

impl Directory {
    pub(super) fn new(workspace: String) -> Self {
        Self(Arc::new(Mutex::new(State {
            workspace,
            active: BTreeMap::new(),
            changes: broadcast::channel(256).0,
            history_revision: 0,
        })))
    }

    pub(super) fn update(&self, view: &SessionView) {
        let mut state = self.0.lock().expect("session directory poisoned");
        let entry = view.list_item(&state.workspace);
        let id = &entry.summary.session_id;
        if state
            .active
            .get(id)
            .is_some_and(|old| old.as_ref() == &entry)
        {
            return;
        }
        let entry = Arc::new(entry);
        state
            .active
            .insert(entry.summary.session_id.clone(), entry.clone());
        let _ = state.changes.send(SessionListUpdate::Changed(entry));
    }

    pub(super) fn inactive(&self, id: &str, deleted: bool) {
        let mut state = self.0.lock().expect("session directory poisoned");
        state.active.remove(id);
        state.history_revision += 1;
        let _ = state.changes.send(SessionListUpdate::Inactive {
            session_id: id.to_owned(),
            deleted,
        });
    }

    pub(super) fn refresh(&self) {
        let mut state = self.0.lock().expect("session directory poisoned");
        state.history_revision += 1;
        let _ = state.changes.send(SessionListUpdate::Refresh);
    }
}

impl SessionView {
    fn list_item(&self, workspace: &str) -> SessionListItem {
        use SessionTransportEvent::*;
        let permissions = self
            .interactions
            .values()
            .filter(|event| {
                matches!(
                    event,
                    PermissionRequested { .. } | ChildPermissionRequested { .. }
                )
            })
            .count();
        let active = SessionActivity {
            status: if self.compacting {
                SessionStatus::Compacting
            } else if self.running {
                SessionStatus::Running
            } else {
                SessionStatus::Idle
            },
            pending_permissions_count: permissions,
            pending_questions_count: self.interactions.len() - permissions,
            is_empty_draft: !self.has_content
                && self.projection.session_title.is_none()
                && !self.compacting
                && !self.running
                && !self.starting_prompt
                && self.interactions.is_empty()
                && self.user_shells.is_empty()
                && self.queue.is_empty(),
        };
        SessionListItem {
            summary: SessionSummary {
                session_id: self.projection.session_id.clone(),
                record_count: 0,
                first_timestamp_ms: None,
                last_timestamp_ms: Some(self.updated_at_ms),
                model: Some(self.projection.model_id.clone()),
                title: self.projection.session_title.clone(),
                last_user_summary: None,
                last_assistant_summary: None,
                workspace: Some(workspace.to_owned()),
            },
            active: Some(active),
            archived: false,
        }
    }
}

impl SessionManager {
    pub(crate) fn archive_idle(
        &self,
        config: crate::configuration::SessionArchiveConfig,
    ) -> Result<crate::event_store::archive::ArchiveRunReport> {
        let report = crate::event_store::archive::run_archive_pass(
            self.sessions_dir(),
            config,
            crate::event_store::archive::ArchiveBudget::default(),
        )?;
        if !report.archived_sessions.is_empty() {
            self.directory.refresh();
        }
        Ok(report)
    }

    pub(crate) fn list(&self, scope: SessionScope) -> Result<Vec<SessionListItem>> {
        Ok(self.list_snapshot(scope)?.items)
    }

    pub(crate) fn subscribe_list(&self) -> Result<SessionListSubscription> {
        self.list_snapshot(SessionScope::Workspace)
    }

    fn list_snapshot(&self, scope: SessionScope) -> Result<SessionListSubscription> {
        let directory = &self.directory.0;
        loop {
            let revision = directory
                .lock()
                .expect("session directory poisoned")
                .history_revision;
            let history = merged_session_summaries(self.sessions_dir())?;
            let (workspace, active, changes) = {
                let state = directory.lock().expect("session directory poisoned");
                if revision != state.history_revision {
                    continue;
                }
                (
                    state.workspace.clone(),
                    state.active.clone(),
                    state.changes.subscribe(),
                )
            };
            let mut items = BTreeMap::new();
            for summary in history {
                if scope == SessionScope::Workspace
                    && summary.workspace.as_deref() != Some(&workspace)
                    && !active.contains_key(&summary.session_id)
                {
                    continue;
                }
                let archived = session_is_archived(self.sessions_dir(), &summary.session_id);
                items.insert(
                    summary.session_id.clone(),
                    SessionListItem {
                        summary,
                        archived,
                        active: None,
                    },
                );
            }
            for (id, live) in active {
                let mut item = live.as_ref().clone();
                if let Some(stored) = items.remove(&id) {
                    let history = stored.summary;
                    item.summary.record_count = history.record_count;
                    item.summary.first_timestamp_ms = history.first_timestamp_ms;
                    item.summary.last_timestamp_ms = item
                        .summary
                        .last_timestamp_ms
                        .max(history.last_timestamp_ms);
                    item.summary.last_user_summary = history.last_user_summary;
                    item.summary.last_assistant_summary = history.last_assistant_summary;
                    item.summary.workspace = history.workspace;
                }
                items.insert(id, item);
            }
            let mut items = items.into_values().collect::<Vec<_>>();
            items.sort_by_key(|item| std::cmp::Reverse(item.summary.last_timestamp_ms));
            return Ok(SessionListSubscription { items, changes });
        }
    }
}
