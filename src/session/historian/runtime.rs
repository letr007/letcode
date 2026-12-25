use crate::agent::{Agent, AgentTemplate, HistorianFailure, HistoryCoordinator, HistoryWork};
use crate::event_store::{HistorianExchangeEvent, TranscriptEvent};
use crate::model::ModelFailure;
use crate::projection::context_history::HistoryPublication;
use crate::session::TranscriptRecorder;
use crate::session::subagent::events::SubagentEventSender;
use crate::session::subagent::{
    SubagentPool, SubagentRunGovernance, SubagentRunSummary, SubagentStatus,
};
use crate::tool::NormalizedSubagentInput;
use anyhow::{Result, anyhow, ensure};
use futures_util::FutureExt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

struct Pending {
    run_id: String,
    first_source_id: Option<String>,
    source_len: usize,
    session_id: String,
    branch_id: String,
    revision: u64,
    receiver: oneshot::Receiver<(
        Result<HistoryPublication>,
        Option<crate::agent::historian::FailureClass>,
    )>,
    route: Option<crate::configuration::ModelRoute>,
    is_fallback: bool,
    cancelled: Arc<Mutex<bool>>,
}

pub(crate) enum HistorianOutput {
    Fallback(String),
    Status {
        session_id: String,
        running: bool,
        failed: bool,
    },
    Delta {
        child_session_id: String,
        text: String,
    },
    Clear {
        child_session_id: String,
    },
    Report {
        child_session_id: String,
        report_json: String,
        sequence: u64,
    },
    Finished {
        child_session_id: String,
        failed: bool,
    },
    Dropped {
        summary: SubagentRunSummary,
    },
}

pub(crate) type HistorianOutputSink = Arc<dyn Fn(HistorianOutput) + Send + Sync>;

/// Attempts the host spends on one uncovered region within one cooldown window.
/// Re-sending the same failing request at every request boundary is what turns
/// one failure into a storm; parking it for the cooldown bounds the retries
/// without stranding a session whose provider recovers.
const MAX_HISTORIAN_ATTEMPTS: u8 = 3;
const HISTORIAN_RETRY_COOLDOWN: Duration = Duration::from_secs(300);

impl HistorianFailure {
    pub(crate) fn defer_background_retry(&self, first: Option<&str>) -> bool {
        let delay = Duration::from_secs(15 * u64::from(self.attempts));
        self.first_source_id.as_deref() == first && self.failed_at.elapsed() < delay
    }

    pub(crate) fn fallback_candidate(&self) -> Option<&crate::configuration::ModelRoute> {
        if self.is_fallback
            || self.failed_at.elapsed() >= HISTORIAN_RETRY_COOLDOWN
            || (self.class == crate::agent::historian::FailureClass::Overflow
                && self.attempts == 1
                && self.source_len > 1)
        {
            return None;
        }
        self.failed_model.as_ref()
    }
}

pub(crate) struct HistorianRuntime {
    pool: SubagentPool,
    sessions_dir: std::path::PathBuf,
    transcript: Arc<Mutex<TranscriptRecorder>>,
    subagent_events: SubagentEventSender,
    output: HistorianOutputSink,
    pending: Mutex<Option<Pending>>,
    /// Last terminal failure, cleared by the next successful publication.
    failure: Mutex<Option<HistorianFailure>>,
    /// Largest source prefix this session has not yet seen rejected as oversized.
    /// Only ever reduced within a session, so discovery work is not repeated.
    pass_limit: Mutex<Option<usize>>,
}
impl HistorianRuntime {
    pub(crate) fn new(
        pool: SubagentPool,
        sessions_dir: std::path::PathBuf,
        transcript: Arc<Mutex<TranscriptRecorder>>,
        subagent_events: SubagentEventSender,
        output: HistorianOutputSink,
    ) -> Self {
        Self {
            pool,
            sessions_dir,
            transcript,
            subagent_events,
            output,
            pending: Mutex::new(None),
            failure: Mutex::new(None),
            pass_limit: Mutex::new(None),
        }
    }

    pub(crate) fn failure(&self) -> Option<HistorianFailure> {
        self.failure.lock().ok().and_then(|failure| failure.clone())
    }

    pub(crate) fn pass_limit(&self) -> Option<usize> {
        self.pass_limit.lock().ok().and_then(|limit| *limit)
    }

    /// Whether the uncovered region starting at `first_source_id` has spent all
    /// of its attempts inside the current cooldown window.
    pub(crate) fn exhausted(&self, first_source_id: Option<&str>) -> bool {
        self.failure
            .lock()
            .ok()
            .and_then(|failure| {
                failure.as_ref().map(|failure| {
                    (failure.is_fallback || failure.attempts >= MAX_HISTORIAN_ATTEMPTS)
                        && failure.failed_at.elapsed() < HISTORIAN_RETRY_COOLDOWN
                        && failure.first_source_id.as_deref() == first_source_id
                })
            })
            .unwrap_or(false)
    }

    fn record_failure(&self, mut failure: HistorianFailure) {
        if let Ok(mut slot) = self.failure.lock() {
            failure.attempts = match slot.as_ref() {
                Some(previous)
                    if previous.first_source_id == failure.first_source_id
                        && previous.failed_at.elapsed() < HISTORIAN_RETRY_COOLDOWN =>
                {
                    previous.attempts.saturating_add(1)
                }
                _ => 1,
            };
            *slot = Some(failure);
        }
    }

    fn clear_failure(&self) {
        if let Ok(mut slot) = self.failure.lock() {
            *slot = None;
        }
    }

    /// Halve the accepted prefix length after an oversized rejection. Takes the
    /// minimum so repeated observations of one failure stay idempotent.
    pub(crate) fn reduce_pass_limit(&self, source_len: usize) {
        let reduced = (source_len / 2).max(1);
        if let Ok(mut limit) = self.pass_limit.lock() {
            *limit = Some(limit.map_or(reduced, |current| current.min(reduced)));
        }
    }

    /// One rejected request must not cap every later pass.
    fn clear_pass_limit(&self) {
        if let Ok(mut limit) = self.pass_limit.lock() {
            *limit = None;
        }
    }

    pub(crate) fn is_running(&self) -> bool {
        self.pending.lock().is_ok_and(|pending| pending.is_some())
    }
    pub(crate) fn cancel(&self) {
        if let Ok(mut pending) = self.pending.lock()
            && let Some(job) = pending.take()
        {
            if let Ok(mut cancelled) = job.cancelled.lock() {
                *cancelled = true;
            }
            self.pool.cancel_run(&job.run_id);
        }
        if let Ok(mut slot) = self.failure.lock()
            && let Some(failure) = slot.as_mut()
        {
            failure.failed_model = None;
        }
        self.emit(false, false);
    }
    fn emit(&self, running: bool, failed: bool) {
        let session_id = self
            .transcript
            .lock()
            .map(|r| r.session_id().to_string())
            .unwrap_or_default();
        (self.output)(HistorianOutput::Status {
            session_id,
            running,
            failed,
        });
    }
    pub(crate) fn start(&self, parent: &Agent, work: HistoryWork) -> Result<()> {
        let mut pending = self
            .pending
            .lock()
            .map_err(|_| anyhow!("historian state poisoned"))?;
        if pending.is_some() {
            return Ok(());
        }
        let summary = match (work.fallback, &work.route) {
            (Some(reason), Some(route)) => {
                let cause = match reason {
                    crate::agent::historian::FailureClass::Transport => "model request failed",
                    crate::agent::historian::FailureClass::Contract => {
                        "invalid summary after repair"
                    }
                    crate::agent::historian::FailureClass::Overflow => "context limit exceeded",
                };
                format!(
                    "Historian: {cause}. Retrying with {}.",
                    route.display_name()
                )
            }
            _ => format!("Organize {} history items", work.source_ids.len()),
        };
        let input = NormalizedSubagentInput {
            objective: summary.clone(),
            owned_paths: vec![],
            timeout_secs: Some(600),
            max_tool_calls: Some(0),
            model: None,
            target_child_session_id: None,
            background: true,
        };
        let template = AgentTemplate::historian();
        let governance = SubagentRunGovernance::from_template_and_input(&template, input, None);
        let started = self.pool.start_governed(
            parent,
            template,
            summary.clone(),
            governance,
            &self.sessions_dir,
            work.session_id.clone(),
            format!("history-{}", work.id),
            Some(self.transcript.clone()),
            Some(self.subagent_events.clone().with_parent_tool_call_id(None)),
        )?;
        if work.fallback.is_some() {
            (self.output)(HistorianOutput::Fallback(summary));
        }
        let run_id = started.run_id().to_string();
        let exchange_run_id = run_id.clone();
        let (tx, rx) = oneshot::channel();
        let cancelled = Arc::new(Mutex::new(false));
        *pending = Some(Pending {
            run_id,
            first_source_id: work.source_ids.first().cloned(),
            source_len: work.source_ids.len(),
            session_id: work.session_id.clone(),
            branch_id: work.branch_id.clone(),
            revision: work.revision,
            route: work.route.clone(),
            is_fallback: work.fallback.is_some(),
            receiver: rx,
            cancelled: cancelled.clone(),
        });
        let pool = self.pool.clone();
        let recorder = self.transcript.clone();
        let output = self.output.clone();
        let child_events = started.child_events();
        self.emit(true, false);
        self.pool.spawn_background(async move {
            let produced = Arc::new(Mutex::new(None));
            let produced_child = produced.clone();
            let source_ids = work.source_ids.clone();
            let publication_id = work.id.clone();
            let project_path = work.project_path.clone();
            let external_fact_ids = work.external_fact_ids.clone();
            let source_session_id = work.session_id.clone();
            let source_branch_id = work.branch_id.clone();
            let input = work.input.clone();
            let executor_output = child_events.map_or_else(|| output.clone(), crate::session::historian::child_output);
            let delta_out = executor_output.clone();
            let report_out = executor_output.clone();
            let finish_out = executor_output;
            let result = pool.complete_started_run_with_executor(started, move |agent, _, child, _, child_session_id, _| {
                async move {
                    let started_at = std::time::Instant::now();
                    // Provisional text is surfaced on the existing child-session
                    // channel. A retried attempt starts a new observation, so the
                    // child view treats it as a separate message.
                    let delta_sink = delta_out.clone();
                    let delta_child = child_session_id.clone();
                    let mut on_delta = move |delta: &str| {
                        (delta_sink)(HistorianOutput::Delta {
                            child_session_id: delta_child.clone(),
                            text: delta.to_string(),
                        });
                        std::future::ready(Ok::<(), ModelFailure>(()))
                    };
                    let outcome = async {
                        let on_attempt = |attempt: crate::agent::historian::HistorianAttempt<'_>| {
                            record_exchange(
                                &child,
                                &exchange_run_id,
                                source_ids.len(),
                                attempt.payload_bytes,
                                attempt.usage,
                                match attempt.response {
                                    Some(response) => Exchange::Rejected { error: attempt.error, response },
                                    None => Exchange::Failed(attempt.error),
                                },
                            );
                        };
                        let crate::agent::historian::HistorianRun {
                            mut publication,
                            usage,
                            payload_bytes,
                        } = crate::agent::history_runtime::run_historian_with_repair(
                            &agent,
                            &publication_id,
                            &source_ids,
                            &input,
                            &mut on_delta,
                            on_attempt,
                            work.fallback.is_none(),
                        )
                        .await.inspect_err(|error| {
                            if let Ok(mut slot) = produced_child.lock() {
                                *slot = Some(Err(crate::agent::historian::classify_failure(&error.to_string())));
                            }
                        })?;
                        record_exchange(&child, &exchange_run_id, source_ids.len(), payload_bytes, &usage, Exchange::Prepared);
                        publication.project_path = Some(project_path);
                        publication.external_fact_ids = external_fact_ids;
                        let report = crate::agent::historian::HistorianReport {
                            kind: crate::agent::historian::HistorianReportKind::Prepared,
                            publication: publication.clone(),
                            source_session_id,
                            source_branch_id,
                            model: agent.model().to_string(),
                            elapsed_ms: started_at.elapsed().as_millis().try_into().unwrap_or(u64::MAX),
                            usage,
                        };
                        let report_json = serde_json::to_string(&report)?;
                        // Clear before persisting: a projection must never see the durable record and the live accumulation together.
                        (report_out)(HistorianOutput::Clear {
                            child_session_id: child_session_id.clone(),
                        });
                        {
                            let mut recorder = child.lock().map_err(|_| anyhow!("historian child transcript poisoned"))?;
                            recorder.record_assistant_message(report_json.clone())?;
                            (report_out)(HistorianOutput::Report {
                                child_session_id: child_session_id.clone(),
                                report_json,
                                sequence: recorder.sequence(),
                            });
                        }
                        let summary = serde_json::json!({"status":"completed","summary":format!("Prepared {} history episodes",publication.compartments.len())}).to_string();
                        *produced_child.lock().map_err(|_| anyhow!("historian result poisoned"))? = Some(Ok(publication));
                        Ok(summary)
                    }
                    .await;
                    // Finalize the child view stream for every outcome; the host
                    // reports failure separately through HistorianStatus.
                    (finish_out)(HistorianOutput::Finished {
                        child_session_id,
                        failed: outcome.is_err(),
                    });
                    outcome
                }.boxed()
            }).await;
            if !pool.manages_sessions() && let Ok(summary) = &result {
                (output)(HistorianOutput::Dropped {
                    summary: summary.clone(),
                });
            }
            let model_failure = match result.as_ref().map(|summary| summary.status) {
                Ok(SubagentStatus::TimedOut) => Some(crate::agent::historian::FailureClass::Transport),
                Ok(SubagentStatus::Failed) => {
                    produced.lock().ok().and_then(|mut slot| slot.take()?.err())
                }
                _ => None,
            };
            let result = (|| -> Result<HistoryPublication> {
                let summary = result?;
                ensure!(
                    summary.status == SubagentStatus::Completed,
                    "historian ended with {}: {}",
                    summary.status.as_str(),
                    summary.summary
                );
                let publication = produced
                    .lock()
                    .map_err(|_| anyhow!("historian result poisoned"))?
                    .take()
                    .and_then(Result::ok)
                    .ok_or_else(|| anyhow!("historian produced no publication"))?;
                // Serialize cancellation acknowledgement with durable publication:
                // cancellation either wins first, or waits for the committed record.
                let cancelled_guard = cancelled
                    .lock()
                    .map_err(|_| anyhow!("historian cancellation state poisoned"))?;
                ensure!(!*cancelled_guard, "historian cancelled before publication");
                let mut recorder = recorder
                    .lock()
                    .map_err(|_| anyhow!("historian transcript poisoned"))?;
                ensure!(
                    recorder.session_id() == work.session_id,
                    "historian session changed"
                );
                ensure!(
                    recorder
                        .current_context_branch_id()
                        .unwrap_or(crate::event_store::ROOT_CONTEXT_BRANCH_ID)
                        == work.branch_id,
                    "historian branch changed"
                );
                crate::session::journal::record_history_event(
                    &mut recorder,
                    TranscriptEvent::HistoryPublished(publication.clone()),
                    work.revision,
                )?;
                Ok(publication)
            })();
            let failed = result.is_err();
            if let Err(error) = &result {
                tracing::warn!(error=%error,"historian background work failed");
            }
            if cancelled.lock().is_ok_and(|value| !*value) {
                (output)(HistorianOutput::Status {
                    session_id: work.session_id.clone(),
                    running: false,
                    failed,
                });
            }
            let _ = tx.send((result, model_failure));
        });
        Ok(())
    }
    pub(crate) fn poll(
        &self,
        session: &str,
        branch: &str,
        revision: u64,
    ) -> Result<Option<HistoryPublication>> {
        let mut guard = self
            .pending
            .lock()
            .map_err(|_| anyhow!("historian state poisoned"))?;
        let Some(job) = guard.as_mut() else {
            return Ok(None);
        };
        if job.session_id != session || job.branch_id != branch || job.revision != revision {
            let id = job.run_id.clone();
            if let Ok(mut cancelled) = job.cancelled.lock() {
                *cancelled = true;
            }
            self.pool.cancel_run(&id);
            *guard = None;
            return Ok(None);
        }
        match job.receiver.try_recv() {
            Ok((result, model_failure)) => {
                let first_source_id = job.first_source_id.clone();
                let failed_model = model_failure.and(job.route.take());
                let is_fallback = job.is_fallback;
                let source_len = job.source_len;
                *guard = None;
                match result {
                    Ok(publication) => {
                        self.clear_failure();
                        self.clear_pass_limit();
                        Ok(Some(publication))
                    }
                    Err(error) => {
                        let message = format!("{error:#}");
                        self.record_failure(HistorianFailure {
                            first_source_id,
                            source_len,
                            class: model_failure.unwrap_or_else(|| {
                                crate::agent::historian::classify_failure(&message)
                            }),
                            failed_model,
                            is_fallback,
                            attempts: 0,
                            failed_at: Instant::now(),
                            message,
                        });
                        Err(error)
                    }
                }
            }
            Err(oneshot::error::TryRecvError::Empty) => Ok(None),
            Err(oneshot::error::TryRecvError::Closed) => {
                *guard = None;
                Err(anyhow!("historian task closed without a result"))
            }
        }
    }
}

const EXCHANGE_RESPONSE_CHARS: usize = 32_768;

enum Exchange<'a> {
    Prepared,
    Rejected { error: String, response: &'a str },
    Failed(String),
}

/// Diagnostic failures are logged, never propagated.
fn record_exchange(
    child: &Arc<Mutex<TranscriptRecorder>>,
    run_id: &str,
    source_count: usize,
    payload_bytes: u64,
    usage: &[crate::agent::historian::UsageUpdate],
    exchange: Exchange<'_>,
) {
    let (outcome, error, response) = match exchange {
        Exchange::Prepared => ("prepared", None, None),
        Exchange::Rejected { error, response } => ("rejected", Some(error), Some(response)),
        Exchange::Failed(error) => ("failed", Some(error), None),
    };
    let tokens = usage.iter().rev().find_map(|update| match update {
        crate::agent::historian::UsageUpdate::Usage {
            input_tokens,
            output_tokens,
            ..
        } => Some((*input_tokens, *output_tokens)),
        crate::agent::historian::UsageUpdate::Cache { .. } => None,
    });
    let event = HistorianExchangeEvent {
        run_id: run_id.to_string(),
        source_count,
        payload_bytes,
        input_tokens: tokens.and_then(|(input, _)| input),
        output_tokens: tokens.and_then(|(_, output)| output),
        response_chars: response.map(|text| text.chars().count() as u64),
        outcome: outcome.to_string(),
        error,
        response: response.map(exchange_response),
    };
    let recorded = child
        .lock()
        .map_err(|_| anyhow!("historian child transcript poisoned"))
        .and_then(|mut recorder| recorder.record_historian_exchange(event));
    if let Err(error) = recorded {
        tracing::warn!(error = %error, "historian exchange diagnostics not recorded");
    }
}

fn exchange_response(raw: &str) -> String {
    if raw.chars().count() <= EXCHANGE_RESPONSE_CHARS {
        return raw.to_string();
    }
    format!(
        "{}…[response truncated]…{}",
        crate::agent::historian::raw_excerpt(raw),
        crate::agent::historian::raw_tail(raw)
    )
}

impl Drop for HistorianRuntime {
    fn drop(&mut self) {
        if let Ok(pending) = self.pending.get_mut()
            && let Some(job) = pending.take()
        {
            if let Ok(mut cancelled) = job.cancelled.lock() {
                *cancelled = true;
            }
            self.pool.cancel_run(&job.run_id);
        }
    }
}

impl HistoryCoordinator for HistorianRuntime {
    fn failure(&self) -> Option<HistorianFailure> {
        HistorianRuntime::failure(self)
    }

    fn pass_limit(&self) -> Option<usize> {
        HistorianRuntime::pass_limit(self)
    }

    fn exhausted(&self, first_source_id: Option<&str>) -> bool {
        HistorianRuntime::exhausted(self, first_source_id)
    }

    fn reduce_pass_limit(&self, source_len: usize) {
        HistorianRuntime::reduce_pass_limit(self, source_len);
    }

    fn is_running(&self) -> bool {
        HistorianRuntime::is_running(self)
    }

    fn cancel(&self) {
        HistorianRuntime::cancel(self);
    }

    fn start(&self, parent: &Agent, work: HistoryWork) -> Result<()> {
        HistorianRuntime::start(self, parent, work)
    }

    fn poll(
        &self,
        session: &str,
        branch: &str,
        revision: u64,
    ) -> Result<Option<HistoryPublication>> {
        HistorianRuntime::poll(self, session, branch, revision)
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/session/historian/runtime/runtime_tests.rs"]
mod tests;
