use crate::projection::context_tree::state::{ContextNodeId, ContextTreeState};
use crate::projection::context_view::ContextViewProjection;
use crate::projection::protocol_frames::{ProtocolFrame, ProtocolFrameItem};
pub(crate) use crate::projection::protocol_frames::{
    RuntimeFrameId, RuntimeFrameProvenance, RuntimeSource, SourceSpan,
};

#[derive(Debug, Clone)]
pub struct HistoryCursor {
    pub session_id: String,
    pub branch_id: String,
    pub leaf_sequence: Option<u64>,
}
#[cfg(test)]
use crate::projection::protocol_frames::ProtocolItem as HistoryItem;
use crate::projection::workflow_state::WorkflowState;
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tracing::warn;

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn retains_raw_sources() -> bool {
    true
}

impl RuntimeFrameId {
    pub(crate) fn from_seed(seed: &RuntimeFrameIdSeed<'_>) -> Self {
        Self(stable_fnv1a_64(&seed.canonical_key()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeFrameIdSeed<'a> {
    pub frame_kind: RuntimeFrameKind,
    pub source: RuntimeSource,
    pub ordinal: u32,
    pub stable_key: &'a str,
    pub source_span: Option<SourceSpan>,
}

impl RuntimeFrameIdSeed<'_> {
    fn canonical_key(&self) -> String {
        let span = self
            .source_span
            .map(|span| format!("{}-{}", span.start_sequence, span.end_sequence))
            .unwrap_or_else(|| "none".to_string());
        format!(
            "runtime-frame:v1:{:?}:{:?}:{}:{}:{}",
            self.frame_kind, self.source, self.ordinal, self.stable_key, span
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RuntimeFrameKind {
    System,
    Developer,
    User,
    Assistant,
    ToolCall,
    ToolOutput,
    Reasoning,
    ContextBlock,
    Summary,
    PromptContributor,
    Metadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum FrameVisibility {
    Active,
    Folded,
    Retired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuntimeFrame {
    pub id: RuntimeFrameId,
    pub kind: RuntimeFrameKind,
    pub visibility: FrameVisibility,
    pub provenance: RuntimeFrameProvenance,
    /// Exact request-bearing data.  Summaries are display metadata and must never
    /// be used to reconstruct or validate protocol state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub protocol: Option<ProtocolFrameItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl RuntimeFrame {
    pub(crate) fn new(
        kind: RuntimeFrameKind,
        visibility: FrameVisibility,
        provenance: RuntimeFrameProvenance,
        seed: RuntimeFrameIdSeed<'_>,
    ) -> Self {
        Self {
            id: RuntimeFrameId::from_seed(&seed),
            kind,
            visibility,
            provenance,
            protocol: None,
            summary: None,
        }
    }

    pub(crate) fn with_summary(mut self, summary: impl Into<String>) -> Self {
        self.summary = Some(summary.into());
        self
    }

    pub(crate) fn with_protocol(mut self, protocol: ProtocolFrameItem) -> Self {
        self.protocol = Some(protocol);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActiveContextMetadata {
    pub branch_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_branch_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_node_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_detail_block_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_block_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pinned_block_ids: Vec<String>,
}

impl ActiveContextMetadata {
    pub(crate) fn new(branch_id: impl Into<String>) -> Self {
        Self {
            branch_id: branch_id.into(),
            parent_branch_id: None,
            active_node_id: None,
            open_detail_block_id: None,
            visible_block_ids: Vec::new(),
            pinned_block_ids: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CompactionState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retired_source_spans: Vec<SourceSpan>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub compacted_frame_ids: Vec<RuntimeFrameId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub protected_frame_ids: Vec<RuntimeFrameId>,
    /// Protections requested independently of the live protocol turn.  Keeping
    /// these separate lets turn protection be recomputed as turns complete.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub explicit_protected_frame_ids: Vec<RuntimeFrameId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turn_protected_frame_ids: Vec<RuntimeFrameId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptContributorKind {
    SystemPrelude,
    DeveloperPrelude,
    SkillMaterial,
    RuntimeContext,
    ContextMaterial,
    ContextIndex,
    TranscriptFrame,
    CurrentTurn,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PromptContributorPlaceholder {
    pub contributor_id: String,
    pub kind: PromptContributorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub provenance: RuntimeFrameProvenance,
    /// Whether this contributor independently retains its raw transcript
    /// sources. Omitted in legacy snapshots and transcripts means `true`.
    #[serde(default = "retains_raw_sources")]
    pub retains_raw_sources: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frame_ids: Vec<RuntimeFrameId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuntimeChildSession {
    pub parent_run_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub status: String,
    pub summary: String,
    pub timestamp_ms: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuntimeSnapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub leaf_sequence: Option<u64>,
    /// Durable identity of the checkout which established this cursor.  Older
    /// transcripts predate checkout identity and therefore belong to revision 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub context_scope_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_turn_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_segment_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub frames: Vec<RuntimeFrame>,
    pub context_tree: ContextTreeState,
    pub context_view: ContextViewProjection,
    #[serde(default)]
    pub history_archive: HistoryArchive,
    pub active_context: ActiveContextMetadata,
    pub compaction: CompactionState,
    #[serde(default, skip_serializing_if = "WorkflowState::is_empty")]
    pub workflow: WorkflowState,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub prompt_contributors: Vec<PromptContributorPlaceholder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub child_sessions: Vec<RuntimeChildSession>,
}

impl RuntimeSnapshot {
    pub(crate) fn new(branch_id: impl Into<String>) -> Self {
        Self {
            session_id: None,
            latest_model: None,
            leaf_sequence: None,
            context_scope_revision: 0,
            current_turn_id: None,
            current_segment_id: None,
            frames: Vec::new(),
            context_tree: ContextTreeState::with_default_root(),
            context_view: ContextViewProjection::default(),
            history_archive: HistoryArchive::default(),
            active_context: ActiveContextMetadata::new(branch_id),
            compaction: CompactionState {
                retired_source_spans: Vec::new(),
                compacted_frame_ids: Vec::new(),
                protected_frame_ids: Vec::new(),
                explicit_protected_frame_ids: Vec::new(),
                turn_protected_frame_ids: Vec::new(),
            },
            workflow: WorkflowState::default(),
            prompt_contributors: Vec::new(),
            child_sessions: Vec::new(),
        }
    }

    pub(crate) fn with_session_id(mut self, session_id: impl Into<String>) -> Self {
        self.session_id = Some(session_id.into());
        self
    }

    pub(crate) fn with_latest_model(mut self, latest_model: impl Into<String>) -> Self {
        self.latest_model = Some(latest_model.into());
        self
    }

    pub(crate) fn with_leaf_sequence(mut self, leaf_sequence: u64) -> Self {
        self.leaf_sequence = Some(leaf_sequence);
        self
    }

    pub(crate) fn with_context_scope_revision(mut self, revision: u64) -> Self {
        self.context_scope_revision = revision;
        self
    }

    pub(crate) fn with_current_turn_id(mut self, current_turn_id: u64) -> Self {
        self.current_turn_id = Some(current_turn_id);
        self
    }

    pub(crate) fn with_current_segment_id(mut self, current_segment_id: u64) -> Self {
        self.current_segment_id = Some(current_segment_id);
        self
    }

    pub(crate) fn push_frame(&mut self, frame: RuntimeFrame) {
        self.frames.push(frame);
    }

    pub(crate) fn set_context_tree(&mut self, context_tree: ContextTreeState) {
        self.context_tree = context_tree;
    }

    pub(crate) fn set_context_view(&mut self, context_view: ContextViewProjection) {
        self.context_view = context_view;
    }

    pub(crate) fn push_prompt_contributor(
        &mut self,
        prompt_contributor: PromptContributorPlaceholder,
    ) {
        self.prompt_contributors.push(prompt_contributor);
    }

    pub(crate) fn push_child_session(&mut self, child_session: RuntimeChildSession) {
        self.child_sessions.push(child_session);
    }

    pub(crate) fn set_turn_protected_frame_ids(&mut self, frame_ids: Vec<RuntimeFrameId>) {
        self.compaction.turn_protected_frame_ids = frame_ids;
        self.recompute_protected_frame_ids();
    }

    pub(crate) fn recompute_protected_frame_ids(&mut self) {
        // Hard protect only. Soft-retaining contributors may still influence
        // prompt assembly, but they must not freeze protocol history via this set.
        let mut protected = self.compaction.explicit_protected_frame_ids.clone();
        protected.extend(self.compaction.turn_protected_frame_ids.iter().copied());
        protected.sort();
        protected.dedup();
        self.compaction.protected_frame_ids = protected;
    }

    /// Returns all source material retained by prompt contributors. Frame
    /// references are authoritative even when the contributor itself has no
    /// span or the referenced frame is folded or retired.
    #[cfg(test)]
    pub(crate) fn prompt_contributor_source_spans(&self) -> Result<Vec<SourceSpan>> {
        let frames = self
            .frames
            .iter()
            .map(|frame| (frame.id, frame))
            .collect::<std::collections::BTreeMap<_, _>>();
        let mut spans = Vec::new();
        for contributor in &self.prompt_contributors {
            if !contributor.retains_raw_sources {
                continue;
            }
            if let Some(span) = contributor.provenance.source_span {
                spans.push(span);
            }
            for frame_id in &contributor.frame_ids {
                let frame = frames.get(frame_id).ok_or_else(|| {
                    anyhow::anyhow!(
                        "prompt contributor '{}' references unknown runtime frame {}",
                        contributor.contributor_id,
                        frame_id.as_u64()
                    )
                })?;
                if let Some(span) = frame.provenance.source_span {
                    spans.push(span);
                }
            }
        }
        Ok(spans)
    }

    /// Ordered active protocol authority. Metadata may appear anywhere in
    /// `frames`; callers must use this projection rather than storage indexes.
    pub(crate) fn active_protocol_frames(&self) -> Vec<ProtocolFrame> {
        self.frames
            .iter()
            .filter(|frame| frame.visibility == FrameVisibility::Active)
            .filter_map(|frame| {
                frame.protocol.clone().map(|item| ProtocolFrame {
                    runtime_frame_id: Some(frame.id),
                    source_provenance: Some(frame.provenance.clone()),
                    history_index: 0,
                    item,
                })
            })
            .enumerate()
            .map(|(history_index, mut frame)| {
                frame.history_index = history_index;
                frame
            })
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn active_history_items(&self) -> Vec<HistoryItem> {
        self.active_protocol_frames()
            .iter()
            .map(ProtocolFrame::to_history_item)
            .collect()
    }

    /// Live frame id set used for reference integrity.
    pub(crate) fn live_frame_ids(&self) -> std::collections::BTreeSet<RuntimeFrameId> {
        self.frames.iter().map(|frame| frame.id).collect()
    }

    /// Structural corruption that heal cannot invent away (duplicate identities).
    pub(crate) fn validate_structure(&self) -> Result<()> {
        let ids = self.live_frame_ids();
        ensure!(
            ids.len() == self.frames.len(),
            "runtime snapshot contains duplicate frame id"
        );
        let contributor_ids = self
            .prompt_contributors
            .iter()
            .map(|contributor| &contributor.contributor_id)
            .collect::<std::collections::BTreeSet<_>>();
        ensure!(
            contributor_ids.len() == self.prompt_contributors.len(),
            "runtime snapshot contains duplicate prompt contributor id"
        );
        Ok(())
    }

    /// Collect dangling compaction/contributor frame ids without mutating.
    pub(crate) fn dangling_reference_report(&self) -> ReferenceScrubReport {
        let live = self.live_frame_ids();
        let mut report = ReferenceScrubReport::default();
        let mut note = |bucket: &str, id: RuntimeFrameId| {
            report.entries.push(ReferenceScrubEntry {
                bucket: bucket.to_string(),
                frame_id: id,
            });
        };
        for id in &self.compaction.protected_frame_ids {
            if !live.contains(id) {
                note("compaction.protected_frame_ids", *id);
            }
        }
        for id in &self.compaction.explicit_protected_frame_ids {
            if !live.contains(id) {
                note("compaction.explicit_protected_frame_ids", *id);
            }
        }
        for id in &self.compaction.turn_protected_frame_ids {
            if !live.contains(id) {
                note("compaction.turn_protected_frame_ids", *id);
            }
        }
        for id in &self.compaction.compacted_frame_ids {
            if !live.contains(id) {
                note("compaction.compacted_frame_ids", *id);
            }
        }
        for contributor in &self.prompt_contributors {
            for id in &contributor.frame_ids {
                if !live.contains(id) {
                    note(
                        &format!(
                            "prompt_contributors[{}].frame_ids",
                            contributor.contributor_id
                        ),
                        *id,
                    );
                }
            }
        }
        report
    }

    #[cfg(test)]
    pub(crate) fn scrub_dangling_references(&mut self) -> ReferenceScrubReport {
        let report = self.dangling_reference_report();
        if report.is_empty() {
            return report;
        }
        let live = self.live_frame_ids();
        self.compaction
            .protected_frame_ids
            .retain(|id| live.contains(id));
        self.compaction
            .explicit_protected_frame_ids
            .retain(|id| live.contains(id));
        self.compaction
            .turn_protected_frame_ids
            .retain(|id| live.contains(id));
        self.compaction
            .compacted_frame_ids
            .retain(|id| live.contains(id));
        for contributor in &mut self.prompt_contributors {
            contributor.frame_ids.retain(|id| live.contains(id));
        }
        report
    }

    #[cfg(test)]
    pub(crate) fn heal_references(&mut self) -> Result<ReferenceScrubReport> {
        let report = self.scrub_dangling_references();
        if !report.is_empty() {
            warn!(
                dangling_count = report.entries.len(),
                entries = ?report.entries,
                "removed dangling runtime snapshot frame references"
            );
        }
        self.validate_structure()?;
        Ok(report)
    }

    /// Replace the frame list and scrub any stale compaction/contributor refs.
    #[cfg(test)]
    pub(crate) fn replace_frames(&mut self, frames: Vec<RuntimeFrame>) {
        self.frames = frames;
        let _ = self.scrub_dangling_references();
    }

    pub(crate) fn validate_references(&self) -> Result<()> {
        self.validate_structure()?;
        let dangling = self.dangling_reference_report();
        if !dangling.is_empty() {
            warn!(
                dangling_count = dangling.entries.len(),
                entries = ?dangling.entries,
                "runtime snapshot has dangling frame references"
            );
        }
        Ok(())
    }
}

/// One removed/observed dangling frame id binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ReferenceScrubEntry {
    pub bucket: String,
    pub frame_id: RuntimeFrameId,
}

/// Report of dangling frame-id bindings scrubbed or observed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ReferenceScrubReport {
    pub entries: Vec<ReferenceScrubEntry>,
}

impl ReferenceScrubReport {
    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// The sole context payload accepted by the TUI.  It deliberately shares the
/// projection rather than copying output bodies into an event-specific model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RuntimeActiveContext {
    pub session_id: String,
    pub leaf_sequence: u64,
    pub context_scope_revision: u64,
    pub active_context: ActiveContextMetadata,
    pub context_tree: ContextTreeState,
    pub context_view: ContextViewProjection,
}

impl TryFrom<&RuntimeSnapshot> for RuntimeActiveContext {
    type Error = anyhow::Error;

    fn try_from(snapshot: &RuntimeSnapshot) -> Result<Self> {
        let session_id = snapshot
            .session_id
            .clone()
            .ok_or_else(|| anyhow::anyhow!("runtime context is missing session_id"))?;
        let leaf_sequence = snapshot
            .leaf_sequence
            .ok_or_else(|| anyhow::anyhow!("runtime context is missing leaf_sequence"))?;
        let active_node = snapshot
            .active_context
            .active_node_id
            .as_ref()
            .map(|id| {
                ContextNodeId::new(id.clone())
                    .map_err(|_| anyhow::anyhow!("invalid active node id '{id}'"))
            })
            .transpose()?;
        ensure!(
            active_node.as_ref() == snapshot.context_tree.active_node_id(),
            "runtime active node does not match context tree"
        );
        ensure!(
            snapshot.active_context.open_detail_block_id
                == snapshot.context_view.provider_open_detail_block_id(),
            "runtime open detail does not match provider context view"
        );
        ensure!(
            snapshot.active_context.visible_block_ids
                == snapshot.context_view.provider_visible_block_ids(),
            "runtime visible blocks do not match provider context view"
        );
        ensure!(
            snapshot.active_context.pinned_block_ids
                == snapshot.context_view.provider_pinned_block_ids(),
            "runtime pinned blocks do not match provider context view"
        );
        Ok(Self {
            session_id,
            leaf_sequence,
            context_scope_revision: snapshot.context_scope_revision,
            active_context: snapshot.active_context.clone(),
            context_tree: snapshot.context_tree.clone(),
            context_view: snapshot.context_view.clone(),
        })
    }
}

fn stable_fnv1a_64(input: &str) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x00000100000001b3;

    let mut hash = OFFSET_BASIS;
    for byte in input.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

#[cfg(test)]
pub(crate) fn group_16_runtime_snapshot() -> RuntimeSnapshot {
    use crate::projection::context_view::{
        ContextBlock, ContextBlockId, ContextBlockKind, ContextBlockSource, ContextViewOperation,
        ContextViewState, SummaryArtifact,
    };
    use crate::projection::protocol_frames::ProtocolFrameItem;
    use crate::projection::protocol_frames::ProtocolToolCall as HistoryToolCall;
    use crate::projection::runtime_context::{
        FrameVisibility, RuntimeFrame, RuntimeFrameIdSeed, RuntimeFrameKind,
        RuntimeFrameProvenance, RuntimeSource,
    };
    use crate::projection::user_content::UserMessageContent;
    use std::collections::BTreeMap;

    fn block(id: &str, title: &str, detail: &str, sequence: u64) -> ContextBlock {
        ContextBlock {
            block_id: ContextBlockId::new(id).expect("valid fixture block id"),
            node_id: None,
            kind: ContextBlockKind::Note,
            title: title.into(),
            detail: detail.into(),
            source: ContextBlockSource::TranscriptSpan {
                start_sequence: sequence,
                end_sequence: sequence,
            },
            source_start_sequence: Some(sequence),
            available_sequence: Some(sequence),
            protected_reasons: Vec::new(),
        }
    }

    let mut blocks = BTreeMap::new();
    for block in [
        block(
            "active-block",
            "CANONICAL ACTIVE TITLE",
            "CANONICAL ACTIVE CONTENT CURRENT-TAIL-SENTINEL",
            20,
        ),
        block(
            "pinned-block",
            "PINNED ACTIVE TITLE",
            "PINNED ACTIVE CONTENT",
            21,
        ),
        block("archived-block", "ARCHIVED TITLE", "ARCHIVED CONTENT", 22),
        block("removed-block", "REMOVED TITLE", "REMOVED SENTINEL", 23),
        block(
            "retired-raw-block",
            "RETIRED RAW TITLE",
            "RETIRED-RAW-SENTINEL",
            10,
        ),
    ] {
        blocks.insert(block.block_id.clone(), block);
    }
    let id = |id| ContextBlockId::new(id).expect("fixture block id");
    let operations = vec![
        ContextViewOperation::Pin {
            block_id: id("pinned-block"),
        },
        ContextViewOperation::Archive {
            block_id: id("archived-block"),
        },
        ContextViewOperation::RemoveFromView {
            block_id: id("removed-block"),
        },
        ContextViewOperation::OpenDetail {
            block_id: id("active-block"),
        },
    ];
    let view_state =
        ContextViewState::replay(&blocks, &operations).expect("fixture view operations");
    let mut view = ContextViewProjection {
        blocks,
        view_state,
        summary_artifacts: vec![SummaryArtifact {
            artifact_id: "current-tail-summary".into(),
            node_id: "root".into(),
            artifact_kind: "summary".into(),
            version: 1,
            summary: "CURRENT-TAIL-SENTINEL".into(),
            source_node_id: None,
            source_block_id: Some("active-block".into()),
            source_start_sequence: Some(20),
            source_end_sequence: Some(20),
            created_sequence: 30,
        }],
        compacted_block_ids: Default::default(),
    };
    view.apply_retired_spans(&[SourceSpan::new(10, 11).expect("fixture retired span")]);

    let mut snapshot = RuntimeSnapshot::new("group-16")
        .with_session_id("group-16-session")
        .with_leaf_sequence(30);
    snapshot.set_context_view(view);
    snapshot.active_context.active_node_id = Some("root".into());
    snapshot.active_context.open_detail_block_id = Some("active-block".into());
    snapshot.active_context.visible_block_ids = snapshot.context_view.provider_visible_block_ids();
    snapshot.active_context.pinned_block_ids = snapshot.context_view.provider_pinned_block_ids();
    for (ordinal, kind, visibility, span, item) in [
        (
            0,
            RuntimeFrameKind::User,
            FrameVisibility::Retired,
            Some(SourceSpan::new(10, 10).expect("fixture span")),
            ProtocolFrameItem::UserMessage {
                content: UserMessageContent::from("RETIRED-RAW-SENTINEL"),
            },
        ),
        (
            1,
            RuntimeFrameKind::Summary,
            FrameVisibility::Active,
            Some(SourceSpan::new(30, 30).expect("fixture span")),
            ProtocolFrameItem::ContextSummary {
                text: "CURRENT-TAIL-SENTINEL".into(),
            },
        ),
        (
            2,
            RuntimeFrameKind::ToolCall,
            FrameVisibility::Active,
            Some(SourceSpan::new(24, 24).expect("fixture span")),
            ProtocolFrameItem::AssistantTurn {
                parts: vec![crate::projection::protocol_frames::AssistantPart::ToolCall(
                    HistoryToolCall {
                        call_id: "current-call".into(),
                        name: "shell__exec".into(),
                        arguments_json: "{}".into(),
                    },
                )],
            },
        ),
        (
            3,
            RuntimeFrameKind::ToolOutput,
            FrameVisibility::Active,
            Some(SourceSpan::new(24, 24).expect("fixture span")),
            ProtocolFrameItem::ToolOutput {
                call_id: "current-call".into(),
                output_json:
                    r#"{"status":0,"body":"SURVIVING-PROTOCOL-SENTINEL ACTIVE-FOLDED-SENTINEL"}"#
                        .into(),
                attachments: Vec::new(),
            },
        ),
        (
            4,
            RuntimeFrameKind::User,
            FrameVisibility::Active,
            Some(SourceSpan::new(25, 25).expect("fixture span")),
            ProtocolFrameItem::UserMessage {
                content: UserMessageContent::from("SURVIVING USER SENTINEL"),
            },
        ),
    ] {
        snapshot.push_frame(
            RuntimeFrame::new(
                kind,
                visibility,
                RuntimeFrameProvenance::new(RuntimeSource::Transcript)
                    .with_span(span.expect("span")),
                RuntimeFrameIdSeed {
                    frame_kind: kind,
                    source: RuntimeSource::Transcript,
                    ordinal,
                    stable_key: "group-16",
                    source_span: span,
                },
            )
            .with_protocol(item),
        );
    }
    snapshot
}

pub(crate) fn runtime_frame_from_protocol_frame(
    frame: &crate::projection::protocol_frames::ProtocolFrame,
    ordinal: u32,
    redaction_enabled: bool,
) -> RuntimeFrame {
    let (kind, stable_key, summary) = match &frame.item {
        crate::projection::protocol_frames::ProtocolFrameItem::ContextSummary { text } => (
            RuntimeFrameKind::Summary,
            format!("context-summary:{}", frame.history_index),
            Some(text.clone()),
        ),
        crate::projection::protocol_frames::ProtocolFrameItem::UserMessage { content } => (
            RuntimeFrameKind::User,
            format!("user:{}", frame.history_index),
            Some(content.prompt_plan_text()),
        ),
        crate::projection::protocol_frames::ProtocolFrameItem::UserShell { text } => (
            RuntimeFrameKind::User,
            format!("user-shell:{}", frame.history_index),
            Some(text.clone()),
        ),
        crate::projection::protocol_frames::ProtocolFrameItem::InternalContinuation { text } => (
            RuntimeFrameKind::Metadata,
            format!("internal-continuation:{}", frame.history_index),
            Some(text.clone()),
        ),
        item @ crate::projection::protocol_frames::ProtocolFrameItem::AssistantTurn { parts } => {
            let calls = crate::projection::protocol_frames::assistant_parts_calls(parts)
                .collect::<Vec<_>>();
            (
                if calls.is_empty() {
                    RuntimeFrameKind::Assistant
                } else {
                    RuntimeFrameKind::ToolCall
                },
                format!(
                    "assistant:{}:{}",
                    frame.history_index,
                    calls
                        .iter()
                        .map(|call| call.call_id.as_str())
                        .collect::<Vec<_>>()
                        .join("|")
                ),
                Some(item.assistant_text().unwrap_or_else(|| {
                    calls
                        .iter()
                        .map(|call| format!("{}({})", call.name, call.call_id))
                        .collect::<Vec<_>>()
                        .join(", ")
                })),
            )
        }
        crate::projection::protocol_frames::ProtocolFrameItem::ToolOutput {
            call_id,
            output_json,
            ..
        } => (
            RuntimeFrameKind::ToolOutput,
            format!("tool-output:{}", call_id),
            Some(output_json.clone()),
        ),
    };
    // Prefer producer provenance. Compatibility frames without provenance get a
    // synthetic transcript span so compaction can still retire them safely.
    // ContextSummary anchors remain spannable-optional (they are not retired).
    let provenance = frame.source_provenance.clone().unwrap_or_else(|| {
        protocol_item_default_provenance(&frame.item, ordinal as u64 + 1, redaction_enabled)
    });
    let source = provenance.source;
    let source_span = provenance.source_span;
    let mut runtime_frame = RuntimeFrame::new(
        kind,
        FrameVisibility::Active,
        provenance,
        RuntimeFrameIdSeed {
            frame_kind: kind,
            source,
            ordinal,
            stable_key: &stable_key,
            source_span,
        },
    );
    runtime_frame.summary = summary;
    runtime_frame.protocol = Some(frame.item.clone());
    runtime_frame
}

pub(crate) fn protocol_item_default_provenance(
    item: &crate::projection::protocol_frames::ProtocolFrameItem,
    sequence: u64,
    redaction_eligible: bool,
) -> RuntimeFrameProvenance {
    match item {
        crate::projection::protocol_frames::ProtocolFrameItem::ContextSummary { .. } => {
            RuntimeFrameProvenance::new(RuntimeSource::SummaryArtifact)
                .with_redaction_eligible(redaction_eligible)
        }
        _ => RuntimeFrameProvenance::new(RuntimeSource::Transcript)
            .with_span(
                SourceSpan::new(sequence.max(1), sequence.max(1)).expect("singleton source span"),
            )
            .with_redaction_eligible(redaction_eligible),
    }
}

/// Close the compaction invariant for live snapshots: every active protocol
/// frame that can participate in retirement must have a source span.
///
/// Synthetic spans are only assigned when producers left `None`. They never
/// overwrite an existing transcript coordinate. ContextSummary anchors may remain
/// spannable-optional because they are selection base markers, not retired bodies.
pub(crate) fn ensure_active_protocol_source_spans(snapshot: &mut RuntimeSnapshot) {
    let mut high = snapshot
        .frames
        .iter()
        .filter_map(|frame| frame.provenance.source_span.map(|span| span.end_sequence))
        .chain(snapshot.leaf_sequence)
        .max()
        .unwrap_or(0);
    for frame in &mut snapshot.frames {
        if frame.visibility != FrameVisibility::Active || frame.protocol.is_none() {
            continue;
        }
        if matches!(
            frame.protocol,
            Some(crate::projection::protocol_frames::ProtocolFrameItem::ContextSummary { .. })
        ) {
            continue;
        }
        if frame.provenance.source_span.is_some() {
            continue;
        }
        high = high.saturating_add(1);
        let span = SourceSpan::new(high, high).expect("singleton source span");
        if frame.provenance.source == RuntimeSource::Derived {
            frame.provenance.source = RuntimeSource::Transcript;
        }
        frame.provenance.source_span = Some(span);
    }
    if snapshot
        .leaf_sequence
        .map(|leaf| leaf < high)
        .unwrap_or(true)
    {
        snapshot.leaf_sequence = Some(high);
    }
}

// Rebuild helpers treat history as the sole protocol authority for the open
// session; RuntimeSnapshot mirrors the active session state.

/// Copy non-protocol runtime surfaces from `source` onto `target` without
/// touching active protocol payloads. Used when rebuilding protocol shells.
#[cfg(test)]
pub(crate) fn merge_non_protocol_runtime_metadata(
    target: &mut RuntimeSnapshot,
    source: &RuntimeSnapshot,
) {
    target.child_sessions = source.child_sessions.clone();
    target.prompt_contributors = source.prompt_contributors.clone();
    target.context_view = source.context_view.clone();
    target.context_tree = source.context_tree.clone();
    target.active_context = source.active_context.clone();
    target.workflow = source.workflow.clone();
    target.compaction.compacted_frame_ids = source.compaction.compacted_frame_ids.clone();
    target.compaction.retired_source_spans = source.compaction.retired_source_spans.clone();
    // Keep any non-protocol frames (no protocol payload) that the rebuild dropped.
    let target_ids = target
        .frames
        .iter()
        .map(|frame| frame.id)
        .collect::<std::collections::HashSet<_>>();
    target.frames.extend(
        source
            .frames
            .iter()
            .filter(|frame| frame.protocol.is_none() && !target_ids.contains(&frame.id))
            .cloned(),
    );
    target.recompute_protected_frame_ids();
}

#[cfg(test)]
pub(crate) fn rebind_active_protocol_from_history(
    snapshot: &mut RuntimeSnapshot,
    history: &[HistoryItem],
) -> Result<()> {
    let active_ids = snapshot
        .frames
        .iter()
        .filter(|frame| {
            frame.visibility == crate::projection::runtime_context::FrameVisibility::Active
                && frame.protocol.is_some()
        })
        .map(|frame| frame.id)
        .collect::<Vec<_>>();
    ensure!(
        active_ids.len() == history.len(),
        "cannot rebind history onto runtime snapshot: active protocol frames {} vs history {}",
        active_ids.len(),
        history.len()
    );
    let payload_by_id = active_ids
        .into_iter()
        .zip(history.iter())
        .map(|(id, item)| {
            (
                id,
                crate::projection::protocol_frames::protocol_frame_item_from_history_item(item),
            )
        })
        .collect::<std::collections::HashMap<_, _>>();
    for frame in &mut snapshot.frames {
        if let Some(item) = payload_by_id.get(&frame.id) {
            if let crate::projection::protocol_frames::ProtocolFrameItem::ToolOutput {
                output_json,
                ..
            } = item
            {
                frame.summary = Some(output_json.clone());
            }
            frame.protocol = Some(item.clone());
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/internal/projection/runtime_context/runtime_context_tests.rs"]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryTier {
    Detailed,
    Compact,
    Anchor,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryCompartment {
    pub id: String,
    pub title: String,
    pub source_ids: Vec<String>,
    pub importance: u8,
    pub detailed: String,
    pub compact: String,
    pub anchor: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HistoryFactCategory {
    ProjectRules,
    Architecture,
    Constraints,
    ConfigValues,
    Naming,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryFact {
    pub id: String,
    pub category: HistoryFactCategory,
    pub text: String,
    pub source_ids: Vec<String>,
    #[serde(default)]
    pub supersedes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPublication {
    pub id: String,
    #[serde(default)]
    pub project_path: Option<String>,
    #[serde(default)]
    pub external_fact_ids: Vec<String>,
    pub source_ids: Vec<String>,
    pub compartments: Vec<HistoryCompartment>,
    #[serde(default)]
    pub facts: Vec<HistoryFact>,
    #[serde(default)]
    pub withdrawn_fact_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistorySelection {
    pub compartment_id: String,
    pub tier: HistoryTier,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryApplication {
    pub publication_ids: Vec<String>,
    pub baseline: Vec<HistorySelection>,
    pub delta: Vec<HistorySelection>,
    #[serde(default)]
    pub baseline_fact_ids: Vec<String>,
    #[serde(default)]
    pub delta_fact_ids: Vec<String>,
    #[serde(default)]
    pub withdrawn_fact_ids: Vec<String>,
    pub first_kept_entry_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_summary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryArchive {
    pub publications: BTreeMap<String, HistoryPublication>,
    #[serde(default)]
    pub publication_order: Vec<String>,
    pub applied_ids: BTreeSet<String>,
    #[serde(default)]
    pub withdrawn_fact_ids: BTreeSet<String>,
    pub application: Option<HistoryApplication>,
}
