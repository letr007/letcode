use crate::agent::request_builder::HistoryItem;
use crate::agent::runtime::Agent;
use crate::agent::turn::TurnRuntimeState;
use crate::event_store::ROOT_CONTEXT_BRANCH_ID;
#[cfg(test)]
use crate::event_store::{ConversationMessage, ConversationRole};
use crate::projection::runtime_context::{
    FrameVisibility, RuntimeSnapshot, ensure_active_protocol_source_spans,
    protocol_item_default_provenance, runtime_frame_from_protocol_frame,
};
use crate::projection::workflow_state::TodoItem;
use anyhow::{Context, Result, anyhow, bail};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub(crate) type RuntimeSnapshotProvider = Arc<dyn Fn() -> Result<RuntimeSnapshot> + Send + Sync>;

fn next_protocol_source_sequence(agent: &Agent) -> u64 {
    let from_frames = agent
        .runtime_snapshot
        .frames
        .iter()
        .filter_map(|frame| frame.provenance.source_span.map(|span| span.end_sequence))
        .max()
        .unwrap_or(0);
    let from_leaf = agent.runtime_snapshot.leaf_sequence.unwrap_or(0);
    from_frames.max(from_leaf).saturating_add(1).max(1)
}

impl Agent {
    /// Active protocol frames projected from the runtime snapshot (single source
    /// of truth). Consumers must read protocol history here, not keep a mirror.
    pub(crate) fn active_protocol_frames(
        &self,
    ) -> Vec<crate::projection::protocol_frames::ProtocolFrame> {
        self.runtime_snapshot.active_protocol_frames()
    }

    pub(crate) fn session_id(&self) -> Option<&str> {
        self.runtime_snapshot.session_id.as_deref()
    }

    pub(crate) fn adopt_fork(&mut self, branch_id: String, checkout_sequence: u64) {
        let context = &mut self.runtime_snapshot.active_context;
        context.parent_branch_id = Some(std::mem::replace(&mut context.branch_id, branch_id));
        self.runtime_snapshot.context_scope_revision = checkout_sequence;
    }

    pub(crate) fn runtime_context(
        &self,
    ) -> Result<crate::projection::runtime_context::RuntimeActiveContext> {
        crate::projection::runtime_context::RuntimeActiveContext::try_from(&self.runtime_snapshot)
    }

    pub(super) fn active_history_items(&self) -> Vec<HistoryItem> {
        crate::projection::protocol_frames::history_items_from_frames(
            &self.active_protocol_frames(),
        )
    }

    pub(crate) fn todos(&self) -> &[TodoItem] {
        &self.runtime_snapshot.workflow.todos
    }

    #[cfg(test)]
    pub fn restore_session_context(
        &mut self,
        messages: Vec<ConversationMessage>,
        max_turn_id: u64,
    ) -> Result<()> {
        let history = messages
            .into_iter()
            .map(|message| match message.role {
                ConversationRole::User => HistoryItem::user(message.content),
                ConversationRole::Assistant => HistoryItem::assistant(message.content),
                ConversationRole::Summary => HistoryItem::context_summary(message.content),
            })
            .collect();
        self.restore_session_history(history, max_turn_id)
    }

    #[cfg(test)]
    pub fn restore_session_history(
        &mut self,
        history: Vec<HistoryItem>,
        max_turn_id: u64,
    ) -> Result<()> {
        let transcript = crate::projection::protocol_frames::analyze_history_items(&history, None)?;
        let mut runtime_snapshot =
            self.rebuilt_runtime_snapshot_from_protocol_frames(&transcript.frames, 0, &[])?;
        runtime_snapshot.current_turn_id = Some(max_turn_id);
        runtime_snapshot.workflow = crate::projection::workflow_state::WorkflowState::default();

        self.runtime_snapshot = runtime_snapshot;
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                None,
            )?;
        self.next_turn_id = max_turn_id;
        self.turn = TurnRuntimeState::default();
        self.clear_resume_proc_local();
        Ok(())
    }

    /// Discard all state that belongs to the current session before creating a
    /// new one. Unlike compatibility rebuilds used by restore and checkout,
    /// this deliberately does not preserve runtime snapshot metadata.
    #[cfg(test)]
    pub fn reset_for_new_session(&mut self) {
        self.runtime_snapshot = Self::fresh_runtime_snapshot(self.model());
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::empty();
        self.turn = TurnRuntimeState::default();
        self.next_turn_id = 0;
        self.clear_resume_proc_local();
        self.authorization().reset();
    }

    /// Validate and normalize a restore package without mutating the live agent.
    ///
    /// Callers that commit durable state must perform this validation before the
    /// commit, then use [`Self::install_validated_runtime_snapshot`] afterwards.
    /// RuntimeSnapshot is the single source of truth: validate its own active
    /// protocol stream, not some external frame list that the caller might
    /// hand in but never install.
    pub fn validate_runtime_snapshot_restore(
        &self,
        mut runtime_snapshot: RuntimeSnapshot,
    ) -> Result<RuntimeSnapshot> {
        ensure_active_protocol_source_spans(&mut runtime_snapshot);

        let frames = runtime_snapshot.active_protocol_frames();
        let history = crate::projection::protocol_frames::history_items_from_frames(&frames);
        crate::projection::protocol_frames::analyze_history_items(&history, None)?;
        if runtime_snapshot.latest_model.is_none() {
            runtime_snapshot.latest_model = Some(self.model().to_owned());
        }
        Ok(runtime_snapshot)
    }

    /// Install a package previously accepted by
    /// [`Self::validate_runtime_snapshot_restore`]. This mutation is infallible.
    pub fn install_validated_runtime_snapshot(&mut self, runtime_snapshot: RuntimeSnapshot) {
        let restored_turn_id = runtime_snapshot.current_turn_id.unwrap_or_default();
        let current_turn_start_index =
            Self::current_turn_start_index_for_snapshot(&runtime_snapshot);
        self.turn = TurnRuntimeState::default();
        self.turn.current_turn_start_index = current_turn_start_index;
        self.runtime_snapshot = runtime_snapshot;
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                current_turn_start_index,
            )
            .expect("validated runtime snapshot protocol state is valid");
        self.next_turn_id = self.next_turn_id.max(restored_turn_id);
        self.clear_resume_proc_local();
    }

    pub(super) fn current_turn_start_index_for_snapshot(
        snapshot: &RuntimeSnapshot,
    ) -> Option<usize> {
        snapshot.active_protocol_frames().iter().position(|frame| {
            frame
                .runtime_frame_id
                .is_some_and(|id| snapshot.compaction.turn_protected_frame_ids.contains(&id))
        })
    }

    pub fn restore_runtime_snapshot(&mut self, runtime_snapshot: RuntimeSnapshot) -> Result<()> {
        let runtime_snapshot = self.validate_runtime_snapshot_restore(runtime_snapshot)?;
        self.install_validated_runtime_snapshot(runtime_snapshot);
        Ok(())
    }

    pub fn restore_turn_sequence(&mut self, max_turn_id: u64) {
        self.next_turn_id = self.next_turn_id.max(max_turn_id);
    }

    /// Commit a snapshot for a wholly new session.  Unlike ordinary restores,
    /// the turn sequence must not retain an id from the abandoned session.
    #[cfg(test)]
    pub fn restore_new_session_runtime_snapshot(
        &mut self,
        runtime_snapshot: RuntimeSnapshot,
        max_turn_id: u64,
    ) -> Result<()> {
        let runtime_snapshot = self.validate_runtime_snapshot_restore(runtime_snapshot)?;
        self.prepare_new_session_permission_reset()?;
        self.install_new_session_runtime_snapshot(runtime_snapshot, max_turn_id);
        Ok(())
    }

    pub(crate) fn install_new_session_runtime_snapshot(
        &mut self,
        runtime_snapshot: RuntimeSnapshot,
        max_turn_id: u64,
    ) {
        self.install_validated_runtime_snapshot(runtime_snapshot);
        self.install_instructions(&[]);
        self.authorization().reset();
        self.next_turn_id = max_turn_id;
    }

    #[cfg(test)]
    pub(crate) fn runtime_snapshot_for_test(&self) -> &RuntimeSnapshot {
        &self.runtime_snapshot
    }

    #[cfg(test)]
    pub(crate) fn history_for_test(&self) -> Vec<HistoryItem> {
        self.active_history_items()
    }

    /// The assistant's most recent narration, which is what the requester last
    /// made visible. Reasoning is not narration and stays out of it.
    pub fn last_visible_assistant_text(&self) -> Option<String> {
        self.active_history_items()
            .into_iter()
            .rev()
            .find_map(|item| match item {
                item @ HistoryItem::AssistantTurn { .. } => {
                    let text = item.assistant_text()?;
                    (!text.trim().is_empty()).then_some(text)
                }
                _ => None,
            })
    }

    #[cfg(test)]
    pub(crate) fn protocol_frames_for_test(
        &self,
    ) -> Vec<crate::projection::protocol_frames::ProtocolFrame> {
        self.active_protocol_frames()
    }

    pub(crate) fn set_runtime_snapshot_provider(&mut self, provider: RuntimeSnapshotProvider) {
        self.runtime_snapshot_provider = Some(provider);
        self.invalidate_request_projection();
    }

    pub(crate) fn has_runtime_snapshot_provider(&self) -> bool {
        self.runtime_snapshot_provider.is_some()
    }

    pub(crate) fn clear_runtime_snapshot_provider(&mut self) {
        self.runtime_snapshot_provider = None;
        self.invalidate_request_projection();
    }

    // The Agent retains no checkpoint candidate or production control state.
    pub(crate) fn clear_logical_checkpoint_candidate_provider(&mut self) {}

    pub(crate) fn reload_runtime_snapshot_from_provider(&mut self) -> Result<()> {
        let provider = self.runtime_snapshot_provider.as_ref().ok_or_else(|| {
            anyhow!("canonical runtime reload requires a runtime snapshot provider")
        })?;
        let mut snapshot = provider().context("failed to project runtime snapshot for reload")?;
        ensure_active_protocol_source_spans(&mut snapshot);
        let protocol_frames = snapshot.active_protocol_frames();
        let history =
            crate::projection::protocol_frames::history_items_from_frames(&protocol_frames);
        crate::projection::protocol_frames::analyze_history_items(&history, None)?;
        let current_turn_start_index = protocol_frames.iter().position(|frame| {
            frame
                .runtime_frame_id
                .is_some_and(|id| snapshot.compaction.turn_protected_frame_ids.contains(&id))
        });
        let restored_turn_id = snapshot.current_turn_id.unwrap_or_default();

        self.runtime_snapshot = snapshot;
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                current_turn_start_index,
            )?;
        self.turn.current_turn_start_index = current_turn_start_index;
        self.next_turn_id = self.next_turn_id.max(restored_turn_id);
        self.clear_resume_proc_local();
        Ok(())
    }

    /// Replace the active runtime with the provider's canonical projection.
    /// Unlike refresh, a context scope transition must not retain frames,
    /// contributors, or protocol identity from the outgoing scope.
    #[cfg(test)]
    fn replace_runtime_snapshot_from_provider(&mut self) -> Result<()> {
        let provider = self.runtime_snapshot_provider.as_ref().ok_or_else(|| {
            anyhow!("successful context scope transition requires a runtime snapshot provider")
        })?;
        let mut snapshot = provider().context("failed to project replacement runtime snapshot")?;
        ensure_active_protocol_source_spans(&mut snapshot);
        let protocol_frames = snapshot.active_protocol_frames();
        let history =
            crate::projection::protocol_frames::history_items_from_frames(&protocol_frames);
        crate::projection::protocol_frames::analyze_history_items(&history, None)?;
        // Scope transitions adopt the provider wholesale (history included).
        // No multi-authority payload equality checks: provider is the new live
        // history for this path only.

        let restored_turn_id = snapshot.current_turn_id.unwrap_or_default();

        self.turn = TurnRuntimeState::default();
        self.runtime_snapshot = snapshot;
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                None,
            )?;
        self.next_turn_id = self.next_turn_id.max(restored_turn_id);
        self.clear_resume_proc_local();
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn history_items(&self) -> Vec<HistoryItem> {
        self.active_history_items()
    }

    /// Test-only seed that installs a history as the live snapshot authority.
    #[cfg(test)]
    pub(crate) fn set_history_for_test(&mut self, history: Vec<HistoryItem>) {
        let frames = crate::projection::protocol_frames::history_items_to_frames(&history);
        self.runtime_snapshot = self
            .rebuilt_runtime_snapshot_from_protocol_frames(&frames, 0, &[])
            .expect("test-seeded history is protocol compatible");
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                self.turn.current_turn_start_index,
            )
            .expect("test-seeded protocol state is valid");
    }

    pub(crate) fn has_incomplete_tool_call_groups(&self) -> bool {
        self.protocol_append_state.has_incomplete_tool_call_groups()
    }

    #[cfg(test)]
    pub(super) fn append_history_item(&mut self, mut item: HistoryItem) -> Result<()> {
        self.mask_history_item_at_creation(&mut item)?;
        self.append_prepared_history_item(item)
    }

    pub(crate) fn append_prepared_history_item(&mut self, item: HistoryItem) -> Result<()> {
        // RuntimeSnapshot is the single source of truth. Append via a derived
        // ProtocolFrame and rebuild the snapshot, preserving frame identity.
        let mut frame = crate::projection::protocol_frames::ProtocolFrame::derived(
            crate::projection::protocol_frames::protocol_frame_item_from_history_item(&item),
        );
        frame.source_provenance = Some(protocol_item_default_provenance(
            &frame.item,
            next_protocol_source_sequence(self),
            self.redaction_enabled(),
        ));
        self.append_protocol_frame_to_snapshot(frame, item)
    }

    #[cfg(test)]
    pub(super) fn replace_history(&mut self, history: Vec<HistoryItem>) -> Result<()> {
        crate::projection::protocol_frames::analyze_history_items(
            &history,
            self.turn.current_turn_start_index,
        )?;
        let frames = crate::projection::protocol_frames::history_items_to_frames(&history);
        self.runtime_snapshot =
            self.rebuilt_runtime_snapshot_from_protocol_frames(&frames, 0, &[])?;
        self.protocol_append_state =
            crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                &self.runtime_snapshot.active_protocol_frames(),
                self.turn.current_turn_start_index,
            )?;
        self.clear_resume_proc_local();
        Ok(())
    }

    /// Snapshot is authoritative; just validate the active stream and heal.
    #[cfg(test)]
    pub(super) fn adopt_snapshot_as_history_seed(&mut self) -> Result<()> {
        crate::projection::protocol_frames::analyze_history_items(
            &self.active_history_items(),
            self.turn.current_turn_start_index,
        )?;
        self.runtime_snapshot.heal_references()?;
        self.clear_provider_usage_anchor();
        Ok(())
    }

    /// Append one protocol frame to the live runtime snapshot. Restore,
    /// replacement, and compaction continue to use the cold rebuild below.
    fn append_protocol_frame_to_snapshot(
        &mut self,
        mut frame: crate::projection::protocol_frames::ProtocolFrame,
        item: HistoryItem,
    ) -> Result<()> {
        let active_protocol_frame_count = self
            .runtime_snapshot
            .frames
            .iter()
            .filter(|runtime_frame| {
                runtime_frame.visibility == FrameVisibility::Active
                    && runtime_frame.protocol.is_some()
            })
            .count();
        let active_protocol_last_id = self
            .runtime_snapshot
            .frames
            .iter()
            .rev()
            .find(|runtime_frame| {
                runtime_frame.visibility == FrameVisibility::Active
                    && runtime_frame.protocol.is_some()
            })
            .map(|runtime_frame| runtime_frame.id);
        if !self.protocol_append_state.is_initialized()
            || self.protocol_append_state.frame_count() != active_protocol_frame_count
            || self.protocol_append_state.last_frame_id() != active_protocol_last_id
        {
            ensure_active_protocol_source_spans(&mut self.runtime_snapshot);
            let active = self.runtime_snapshot.active_protocol_frames();
            self.protocol_append_state =
                crate::projection::protocol_frames::ProtocolAppendState::from_frames(
                    &active,
                    self.turn.current_turn_start_index,
                )?;
        }

        let next_item =
            crate::projection::protocol_frames::protocol_frame_item_from_history_item(&item);
        if self.protocol_append_state.has_incomplete_tool_call_groups()
            && !matches!(
                &next_item,
                crate::projection::protocol_frames::ProtocolFrameItem::ToolOutput { call_id, .. }
                    if self
                        .protocol_append_state
                        .incomplete_tool_call_ids()
                        .contains(call_id)
            )
        {
            bail!(
                "cannot append {:?} while assistant tool call group is incomplete",
                next_item
            );
        }

        let history_index = self.protocol_append_state.frame_count();
        frame.item = next_item;
        frame.history_index = history_index;
        let runtime_frame = runtime_frame_from_protocol_frame(
            &frame,
            history_index as u32,
            self.redaction_enabled(),
        );
        let frame_id = runtime_frame.id;
        self.protocol_append_state.append(
            history_index,
            frame_id,
            &frame.item,
            self.turn.current_turn_start_index,
        )?;
        self.runtime_snapshot.push_frame(runtime_frame);
        if let Some(span) = self
            .runtime_snapshot
            .frames
            .last()
            .and_then(|frame| frame.provenance.source_span)
        {
            self.runtime_snapshot.leaf_sequence = Some(
                self.runtime_snapshot
                    .leaf_sequence
                    .unwrap_or(0)
                    .max(span.end_sequence),
            );
        }
        let mut turn_protected_frame_ids =
            self.protocol_append_state.protected_frame_ids().to_vec();
        turn_protected_frame_ids.sort();
        turn_protected_frame_ids.dedup();
        self.runtime_snapshot
            .set_turn_protected_frame_ids(turn_protected_frame_ids);
        Ok(())
    }

    pub(super) fn fresh_runtime_snapshot(model: &str) -> RuntimeSnapshot {
        RuntimeSnapshot::new(ROOT_CONTEXT_BRANCH_ID).with_latest_model(model.to_string())
    }

    pub(super) fn rebuilt_runtime_snapshot_from_protocol_frames(
        &self,
        protocol_frames: &[crate::projection::protocol_frames::ProtocolFrame],
        _previous_protocol_frame_count: usize,
        _old_history: &[HistoryItem],
    ) -> Result<RuntimeSnapshot> {
        // Runtime snapshots contain considerably more than protocol history. Keep
        // the restored context tree, view, compaction, child and contributor data;
        // only replace the leading protocol-derived frame portion.
        let mut snapshot = self.runtime_snapshot.clone();
        let old_frames = std::mem::take(&mut snapshot.frames);
        // Protocol caches retain their runtime IDs.  Never recover identity by
        // payload equality, call id, or a storage offset: equal messages are
        // distinct frames and metadata may be interspersed with protocol data.
        let old_by_id = old_frames
            .iter()
            .map(|frame| (frame.id, frame))
            .collect::<HashMap<_, _>>();
        let preserved_frames = old_frames
            .iter()
            // Retired protocol frames are durable compaction records, not cache
            // entries. Keep their exact identity, payload, provenance and span.
            .filter(|frame| {
                frame.protocol.is_none() || frame.visibility == FrameVisibility::Retired
            })
            .cloned()
            .collect::<Vec<_>>();
        snapshot.frames.clear();
        if snapshot.latest_model.is_none() {
            snapshot.latest_model = Some(self.model().to_owned());
        }
        if self.turn.turn_id != 0 || snapshot.current_turn_id.is_none() {
            snapshot.current_turn_id = Some(self.turn.turn_id);
        }
        for (ordinal, frame) in protocol_frames.iter().enumerate() {
            let runtime_frame = frame
                .runtime_frame_id
                .and_then(|id| old_by_id.get(&id).cloned())
                .cloned()
                .map(|mut existing| {
                    existing.protocol = Some(frame.item.clone());
                    // Prefer the producer-attached span when a cached frame was
                    // created before provenance was required.
                    if existing.provenance.source_span.is_none()
                        && let Some(provenance) = frame.source_provenance.clone()
                    {
                        existing.provenance = provenance;
                    }
                    existing
                })
                .unwrap_or_else(|| {
                    runtime_frame_from_protocol_frame(
                        frame,
                        ordinal as u32,
                        self.redaction_enabled(),
                    )
                });
            snapshot.push_frame(runtime_frame);
        }
        snapshot.frames.extend(preserved_frames);
        ensure_active_protocol_source_spans(&mut snapshot);
        crate::projection::protocol_frames::analyze_history_items(
            &crate::projection::protocol_frames::history_items_from_frames(protocol_frames),
            self.turn.current_turn_start_index,
        )?;
        // Normal request construction protects every active-turn frame. The
        // compaction selector has its own narrower retirement blocker view.
        let start = self
            .turn
            .current_turn_start_index
            .unwrap_or(protocol_frames.len())
            .min(protocol_frames.len());
        let active_protocol_frames = snapshot.active_protocol_frames();
        let mut turn_protected_frame_ids = active_protocol_frames[start..]
            .iter()
            .filter_map(|frame| frame.runtime_frame_id)
            .collect::<Vec<_>>();
        turn_protected_frame_ids.sort();
        turn_protected_frame_ids.dedup();
        let active_frame_ids = snapshot
            .frames
            .iter()
            .map(|frame| frame.id)
            .collect::<HashSet<_>>();
        turn_protected_frame_ids.retain(|id| active_frame_ids.contains(id));
        snapshot.set_turn_protected_frame_ids(turn_protected_frame_ids);
        Ok(snapshot)
    }
}
