use crate::event_store::{ChildSessionSummary, SubagentJob, TranscriptEvent, TranscriptRecord};
use indexmap::IndexMap;
use std::collections::BTreeMap;

struct Delegation<'a> {
    parent_session_id: &'a str,
    parent_run_id: &'a str,
    timestamp_ms: u128,
    job: SubagentJob,
}

fn delegations(records: &[TranscriptRecord]) -> impl Iterator<Item = Delegation<'_>> {
    let mut runs = IndexMap::new();
    for record in records {
        match &record.event {
            TranscriptEvent::SubagentStarted {
                run_id,
                parent_session_id,
                parent_run_id,
                child_session_id,
                agent_name,
                summary,
                pool_ordinal,
            } if parent_session_id == &record.session_id => {
                runs.insert(
                    run_id,
                    Delegation {
                        parent_session_id,
                        parent_run_id,
                        timestamp_ms: record.timestamp_ms,
                        job: SubagentJob {
                            active: true,
                            run_id: run_id.clone(),
                            child_session_id: child_session_id.clone(),
                            agent_name: agent_name.clone(),
                            status: "running".into(),
                            summary: summary.clone(),
                            pool_ordinal: *pool_ordinal,
                        },
                    },
                );
            }
            TranscriptEvent::SubagentResult {
                run_id,
                parent_session_id,
                child_session_id,
                status,
                summary,
                ..
            } if parent_session_id == &record.session_id => {
                if let Some(run) = runs.get_mut(run_id)
                    && &run.job.child_session_id == child_session_id
                {
                    run.job.active = false;
                    run.job.status.clone_from(status);
                    run.job.summary.clone_from(summary);
                }
            }
            _ => {}
        }
    }
    runs.into_values()
}

pub(crate) fn project_child_session_summaries(
    records: &[TranscriptRecord],
) -> Vec<ChildSessionSummary> {
    let mut children = BTreeMap::new();
    for run in delegations(records) {
        let job = run.job;
        children.insert(
            job.child_session_id.clone(),
            ChildSessionSummary {
                parent_session_id: run.parent_session_id.to_owned(),
                parent_run_id: run.parent_run_id.to_owned(),
                child_session_id: job.child_session_id,
                agent_name: job.agent_name,
                status: job.status,
                summary: job.summary,
                timestamp_ms: run.timestamp_ms,
                pool_ordinal: job.pool_ordinal,
            },
        );
    }
    let mut children = children.into_values().collect::<Vec<_>>();
    children.sort_by_key(|child| child.timestamp_ms);
    children
}

pub(crate) fn project_subagent_jobs(records: &[TranscriptRecord]) -> Vec<SubagentJob> {
    let mut jobs: Vec<_> = delegations(records).map(|run| run.job).collect();
    jobs.sort_by(|a, b| a.run_id.cmp(&b.run_id));
    jobs
}

#[cfg(test)]
#[path = "../../tests/internal/projection/job_board/job_board_tests.rs"]
mod tests;
