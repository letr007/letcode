use anyhow::Result;
use indexmap::IndexMap;

use crate::event_store::{
    ChildSessionSummary, SubagentRunSummary, TranscriptRecord,
    read_child_session_records_allow_partial_tail, read_main_session_records_allow_partial_tail,
    unix_timestamp_ms,
};
use crate::session::child_view::project_members_from_records;
use crate::session::{SessionEvent, SessionManager, TurnOutcome};

#[derive(Clone, Debug)]
pub(crate) struct SessionMember {
    pub child_session_id: String,
    pub agent_name: String,
    pub status: String,
    pub summary: String,
    pub timestamp_ms: u128,
    pub pool_ordinal: u32,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct SessionMembers(IndexMap<String, SessionMember>);

impl SessionMembers {
    pub(crate) fn update(
        &mut self,
        id: &str,
        name: Option<&str>,
        event: &SessionEvent,
    ) -> &SessionMember {
        let entry = self
            .0
            .entry(id.to_owned())
            .or_insert_with(|| SessionMember {
                child_session_id: id.to_owned(),
                agent_name: "subagent".into(),
                status: "running".into(),
                summary: String::new(),
                timestamp_ms: 0,
                pool_ordinal: 0,
            });
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            entry.agent_name = name.to_owned();
        }
        entry.timestamp_ms = unix_timestamp_ms();
        let status = match event {
            SessionEvent::TurnStarted => "running",
            SessionEvent::TurnFinished { outcome } => match outcome {
                TurnOutcome::Completed => "completed",
                TurnOutcome::Failed => "failed",
                TurnOutcome::Interrupted | TurnOutcome::Aborted => "cancelled",
            },
            SessionEvent::Interrupted => "cancelled",
            SessionEvent::Error(_) => "failed",
            SessionEvent::Done if entry.status == "running" => "completed",
            _ => return entry,
        };
        entry.status = status.to_owned();
        entry
    }

    pub(crate) fn finish(&mut self, result: &SubagentRunSummary) {
        if let Some(entry) = self.0.get_mut(&result.child_session_id) {
            entry.status = result.status.as_str().to_owned();
        }
    }

    fn merge(mut self, history: Vec<ChildSessionSummary>) -> Vec<SessionMember> {
        let mut members = Vec::with_capacity(history.len());
        for child in history {
            let mut status = child.status;
            if let Some(live) = self.0.shift_remove(&child.child_session_id)
                && (status.eq_ignore_ascii_case("running") || live.status == "running")
            {
                status = live.status;
            }
            members.push(SessionMember {
                child_session_id: child.child_session_id,
                agent_name: child.agent_name,
                status,
                summary: child.summary,
                timestamp_ms: child.timestamp_ms,
                pool_ordinal: child.pool_ordinal,
            });
        }
        members.extend(self.0.into_values());
        members
    }
}

impl SessionManager {
    pub(crate) fn members(&self, root: &str) -> Result<Vec<SessionMember>> {
        let (records, live) = self.read_with(
            root,
            |dir, id| match read_main_session_records_allow_partial_tail(dir, id) {
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
                {
                    Ok(Vec::new())
                }
                records => records,
            },
            |endpoint| endpoint.publication.members(),
        )?;
        let history = project_members_from_records(self.sessions_dir(), &records)?;
        Ok(live.unwrap_or_default().merge(history))
    }

    pub(crate) fn child_history(
        &self,
        root: &str,
        child_id: &str,
    ) -> Result<Vec<TranscriptRecord>> {
        if !self
            .members(root)?
            .iter()
            .any(|member| member.child_session_id == child_id)
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("child session {child_id} not found"),
            )
            .into());
        }
        read_child_session_records_allow_partial_tail(self.sessions_dir(), child_id)
    }
}
