//! Incremental Historian orchestration at request boundaries.
use crate::agent::catalog::{AgentFactory, AgentTemplate};
use crate::agent::events::AgentEvent;
use crate::agent::historian::{
    FailureClass, HistorianAttempt, HistorianRun, parse_publication, payload_bytes, repair_input,
};
use crate::agent::prelude::prepend_fake_claude_client_blocks;
use crate::agent::request_builder::{HistoryItem, effective_input_budget_tokens};
use crate::agent::runtime::Agent;
use crate::agent::{compaction, history_compact, protocol_stream};
use crate::configuration::ModelRoute;
use crate::projection::context_history::{
    HistoryApplication, HistoryCompartment, HistorySelection, HistoryTier, select_tiers,
};
use crate::projection::runtime_context::RuntimeSnapshot;
use crate::projection::user_content::UserMessageContent;
use anyhow::{Result, anyhow};
use std::future::Future;
use std::time::Instant;

#[derive(Clone)]
pub(crate) struct HistoryWork {
    pub(crate) id: String,
    pub(crate) session_id: String,
    pub(crate) branch_id: String,
    pub(crate) revision: u64,
    pub(crate) source_ids: Vec<String>,
    pub(crate) uncovered_tokens: u64,
    pub(crate) chunk_tokens: u64,
    pub(crate) input: crate::projection::user_content::UserMessageContent,
    pub(crate) project_path: String,
    pub(crate) external_fact_ids: Vec<String>,
    pub(crate) route: Option<ModelRoute>,
    pub(crate) fallback: Option<FailureClass>,
}

#[derive(Clone)]
pub(crate) struct HistorianFailure {
    pub first_source_id: Option<String>,
    pub source_len: usize,
    pub class: FailureClass,
    pub failed_model: Option<ModelRoute>,
    pub is_fallback: bool,
    pub attempts: u8,
    pub failed_at: Instant,
    pub message: String,
}

pub(crate) trait HistoryCoordinator: Send + Sync {
    fn failure(&self) -> Option<HistorianFailure>;
    fn pass_limit(&self) -> Option<usize>;
    fn exhausted(&self, first_source_id: Option<&str>) -> bool;
    fn reduce_pass_limit(&self, source_len: usize);
    fn is_running(&self) -> bool;
    fn cancel(&self);
    fn start(&self, parent: &Agent, work: HistoryWork) -> Result<()>;
    fn poll(
        &self,
        session: &str,
        branch: &str,
        revision: u64,
    ) -> Result<Option<crate::event_store::HistoryPublication>>;
}

fn historian_chunk_tokens(main_budget: u64, helper_budget: u64, manual: bool) -> u64 {
    let ceiling = if manual {
        80_000
    } else {
        (main_budget / 5).clamp(60_000, 160_000)
    };
    (helper_budget / 3).clamp(20_000, ceiling)
}

const PREPARE_WATERMARK_PERCENT: u64 = 75;
const APPLY_WATERMARK_PERCENT: u64 = 85;
const EMERGENCY_APPLY_WATERMARK_PERCENT: u64 = 92;

fn current_input_usage_and_limit(agent: &Agent) -> (u64, u64) {
    let model = agent.active_model_metadata();
    let tools = agent.tool_definitions();
    let tools_tokens = if model.supports_tools {
        crate::agent::request_builder::estimate_tools_tokens(&tools)
    } else {
        0
    };
    let total_input_limit =
        effective_input_budget_tokens(&model, &tools).saturating_add(tools_tokens);
    if let Some(projected) = agent.projected_token_usage()
        && projected.input_tokens > 0
    {
        return (projected.input_tokens, total_input_limit);
    }
    let prelude_tokens: u64 = agent
        .static_messages()
        .map(crate::agent::request_builder::estimate_prompt_message_tokens)
        .sum();
    let history_tokens: u64 = agent
        .active_history_items()
        .iter()
        .map(crate::agent::request_builder::estimate_history_item_tokens)
        .sum();
    (
        prelude_tokens
            .saturating_add(tools_tokens)
            .saturating_add(history_tokens),
        total_input_limit,
    )
}

fn has_pending_prefix_publication(agent: &Agent) -> bool {
    let archive = &agent.runtime_snapshot.history_archive;
    let frames = agent.active_protocol_frames();
    let Some(first) = frames
        .iter()
        .find(|f| !matches!(f.item, HistoryItem::ContextSummary { .. }))
        .and_then(|f| f.source_provenance.as_ref())
        .and_then(|p| p.source_id.as_ref())
    else {
        return false;
    };
    archive
        .publications
        .values()
        .any(|p| !archive.applied_ids.contains(&p.id) && p.source_ids.first() == Some(first))
}

// Live appends retain process-local frame identities for request replay, but
// their provisional spans are not journal coordinates. History work and retained
// boundaries must come from the recorder's selected projection, without replacing
// the live request state merely to prepare a background task.
fn persisted_history_snapshot(agent: &Agent) -> Result<RuntimeSnapshot> {
    let provider = agent
        .runtime_snapshot_provider
        .as_ref()
        .ok_or_else(|| anyhow!("history requires a persisted runtime snapshot provider"))?;
    let snapshot = provider()?;
    anyhow::ensure!(
        snapshot.session_id == agent.runtime_snapshot.session_id
            && snapshot.active_context.branch_id == agent.runtime_snapshot.active_context.branch_id
            && snapshot.context_scope_revision == agent.runtime_snapshot.context_scope_revision,
        "history source scope changed before preparation: active session={:?}, branch={}, revision={}; persisted session={:?}, branch={}, revision={}",
        agent.runtime_snapshot.session_id,
        agent.runtime_snapshot.active_context.branch_id,
        agent.runtime_snapshot.context_scope_revision,
        snapshot.session_id,
        snapshot.active_context.branch_id,
        snapshot.context_scope_revision
    );
    Ok(snapshot)
}

pub(super) fn work(
    agent: &Agent,
    manual: bool,
    pass_limit: Option<usize>,
) -> Result<Option<HistoryWork>> {
    work_for_route(agent, agent, manual, pass_limit)
}

fn work_for_route(
    agent: &Agent,
    parent: &Agent,
    manual: bool,
    pass_limit: Option<usize>,
) -> Result<Option<HistoryWork>> {
    let snapshot = persisted_history_snapshot(agent)?;
    let frames = snapshot.active_protocol_frames();
    let history = crate::projection::protocol_frames::history_items_from_frames(&frames);
    let current_turn_start_index = Agent::current_turn_start_index_for_snapshot(&snapshot);
    let analysis = crate::projection::protocol_frames::analyze_history_items(
        &history,
        current_turn_start_index,
    )?;
    let budget =
        effective_input_budget_tokens(&agent.active_model_metadata(), &agent.tool_definitions());
    let preserve = if manual {
        0
    } else {
        agent
            .compaction_config()
            .preserve_recent_tokens
            .unwrap_or_else(|| compaction::default_preserve_recent_budget(budget))
    };
    let Some(cut) = history_compact::plan_turn_cut_with_transcript(
        &history,
        current_turn_start_index,
        preserve,
        &analysis,
    )?
    else {
        return Ok(None);
    };
    let published: std::collections::HashSet<_> = snapshot
        .history_archive
        .publications
        .values()
        .flat_map(|p| p.source_ids.iter())
        .collect();
    // Published sources stay visible until applied; the next batch follows them.
    let Some(start) = (cut.cut_end - cut.prefix.len()..cut.cut_end).find(|&i| {
        !frames[i]
            .source_provenance
            .as_ref()
            .and_then(|p| p.source_id.as_ref())
            .is_some_and(|id| published.contains(id))
    }) else {
        return Ok(None);
    };
    let helper = historian_helper(parent)?;
    let route = helper
        .resolved_model_route()
        .ok_or_else(|| anyhow!("historian requires a resolved route"))?;
    let session_id = snapshot
        .session_id
        .clone()
        .ok_or_else(|| anyhow!("historian requires a persisted session"))?;
    let archive = &snapshot.history_archive;
    let references: Vec<_> = archive
        .publication_order
        .iter()
        .rev()
        .filter_map(|id| archive.publications.get(id))
        .flat_map(|p| p.compartments.iter().rev())
        .take(6)
        .map(|c| serde_json::json!({"title":c.title,"compact":c.compact,"importance":c.importance}))
        .collect();
    let mut facts = Vec::new();
    let mut fact_tokens = 0;
    let external_fact_ids = Vec::new();
    for fact in snapshot.history_archive.facts_recent_first() {
        let item = serde_json::json!({"id":fact.id,"text":fact.text});
        let cost = (item.to_string().len() as u64).div_ceil(3);
        if fact_tokens + cost <= crate::agent::request_builder::fact_budget_tokens(budget) {
            facts.push(item);
            fact_tokens += cost;
        }
    }
    let mut end = cut.cut_end;
    let helper_budget =
        effective_input_budget_tokens(&helper.active_model_metadata(), &helper.tool_definitions());
    let chunk_tokens = historian_chunk_tokens(budget, helper_budget, manual);
    let uncovered_tokens: u64 = history[start..cut.cut_end]
        .iter()
        .map(crate::agent::request_builder::estimate_history_item_tokens)
        .sum();
    let mut tokens = 0u64;
    let mut requested = start;
    for (offset, item) in history[start..cut.cut_end].iter().enumerate() {
        tokens = tokens.saturating_add(
            crate::agent::request_builder::estimate_history_item_tokens(item),
        );
        // A single message that exceeds the budget is still sent whole: the host
        // cannot cut inside a message.
        if tokens > chunk_tokens && offset > 0 {
            break;
        }
        requested = start + offset + 1;
    }
    if requested > start {
        let capped =
            crate::projection::protocol_frames::canonical_compaction_boundary_with_transcript(
                &analysis, requested,
            )?;
        if capped > start && capped < end {
            end = capped;
        }
    }
    // A provider rejection for an oversized request is authoritative: no later
    // local preflight can prove the window is large enough, so bound the prefix
    // by the last length this session has not yet seen rejected.
    if let Some(limit) = pass_limit {
        let requested = start.saturating_add(limit).min(end);
        let capped =
            crate::projection::protocol_frames::canonical_compaction_boundary_with_transcript(
                &analysis, requested,
            )?;
        if capped > start {
            end = capped;
        }
    }
    // Use the configured Historian route's actual preparation budget. Never
    // retire a message which did not fit into the producer input.
    let mut prelude = helper.static_prelude();
    prepend_fake_claude_client_blocks(&helper, &route.protocol_id, &mut prelude);
    let decorator = protocol_stream::fake_request_decorator(&helper, route);
    while end > start {
        let source_ids = frames[start..end]
            .iter()
            .map(|f| {
                f.source_provenance
                    .as_ref()
                    .and_then(|p| p.source_id.clone())
                    .ok_or_else(|| anyhow!("historian source has no durable identity"))
            })
            .collect::<Result<Vec<_>>>()?;
        let input =
            crate::agent::historian::history_input(&history[start..end], &references, &facts);
        match protocol_stream::prepare_resolved_oneshot_request(
            route,
            helper.active_model_metadata(),
            &prelude,
            &input,
            decorator.as_ref(),
            false,
        ) {
            Ok(_) => {
                let identity = format!(
                    "{}:{}:{}:{}",
                    session_id,
                    snapshot.active_context.branch_id,
                    snapshot.context_scope_revision,
                    source_ids.join("|")
                );
                let id = crate::model::sha256_hex(identity.as_bytes()).to_string();
                return Ok(Some(HistoryWork {
                    id,
                    session_id,
                    branch_id: snapshot.active_context.branch_id.clone(),
                    revision: snapshot.context_scope_revision,
                    source_ids,
                    uncovered_tokens,
                    chunk_tokens,
                    input,
                    project_path: parent.workspace().root().to_string_lossy().into_owned(),
                    external_fact_ids: external_fact_ids.clone(),
                    route: helper.primary_route().cloned(),
                    fallback: None,
                }));
            }
            Err(error)
                if compaction::is_recognized_request_budget_overflow(&error)
                    || error.to_string().contains("input budget") =>
            {
                end = crate::projection::protocol_frames::canonical_compaction_boundary_with_transcript(
                    &analysis,
                    end - 1,
                )?;
            }
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

fn historian_helper(parent: &Agent) -> Result<Agent> {
    AgentFactory::create_child_with_route_and_max_tool_calls(
        parent,
        &AgentTemplate::historian(),
        None,
        false,
        Some(0),
    )
}

fn main_route_for_retry<'a>(agent: &'a Agent, failed: &ModelRoute) -> Option<&'a ModelRoute> {
    let main = agent
        .inherited_main_route
        .as_ref()
        .or_else(|| agent.primary_route())?;
    (agent.historian_fallback_to_main && main != failed).then_some(main)
}

fn fallback_work(
    agent: &Agent,
    manual: bool,
    failed: &ModelRoute,
    class: FailureClass,
    source_len: usize,
) -> Result<Option<(Agent, HistoryWork)>> {
    let Some(main) = main_route_for_retry(agent, failed) else {
        return Ok(None);
    };
    let mut seed = AgentFactory::launch_seed(agent);
    if seed.primary_route() != Some(main) {
        seed.apply_prepared_route(agent.prepare_primary_route(main.clone())?);
    }
    // Only this isolated launch inherits the main route instead of resolving the expert policy.
    seed.subagent_child_factory = None;
    let Some(mut work) = work_for_route(agent, &seed, manual, Some(source_len))? else {
        return Ok(None);
    };
    work.fallback = Some(class);
    tracing::warn!(from = %failed.display_name(), to = %main.display_name(), reason = ?class, "retrying historian with main model");
    Ok(Some((seed, work)))
}

fn pending_application(agent: &Agent, hard: bool) -> Result<Option<HistoryApplication>> {
    let snapshot = persisted_history_snapshot(agent)?;
    let archive = &snapshot.history_archive;
    let frames = snapshot.active_protocol_frames();
    let raw: Vec<_> = frames
        .iter()
        .filter(|f| !matches!(f.item, HistoryItem::ContextSummary { .. }))
        .collect();
    let mut offset = 0;
    let mut publication_ids = Vec::new();
    let mut new_compartments = Vec::new();
    while let Some(first) = raw
        .get(offset)
        .and_then(|f| f.source_provenance.as_ref())
        .and_then(|p| p.source_id.as_ref())
    {
        let Some(p) = archive
            .publications
            .values()
            .find(|p| !archive.applied_ids.contains(&p.id) && p.source_ids.first() == Some(first))
        else {
            break;
        };
        let actual: Vec<_> = raw
            .iter()
            .skip(offset)
            .take(p.source_ids.len())
            .filter_map(|f| {
                f.source_provenance
                    .as_ref()
                    .and_then(|p| p.source_id.as_ref())
            })
            .collect();
        anyhow::ensure!(
            actual.iter().copied().eq(p.source_ids.iter()),
            "pending historian source no longer matches the active prefix"
        );
        offset += p.source_ids.len();
        publication_ids.push(p.id.clone());
        new_compartments.extend(p.compartments.iter().cloned());
    }
    if publication_ids.is_empty() && (!hard || archive.application.is_none()) {
        return Ok(None);
    }
    let first_kept_entry_id = raw
        .get(offset)
        .and_then(|f| f.source_provenance.as_ref())
        .and_then(|p| p.source_id.clone());
    let input_budget =
        effective_input_budget_tokens(&agent.active_model_metadata(), &agent.tool_definitions());
    let history_budget = (input_budget / 5)
        .min(agent.history_budget_limit.unwrap_or(u64::MAX))
        .saturating_sub(128);
    let previous = archive.application.as_ref();
    let legacy_summary = match previous {
        Some(a) => a.legacy_summary.clone(),
        None => {
            let legacy = frames
                .iter()
                .filter_map(|f| match &f.item {
                    HistoryItem::ContextSummary { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            (!legacy.is_empty()).then_some(legacy)
        }
    };
    let mut baseline = previous.map(|a| a.baseline.clone()).unwrap_or_default();
    let mut delta = previous.map(|a| a.delta.clone()).unwrap_or_default();
    delta.extend(new_compartments.iter().map(|c| HistorySelection {
        compartment_id: c.id.clone(),
        tier: HistoryTier::Detailed,
    }));
    let mut baseline_fact_ids = previous
        .map(|a| a.baseline_fact_ids.clone())
        .unwrap_or_default();
    let mut delta_fact_ids = previous
        .map(|a| a.delta_fact_ids.clone())
        .unwrap_or_default();
    let mut withdrawn_fact_ids = previous
        .map(|a| a.withdrawn_fact_ids.clone())
        .unwrap_or_default();
    for id in &publication_ids {
        let publication = &archive.publications[id];
        delta_fact_ids.extend(publication.facts.iter().map(|f| f.id.clone()));
        withdrawn_fact_ids.extend(publication.withdrawn_fact_ids.iter().cloned());
    }
    let delta_tokens = (archive.render(&delta).len() as u64).div_ceil(3)
        + (archive.render_facts(&delta_fact_ids).len() as u64).div_ceil(3);
    if hard || previous.is_none() || delta_tokens > history_budget / 5 {
        baseline_fact_ids.clear();
        let mut fact_cost = 0;
        for id in archive.effective_fact_ids(&publication_ids) {
            let cost = (archive.render_facts(std::slice::from_ref(&id)).len() as u64).div_ceil(3);
            if fact_cost + cost
                <= crate::agent::request_builder::fact_budget_tokens(input_budget)
                    .min(history_budget)
            {
                fact_cost += cost;
                baseline_fact_ids.push(id);
            }
        }
        delta_fact_ids.clear();
        withdrawn_fact_ids.clear();
        // Re-materialize from the full applied archive, including episodes
        // previously omitted at a smaller budget. Never decay a decay result.
        let compartments: Vec<HistoryCompartment> = archive
            .publication_order
            .iter()
            .filter(|id| archive.applied_ids.contains(*id) || publication_ids.contains(*id))
            .filter_map(|id| archive.publications.get(id))
            .flat_map(|p| p.compartments.iter().cloned())
            .collect();
        baseline = select_tiers(
            &compartments,
            history_budget.saturating_sub(fact_cost).saturating_sub(
                legacy_summary
                    .as_ref()
                    .map(|s| (s.len() as u64).div_ceil(3))
                    .unwrap_or(0),
            ),
        );
        delta.clear();
    }
    if publication_ids.is_empty()
        && previous.is_some_and(|p| {
            p.baseline == baseline
                && p.delta == delta
                && p.baseline_fact_ids == baseline_fact_ids
                && p.delta_fact_ids == delta_fact_ids
                && p.withdrawn_fact_ids == withdrawn_fact_ids
        })
    {
        return Ok(None);
    }
    Ok(Some(HistoryApplication {
        publication_ids,
        baseline,
        delta,
        baseline_fact_ids,
        delta_fact_ids,
        withdrawn_fact_ids,
        first_kept_entry_id,
        legacy_summary,
    }))
}

async fn apply_history<E, Efut>(
    agent: &mut Agent,
    application: HistoryApplication,
    blocking: bool,
    on_event: &mut E,
) -> Result<()>
where
    E: FnMut(AgentEvent) -> Efut + Send + ?Sized,
    Efut: Future<Output = Result<()>> + Send,
{
    on_event(AgentEvent::HistoryApplied {
        application,
        revision: agent.runtime_snapshot.context_scope_revision,
        blocking,
    })
    .await?;
    agent.reload_runtime_snapshot_from_provider()?;
    agent.invalidate_request_projection();
    agent.clear_provider_usage_anchor();
    // The retired conversation is replaced by summary text. Workflow state is
    // snapshot state rather than transcript text, so restate it for the model;
    // without this the todos the session is working through disappear here.
    if let Some(text) = agent.runtime_snapshot.workflow.render_compaction_reminder()
        && !matches!(
            agent.active_history_items().last(),
            Some(HistoryItem::InternalContinuation { text: last }) if last == &text
        )
    {
        let text = agent.append_internal_continuation(text)?;
        on_event(AgentEvent::InternalContinuation {
            text,
            source: crate::event_store::InternalContinuationSource::CompactionReminder,
        })
        .await?;
    }
    Ok(())
}

fn start_next(
    agent: &Agent,
    runtime: &dyn HistoryCoordinator,
    manual: bool,
    blocking: bool,
    has_pending: bool,
) -> Result<bool> {
    let failure = runtime.failure();
    if let Some(failure) = &failure
        && failure.class.shrinks()
        && !failure.is_fallback
    {
        runtime.reduce_pass_limit(failure.source_len);
    }
    let Some(work) = work(agent, manual, runtime.pass_limit())? else {
        return Ok(false);
    };
    if !blocking && !manual && has_pending && work.uncovered_tokens < work.chunk_tokens / 2 {
        return Ok(false);
    }
    let first = work.source_ids.first();
    if runtime.exhausted(first.map(String::as_str)) {
        if blocking {
            let detail = failure
                .map(|f| f.message)
                .unwrap_or_else(|| "unknown failure".to_string());
            anyhow::bail!("historian history preparation failed: {detail}");
        }
        return Ok(false);
    }
    if !blocking
        && (agent.last_historian_work.as_ref() == Some(&work.id)
            || failure
                .as_ref()
                .is_some_and(|f| f.defer_background_retry(first.map(String::as_str))))
    {
        return Ok(false);
    }
    if let Some(failure) = &failure
        && failure.first_source_id.as_ref() == first
        && let Some(route) = failure.fallback_candidate()
        && work.route.as_ref() == Some(route)
        && let Some((seed, retry)) =
            fallback_work(agent, manual, route, failure.class, failure.source_len)?
    {
        runtime.start(&seed, retry)?;
    } else {
        runtime.start(agent, work)?;
    }
    Ok(true)
}

async fn run_direct(
    agent: &Agent,
    manual: bool,
    mut work: HistoryWork,
) -> Result<(HistoryWork, HistorianRun)> {
    let helper = historian_helper(agent)?;
    let mut shrunk = false;
    loop {
        let error = match run_direct_attempt(&helper, &work).await {
            Ok(run) => return Ok((work, run)),
            Err(error) => error,
        };
        let Some(route) = work
            .route
            .as_ref()
            .filter(|route| main_route_for_retry(agent, route).is_some())
        else {
            return Err(error);
        };
        let class = crate::agent::historian::classify_failure(&error.to_string());
        let len = work.source_ids.len();
        if class == FailureClass::Overflow
            && !shrunk
            && len > 1
            && let Some(smaller) = work_for_route(agent, agent, manual, Some(len / 2))?
            && smaller.source_ids.len() < len
        {
            work = smaller;
            shrunk = true;
            continue;
        }
        let Some((seed, retry)) = fallback_work(agent, manual, route, class, len)? else {
            return Err(error);
        };
        let run = run_direct_attempt(&historian_helper(&seed)?, &retry).await?;
        return Ok((retry, run));
    }
}

async fn run_direct_attempt(helper: &Agent, work: &HistoryWork) -> Result<HistorianRun> {
    run_historian_with_repair(
        helper,
        &work.id,
        &work.source_ids,
        &work.input,
        |_: &str| std::future::ready(Ok::<(), crate::model::ModelFailure>(())),
        |_| {},
        work.fallback.is_none(),
    )
    .await
}

pub(super) async fn advance<E, Efut>(
    agent: &mut Agent,
    blocking: bool,
    manual: bool,
    on_event: &mut E,
) -> Result<bool>
where
    E: FnMut(AgentEvent) -> Efut + Send + ?Sized,
    Efut: Future<Output = Result<()>> + Send,
{
    if agent.runtime_snapshot_provider.is_none() {
        return Ok(false);
    }
    let runtime = agent.historian_runtime.clone();
    if let Some(runtime) = &runtime {
        let snapshot = &agent.runtime_snapshot;
        match runtime.poll(
            snapshot.session_id.as_deref().unwrap_or(""),
            &snapshot.active_context.branch_id,
            snapshot.context_scope_revision,
        ) {
            Ok(Some(publication)) => {
                agent.reload_runtime_snapshot_from_provider()?;
                agent.last_historian_work = Some(publication.id);
            }
            Ok(None) => {}
            Err(error) => {
                tracing::warn!(error=%error,"historian unavailable; raw context remains active")
            }
        }
    }
    if blocking {
        if let Some(application) = pending_application(agent, true)? {
            apply_history(agent, application, true, on_event).await?;
            return Ok(true);
        }
    } else {
        let (used_input, total_input_limit) = current_input_usage_and_limit(agent);
        let prepare_threshold = total_input_limit.saturating_mul(PREPARE_WATERMARK_PERCENT) / 100;
        if used_input < prepare_threshold {
            return Ok(false);
        }
        let apply_threshold = total_input_limit.saturating_mul(APPLY_WATERMARK_PERCENT) / 100;
        let emergency_threshold =
            total_input_limit.saturating_mul(EMERGENCY_APPLY_WATERMARK_PERCENT) / 100;
        let has_pending = has_pending_prefix_publication(agent);
        let started_next = if let Some(runtime) = &runtime
            && !runtime.is_running()
        {
            start_next(agent, runtime.as_ref(), manual, false, has_pending)?
        } else {
            false
        };
        let running = runtime.as_ref().is_some_and(|r| r.is_running());
        let should_apply = has_pending
            && ((used_input >= apply_threshold && !running && !started_next)
                || used_input >= emergency_threshold);
        if should_apply && let Some(application) = pending_application(agent, false)? {
            apply_history(agent, application, false, on_event).await?;
            return Ok(true);
        }
        return Ok(false);
    }
    if let Some(runtime) = &runtime {
        let session = agent
            .runtime_snapshot
            .session_id
            .clone()
            .unwrap_or_default();
        let branch = agent.runtime_snapshot.active_context.branch_id.clone();
        let revision = agent.runtime_snapshot.context_scope_revision;
        // A provider rejection for an oversized request is authoritative: the
        // declared window cannot be trusted, so shrink the prefix and retry
        // within this bounded preparation round rather than failing the turn.
        let mut shrink_rounds = 0u8;
        loop {
            if !runtime.is_running() && !start_next(agent, runtime.as_ref(), manual, true, false)? {
                return Ok(false);
            }
            let outcome = tokio::time::timeout(std::time::Duration::from_secs(610), async {
                loop {
                    if let Some(publication) = runtime.poll(&session, &branch, revision)? {
                        return Ok::<_, anyhow::Error>(publication);
                    }
                    if !runtime.is_running() {
                        anyhow::bail!("historian stopped before publishing");
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            })
            .await
            .map_err(|_| anyhow!("historian completion timed out"))?;
            match outcome {
                Ok(publication) => {
                    agent.last_historian_work = Some(publication.id);
                    break;
                }
                Err(error) => {
                    if let Some(failure) = runtime.failure()
                        && !failure.is_fallback
                        && failure.failed_model.is_some()
                        && (failure.class.shrinks()
                            || failure
                                .fallback_candidate()
                                .and_then(|route| main_route_for_retry(agent, route))
                                .is_some())
                        && shrink_rounds < 6
                    {
                        shrink_rounds += 1;
                        continue;
                    }
                    return Err(error);
                }
            }
        }
        agent.reload_runtime_snapshot_from_provider()?;
    } else {
        // Child-session and direct runner paths use the same producer contract
        // synchronously, without constructing recursive Historian sessions.
        let Some(work) = work(agent, manual, None)? else {
            return Ok(false);
        };
        let (
            work,
            HistorianRun {
                mut publication, ..
            },
        ) = run_direct(agent, manual, work).await?;
        publication.project_path = Some(work.project_path.clone());
        publication.external_fact_ids = work.external_fact_ids.clone();
        let publication_id = publication.id.clone();
        on_event(AgentEvent::HistoryPublished {
            publication,
            revision: work.revision,
        })
        .await?;
        agent.last_historian_work = Some(publication_id);
        agent.reload_runtime_snapshot_from_provider()?;
    }
    if let Some(application) = pending_application(agent, true)? {
        apply_history(agent, application, blocking, on_event).await?;
        return Ok(true);
    }
    Ok(false)
}

pub(crate) async fn run_historian_with_repair<F, Fut, A>(
    agent: &Agent,
    id: &str,
    source_ids: &[String],
    input: &UserMessageContent,
    mut on_delta: F,
    mut on_attempt: A,
    allow_repair: bool,
) -> Result<HistorianRun>
where
    F: FnMut(&str) -> Fut + Send,
    Fut: std::future::Future<Output = Result<(), crate::model::ModelFailure>> + Send,
    A: FnMut(HistorianAttempt<'_>) + Send,
{
    let chunk_bytes = payload_bytes(input);
    let mut usage = Vec::new();
    let raw = match agent.run_historian(input, &mut on_delta, &mut usage).await {
        Ok(exchange) => exchange,
        Err(error) => {
            on_attempt(HistorianAttempt {
                response: None,
                error: format!("{error:#}"),
                usage: &usage,
                payload_bytes: chunk_bytes,
            });
            return Err(error);
        }
    };
    let error = match parse_publication(id, source_ids, &raw) {
        Ok(publication) => {
            return Ok(HistorianRun {
                publication,
                usage,
                payload_bytes: chunk_bytes,
            });
        }
        Err(error) => error.to_string(),
    };
    on_attempt(HistorianAttempt {
        response: Some(&raw),
        error: error.clone(),
        usage: &usage,
        payload_bytes: chunk_bytes,
    });
    if !allow_repair {
        return Err(anyhow::Error::msg(error));
    }
    let repair = repair_input(input, &raw, &error);
    let repair_bytes = payload_bytes(&repair);
    usage.clear();
    let raw = match agent
        .run_historian(&repair, &mut on_delta, &mut usage)
        .await
    {
        Ok(exchange) => exchange,
        Err(error) => {
            on_attempt(HistorianAttempt {
                response: None,
                error: format!("{error:#}"),
                usage: &usage,
                payload_bytes: repair_bytes,
            });
            return Err(error);
        }
    };
    match parse_publication(id, source_ids, &raw) {
        Ok(publication) => Ok(HistorianRun {
            publication,
            usage,
            payload_bytes: repair_bytes,
        }),
        Err(error) => {
            let error = error.to_string();
            on_attempt(HistorianAttempt {
                response: Some(&raw),
                error: error.clone(),
                usage: &usage,
                payload_bytes: repair_bytes,
            });
            Err(anyhow::Error::msg(error))
        }
    }
}

impl Agent {
    /// One non-tool model call for the historian. The episode contract lives in
    /// the prompt and the host parser.
    ///
    /// `on_delta` receives provisional text from every attempt; a retried
    /// attempt starts a fresh observation, so callers that display deltas must
    /// treat a retry as a new message rather than appended text.
    pub(crate) async fn run_historian<F, Fut>(
        &self,
        user_input: &UserMessageContent,
        on_delta: F,
        usage: &mut Vec<crate::agent::historian::UsageUpdate>,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), crate::model::ModelFailure>> + Send,
    {
        let route = self
            .resolved_model_route()
            .ok_or_else(|| anyhow!("historian oneshot requires a resolved route"))?;
        let mut prelude = self.static_prelude();
        prepend_fake_claude_client_blocks(self, &route.protocol_id, &mut prelude);
        let decorator = protocol_stream::fake_request_decorator(self, route);
        let (_, request) = protocol_stream::prepare_resolved_oneshot_request(
            route,
            self.active_model_metadata(),
            &prelude,
            user_input,
            decorator.as_ref(),
            false,
        )?;
        let (text, attempts) = crate::model::runtime::ModelRuntime::default()
            .execute_prepared_text_oneshot_with_usage(request, on_delta, || async { Ok(()) })
            .await;
        usage.extend(
            attempts
                .into_iter()
                .flat_map(crate::agent::historian::UsageUpdate::from_attempt),
        );
        text.map_err(anyhow::Error::new)
    }
}

#[cfg(test)]
#[path = "../../tests/internal/agent/history_runtime/history_runtime_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/internal/agent/history_runtime/wire_tests.rs"]
mod wire_tests;

#[cfg(test)]
#[path = "../../tests/internal/agent/history_runtime/live_source_tests.rs"]
mod live_source_tests;
