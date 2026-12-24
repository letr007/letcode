#[cfg(test)]
use crate::context_tree::{
    ContextBlockRef, ContextNodeId, ContextNodeStatus, ContextSourceRef, ContextTreeOp,
};
use crate::event_store::{
    ContextCompactionEvent, EventTransaction, EventWriter, HistorianExchangeEvent,
    InternalContinuationSource, LlmRequestTelemetry, LlmRequestTelemetryPhase,
    NormalizedSubagentInput, ProviderUsageCompleteness, ROOT_CONTEXT_BRANCH_ID,
    StructuredSubagentResult, SwarmMember, ToolExecutionSummaryEvent, ToolResult,
    TranscriptAssistantTurn, TranscriptEvent, TranscriptRecord, TurnFinalizedEvent,
    ValidationAdvisory, read_records, truncate_text,
};
#[cfg(test)]
use crate::event_store::{JournalSink, RecorderHealth, TurnStartedEvent, transcript_records_match};
use crate::user_content::UserMessageContent;
use crate::workflow_state::{AutoContinueState, TodoItem};
use anyhow::{Result, anyhow, ensure};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveContextExperiment {
    pub branch_id: String,
    pub parent_branch_id: String,
    pub base_sequence: u64,
    pub writes_observed: bool,
}

#[derive(Debug, Clone, Default)]
pub struct ContextScopeState {
    pub active_experiment: Option<ActiveContextExperiment>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ActiveTurnTracker {
    pub(crate) turn_id: Option<u64>,
    pub(crate) unfinished_tool_calls: Vec<(String, String)>,
}

impl ActiveTurnTracker {
    fn apply(&mut self, event: &TranscriptEvent) {
        match event {
            TranscriptEvent::TurnStarted(event) => {
                self.turn_id = Some(event.turn_id);
                self.unfinished_tool_calls.clear();
            }
            TranscriptEvent::TurnInterrupted { turn_id }
                if self.turn_id.is_none() || turn_id.is_none() || *turn_id == self.turn_id =>
            {
                self.turn_id = None;
                self.unfinished_tool_calls.clear();
            }
            TranscriptEvent::TurnFinalized(event) if self.turn_id == Some(event.turn_id) => {
                self.turn_id = None;
                self.unfinished_tool_calls.clear();
            }
            TranscriptEvent::AssistantTurn(turn) => {
                for call in turn.calls() {
                    if !self
                        .unfinished_tool_calls
                        .iter()
                        .any(|(id, _)| id == &call.call_id)
                    {
                        self.unfinished_tool_calls
                            .push((call.call_id.clone(), call.name.clone()));
                    }
                }
            }
            TranscriptEvent::AssistantToolCallBatch { calls, .. } => {
                for call in calls {
                    if !self
                        .unfinished_tool_calls
                        .iter()
                        .any(|(id, _)| id == &call.call_id)
                    {
                        self.unfinished_tool_calls
                            .push((call.call_id.clone(), call.name.clone()));
                    }
                }
            }
            TranscriptEvent::ToolCallStarted { call_id, name, .. }
                if !self
                    .unfinished_tool_calls
                    .iter()
                    .any(|(id, _)| id == call_id) =>
            {
                self.unfinished_tool_calls
                    .push((call_id.clone(), name.clone()));
            }
            TranscriptEvent::ToolCallFinished { call_id, .. }
            | TranscriptEvent::ToolCallCancelled { call_id, .. } => {
                self.unfinished_tool_calls.retain(|(id, _)| id != call_id);
            }
            _ => {}
        }
    }

    fn from_records(records: &[TranscriptRecord]) -> Self {
        let mut tracker = Self::default();
        for record in records {
            tracker.apply(&record.event);
        }
        tracker
    }
}

pub struct TranscriptRecorder {
    writer: EventWriter,
    current_context_branch_id: Option<String>,
    context_scope_state: Arc<Mutex<ContextScopeState>>,
    reasoning_started_at: std::collections::HashMap<String, std::time::Instant>,
    pub(crate) active_turn_trackers: HashMap<String, ActiveTurnTracker>,
}

impl TranscriptRecorder {
    pub fn create(base_dir: impl AsRef<Path>) -> Result<Self> {
        Ok(Self::new(EventWriter::create(base_dir)?))
    }

    fn new(writer: EventWriter) -> Self {
        Self {
            writer,
            current_context_branch_id: None,
            context_scope_state: Arc::new(Mutex::new(ContextScopeState::default())),
            reasoning_started_at: std::collections::HashMap::new(),
            active_turn_trackers: HashMap::from([(
                ROOT_CONTEXT_BRANCH_ID.to_string(),
                ActiveTurnTracker::default(),
            )]),
        }
    }

    /// Open an existing session transcript for append (takeover / resume writes).
    pub fn open(base_dir: impl AsRef<Path>, session_id: impl Into<String>) -> Result<Self> {
        Self::open_existing(base_dir, &session_id.into())
    }

    pub(crate) fn open_after_partial_tail_repair(
        base_dir: impl AsRef<Path>,
        session_id: &str,
    ) -> Result<Self> {
        Self::open_for_append(base_dir.as_ref(), session_id, true)
    }

    pub fn open_existing(base_dir: impl AsRef<Path>, session_id: &str) -> Result<Self> {
        Self::open_for_append(base_dir.as_ref(), session_id, false)
    }

    #[cfg(test)]
    pub fn open_existing_with_records(
        base_dir: impl AsRef<Path>,
        session_id: &str,
        records: &[TranscriptRecord],
    ) -> Result<Self> {
        ensure!(
            records.iter().all(|record| record.session_id == session_id),
            "transcript contains records for a different session"
        );
        let recorder = Self::open_existing(base_dir, session_id)?;
        ensure!(
            transcript_records_match(recorder.records(), records)?,
            "transcript changed after records were loaded; retry resume"
        );
        Ok(recorder)
    }

    fn open_for_append(
        base_dir: &Path,
        session_id: &str,
        repair_partial_tail: bool,
    ) -> Result<Self> {
        let (writer, (context, current_context_branch_id, active_turn_trackers)) =
            EventWriter::open(base_dir, session_id, repair_partial_tail, |records| {
                let context = reconstruct_context_scope_state(records)?;
                let (branch, turns) = reconstruct_active_turn_trackers(session_id, records)?;
                Ok((context, branch, turns))
            })?;
        Ok(Self {
            writer,
            current_context_branch_id,
            context_scope_state: Arc::new(Mutex::new(context)),
            reasoning_started_at: HashMap::new(),
            active_turn_trackers,
        })
    }

    pub fn session_id(&self) -> &str {
        self.writer.session_id()
    }

    pub fn path(&self) -> &Path {
        self.writer.path()
    }

    pub(crate) fn records(&self) -> &[TranscriptRecord] {
        self.writer.records()
    }

    pub(crate) fn sequence(&self) -> u64 {
        self.writer.sequence
    }

    #[cfg(test)]
    pub(crate) fn health(&self) -> RecorderHealth {
        self.writer.health
    }

    #[cfg(test)]
    pub(crate) fn with_sink_for_test(sink: Box<dyn JournalSink>) -> Self {
        Self::new(EventWriter::with_sink_for_test(sink))
    }

    #[cfg(test)]
    pub(crate) fn replace_sink_for_test(&mut self, sink: Box<dyn JournalSink>) {
        self.writer.replace_sink_for_test(sink);
    }

    pub fn record_session_started(&mut self, model: impl Into<String>) -> Result<()> {
        self.append(TranscriptEvent::SessionStarted {
            model: model.into(),
        })
    }

    pub fn record_session_workspace(&mut self, root: impl Into<String>) -> Result<()> {
        self.append_metadata(TranscriptEvent::SessionWorkspace { root: root.into() })
    }

    pub fn record_model_changed(
        &mut self,
        previous_model: impl Into<String>,
        new_model: impl Into<String>,
    ) -> Result<()> {
        self.append(TranscriptEvent::ModelChanged {
            previous_model: previous_model.into(),
            new_model: new_model.into(),
        })
    }

    pub fn record_reasoning_effort_changed(
        &mut self,
        model_id: impl Into<String>,
        effort: crate::request_builder::ModelReasoningEffort,
    ) -> Result<()> {
        self.append(TranscriptEvent::ReasoningEffortChanged {
            model_id: model_id.into(),
            effort,
        })
    }

    pub fn set_current_context_branch_id(&mut self, branch_id: Option<String>) {
        self.current_context_branch_id = branch_id;
    }

    pub fn current_context_branch_id(&self) -> Option<&str> {
        self.current_context_branch_id.as_deref()
    }

    pub(crate) fn active_turn_id(&self) -> anyhow::Result<Option<u64>> {
        Ok(self.current_active_turn_tracker()?.turn_id)
    }

    pub(crate) fn unfinished_tool_calls_in_active_turn(
        &self,
    ) -> anyhow::Result<Vec<(String, String)>> {
        Ok(self.current_active_turn_tracker()?.unfinished_tool_calls)
    }

    pub(crate) fn interrupt_transcript_plan(
        &self,
    ) -> anyhow::Result<(u64, Option<String>, Option<u64>, Vec<(String, String)>)> {
        Ok((
            self.sequence(),
            self.current_context_branch_id.clone(),
            self.active_turn_id()?,
            self.unfinished_tool_calls_in_active_turn()?,
        ))
    }

    fn active_branch_key(&self) -> String {
        self.current_context_branch_id
            .as_deref()
            .unwrap_or(ROOT_CONTEXT_BRANCH_ID)
            .to_string()
    }

    fn current_active_turn_tracker(&self) -> anyhow::Result<ActiveTurnTracker> {
        self.active_turn_trackers
            .get(&self.active_branch_key())
            .cloned()
            .ok_or_else(|| {
                anyhow!(
                    "active-turn tracker is unavailable for branch '{}'",
                    self.active_branch_key()
                )
            })
    }

    /// Adopts a projected legacy branch as the ordinary append scope when a
    /// session is resumed. This is deliberately in-memory only: legacy
    /// experiment state is compatibility metadata, not a live experiment.
    pub fn adopt_legacy_linear_branch(&mut self, selected_branch_id: &str) -> Result<()> {
        let active_experiment = self.active_context_experiment();
        if let Some(experiment) = active_experiment {
            ensure!(
                experiment.branch_id == selected_branch_id,
                "cannot resume selected branch '{}' while legacy experiment branch '{}' is unreturned",
                selected_branch_id,
                experiment.branch_id
            );
        }

        self.current_context_branch_id =
            (selected_branch_id != ROOT_CONTEXT_BRANCH_ID).then(|| selected_branch_id.to_string());
        // An unreturned legacy experiment must not restore a live Agent lock:
        // normal subsequent turns own their usual finalization lifecycle.
        self.set_active_context_experiment(None);
        Ok(())
    }

    pub fn context_scope_state(&self) -> Arc<Mutex<ContextScopeState>> {
        Arc::clone(&self.context_scope_state)
    }

    pub fn active_context_experiment(&self) -> Option<ActiveContextExperiment> {
        self.context_scope_state
            .lock()
            .ok()
            .and_then(|state| state.active_experiment.clone())
    }

    #[cfg(test)]
    pub fn record_context_branch_created(
        &mut self,
        branch_id: impl Into<String>,
        parent_branch_id: impl Into<String>,
        base_sequence: u64,
        label: Option<String>,
    ) -> Result<()> {
        self.append_metadata(TranscriptEvent::ContextBranchCreated {
            branch_id: branch_id.into(),
            parent_branch_id: parent_branch_id.into(),
            base_sequence,
            label,
        })
    }

    #[cfg(test)]
    pub fn record_context_checkout(
        &mut self,
        branch_id: impl Into<String>,
        leaf_sequence: u64,
    ) -> Result<()> {
        self.append_metadata(TranscriptEvent::ContextCheckout {
            branch_id: branch_id.into(),
            leaf_sequence,
        })
    }

    #[cfg(test)]
    pub fn record_context_view_operation_metadata(
        &mut self,
        operation: impl Into<String>,
        block_id: Option<String>,
        node_id: Option<String>,
        detail: Option<String>,
    ) -> Result<()> {
        self.append_metadata(TranscriptEvent::ContextViewOperationMetadata {
            operation: operation.into(),
            node_id,
            block_id,
            detail,
        })
    }

    pub fn record_session_title(&mut self, title: impl Into<String>) -> Result<()> {
        self.append_metadata(TranscriptEvent::SessionTitle {
            title: title.into(),
        })
    }

    pub fn record_subagent_started(
        &mut self,
        run_id: impl Into<String>,
        parent_session_id: impl Into<String>,
        parent_run_id: impl Into<String>,
        child_session_id: impl Into<String>,
        agent_name: impl Into<String>,
        summary: impl Into<String>,
        pool_ordinal: u32,
    ) -> Result<()> {
        self.append(TranscriptEvent::SubagentStarted {
            run_id: run_id.into(),
            parent_session_id: parent_session_id.into(),
            parent_run_id: parent_run_id.into(),
            child_session_id: child_session_id.into(),
            agent_name: agent_name.into(),
            summary: summary.into(),
            pool_ordinal,
        })
    }

    pub(crate) fn record_subagent_activation(
        &mut self,
        run_id: String,
        member: SwarmMember,
    ) -> Result<()> {
        self.append_metadata(TranscriptEvent::SubagentActivated { run_id, member })
    }

    pub fn record_subagent_delegation(
        &mut self,
        run_id: String,
        input: NormalizedSubagentInput,
    ) -> Result<()> {
        self.append(TranscriptEvent::SubagentDelegation { run_id, input })
    }

    pub fn record_subagent_lifecycle(
        &mut self,
        run_id: impl Into<String>,
        parent_session_id: impl Into<String>,
        parent_run_id: impl Into<String>,
        agent_name: impl Into<String>,
        status: impl Into<String>,
        detail: Option<String>,
    ) -> Result<()> {
        self.append(TranscriptEvent::SubagentLifecycle {
            run_id: run_id.into(),
            parent_session_id: parent_session_id.into(),
            parent_run_id: parent_run_id.into(),
            agent_name: agent_name.into(),
            status: status.into(),
            detail,
        })
    }

    #[cfg(test)]
    pub fn record_subagent_result(
        &mut self,
        run_id: impl Into<String>,
        parent_session_id: impl Into<String>,
        parent_run_id: impl Into<String>,
        child_session_id: impl Into<String>,
        agent_name: impl Into<String>,
        status: impl Into<String>,
        summary: impl Into<String>,
    ) -> Result<()> {
        self.record_subagent_result_structured(
            run_id,
            parent_session_id,
            parent_run_id,
            child_session_id,
            agent_name,
            status,
            summary,
            false,
            None,
        )
    }

    pub fn record_subagent_result_structured(
        &mut self,
        run_id: impl Into<String>,
        parent_session_id: impl Into<String>,
        parent_run_id: impl Into<String>,
        child_session_id: impl Into<String>,
        agent_name: impl Into<String>,
        status: impl Into<String>,
        summary: impl Into<String>,
        background: bool,
        structured_result: Option<StructuredSubagentResult>,
    ) -> Result<()> {
        self.append(TranscriptEvent::SubagentResult {
            run_id: run_id.into(),
            parent_session_id: parent_session_id.into(),
            parent_run_id: parent_run_id.into(),
            child_session_id: child_session_id.into(),
            agent_name: agent_name.into(),
            status: status.into(),
            summary: summary.into(),
            background,
            structured_result,
        })
    }

    pub fn record_user_message(&mut self, content: impl Into<String>) -> Result<()> {
        self.record_user_message_content(UserMessageContent::new(content, Vec::new()))
    }

    pub fn record_user_message_content(&mut self, content: UserMessageContent) -> Result<()> {
        self.append(TranscriptEvent::UserMessage { content })
    }

    pub fn record_assistant_message(&mut self, content: impl Into<String>) -> Result<()> {
        self.record_assistant_parts(vec![crate::protocol_frames::AssistantPart::Text {
            text: content.into(),
        }])
    }

    pub fn record_assistant_parts(
        &mut self,
        parts: Vec<crate::protocol_frames::AssistantPart>,
    ) -> Result<()> {
        self.append(TranscriptEvent::AssistantTurn(TranscriptAssistantTurn {
            parts,
        }))
    }

    pub fn record_historian_exchange(&mut self, exchange: HistorianExchangeEvent) -> Result<()> {
        self.append(TranscriptEvent::HistorianExchange(exchange))
    }

    #[cfg(test)]
    pub fn record_turn_started(&mut self, event: TurnStartedEvent) -> Result<()> {
        self.append(TranscriptEvent::TurnStarted(event))
    }

    pub fn record_llm_request_telemetry(&mut self, telemetry: LlmRequestTelemetry) -> Result<()> {
        let usage = telemetry.usage;
        let phase = match telemetry.phase {
            LlmRequestTelemetryPhase::Prepared => "prepared",
            LlmRequestTelemetryPhase::Completed => "completed",
            LlmRequestTelemetryPhase::Failed => "failed",
            LlmRequestTelemetryPhase::Interrupted => "interrupted",
        };
        self.append(TranscriptEvent::LlmRequestTelemetry {
            version: 6,
            logical_request_id: truncate_text(&telemetry.logical_request_id, 128),
            turn_id: telemetry.turn_id,
            iteration: telemetry.iteration,
            attempt: telemetry.attempt,
            phase: phase.into(),
            error_class: telemetry.error_class.map(|value| value.as_str().into()),
            model: truncate_text(&telemetry.model, 256),
            protocol: match telemetry.protocol {
                crate::config::ApiProtocol::Responses => "responses",
                crate::config::ApiProtocol::Completions => "chat_completions",
                crate::config::ApiProtocol::Anthropic => "anthropic_messages",
                crate::config::ApiProtocol::Google => "google_generate_content",
            }
            .into(),
            context_window_tokens: telemetry.context_window_tokens,
            input_budget_tokens: telemetry.input_budget_tokens,
            estimated_request_tokens: telemetry.estimated_request_tokens,
            estimated_prelude_tokens: telemetry.estimated_prelude_tokens,
            estimated_protected_tokens: telemetry.estimated_protected_tokens,
            protected_safe_ceiling_tokens: telemetry.protected_safe_ceiling_tokens,
            protected_reserve_tokens: telemetry.protected_reserve_tokens,
            estimated_unaddressable_protected_tokens: telemetry
                .estimated_unaddressable_protected_tokens,
            estimated_retained_history_tokens: telemetry.estimated_retained_history_tokens,
            estimated_tools_tokens: telemetry.estimated_tools_tokens,
            estimated_required_fallback_tokens: telemetry.estimated_required_fallback_tokens,
            dropped_history_items: telemetry.dropped_history_items,
            truncated: telemetry.truncated,
            prompt_segment_count: telemetry.prompt_segment_count,
            prompt_contributor_count: telemetry.prompt_contributor_count,
            prompt_composition: telemetry.prompt_composition.clone(),
            prompt_stable_prefix_hash: telemetry
                .prompt_stable_prefix_hash
                .map(|value| truncate_text(&value, 256)),
            cache_first_volatile_index: telemetry.cache_first_volatile_index,
            plan_total_prompt_tokens: telemetry.cache_stable_prompt_tokens
                + telemetry.cache_volatile_prompt_tokens,
            plan_stable_prompt_tokens: telemetry.cache_stable_prompt_tokens,
            plan_volatile_prompt_tokens: telemetry.cache_volatile_prompt_tokens,
            plan_cacheable_prefix_tokens: telemetry.cacheable_prefix_tokens,
            plan_stable_after_boundary_tokens: telemetry.cache_stable_after_boundary_tokens,
            cache_configured: telemetry.cache_configured,
            cache_hint_serialized: telemetry.cache_hint_serialized,
            cache_retention_sent: telemetry.cache_retention_sent.map(|value| {
                match value {
                    crate::config::PromptCacheRetention::InMemory => "in_memory",
                    crate::config::PromptCacheRetention::TwentyFourHours => "24h",
                }
                .into()
            }),
            cache_stable_prefix_segments: telemetry.cache_stable_prefix_segments,
            cache_stable_prompt_tokens: telemetry.cache_stable_prompt_tokens,
            cache_volatile_prompt_tokens: telemetry.cache_volatile_prompt_tokens,
            cacheable_prefix_tokens: telemetry.cacheable_prefix_tokens,
            cache_stable_after_boundary_tokens: telemetry.cache_stable_after_boundary_tokens,
            tool_call_count_before: telemetry.tool_call_count_before,
            tool_definitions_count: telemetry.tool_definitions_count,
            local_prefix_fingerprint: telemetry
                .local_prefix_fingerprint
                .map(|value| truncate_text(&value, 256)),
            routing_key: telemetry
                .routing_key
                .map(|value| truncate_text(&value, 256)),
            // `cached_tokens == 0` is retained for UI compatibility when a
            // provider omits cache details, but it is not a provider fact.
            provider_cached_tokens: (telemetry.usage_completeness
                == ProviderUsageCompleteness::Complete)
                .then(|| usage.map(|value| value.cached_tokens))
                .flatten(),
            provider_input_tokens: usage.map(|value| value.input_tokens),
            provider_output_tokens: usage.map(|value| value.output_tokens),
            provider_total_tokens: usage.map(|value| value.used_tokens),
            provider_response_id: telemetry
                .provider_response_id
                .as_deref()
                .map(sanitize_opaque_identifier),
            adjacent_lcp_units: telemetry.adjacent_lcp_units,
            adjacent_lcp_bytes: telemetry.adjacent_lcp_bytes,
            adjacent_lcp_estimated_tokens: telemetry.adjacent_lcp_estimated_tokens,
            current_unit_count: telemetry.current_unit_count,
            first_breaker: telemetry.first_breaker.map(|value| value.as_str().into()),
            cohort_comparable: telemetry.cohort_comparable,
            cohort_changed: telemetry.cohort_changed,
            usage_completeness: telemetry.usage_completeness.as_str().into(),
            cache_write_tokens: telemetry.cache_write_tokens,
            original_history_items: telemetry.original_history_items,
            retained_history_items: telemetry.retained_history_items,
        })
    }

    pub fn observe_reasoning_delta(&mut self, item_id: &str) {
        self.reasoning_started_at
            .entry(item_id.to_string())
            .or_insert_with(std::time::Instant::now);
    }

    pub fn clear_reasoning_observations(&mut self) {
        self.reasoning_started_at.clear();
    }

    pub fn record_reasoning_message(
        &mut self,
        item_id: &str,
        content: impl Into<String>,
    ) -> Result<()> {
        let duration_ms = self
            .reasoning_started_at
            .remove(item_id)
            .map(|started_at| u64::try_from(started_at.elapsed().as_millis()).unwrap_or(u64::MAX));
        self.append(TranscriptEvent::ReasoningMessage {
            content: content.into(),
            duration_ms,
        })
    }

    pub fn record_tool_call_started(
        &mut self,
        call_id: impl Into<String>,
        name: impl Into<String>,
        args: Value,
    ) -> Result<()> {
        self.append(TranscriptEvent::ToolCallStarted {
            call_id: call_id.into(),
            name: name.into(),
            args,
        })
    }

    pub fn record_tool_call_finished(
        &mut self,
        call_id: impl Into<String>,
        name: impl Into<String>,
        ok: bool,
        output: ToolResult,
    ) -> Result<()> {
        self.append(TranscriptEvent::ToolCallFinished {
            call_id: call_id.into(),
            name: name.into(),
            ok,
            output,
        })
    }

    pub fn record_tool_call_cancelled(
        &mut self,
        call_id: impl Into<String>,
        name: impl Into<String>,
    ) -> Result<()> {
        self.append(TranscriptEvent::ToolCallCancelled {
            call_id: call_id.into(),
            name: name.into(),
        })
    }

    pub(crate) fn record_user_shell_started(
        &mut self,
        id: String,
        command: String,
        branch_id: Option<String>,
    ) -> Result<&TranscriptRecord> {
        self.append_record(TranscriptEvent::UserShellStarted { id, command }, branch_id)
    }

    pub(crate) fn record_user_shell_finished(
        &mut self,
        id: String,
        command: String,
        result: std::result::Result<crate::tool::command::ShellResult, String>,
        branch_id: Option<String>,
    ) -> Result<()> {
        self.append_record(
            TranscriptEvent::UserShellFinished {
                id,
                command,
                result,
            },
            branch_id,
        )
        .map(|_| ())
    }

    pub fn record_permission_decision_details(
        &mut self,
        call_id: Option<String>,
        tool: impl Into<String>,
        args: Value,
        allowed: bool,
        reason: Option<String>,
    ) -> Result<()> {
        self.record_permission_decision_full(
            call_id, tool, args, allowed, reason, None, None, None, None,
        )
    }

    pub fn record_permission_decision_full(
        &mut self,
        call_id: Option<String>,
        tool: impl Into<String>,
        args: Value,
        allowed: bool,
        reason: Option<String>,
        reviewer: Option<String>,
        approval: Option<String>,
        risk: Option<String>,
        reviewer_child_session_id: Option<String>,
    ) -> Result<()> {
        self.append(TranscriptEvent::PermissionDecision {
            call_id,
            tool: tool.into(),
            args,
            allowed,
            reason,
            reviewer,
            approval,
            risk,
            reviewer_child_session_id,
        })
    }

    pub fn record_permission_mode_changed(
        &mut self,
        previous_mode: impl Into<String>,
        new_mode: impl Into<String>,
    ) -> Result<()> {
        self.append(TranscriptEvent::PermissionModeChanged {
            previous_mode: previous_mode.into(),
            new_mode: new_mode.into(),
        })
    }

    pub fn record_fake_client_changed(
        &mut self,
        previous_client: Option<crate::fake::FakeClient>,
        new_client: Option<crate::fake::FakeClient>,
    ) -> Result<()> {
        self.append(TranscriptEvent::FakeClientChanged {
            previous_client,
            new_client,
        })
    }

    pub fn record_todo_snapshot(&mut self, items: Vec<TodoItem>) -> Result<()> {
        self.append(TranscriptEvent::TodoSnapshot { items })
    }

    pub fn record_auto_continue_changed(&mut self, state: AutoContinueState) -> Result<()> {
        self.append(TranscriptEvent::AutoContinueChanged { state })
    }

    pub fn record_auto_continuation_scheduled(
        &mut self,
        continuation_count: usize,
        remaining_unfinished: usize,
    ) -> Result<()> {
        self.append(TranscriptEvent::AutoContinuationScheduled {
            continuation_count,
            remaining_unfinished,
        })
    }

    pub fn record_internal_continuation(
        &mut self,
        text: impl Into<String>,
        source: InternalContinuationSource,
    ) -> Result<()> {
        self.append(TranscriptEvent::InternalContinuation {
            text: text.into(),
            source,
        })
    }

    pub fn record_validation_advisory(&mut self, advisory: ValidationAdvisory) -> Result<()> {
        self.append(TranscriptEvent::ValidationAdvisory(advisory))
    }

    pub fn record_tool_execution_summary(
        &mut self,
        event: ToolExecutionSummaryEvent,
    ) -> Result<()> {
        self.append(TranscriptEvent::ToolExecutionSummary(event))
    }

    pub fn record_context_compaction(&mut self, event: ContextCompactionEvent) -> Result<()> {
        ensure!(
            event.tail_start_index.is_none(),
            "new context compaction records must omit legacy tail_start_index"
        );
        ensure!(
            event.checkpoint.is_none(),
            "new context compaction records must omit legacy checkpoint"
        );
        {
            let records = read_records(self.path())?;
            ensure!(
                records
                    .iter()
                    .map(|record| record.sequence)
                    .max()
                    .unwrap_or(0)
                    == self.sequence(),
                "context compaction recorder frontier does not match committed transcript"
            );
            if self.current_context_branch_id.is_none() {
                ensure!(
                    crate::projection::effective_branch_id_at_frontier(&records)?
                        == ROOT_CONTEXT_BRANCH_ID,
                    "context compaction recorder scope is ambiguous: an explicit branch cursor is required when the latest checkout is non-root"
                );
            }
            // A recorder can be positioned on a branch whose sibling has a
            // divergent history. Compaction anchors describe only that visible
            // branch/leaf, never the complete append-only journal.
            let scope = crate::projection::context_compaction_validation_scope(
                &records,
                self.sequence(),
                crate::projection::SessionContextCursor {
                    branch_id: self.current_context_branch_id.clone(),
                    leaf_sequence: None,
                },
            )?;
            crate::projection::validate_context_compaction_event_in_scope(&scope, &event)?;
            // This acknowledgement is the commit point for compaction.  It must
            // survive a crash before the agent adopts the resulting projection.
            self.append_record(
                TranscriptEvent::ContextCompaction(event),
                scope.actual_append_branch_id().clone(),
            )
            .map(|_| ())
        }
    }

    pub fn record_turn_finalized(&mut self, event: TurnFinalizedEvent) -> Result<()> {
        self.append(TranscriptEvent::TurnFinalized(event))
    }

    pub fn record_turn_interrupted(&mut self, turn_id: Option<u64>) -> Result<()> {
        self.clear_reasoning_observations();
        self.append(TranscriptEvent::TurnInterrupted { turn_id })
    }

    pub fn record_error(&mut self, message: impl Into<String>) -> Result<()> {
        self.append(TranscriptEvent::Error {
            message: message.into(),
        })
    }

    pub fn append(&mut self, event: TranscriptEvent) -> Result<()> {
        let context_branch_id = if event.is_context_branch_metadata() {
            None
        } else {
            self.current_context_branch_id.clone()
        };
        self.append_record(event, context_branch_id).map(|_| ())
    }

    pub fn record_session_redaction(&mut self, enabled: bool) -> Result<()> {
        self.append(TranscriptEvent::SessionRedaction { enabled })
    }

    pub(crate) fn record_subagents_policy(
        &mut self,
        policy: &crate::config::SubagentsConfig,
    ) -> Result<()> {
        self.append_metadata(TranscriptEvent::SessionSubagentsPolicy {
            policy: policy.clone(),
        })
    }

    pub fn append_metadata(&mut self, event: TranscriptEvent) -> Result<()> {
        self.append_record(event, None).map(|_| ())
    }

    fn set_active_context_experiment(&self, experiment: Option<ActiveContextExperiment>) {
        if let Ok(mut state) = self.context_scope_state.lock() {
            state.active_experiment = experiment;
        }
    }

    #[cfg(test)]
    fn current_context_tree_state(&self) -> Result<crate::context_tree::ContextTreeState> {
        let records = read_records(self.path())?;
        crate::projection::project_context_tree_for_active_branch(
            &records,
            self.current_context_branch_id(),
        )
    }

    #[cfg(test)]
    fn current_active_context_node_id(&self) -> Result<String> {
        self.current_context_tree_state()?
            .active_node_id()
            .map(|node_id| node_id.as_str().to_string())
            .ok_or_else(|| anyhow!("context tree has no active node"))
    }

    #[cfg(test)]
    fn validate_context_tree_op(&self, op: ContextTreeOp) -> Result<()> {
        let mut state = self.current_context_tree_state()?;
        state.apply(&op)
    }

    fn append_record(
        &mut self,
        event: TranscriptEvent,
        context_branch_id: Option<String>,
    ) -> Result<&TranscriptRecord> {
        let record = self.writer.append_record(event, context_branch_id)?;
        apply_active_turn_record(&mut self.active_turn_trackers, record);
        Ok(record)
    }

    pub(crate) fn prepare_transaction(
        &mut self,
        events: Vec<(TranscriptEvent, Option<String>)>,
    ) -> Result<PreparedTransaction<'_>> {
        Ok(PreparedTransaction {
            transaction: self.writer.prepare_transaction(events)?,
            turns: &mut self.active_turn_trackers,
        })
    }

    pub fn append_transaction(
        &mut self,
        events: Vec<(TranscriptEvent, Option<String>)>,
    ) -> Result<&[TranscriptRecord]> {
        self.prepare_transaction(events)?.commit()
    }
}

pub(crate) struct PreparedTransaction<'a> {
    transaction: EventTransaction<'a>,
    turns: &'a mut HashMap<String, ActiveTurnTracker>,
}

impl<'a> PreparedTransaction<'a> {
    pub(crate) fn records(&self) -> &[TranscriptRecord] {
        self.transaction.records()
    }

    pub(crate) fn commit(self) -> Result<&'a [TranscriptRecord]> {
        let records = self.transaction.commit()?;
        for record in records {
            apply_active_turn_record(self.turns, record);
        }
        Ok(records)
    }
}

fn apply_active_turn_record(
    turns: &mut HashMap<String, ActiveTurnTracker>,
    record: &TranscriptRecord,
) {
    if let TranscriptEvent::ContextBranchCreated {
        branch_id,
        parent_branch_id,
        ..
    } = &record.event
    {
        let parent_tracker = turns.get(parent_branch_id).cloned().unwrap_or_default();
        turns.entry(branch_id.clone()).or_insert(parent_tracker);
        return;
    }

    let branch_id = record
        .context_branch_id
        .as_deref()
        .unwrap_or(ROOT_CONTEXT_BRANCH_ID)
        .to_string();
    turns.entry(branch_id).or_default().apply(&record.event);
}

pub fn sync_recorder_branch(recorder: &mut TranscriptRecorder, branch_id: &str) {
    if branch_id == ROOT_CONTEXT_BRANCH_ID {
        recorder.set_current_context_branch_id(None);
    } else {
        recorder.set_current_context_branch_id(Some(branch_id.to_string()));
    }
}

fn reconstruct_active_turn_trackers(
    session_id: &str,
    records: &[TranscriptRecord],
) -> Result<(Option<String>, HashMap<String, ActiveTurnTracker>)> {
    let mut trackers = HashMap::new();
    let mut branches = vec![ROOT_CONTEXT_BRANCH_ID.to_string()];
    for record in records {
        if let TranscriptEvent::ContextBranchCreated { branch_id, .. } = &record.event {
            branches.push(branch_id.clone());
        }
    }
    branches.sort();
    branches.dedup();
    let branch_records =
        crate::projection::validated_branch_tip_records(session_id, records, &branches)?;
    for (branch, branch_records) in branches.into_iter().zip(branch_records) {
        trackers.insert(branch, ActiveTurnTracker::from_records(&branch_records));
    }
    let current_branch = crate::projection::effective_branch_id_at_frontier(records)?;
    let current_context_branch_id =
        (current_branch != ROOT_CONTEXT_BRANCH_ID).then_some(current_branch);
    Ok((current_context_branch_id, trackers))
}

fn reconstruct_context_scope_state(records: &[TranscriptRecord]) -> Result<ContextScopeState> {
    let mut state = ContextScopeState::default();
    for record in records {
        match &record.event {
            TranscriptEvent::ContextExperimentStarted {
                branch_id,
                parent_branch_id,
                base_sequence,
            } => {
                ensure!(
                    state.active_experiment.is_none(),
                    "nested context experiments are not supported in transcript replay"
                );
                state.active_experiment = Some(ActiveContextExperiment {
                    branch_id: branch_id.clone(),
                    parent_branch_id: parent_branch_id.clone(),
                    base_sequence: *base_sequence,
                    writes_observed: false,
                });
            }
            TranscriptEvent::ContextExperimentReturned { branch_id, .. } => {
                ensure!(
                    state
                        .active_experiment
                        .as_ref()
                        .is_some_and(|experiment| experiment.branch_id == *branch_id),
                    "context experiment return for unknown branch '{branch_id}'"
                );
                state.active_experiment = None;
            }
            TranscriptEvent::ToolExecutionSummary(event) => {
                if event.effect_kind == "write"
                    && let Some(experiment) = state.active_experiment.as_mut()
                    && record
                        .context_branch_id
                        .as_deref()
                        .unwrap_or(ROOT_CONTEXT_BRANCH_ID)
                        == experiment.branch_id
                {
                    experiment.writes_observed = true;
                }
            }
            _ => {}
        }
    }
    Ok(state)
}

/// Return a bounded safe provider identifier, hashing hostile values so no
/// provider payload, URL, or control-delimited secret enters the journal.
fn sanitize_opaque_identifier(value: &str) -> String {
    const MAX_LEN: usize = 128;
    if !value.is_empty()
        && value.len() <= MAX_LEN
        && !value.contains("://")
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b':'))
    {
        return value.into();
    }
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    format!("opaque-{:016x}", hasher.finish())
}
