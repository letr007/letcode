use anyhow::{Result, anyhow};
use serde_json::json;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use crate::subagent::{SubagentJob, SubagentPool, SubagentRunSummary};
use crate::tool::ToolResult;
use crate::transcript::{TranscriptEvent, TranscriptRecorder};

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

    pub(crate) fn control<'a>(
        &'a self,
        tool_name: &'a str,
        args: &'a serde_json::Value,
    ) -> Pin<Box<dyn std::future::Future<Output = Result<ToolResult>> + Send + 'a>> {
        Box::pin(async move {
            match tool_name {
                crate::tool_names::TOOL_AGENT_JOBS => {
                    let parent_records = self.parent_records()?;
                    if crate::transcript::restore_subagents_policy(&parent_records)?.mode
                        == crate::config::SubagentMode::Swarm
                    {
                        let snapshot = self
                            .runtime
                            .swarm_snapshot(&self.sessions_dir, &parent_records)?;
                        return Ok(ToolResult::ok(
                            tool_name,
                            json!({"jobs": snapshot.latest_jobs()}),
                        ));
                    }
                    let mut jobs = crate::transcript::project_subagent_jobs(
                        &self.sessions_dir,
                        &parent_records,
                    )?;
                    merge_live_jobs(&mut jobs, self.runtime.active_jobs(), &parent_records);
                    Ok(ToolResult::ok(tool_name, json!({"jobs": jobs})))
                }
                crate::tool_names::TOOL_AGENT_STATUS => {
                    let records = self.parent_records()?;
                    if crate::transcript::restore_subagents_policy(&records)?.mode
                        == crate::config::SubagentMode::Swarm
                    {
                        let (key, value) = swarm_status_selector(args)?;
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
                    let run_id = control_run_id(tool_name, args)?;
                    let job = self.job(run_id)?;
                    match job {
                        Some(job) => Ok(ToolResult::ok(tool_name, serde_json::to_value(job)?)),
                        None => Ok(ToolResult::err(
                            tool_name,
                            format!("unknown subagent run_id: {run_id}"),
                        )),
                    }
                }
                crate::tool_names::TOOL_AGENT_WAIT => {
                    let run_id = control_run_id(tool_name, args)?;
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
                crate::tool_names::TOOL_AGENT_CANCEL => {
                    let run_id = control_run_id(tool_name, args)?;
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
                _ => Ok(ToolResult::err(
                    tool_name,
                    format!("unknown subagent control tool: {tool_name}"),
                )),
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
            if self.runtime.is_foregrounded(&result.run_id) {
                continue;
            }
            deliver(&caller, &result)?;
        }
        Ok(())
    }

    fn job(&self, run_id: &str) -> Result<Option<SubagentJob>> {
        let parent_records = self.parent_records()?;
        if crate::transcript::restore_subagents_policy(&parent_records)?.mode
            == crate::config::SubagentMode::Swarm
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
        Ok(
            crate::transcript::project_subagent_jobs(&self.sessions_dir, &parent_records)?
                .into_iter()
                .find(|job| job.run_id == run_id),
        )
    }

    fn parent_records(&self) -> Result<Vec<crate::transcript::TranscriptRecord>> {
        self.transcript
            .lock()
            .map_err(|_| anyhow!("transcript recorder poisoned"))
            .and_then(|recorder| {
                crate::transcript::read_records_allow_partial_tail(recorder.path())
            })
    }
}

fn pool_ordinal_for_run(records: &[crate::transcript::TranscriptRecord], run_id: &str) -> u32 {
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

fn control_run_id<'a>(tool_name: &str, args: &'a serde_json::Value) -> Result<&'a str> {
    args.get("run_id")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|run_id| !run_id.is_empty())
        .ok_or_else(|| anyhow!("{tool_name} requires non-empty run_id"))
}

fn swarm_status_selector(args: &serde_json::Value) -> Result<(&str, &str)> {
    let object = args
        .as_object()
        .ok_or_else(|| anyhow!("agent__status requires an object"))?;
    anyhow::ensure!(
        object.len() == 1,
        "agent__status requires exactly one of run_id or session_id"
    );
    let (key, value) = object.iter().next().expect("one selector");
    anyhow::ensure!(
        key == "run_id" || key == "session_id",
        "agent__status requires run_id or session_id"
    );
    let value = value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow!("agent__status requires a non-empty {key}"))?;
    Ok((key, value))
}

fn merge_live_jobs(
    jobs: &mut Vec<SubagentJob>,
    live: Vec<SubagentJob>,
    parent_records: &[crate::transcript::TranscriptRecord],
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
