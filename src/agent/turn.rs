use crate::agent::audit::{classify_child_validation_entries, is_failed_validation_attempt};
use crate::agent::events::{
    AgentEvent, ToolExecutionSummaryEvent, TurnFinalizedEvent, TurnStartedEvent, ValidationAdvisory,
};
use crate::agent::request_builder::HistoryItem;
use crate::agent::runtime::Agent;
use crate::observability::{ToolEffects, ToolExecutionRecord, ToolExecutionStatus};
use crate::tool::subagent::{is_subagent_tool_name, subagent_tool_name_for_agent_name};
use crate::tool::{ToolEffectKind, ToolResult, names};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::future::Future;
use tracing::warn;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TurnRuntimeState {
    pub(super) turn_id: u64,
    pub(super) current_turn_start_index: Option<usize>,
    counters: TurnCounters,
    counted_subagent_runs: std::collections::BTreeSet<String>,
    pub(super) pressure_compaction: PressureCompactionState,
}

impl TurnRuntimeState {
    fn new(turn_id: u64) -> Self {
        Self {
            turn_id,
            current_turn_start_index: None,
            counters: TurnCounters::default(),
            counted_subagent_runs: std::collections::BTreeSet::new(),
            pressure_compaction: PressureCompactionState::default(),
        }
    }
}

/// Ephemeral pressure-compaction state. It is absent from transcript and
/// snapshot projections, so a restored turn never inherits an attempted prompt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct PressureCompactionState {
    last_attempted_frontier: Option<PressureCompactionFrontier>,
    /// Set after a successful pressure compact in this turn. Soft-watermark
    /// re-entry is suppressed so partial reclaim cannot spin compact→still
    /// above watermark→compact again across agent iterations; hard overflow
    /// still retries when the protocol frontier advances.
    pub(super) compacted_this_turn: bool,
    suppressed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PressureCompactionFrontier {
    pub(super) frame_count: usize,
    pub(super) protocol_prefix_digest: String,
}

impl PressureCompactionState {
    pub(super) fn mark_attempted(&mut self, frontier: PressureCompactionFrontier) -> Result<()> {
        ensure!(!self.suppressed, "pressure compaction is suppressed");
        ensure!(
            self.last_attempted_frontier.as_ref() != Some(&frontier),
            "pressure compaction already attempted for this protocol frontier"
        );
        self.last_attempted_frontier = Some(frontier);
        Ok(())
    }

    pub(super) fn suppress(&mut self) {
        self.suppressed = true;
    }

    fn reset_for_turn_end(&mut self) {
        *self = Self::default();
    }
}

impl Default for TurnRuntimeState {
    fn default() -> Self {
        Self::new(0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TurnCounters {
    write_effects: usize,
    validation_effects: usize,
    failed_validation_effects: usize,
    child_write_effects: usize,
    child_validation_effects: usize,
    child_failed_validation_effects: usize,
}

impl Agent {
    #[cfg(test)]
    #[cfg(test)]
    pub(super) fn current_turn_id(&self) -> u64 {
        self.turn.turn_id
    }

    pub(crate) fn apply_delivered_results(
        &mut self,
        results: &[crate::event_store::SubagentRunSummary],
    ) -> Result<()> {
        self.reload_runtime_snapshot_from_provider()?;
        for result in results {
            self.record_background_subagent_effects(result);
        }
        Ok(())
    }

    pub(crate) fn begin_turn(
        &mut self,
        commit: impl FnOnce(TurnStartedEvent) -> Result<()>,
    ) -> Result<()> {
        let turn_id = self.next_turn_id.saturating_add(1);
        commit(TurnStartedEvent { turn_id })?;
        self.tools.refresh_mcp();
        self.invalidate_request_projection();
        self.next_turn_id = turn_id;
        self.turn = TurnRuntimeState::new(self.next_turn_id);
        if self.pressure_compaction_suppressed {
            self.turn.pressure_compaction.suppress();
        }
        self.runtime_snapshot.current_turn_id = Some(self.next_turn_id);
        Ok(())
    }

    pub(super) async fn finish_reply_turn<E, Efut>(
        &mut self,
        on_event: &mut E,
        tool_call_count: usize,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        let validation_advisory_emitted = self.emit_validation_advisory_if_needed(on_event).await?;
        on_event(AgentEvent::TurnFinalized(self.turn_finalized_event(
            "completed",
            tool_call_count,
            validation_advisory_emitted,
        )))
        .await?;
        self.finish_current_turn()
    }

    pub(super) async fn finish_member_turn<E, Efut>(
        &mut self,
        on_event: &mut E,
        tool_calls: usize,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        on_event(AgentEvent::TurnFinalized(self.turn_finalized_event(
            "completed",
            tool_calls,
            false,
        )))
        .await?;
        self.finish_current_turn()
    }

    async fn emit_validation_advisory_if_needed<E, Efut>(&self, on_event: &mut E) -> Result<bool>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        let Some(advisory) = self.pending_validation_advisory() else {
            return Ok(false);
        };

        on_event(AgentEvent::ValidationAdvisory(advisory)).await?;
        Ok(true)
    }

    pub(super) async fn emit_audit_event<E, Efut>(
        on_event: &mut E,
        event: AgentEvent,
        event_kind: &'static str,
    ) where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        if let Err(error) = on_event(event).await {
            warn!(
                error = %error,
                event_kind,
                "audit event handler failed; continuing agent turn"
            );
        }
    }

    fn turn_finalized_event(
        &self,
        outcome: &str,
        tool_call_count: usize,
        validation_advisory_emitted: bool,
    ) -> TurnFinalizedEvent {
        TurnFinalizedEvent {
            turn_id: self.turn.turn_id,
            outcome: outcome.to_string(),
            waiting_ms: None,
            tool_call_count,
            continuation_count: 0,
            write_effects: self.turn.counters.write_effects,
            validation_effects: self.turn.counters.validation_effects,
            failed_validation_effects: self.turn.counters.failed_validation_effects,
            validation_advisory_emitted,
        }
    }

    fn finish_current_turn(&mut self) -> Result<()> {
        self.turn.pressure_compaction.reset_for_turn_end();
        self.turn.current_turn_start_index = None;
        self.runtime_snapshot.current_turn_id = None;
        let active_protocol_frames = self.active_protocol_frames();
        let active_history_items =
            crate::projection::protocol_frames::history_items_from_frames(&active_protocol_frames);
        self.runtime_snapshot = self.rebuilt_runtime_snapshot_from_protocol_frames(
            &active_protocol_frames,
            active_protocol_frames.len(),
            &active_history_items,
        )?;
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                None,
            )?;
        self.runtime_snapshot.current_turn_id = None;
        self.invalidate_request_projection();
        Ok(())
    }

    pub(super) fn tool_execution_summary_event(
        &self,
        record: &ToolExecutionRecord,
    ) -> ToolExecutionSummaryEvent {
        record.log(self.turn.turn_id);
        ToolExecutionSummaryEvent {
            turn_id: self.turn.turn_id,
            call_id: record.call_id.clone(),
            name: record.tool_name.clone(),
            duration_ms: record.duration.map(|elapsed| elapsed.as_millis() as u64),
            args_json_bytes: Some(record.args_json_bytes as u64),
            status: record.status.as_str().to_string(),
            rejection: record
                .rejection
                .map(|rejection| rejection.as_str().to_string()),
            effect_kind: record.effects.kind.as_str().to_string(),
            primary_path: record.effects.primary_path.clone(),
            command: record.effects.command.clone(),
        }
    }

    fn pending_validation_advisory(&self) -> Option<ValidationAdvisory> {
        let write_effects =
            self.turn.counters.write_effects + self.turn.counters.child_write_effects;
        let validation_effects =
            self.turn.counters.validation_effects + self.turn.counters.child_validation_effects;
        let failed_validation_effects = self.turn.counters.failed_validation_effects
            + self.turn.counters.child_failed_validation_effects;

        (write_effects > 0 && (validation_effects == 0 || failed_validation_effects > 0)).then(|| {
            let message = if failed_validation_effects > 0 {
                "本回合产生了写变更（含委派的子工作），且验证已运行但失败。在依赖这些变更前请先审查失败的验证输出；至少有一项验证失败。"
            } else {
                "本回合产生了写变更（含委派的子工作），但未运行验证。如有需要，请审查并运行最相关的检查。"
            };

            ValidationAdvisory {
                write_effects,
                validation_effects,
                failed_validation_effects,
                message: message.into(),
            }
        })
    }

    pub(super) fn record_tool_effects(&mut self, record: &ToolExecutionRecord) {
        if is_subagent_tool_name(&record.tool_name) || record.tool_name == names::TOOL_AGENT_WAIT {
            self.record_subagent_effects(record);
        }
        match record.effects.kind {
            ToolEffectKind::Write => {
                self.turn.counters.write_effects =
                    self.turn.counters.write_effects.saturating_add(1);
            }
            ToolEffectKind::Validation => {
                self.turn.counters.validation_effects =
                    self.turn.counters.validation_effects.saturating_add(1);
            }
            ToolEffectKind::Diagnostic if is_failed_validation_attempt(record) => {
                self.turn.counters.failed_validation_effects = self
                    .turn
                    .counters
                    .failed_validation_effects
                    .saturating_add(1);
            }
            _ => {}
        }
    }

    pub(crate) fn append_internal_continuation(&mut self, text: String) -> Result<String> {
        let mut item = HistoryItem::internal_continuation(text);
        self.mask_history_item_at_creation(&mut item)?;
        self.append_prepared_history_item(item.clone())?;
        let HistoryItem::InternalContinuation { text } = item else {
            unreachable!()
        };
        Ok(text)
    }

    pub(crate) fn install_background_subagent_result(
        &mut self,
        result: &crate::event_store::SubagentRunSummary,
    ) -> Result<()> {
        self.record_background_subagent_effects(result);
        Ok(())
    }

    fn record_background_subagent_effects(
        &mut self,
        result: &crate::event_store::SubagentRunSummary,
    ) {
        let parent_tool = subagent_tool_name_for_agent_name(&result.agent_name)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("agent__{}", result.agent_name));
        let record = ToolExecutionRecord {
            history_output: None,
            call_id: format!("background-{}", result.run_id),
            tool_name: parent_tool.clone(),
            args_json_bytes: 0,
            duration: None,
            permission_class: crate::tool::ToolPermissionClass::Preview,
            status: ToolExecutionStatus::Executed,
            rejection: None,
            output: ToolResult::ok(
                parent_tool,
                serde_json::json!({
                    "run_id": result.run_id,
                    "child_session_id": result.child_session_id,
                    "agent_name": result.agent_name,
                    "status": result.status.as_str(),
                    "summary": result.summary,
                    "structured_result": result.structured_result,
                    "active": false,
                    "background": true,
                }),
            ),
            effects: ToolEffects {
                kind: ToolEffectKind::Read,
                primary_path: None,
                edited_paths: result.structured_result.files_changed.clone(),
                command: None,
            },
        };
        self.record_subagent_effects(&record);
    }

    #[cfg(test)]
    pub(crate) fn child_effect_counts_for_test(&self) -> (usize, usize, usize) {
        (
            self.turn.counters.child_write_effects,
            self.turn.counters.child_validation_effects,
            self.turn.counters.child_failed_validation_effects,
        )
    }

    fn record_subagent_effects(&mut self, record: &ToolExecutionRecord) {
        let Some(run_id) = record
            .output
            .data
            .as_ref()
            .and_then(|data| data.get("run_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return;
        };
        if !self.turn.counted_subagent_runs.insert(run_id) {
            return;
        }
        let Some(structured) = record
            .output
            .data
            .as_ref()
            .and_then(|data| data.get("structured_result"))
            .cloned()
            .and_then(|value| {
                serde_json::from_value::<crate::event_store::StructuredSubagentResult>(value).ok()
            })
        else {
            return;
        };

        self.turn.counters.child_write_effects = self
            .turn
            .counters
            .child_write_effects
            .saturating_add(structured.files_changed.len());
        let (ran_validation_effects, failed_validation_effects) =
            classify_child_validation_entries(&structured.validation);
        self.turn.counters.child_validation_effects = self
            .turn
            .counters
            .child_validation_effects
            .saturating_add(ran_validation_effects);
        self.turn.counters.child_failed_validation_effects = self
            .turn
            .counters
            .child_failed_validation_effects
            .saturating_add(failed_validation_effects);
    }
}
