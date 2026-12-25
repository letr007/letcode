use anyhow::{Result, anyhow};
use serde_json::json;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::event_store::TranscriptEvent;
use crate::session::TranscriptRecorder;
use crate::subagent::{SubagentJob, SubagentPool, SubagentRunSummary, SubagentStatus};
use crate::tool::{ToolResult, ToolSubagentControl};

#[derive(Clone, Default)]
pub(crate) struct ChildCompletions {
    queue: Arc<Mutex<Vec<std::result::Result<SubagentRunSummary, String>>>>,
}

impl ChildCompletions {
    pub(crate) fn push(&self, result: std::result::Result<SubagentRunSummary, String>) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(result);
        }
    }
}

#[derive(Clone)]
pub(crate) struct SubagentControl {
    runtime: SubagentPool,
    sessions_dir: PathBuf,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    child_completions: Option<ChildCompletions>,
}

impl SubagentControl {
    pub(crate) fn new(
        runtime: SubagentPool,
        sessions_dir: PathBuf,
        transcript: Arc<Mutex<TranscriptRecorder>>,
    ) -> Self {
        Self {
            runtime,
            sessions_dir,
            transcript,
            child_completions: None,
        }
    }

    pub(crate) fn with_completions(mut self, completions: Option<ChildCompletions>) -> Self {
        self.child_completions = completions;
        self
    }

    pub(crate) fn control(
        &self,
        command: ToolSubagentControl,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<ToolResult>> + Send + '_>> {
        Box::pin(async move {
            let tool_name = command.name();
            match &command {
                ToolSubagentControl::Jobs => {
                    let parent_records = self.parent_records()?;
                    if crate::projection::restore_subagents_policy(&parent_records)?.mode
                        == crate::configuration::SubagentMode::Swarm
                    {
                        let snapshot = self
                            .runtime
                            .swarm_snapshot(&self.sessions_dir, &parent_records)?;
                        return Ok(ToolResult::ok(
                            tool_name,
                            json!({"jobs": snapshot.latest_jobs()}),
                        ));
                    }
                    let mut jobs = crate::projection::project_subagent_jobs(&parent_records);
                    merge_live_jobs(&mut jobs, self.runtime.active_jobs(), &parent_records);
                    Ok(ToolResult::ok(tool_name, json!({"jobs": jobs})))
                }
                ToolSubagentControl::StatusRun(id) | ToolSubagentControl::StatusSession(id) => {
                    let records = self.parent_records()?;
                    if crate::projection::restore_subagents_policy(&records)?.mode
                        == crate::configuration::SubagentMode::Swarm
                    {
                        let key = if matches!(command, ToolSubagentControl::StatusRun(_)) {
                            "run_id"
                        } else {
                            "session_id"
                        };
                        let value = id.as_str();
                        let snapshot = self.runtime.swarm_snapshot(&self.sessions_dir, &records)?;
                        let job = if key == "run_id" {
                            snapshot
                                .runs
                                .iter()
                                .find(|job| job.run_id.as_deref() == Some(value))
                                .cloned()
                        } else {
                            snapshot
                                .latest_jobs()
                                .into_iter()
                                .find(|job| job.session_id == value)
                        };
                        return match job {
                            Some(job) => Ok(ToolResult::ok(tool_name, serde_json::to_value(job)?)),
                            None => Ok(ToolResult::err(
                                tool_name,
                                format!("unknown swarm {key}: {value}"),
                            )),
                        };
                    }
                    let run_id = id.as_str();
                    let job = self.job(run_id)?;
                    match job {
                        Some(job) => Ok(ToolResult::ok(tool_name, serde_json::to_value(job)?)),
                        None => Ok(ToolResult::err(
                            tool_name,
                            format!("unknown subagent run_id: {run_id}"),
                        )),
                    }
                }
                ToolSubagentControl::Wait(run_id) => {
                    let Some(job) = self.job(run_id)? else {
                        return Ok(ToolResult::err(
                            tool_name,
                            format!("unknown subagent run_id: {run_id}"),
                        ));
                    };
                    if !job.active {
                        return Ok(ToolResult::err(
                            tool_name,
                            format!("subagent run is already terminal: {run_id}"),
                        ));
                    }
                    let Some(mut foreground) = self.runtime.claim_foreground(run_id)? else {
                        return Ok(ToolResult::err(
                            tool_name,
                            format!("subagent run is already terminal or foregrounded: {run_id}"),
                        ));
                    };
                    let result = self.runtime.wait_for_result(run_id).await?;
                    match result {
                        Some(result) => {
                            foreground.retain();
                            let model_text = result.model_text();
                            Ok(ToolResult::ok(
                                tool_name,
                                json!({
                                    "run_id": result.run_id,
                                    "child_session_id": result.child_session_id,
                                    "agent_name": result.agent_name,
                                    "status": result.status.as_str(),
                                    "failure_kind": result.failure_kind.map(|kind| kind.as_str()),
                                    "summary": result.summary,
                                    "structured_result": result.structured_result,
                                    "active": false,
                                }),
                            )
                            .with_model_text(model_text))
                        }
                        None => {
                            self.runtime.release_foreground(run_id);
                            Ok(ToolResult::err(
                                tool_name,
                                format!("subagent run ended without a terminal result: {run_id}"),
                            ))
                        }
                    }
                }
                ToolSubagentControl::Cancel(run_id) => {
                    if self.job(run_id)?.is_some() && self.runtime.cancel_run(run_id) {
                        Ok(ToolResult::ok(
                            tool_name,
                            json!({"run_id": run_id, "cancellation_requested": true}),
                        ))
                    } else if let Some(job) = self.job(run_id)? {
                        Ok(ToolResult::ok(
                            tool_name,
                            json!({"run_id": run_id, "cancellation_requested": false, "job": job}),
                        ))
                    } else {
                        Ok(ToolResult::err(
                            tool_name,
                            format!("unknown subagent run_id: {run_id}"),
                        ))
                    }
                }
            }
        })
    }

    pub(crate) fn take_completed(
        &self,
        deliver: &mut dyn FnMut(&str, &SubagentRunSummary) -> Result<()>,
    ) -> Result<()> {
        let Some(queue) = &self.child_completions else {
            return Ok(());
        };
        let caller = self
            .transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))?
            .session_id()
            .to_string();
        if self.runtime.member_scope_stopped(&caller) {
            return Ok(());
        }
        let mut queue = queue
            .queue
            .lock()
            .map_err(|_| anyhow!("child completion queue poisoned"))?;
        for result in queue.drain(..) {
            let result = result.map_err(|error| anyhow!("background subagent failed: {error}"))?;
            if result.status == SubagentStatus::Cancelled
                || self.runtime.is_foregrounded(&result.run_id)
            {
                continue;
            }
            deliver(&caller, &result)?;
        }
        Ok(())
    }

    fn job(&self, run_id: &str) -> Result<Option<SubagentJob>> {
        let parent_records = self.parent_records()?;
        if crate::projection::restore_subagents_policy(&parent_records)?.mode
            == crate::configuration::SubagentMode::Swarm
        {
            let snapshot = self
                .runtime
                .swarm_snapshot(&self.sessions_dir, &parent_records)?;
            let caller = parent_records
                .first()
                .ok_or_else(|| anyhow!("missing caller session"))?
                .session_id
                .as_str();
            let Some(run) = snapshot
                .runs
                .iter()
                .find(|run| run.run_id.as_deref() == Some(run_id))
            else {
                return Ok(None);
            };
            let mut ancestor = snapshot
                .members
                .get(&run.session_id)
                .map(|member| member.parent_session_id.as_str());
            let mut owned = false;
            while let Some(parent) = ancestor {
                if parent == caller {
                    owned = true;
                    break;
                }
                ancestor = snapshot
                    .members
                    .get(parent)
                    .map(|member| member.parent_session_id.as_str());
            }
            if !owned {
                return Ok(None);
            }
            return Ok(Some(SubagentJob {
                active: run.active,
                run_id: run_id.into(),
                child_session_id: run.session_id.clone(),
                agent_name: run.role.clone(),
                status: run.status.clone(),
                summary: self
                    .runtime
                    .completed_result(run_id)
                    .map_or_else(String::new, |result| result.summary),
                pool_ordinal: run.pool_ordinal.unwrap_or(0),
            }));
        }
        if let Some(result) = self.runtime.completed_result(run_id) {
            let pool_ordinal = pool_ordinal_for_run(&parent_records, run_id);
            if pool_ordinal > 0 {
                let mut job = SubagentJob::from_result(result);
                job.pool_ordinal = pool_ordinal;
                return Ok(Some(job));
            }
        }
        if let Some(job) = self.runtime.active_jobs().into_iter().find(|job| {
            job.run_id == run_id && pool_ordinal_for_run(&parent_records, &job.run_id) > 0
        }) {
            return Ok(Some(job));
        }
        Ok(crate::projection::project_subagent_jobs(&parent_records)
            .into_iter()
            .find(|job| job.run_id == run_id))
    }

    fn parent_records(&self) -> Result<Vec<crate::event_store::TranscriptRecord>> {
        self.transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))
            .and_then(|recorder| {
                crate::event_store::read_records_allow_partial_tail(recorder.path())
            })
    }
}

fn pool_ordinal_for_run(records: &[crate::event_store::TranscriptRecord], run_id: &str) -> u32 {
    records
        .iter()
        .find_map(|record| match &record.event {
            TranscriptEvent::SubagentStarted {
                run_id: recorded,
                pool_ordinal,
                ..
            } if recorded == run_id => Some(*pool_ordinal),
            _ => None,
        })
        .unwrap_or(0)
}

fn merge_live_jobs(
    jobs: &mut Vec<SubagentJob>,
    live: Vec<SubagentJob>,
    parent_records: &[crate::event_store::TranscriptRecord],
) {
    for live_job in live {
        if pool_ordinal_for_run(parent_records, &live_job.run_id) == 0 {
            continue;
        }
        if let Some(job) = jobs.iter_mut().find(|job| job.run_id == live_job.run_id) {
            *job = live_job;
        } else {
            jobs.push(live_job);
        }
    }
    jobs.sort_by_key(|job| (job.pool_ordinal, job.run_id.clone()));
}
