use crate::projection::user_content::{UserMessageContent, UserMessagePart};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub(crate) struct RuntimeFrameId(pub(crate) u64);

impl RuntimeFrameId {
    pub(crate) fn as_u64(self) -> u64 {
        self.0
    }

    #[cfg(test)]
    pub(crate) fn from_persisted(value: u64) -> Self {
        Self(value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct SourceSpan {
    pub start_sequence: u64,
    pub end_sequence: u64,
}

impl SourceSpan {
    pub(crate) fn new(start_sequence: u64, end_sequence: u64) -> Result<Self> {
        ensure!(
            start_sequence <= end_sequence,
            "source span start_sequence must be <= end_sequence"
        );
        Ok(Self {
            start_sequence,
            end_sequence,
        })
    }

    pub(crate) fn overlaps(self, other: Self) -> bool {
        self.start_sequence <= other.end_sequence && other.start_sequence <= self.end_sequence
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RuntimeSource {
    Transcript,
    ContextView,
    ContextTree,
    SummaryArtifact,
    PromptContributor,
    SessionState,
    Derived,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct RuntimeFrameProvenance {
    pub source: RuntimeSource,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_span: Option<SourceSpan>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    #[serde(default)]
    pub redaction_eligible: bool,
}

impl RuntimeFrameProvenance {
    pub(crate) fn new(source: RuntimeSource) -> Self {
        Self {
            source,
            label: None,
            source_span: None,
            source_id: None,
            redaction_eligible: false,
        }
    }

    pub(crate) fn with_span(mut self, source_span: SourceSpan) -> Self {
        self.source_span = Some(source_span);
        self
    }

    pub(crate) fn with_source_id(mut self, source_id: impl Into<String>) -> Self {
        self.source_id = Some(source_id.into());
        self
    }

    pub(crate) fn with_redaction_eligible(mut self, eligible: bool) -> Self {
        self.redaction_eligible = eligible;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProtocolFrameKind {
    ContextSummary,
    User,
    InternalContinuation,
    UserShell,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProtocolToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments_json: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedToolCall {
    pub call_id: String,
    pub name: String,
    pub arguments: Value,
    pub status: String,
    pub producer: ReplayProducer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AssistantPart {
    HostedTool(Box<HostedToolCall>),
    MessageBoundary {
        item_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        phase: Option<String>,
    },
    Text {
        text: String,
    },
    Reasoning {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_id: Option<String>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        replay: Option<OpaqueReplayState>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        progress_update: bool,
    },
    ToolCall(ProtocolToolCall),
}

pub(crate) fn assistant_parts_text(parts: &[AssistantPart]) -> Option<String> {
    let mut text = String::new();
    let mut found = false;
    for part in parts {
        if let AssistantPart::Text { text: value } = part {
            text.push_str(value);
            found = true;
        }
    }
    found.then_some(text)
}

pub(crate) fn assistant_result_override(parts: &[AssistantPart]) -> Option<String> {
    let mut start = 0;
    let mut commentary = false;
    let mut has_progress = false;
    for (index, part) in parts.iter().enumerate() {
        match part {
            AssistantPart::MessageBoundary { phase, .. } => {
                start = index + 1;
                commentary = phase.as_deref() == Some("commentary");
            }
            AssistantPart::Reasoning {
                progress_update: true,
                ..
            } => has_progress = true,
            _ => {}
        }
    }
    if commentary {
        return Some(String::new());
    }
    if has_progress
        || parts[..start]
            .iter()
            .any(|part| matches!(part, AssistantPart::Text { .. }))
    {
        return Some(assistant_parts_text(&parts[start..]).unwrap_or_default());
    }
    None
}

pub(crate) fn assistant_parts_reasoning(parts: &[AssistantPart]) -> String {
    let mut reasoning = String::new();
    for part in parts {
        if let AssistantPart::Reasoning { text, .. } = part {
            reasoning.push_str(text);
        }
    }
    reasoning
}

pub(crate) fn assistant_parts_calls(
    parts: &[AssistantPart],
) -> impl Iterator<Item = &ProtocolToolCall> {
    parts.iter().filter_map(|part| match part {
        AssistantPart::ToolCall(call) => Some(call),
        _ => None,
    })
}

pub(crate) fn assistant_parts_from_legacy(
    text: Option<String>,
    reasoning_content: Option<String>,
    replay: Option<OpaqueReplayState>,
    calls: Vec<ProtocolToolCall>,
) -> Vec<AssistantPart> {
    let mut parts = Vec::new();
    if let Some(text) = text {
        parts.push(AssistantPart::Text { text });
    }
    if reasoning_content.is_some() || replay.is_some() {
        parts.push(AssistantPart::Reasoning {
            item_id: None,
            text: reasoning_content.unwrap_or_default(),
            replay,
            progress_update: false,
        });
    }
    parts.extend(calls.into_iter().map(AssistantPart::ToolCall));
    parts
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProtocolItem {
    ContextSummary {
        text: String,
    },
    UserMessage {
        content: UserMessageContent,
    },
    InternalContinuation {
        text: String,
    },
    AssistantTurn {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        parts: Vec<AssistantPart>,
    },
    ToolOutput {
        call_id: String,
        output_json: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<crate::projection::user_content::UserAttachment>,
    },
    UserShell {
        text: String,
    },
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum ProtocolItemRepr {
    ContextSummary {
        text: String,
    },
    UserMessage {
        content: UserMessageContent,
    },
    InternalContinuation {
        text: String,
    },
    AssistantTurn {
        #[serde(default)]
        parts: Vec<AssistantPart>,
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        reasoning_content: Option<String>,
        #[serde(default)]
        replay: Option<OpaqueReplayState>,
        #[serde(default)]
        calls: Vec<ProtocolToolCall>,
    },
    ToolOutput {
        call_id: String,
        output_json: String,
        #[serde(default, alias = "images")]
        attachments: Vec<crate::projection::user_content::UserAttachment>,
    },
    UserShell {
        text: String,
    },
}

impl From<ProtocolItemRepr> for ProtocolItem {
    fn from(repr: ProtocolItemRepr) -> Self {
        match repr {
            ProtocolItemRepr::ContextSummary { text } => Self::ContextSummary { text },
            ProtocolItemRepr::UserMessage { content } => Self::UserMessage { content },
            ProtocolItemRepr::InternalContinuation { text } => Self::InternalContinuation { text },
            ProtocolItemRepr::AssistantTurn {
                parts,
                text,
                reasoning_content,
                replay,
                calls,
            } => Self::AssistantTurn {
                parts: if parts.is_empty() {
                    assistant_parts_from_legacy(text, reasoning_content, replay, calls)
                } else {
                    parts
                },
            },
            ProtocolItemRepr::ToolOutput {
                call_id,
                output_json,
                attachments,
            } => Self::ToolOutput {
                call_id,
                output_json,
                attachments,
            },
            ProtocolItemRepr::UserShell { text } => Self::UserShell { text },
        }
    }
}

impl<'de> Deserialize<'de> for ProtocolItem {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        ProtocolItemRepr::deserialize(deserializer).map(Self::from)
    }
}

pub(crate) fn protocol_frame_item_from_history_item(item: &ProtocolItem) -> ProtocolFrameItem {
    item.clone()
}

impl ProtocolItem {
    pub fn context_summary(text: impl Into<String>) -> Self {
        Self::ContextSummary { text: text.into() }
    }

    #[cfg(test)]
    pub fn user(text: impl Into<String>) -> Self {
        Self::UserMessage {
            content: UserMessageContent::new(text, Vec::new()),
        }
    }

    pub fn user_content(content: UserMessageContent) -> Self {
        Self::UserMessage { content }
    }

    pub fn internal_continuation(text: impl Into<String>) -> Self {
        Self::InternalContinuation { text: text.into() }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::AssistantTurn {
            parts: vec![AssistantPart::Text { text: text.into() }],
        }
    }

    pub(crate) fn assistant_parts(&self) -> &[AssistantPart] {
        match self {
            Self::AssistantTurn { parts } => parts,
            _ => &[],
        }
    }

    pub(crate) fn assistant_text(&self) -> Option<String> {
        assistant_parts_text(self.assistant_parts())
    }

    pub(crate) fn assistant_reasoning(&self) -> String {
        assistant_parts_reasoning(self.assistant_parts())
    }

    pub(crate) fn assistant_calls(&self) -> impl Iterator<Item = &ProtocolToolCall> {
        assistant_parts_calls(self.assistant_parts())
    }

    pub(crate) fn assistant_has_calls(&self) -> bool {
        self.assistant_calls().next().is_some()
    }
}

pub(crate) type ProtocolFrameItem = ProtocolItem;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProtocolFrame {
    /// The durable runtime identity when this frame was projected from a snapshot.
    /// Compatibility history projections deliberately leave this unset.
    pub runtime_frame_id: Option<RuntimeFrameId>,
    /// Provenance is retained for runtime material that is rendered without being
    /// part of the transcript protocol authority.
    pub source_provenance: Option<RuntimeFrameProvenance>,
    pub history_index: usize,
    pub item: ProtocolFrameItem,
}

impl ProtocolFrame {
    pub(crate) fn derived(item: ProtocolFrameItem) -> Self {
        Self {
            runtime_frame_id: None,
            source_provenance: None,
            history_index: usize::MAX,
            item,
        }
    }

    pub(crate) fn from_history_item(history_index: usize, item: &ProtocolItem) -> Self {
        Self {
            runtime_frame_id: None,
            source_provenance: None,
            history_index,
            item: item.clone(),
        }
    }

    pub(crate) fn kind(&self) -> ProtocolFrameKind {
        match &self.item {
            ProtocolFrameItem::ContextSummary { .. } => ProtocolFrameKind::ContextSummary,
            ProtocolFrameItem::UserMessage { .. } => ProtocolFrameKind::User,
            ProtocolFrameItem::InternalContinuation { .. } => {
                ProtocolFrameKind::InternalContinuation
            }
            ProtocolFrameItem::UserShell { .. } => ProtocolFrameKind::UserShell,
            ProtocolFrameItem::AssistantTurn { .. } => ProtocolFrameKind::Assistant,
            ProtocolFrameItem::ToolOutput { .. } => ProtocolFrameKind::Tool,
        }
    }

    pub(crate) fn stable_prompt_key(&self) -> String {
        match &self.item {
            ProtocolFrameItem::ContextSummary { text } => {
                format!("context_summary:{}:{}", self.history_index, text)
            }
            ProtocolFrameItem::UserMessage { content } => {
                format!("user:{}:{}", self.history_index, content.prompt_plan_text())
            }
            ProtocolFrameItem::InternalContinuation { text } => {
                format!("internal_continuation:{}:{}", self.history_index, text)
            }
            ProtocolFrameItem::UserShell { text } => {
                format!("user_shell:{}:{}", self.history_index, text)
            }
            ProtocolFrameItem::AssistantTurn { parts } => format!(
                "assistant_turn:{}:{}",
                self.history_index,
                serde_json::to_string(parts).unwrap_or_default()
            ),
            ProtocolFrameItem::ToolOutput {
                call_id,
                output_json,
                attachments,
            } => format!(
                "tool_output:{}:{}:{}:{}",
                self.history_index,
                call_id,
                output_json,
                attachments
                    .iter()
                    .map(crate::projection::user_content::UserAttachment::prompt_plan_placeholder)
                    .collect::<Vec<_>>()
                    .join("|")
            ),
        }
    }

    pub(crate) fn prompt_source_label(&self) -> &'static str {
        match self.kind() {
            ProtocolFrameKind::ContextSummary => "context_summary",
            ProtocolFrameKind::User => "user",
            ProtocolFrameKind::InternalContinuation => "internal_continuation",
            ProtocolFrameKind::UserShell => "user_shell",
            ProtocolFrameKind::Assistant => "assistant",
            ProtocolFrameKind::Tool => "tool",
        }
    }

    pub(crate) fn to_history_item(&self) -> ProtocolItem {
        self.item.clone()
    }
}

pub(crate) fn history_items_to_frames(history: &[ProtocolItem]) -> Vec<ProtocolFrame> {
    history
        .iter()
        .enumerate()
        .map(|(index, item)| ProtocolFrame::from_history_item(index, item))
        .collect()
}

pub(crate) fn history_items_from_frames(frames: &[ProtocolFrame]) -> Vec<ProtocolItem> {
    frames.iter().map(ProtocolFrame::to_history_item).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ToolCallGroupStatus {
    Complete,
    Incomplete,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct ToolCallGroupProtection {
    pub current_turn: bool,
    pub incomplete: bool,
}

impl ToolCallGroupProtection {
    #[cfg(test)]
    pub(crate) fn is_protected(self) -> bool {
        self.current_turn || self.incomplete
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ToolCallGroup {
    pub assistant_index: usize,
    pub tool_output_indexes: Vec<usize>,
    pub call_ids: Vec<String>,
    pub status: ToolCallGroupStatus,
    pub protection: ToolCallGroupProtection,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProtocolTranscript {
    pub frames: Vec<ProtocolFrame>,
    pub tool_call_groups: Vec<ToolCallGroup>,
}

/// Incremental protocol validation state for the live append path. The durable
/// snapshot remains the authority; this cache is rebuilt for restore/compaction
/// and only avoids replaying the whole protocol stream for ordinary appends.
static NEXT_APPEND_LINEAGE: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProtocolAppendState {
    initialized: bool,
    frontier_token: u64,
    generation: u64,
    frame_ids: Vec<RuntimeFrameId>,
    completed_groups: Vec<IncrementalToolCallGroup>,
    historical_incomplete_groups: Vec<IncrementalToolCallGroup>,
    tail_open_group: Option<IncrementalToolCallGroup>,
    next_group_order: usize,
    current_turn_start_index: Option<usize>,
    protected_frame_ids: Vec<RuntimeFrameId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct IncrementalToolCallGroup {
    assistant_index: usize,
    call_ids: Vec<String>,
    pending_call_ids: BTreeSet<String>,
    tool_output_indexes: Vec<usize>,
    frame_ids: Vec<RuntimeFrameId>,
    order: usize,
}

impl ProtocolAppendState {
    pub(crate) fn empty() -> Self {
        Self {
            initialized: false,
            frontier_token: 0,
            generation: 0,
            frame_ids: Vec::new(),
            completed_groups: Vec::new(),
            historical_incomplete_groups: Vec::new(),
            tail_open_group: None,
            next_group_order: 0,
            current_turn_start_index: None,
            protected_frame_ids: Vec::new(),
        }
    }

    pub(crate) fn from_frames(
        frames: &[ProtocolFrame],
        current_turn_start_index: Option<usize>,
    ) -> Result<Self> {
        let mut state = Self::empty();
        state.initialized = true;
        state.frontier_token = NEXT_APPEND_LINEAGE.fetch_add(1, Ordering::Relaxed);
        state.current_turn_start_index = current_turn_start_index;
        for frame in frames {
            let frame_id = frame.runtime_frame_id.ok_or_else(|| {
                anyhow::anyhow!("incremental protocol state requires runtime frame identity")
            })?;
            state.append_internal(
                frame.history_index,
                frame_id,
                &frame.item,
                current_turn_start_index,
                false,
            )?;
        }
        state.recompute_protected_frame_ids();
        Ok(state)
    }

    pub(crate) fn is_initialized(&self) -> bool {
        self.initialized
    }

    pub(crate) fn frame_count(&self) -> usize {
        self.frame_ids.len()
    }

    pub(crate) fn frontier_token(&self) -> u64 {
        self.frontier_token
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn last_frame_id(&self) -> Option<RuntimeFrameId> {
        self.frame_ids.last().copied()
    }

    pub(crate) fn appended_frame_ids(
        &self,
        token: u64,
        generation: u64,
        frame_count: usize,
    ) -> Option<&[RuntimeFrameId]> {
        (self.initialized
            && self.frontier_token == token
            && self.generation >= generation
            && self.frame_ids.len() >= frame_count)
            .then(|| &self.frame_ids[frame_count..])
    }

    pub(crate) fn protected_frame_ids(&self) -> &[RuntimeFrameId] {
        &self.protected_frame_ids
    }

    pub(crate) fn has_incomplete_tool_call_groups(&self) -> bool {
        !self.historical_incomplete_groups.is_empty() || self.tail_open_group.is_some()
    }

    #[cfg(test)]
    pub(crate) fn has_historical_incomplete_tool_call_groups(&self) -> bool {
        !self.historical_incomplete_groups.is_empty()
    }

    pub(crate) fn incomplete_tool_call_ids(&self) -> BTreeSet<String> {
        self.tail_open_group
            .iter()
            .flat_map(|group| group.pending_call_ids.iter().cloned())
            .collect()
    }

    pub(crate) fn append(
        &mut self,
        history_index: usize,
        frame_id: RuntimeFrameId,
        item: &ProtocolFrameItem,
        current_turn_start_index: Option<usize>,
    ) -> Result<()> {
        self.append_internal(
            history_index,
            frame_id,
            item,
            current_turn_start_index,
            true,
        )
    }

    fn append_internal(
        &mut self,
        history_index: usize,
        frame_id: RuntimeFrameId,
        item: &ProtocolFrameItem,
        current_turn_start_index: Option<usize>,
        enforce_incomplete_group_boundary: bool,
    ) -> Result<()> {
        if enforce_incomplete_group_boundary {
            match item {
                ProtocolFrameItem::ToolOutput { call_id, .. } => {
                    let Some(group) = self.tail_open_group.as_ref() else {
                        bail!(
                            "orphan tool output at history index {} for call_id '{}'",
                            history_index,
                            call_id
                        );
                    };
                    ensure!(
                        group.pending_call_ids.contains(call_id),
                        "orphan tool output at history index {} for call_id '{}'",
                        history_index,
                        call_id
                    );
                }
                _ if self.has_incomplete_tool_call_groups() => {
                    bail!(
                        "cannot append {:?} while assistant tool call group is incomplete",
                        item
                    );
                }
                _ => {}
            }
        }

        let assistant_calls = match item {
            ProtocolFrameItem::AssistantTurn { parts } => {
                assistant_parts_calls(parts).collect::<Vec<_>>()
            }
            _ => Vec::new(),
        };
        match item {
            ProtocolFrameItem::AssistantTurn { .. } if !assistant_calls.is_empty() => {
                ensure_unique_call_ids(history_index, assistant_calls.iter().copied())?;
            }
            ProtocolFrameItem::ToolOutput { call_id, .. } => {
                ensure!(
                    self.tail_open_group
                        .as_ref()
                        .is_some_and(|group| group.pending_call_ids.contains(call_id)),
                    "orphan tool output at history index {} for call_id '{}'",
                    history_index,
                    call_id
                );
            }
            _ => {}
        }

        self.initialized = true;
        if self.current_turn_start_index != current_turn_start_index {
            self.current_turn_start_index = current_turn_start_index;
            self.generation = self.generation.saturating_add(1);
            self.recompute_protected_frame_ids();
        }

        match item {
            ProtocolFrameItem::AssistantTurn { .. } if !assistant_calls.is_empty() => {
                if let Some(group) = self.tail_open_group.take() {
                    self.historical_incomplete_groups.push(group);
                }
                {
                    let order = self.next_group_order;
                    self.next_group_order = self.next_group_order.saturating_add(1);
                    self.tail_open_group = Some(IncrementalToolCallGroup {
                        assistant_index: history_index,
                        call_ids: assistant_calls
                            .iter()
                            .map(|call| call.call_id.clone())
                            .collect(),
                        pending_call_ids: assistant_calls
                            .iter()
                            .map(|call| call.call_id.clone())
                            .collect(),
                        tool_output_indexes: Vec::new(),
                        frame_ids: vec![frame_id],
                        order,
                    });
                }
            }
            ProtocolFrameItem::ToolOutput { call_id, .. } => {
                let group = self
                    .tail_open_group
                    .as_mut()
                    .expect("tool output was validated against the tail-open group");
                let removed = group.pending_call_ids.remove(call_id);
                debug_assert!(removed, "tool output was validated against its group");
                group.tool_output_indexes.push(history_index);
                group.frame_ids.push(frame_id);
                if group.pending_call_ids.is_empty() {
                    let group = self
                        .tail_open_group
                        .take()
                        .expect("tail-open group should exist");
                    self.completed_groups.push(group);
                }
            }
            _ => {
                if let Some(group) = self.tail_open_group.take() {
                    self.historical_incomplete_groups.push(group);
                }
            }
        }
        self.frame_ids.push(frame_id);
        self.generation = self.generation.saturating_add(1);
        self.update_protected_frame_ids(history_index, frame_id);
        Ok(())
    }

    fn update_protected_frame_ids(&mut self, history_index: usize, frame_id: RuntimeFrameId) {
        let Some(start) = self.current_turn_start_index else {
            return;
        };
        if history_index >= start {
            self.protect(frame_id);
        }
        let ids = self
            .completed_groups
            .iter()
            .chain(self.historical_incomplete_groups.iter())
            .filter(|group| {
                group.assistant_index.ge(&start)
                    || group
                        .tool_output_indexes
                        .iter()
                        .any(|index| *index >= start)
            })
            .flat_map(|group| group.frame_ids.iter().copied())
            .chain(self.tail_open_group.iter().flat_map(|group| {
                group
                    .frame_ids
                    .iter()
                    .copied()
                    .filter(|_| group.assistant_index >= start)
            }))
            .collect::<Vec<_>>();
        for id in ids {
            self.protect(id);
        }
    }

    fn recompute_protected_frame_ids(&mut self) {
        self.protected_frame_ids.clear();
        let Some(start) = self.current_turn_start_index else {
            return;
        };
        let frame_ids = self
            .frame_ids
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, id)| (index >= start).then_some(id))
            .collect::<Vec<_>>();
        for id in frame_ids {
            self.protect(id);
        }
        let group_ids = self
            .completed_groups
            .iter()
            .chain(self.historical_incomplete_groups.iter())
            .chain(self.tail_open_group.iter())
            .filter(|group| {
                group.assistant_index >= start
                    || group
                        .tool_output_indexes
                        .iter()
                        .any(|index| *index >= start)
            })
            .flat_map(|group| group.frame_ids.iter().copied())
            .collect::<Vec<_>>();
        for id in group_ids {
            self.protect(id);
        }
    }

    fn protect(&mut self, id: RuntimeFrameId) {
        if !self.protected_frame_ids.contains(&id) {
            self.protected_frame_ids.push(id);
        }
    }

    #[cfg(test)]
    pub(crate) fn tool_call_groups(&self) -> Vec<ToolCallGroup> {
        let mut groups = self
            .completed_groups
            .iter()
            .chain(self.historical_incomplete_groups.iter())
            .chain(self.tail_open_group.iter())
            .collect::<Vec<_>>();
        groups.sort_by_key(|group| group.order);
        groups
            .into_iter()
            .map(|group| {
                let current_turn = self.current_turn_start_index.is_some_and(|start| {
                    group.assistant_index >= start
                        || group
                            .tool_output_indexes
                            .iter()
                            .any(|index| *index >= start)
                });
                ToolCallGroup {
                    assistant_index: group.assistant_index,
                    tool_output_indexes: group.tool_output_indexes.clone(),
                    call_ids: group.call_ids.clone(),
                    status: if group.pending_call_ids.is_empty() {
                        ToolCallGroupStatus::Complete
                    } else {
                        ToolCallGroupStatus::Incomplete
                    },
                    protection: ToolCallGroupProtection {
                        current_turn,
                        incomplete: !group.pending_call_ids.is_empty(),
                    },
                }
            })
            .collect()
    }
}

impl ProtocolTranscript {
    #[cfg(test)]
    pub(crate) fn protected_history_indexes(&self) -> BTreeSet<usize> {
        let mut protected = BTreeSet::new();
        for group in &self.tool_call_groups {
            if !group.protection.is_protected() {
                continue;
            }
            protected.insert(group.assistant_index);
            protected.extend(group.tool_output_indexes.iter().copied());
        }
        protected
    }

    #[cfg(test)]
    pub(crate) fn has_incomplete_tool_call_groups(&self) -> bool {
        self.tool_call_groups
            .iter()
            .any(|group| group.status == ToolCallGroupStatus::Incomplete)
    }
}

pub(crate) fn analyze_history_items(
    history: &[ProtocolItem],
    current_turn_start_index: Option<usize>,
) -> Result<ProtocolTranscript> {
    let frames = history
        .iter()
        .enumerate()
        .map(|(index, item)| ProtocolFrame::from_history_item(index, item))
        .collect::<Vec<_>>();
    let current_turn_start_index = current_turn_start_index.unwrap_or(history.len());

    let mut tool_call_groups = Vec::new();
    let mut pending_group: Option<PendingToolCallGroup> = None;

    for frame in &frames {
        match &frame.item {
            ProtocolFrameItem::AssistantTurn { parts } => {
                let calls = assistant_parts_calls(parts).collect::<Vec<_>>();
                if calls.is_empty() {
                    if let Some(group) = pending_group.take() {
                        tool_call_groups.push(group.finish_incomplete());
                    }
                    continue;
                }
                if let Some(group) = pending_group.take() {
                    tool_call_groups.push(group.finish_incomplete());
                }

                ensure_unique_call_ids(frame.history_index, calls.iter().copied())?;
                pending_group = Some(PendingToolCallGroup::new(
                    frame.history_index,
                    calls.iter().map(|call| call.call_id.clone()).collect(),
                    frame.history_index >= current_turn_start_index,
                ));
            }
            ProtocolFrameItem::ToolOutput { call_id, .. } => {
                let Some(group) = pending_group.as_mut() else {
                    bail!(
                        "orphan tool output at history index {} for call_id '{}'",
                        frame.history_index,
                        call_id
                    );
                };

                group.push_tool_output(frame.history_index, call_id, current_turn_start_index)?;
                if group.pending_call_ids.is_empty() {
                    let group = pending_group.take().expect("pending group should exist");
                    tool_call_groups.push(group.finish_complete());
                }
            }
            _ => {
                if let Some(group) = pending_group.take() {
                    tool_call_groups.push(group.finish_incomplete());
                }
            }
        }
    }

    if let Some(group) = pending_group.take() {
        tool_call_groups.push(group.finish_incomplete());
    }

    Ok(ProtocolTranscript {
        frames,
        tool_call_groups,
    })
}

pub(crate) fn validate_history_items_complete(
    history: &[ProtocolItem],
    current_turn_start_index: Option<usize>,
) -> Result<ProtocolTranscript> {
    let transcript = analyze_history_items(history, current_turn_start_index)?;
    if let Some(group) = transcript
        .tool_call_groups
        .iter()
        .find(|group| group.status == ToolCallGroupStatus::Incomplete)
    {
        bail!(
            "dangling assistant tool calls at history index {} for call_ids {:?}",
            group.assistant_index,
            group.call_ids
        );
    }
    Ok(transcript)
}

/// Compaction can only split history between complete tool-call groups. Moving
/// a boundary left is lossless: the group joins the summarized prefix instead
/// of leaving outputs whose declaring assistant frame was removed.
pub(crate) fn canonical_compaction_boundary(
    history: &[ProtocolItem],
    requested_boundary: usize,
) -> Result<usize> {
    let transcript = analyze_history_items(history, None)?;
    canonical_compaction_boundary_with_transcript(&transcript, requested_boundary)
}

/// Like [`canonical_compaction_boundary`], but reuses an already-computed
/// transcript. The boundary only depends on tool-call group span indexes, so it
/// is safe to reuse a transcript produced with any turn cursor — avoiding a
/// second full pass that deep-clones every history item into a ProtocolFrame.
#[cfg(test)]
pub(crate) fn is_canonical_compaction_boundary(
    transcript: &ProtocolTranscript,
    boundary: usize,
) -> bool {
    if boundary == 0 || boundary > transcript.frames.len() {
        return false;
    }
    transcript.tool_call_groups.iter().all(|group| {
        let group_end = group
            .tool_output_indexes
            .last()
            .copied()
            .map(|index| index + 1)
            .unwrap_or(group.assistant_index + 1);
        !(group.assistant_index < boundary && boundary < group_end)
    })
}

pub(crate) fn canonical_compaction_boundary_with_transcript(
    transcript: &ProtocolTranscript,
    requested_boundary: usize,
) -> Result<usize> {
    let mut boundary = requested_boundary.min(transcript.frames.len());
    for group in &transcript.tool_call_groups {
        let group_end = group
            .tool_output_indexes
            .last()
            .copied()
            .map(|index| index + 1)
            .unwrap_or(group.assistant_index + 1);
        if group.assistant_index < boundary && boundary < group_end {
            boundary = group.assistant_index;
        }
    }
    Ok(boundary)
}

/// Cap on the characters of a single string field folded into an identity
/// fingerprint. Enough to stay content-sensitive for real payloads while keeping
/// cost bounded instead of O(raw payload size).
const IDENTITY_FIELD_PREFIX_CHARS: usize = 128;

impl ProtocolFrame {
    /// Bounded, deterministic integrity fingerprint of one frame. Large string
    /// fields (tool outputs, arguments, text, image data URLs) are covered by
    /// byte length + a bounded prefix instead of being fully serialized, so cost
    /// is O(fields + capped prefixes) rather than O(raw payload size). Used only
    /// for process-local consistency comparisons (pressure frontier / usage
    /// anchor), never persisted.
    pub(crate) fn bounded_identity_bytes(&self) -> Vec<u8> {
        let mut buf = Vec::with_capacity(192);
        match &self.runtime_frame_id {
            Some(id) => {
                buf.push(1);
                buf.extend_from_slice(&serde_json::to_vec(id).unwrap_or_default());
            }
            None => buf.push(0),
        }
        buf.extend_from_slice(&(self.history_index as u64).to_le_bytes());
        self.item.write_bounded(&mut buf);
        buf
    }
}

impl ProtocolItem {
    /// Field tag + byte length + capped prefix, streamed in a stable order.
    fn write_bounded(&self, out: &mut Vec<u8>) {
        macro_rules! field {
            ($tag:expr, $s:expr) => {{
                let bytes = $s.as_bytes();
                out.push($tag);
                out.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
                let cap = bytes.len().min(IDENTITY_FIELD_PREFIX_CHARS);
                out.extend_from_slice(&bytes[..cap]);
            }};
        }
        match self {
            ProtocolItem::ContextSummary { text } => {
                out.push(0x00);
                field!(0x01, text);
            }
            ProtocolItem::UserMessage { content } => {
                out.push(0x01);
                field!(0x02, &content.text);
                out.push(0x0a);
                out.extend_from_slice(&(content.attachments.len() as u64).to_le_bytes());
                out.push(0x0b);
                out.extend_from_slice(&(content.selected_skills.len() as u64).to_le_bytes());
                for skill in &content.selected_skills {
                    field!(0x0c, skill);
                }
                for skill in &content.skill_material {
                    if let Some(body) = &skill.content {
                        field!(0x10, &skill.name);
                        field!(0x11, body);
                    }
                }
                for part in &content.parts {
                    match part {
                        UserMessagePart::Text { text } => field!(0x0d, text),
                        UserMessagePart::Command { invocation, prompt } => {
                            field!(0x12, invocation);
                            field!(0x13, prompt);
                        }
                        UserMessagePart::Attachment { attachment } => {
                            let placeholder = attachment.prompt_plan_placeholder();
                            field!(0x0e, &placeholder);
                        }
                    }
                }
            }
            ProtocolItem::InternalContinuation { text } => {
                out.push(0x02);
                field!(0x01, text);
            }
            ProtocolItem::UserShell { text } => {
                out.push(0x03);
                field!(0x01, text);
            }
            ProtocolItem::AssistantTurn { parts } => {
                out.push(0x04);
                out.extend_from_slice(&(parts.len() as u64).to_le_bytes());
                for part in parts {
                    match part {
                        AssistantPart::MessageBoundary { item_id, phase } => {
                            out.push(0x04);
                            field!(0x20, item_id);
                            match phase {
                                Some(phase) => field!(0x21, phase),
                                None => out.push(0x00),
                            }
                        }
                        AssistantPart::Text { text } => {
                            out.push(0x01);
                            field!(0x01, text);
                        }
                        AssistantPart::Reasoning {
                            item_id,
                            text,
                            replay,
                            ..
                        } => {
                            out.push(0x02);
                            match item_id {
                                Some(item_id) => field!(0x20, item_id),
                                None => out.push(0x00),
                            }
                            field!(0x02, text);
                            match replay {
                                Some(replay) => {
                                    field!(0x17, &replay.namespace);
                                    out.extend_from_slice(&replay.version.to_le_bytes());
                                    let producer =
                                        serde_json::to_string(&replay.producer).unwrap_or_default();
                                    field!(0x18, &producer);
                                    let payload = replay.payload.to_string();
                                    field!(0x19, &payload);
                                }
                                None => out.push(0x00),
                            }
                        }
                        AssistantPart::HostedTool(call) => {
                            out.push(0x05);
                            let payload = serde_json::to_string(call).unwrap_or_default();
                            field!(0x22, &payload);
                        }
                        AssistantPart::ToolCall(call) => {
                            out.push(0x03);
                            field!(0x10, &call.call_id);
                            field!(0x11, &call.name);
                            field!(0x12, &call.arguments_json);
                        }
                    }
                }
            }
            ProtocolItem::ToolOutput {
                call_id,
                output_json,
                attachments,
            } => {
                out.push(0x05);
                field!(0x13, call_id);
                field!(0x14, output_json);
                out.push(0x15);
                out.extend_from_slice(&(attachments.len() as u64).to_le_bytes());
                for attachment in attachments {
                    let placeholder = attachment.prompt_plan_placeholder();
                    field!(0x16, &placeholder);
                }
            }
        }
    }
}

fn ensure_unique_call_ids<'a>(
    history_index: usize,
    calls: impl IntoIterator<Item = &'a ProtocolToolCall>,
) -> Result<()> {
    let mut seen = BTreeSet::new();
    for call in calls {
        ensure!(
            seen.insert(call.call_id.clone()),
            "duplicate assistant tool call_id '{}' at history index {}",
            call.call_id,
            history_index
        );
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct PendingToolCallGroup {
    assistant_index: usize,
    call_ids: Vec<String>,
    pending_call_ids: BTreeSet<String>,
    tool_output_indexes: Vec<usize>,
    current_turn: bool,
}

impl PendingToolCallGroup {
    fn new(assistant_index: usize, call_ids: Vec<String>, current_turn: bool) -> Self {
        Self {
            assistant_index,
            pending_call_ids: call_ids.iter().cloned().collect(),
            call_ids,
            tool_output_indexes: Vec::new(),
            current_turn,
        }
    }

    fn push_tool_output(
        &mut self,
        history_index: usize,
        call_id: &str,
        current_turn_start_index: usize,
    ) -> Result<()> {
        ensure!(
            self.pending_call_ids.remove(call_id),
            "orphan tool output at history index {} for call_id '{}'",
            history_index,
            call_id
        );
        self.tool_output_indexes.push(history_index);
        if history_index >= current_turn_start_index {
            self.current_turn = true;
        }
        Ok(())
    }

    fn finish_complete(self) -> ToolCallGroup {
        ToolCallGroup {
            assistant_index: self.assistant_index,
            tool_output_indexes: self.tool_output_indexes,
            call_ids: self.call_ids,
            status: ToolCallGroupStatus::Complete,
            protection: ToolCallGroupProtection {
                current_turn: self.current_turn,
                incomplete: false,
            },
        }
    }

    fn finish_incomplete(self) -> ToolCallGroup {
        ToolCallGroup {
            assistant_index: self.assistant_index,
            tool_output_indexes: self.tool_output_indexes,
            call_ids: self.call_ids,
            status: ToolCallGroupStatus::Incomplete,
            protection: ToolCallGroupProtection {
                current_turn: self.current_turn,
                incomplete: true,
            },
        }
    }
}

#[cfg(test)]
#[path = "../../tests/internal/projection/protocol_frames/protocol_frames_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../../tests/internal/projection/protocol_frames/user_shell_tests.rs"]
mod user_shell_tests;

const MAX_IDENTIFIER_BYTES: usize = 128;

/// A validated and extensible protocol identifier.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ProtocolId(String);

impl ProtocolId {
    pub fn new(value: impl AsRef<str>) -> Result<Self, ProtocolIdError> {
        let value = value.as_ref();
        validate_identifier(value, "protocol id")?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProtocolId {
    type Error = ProtocolIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl FromStr for ProtocolId {
    type Err = ProtocolIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<&str> for ProtocolId {
    type Error = ProtocolIdError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl fmt::Display for ProtocolId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolIdError {
    Empty,
    Invalid(String),
    TooLong,
}

impl fmt::Display for ProtocolIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("identifier must not be empty"),
            Self::Invalid(label) => write!(f, "{label} contains invalid characters"),
            Self::TooLong => write!(f, "identifier exceeds {MAX_IDENTIFIER_BYTES} bytes"),
        }
    }
}

impl std::error::Error for ProtocolIdError {}

fn validate_identifier(value: &str, label: &str) -> Result<(), ProtocolIdError> {
    if value.is_empty() {
        return Err(ProtocolIdError::Empty);
    }
    if value.len() > MAX_IDENTIFIER_BYTES {
        return Err(ProtocolIdError::TooLong);
    }
    if value.trim() != value || value.chars().any(char::is_control) {
        return Err(ProtocolIdError::Invalid(label.to_owned()));
    }
    Ok(())
}

/// Identity of a profile selected by a route.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct ProfileIdentity(String);

impl ProfileIdentity {
    pub fn new(value: impl AsRef<str>) -> Result<Self, ProtocolIdError> {
        let value = value.as_ref();
        validate_identifier(value, "profile identity")?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for ProfileIdentity {
    type Error = ProtocolIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl FromStr for ProfileIdentity {
    type Err = ProtocolIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl fmt::Display for ProfileIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Identity of an adapter flavor selected for a route.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct BindingFlavor(String);

impl BindingFlavor {
    pub fn new(value: impl AsRef<str>) -> Result<Self, ProtocolIdError> {
        let value = value.as_ref();
        validate_identifier(value, "binding flavor")?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for BindingFlavor {
    type Error = ProtocolIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl FromStr for BindingFlavor {
    type Err = ProtocolIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

/// Identity of a configured route within a profile.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct RouteIdentity(String);

impl RouteIdentity {
    pub fn new(value: impl AsRef<str>) -> Result<Self, ProtocolIdError> {
        let value = value.as_ref();
        validate_identifier(value, "route identity")?;
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for RouteIdentity {
    type Error = ProtocolIdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl FromStr for RouteIdentity {
    type Err = ProtocolIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

/// Stable identity used to decide whether adapter-owned replay data can be
/// reused by a target binding.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BindingIdentity {
    pub protocol_id: ProtocolId,
    pub profile_identity: ProfileIdentity,
    pub route_identity: RouteIdentity,
}

impl BindingIdentity {
    pub fn new(
        protocol_id: ProtocolId,
        profile_identity: ProfileIdentity,
        route_identity: RouteIdentity,
    ) -> Self {
        Self {
            protocol_id,
            profile_identity,
            route_identity,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplayScope {
    None,
    Protocol,
    Profile,
    Route,
}

impl ReplayScope {
    pub fn is_compatible_with(self, producer: &ReplayProducer, target: &BindingIdentity) -> bool {
        if producer.scope != self {
            return false;
        }
        match self {
            Self::None => false,
            Self::Protocol => producer.protocol_id == target.protocol_id,
            Self::Profile => {
                producer.protocol_id == target.protocol_id
                    && producer.profile_identity.as_ref() == Some(&target.profile_identity)
            }
            Self::Route => {
                producer.protocol_id == target.protocol_id
                    && producer.profile_identity.as_ref() == Some(&target.profile_identity)
                    && producer.route_identity.as_ref() == Some(&target.route_identity)
            }
        }
    }
}

/// Identity of the binding that produced replay material.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReplayProducer {
    pub scope: ReplayScope,
    pub protocol_id: ProtocolId,
    pub profile_identity: Option<ProfileIdentity>,
    pub route_identity: Option<RouteIdentity>,
}

impl ReplayProducer {
    pub fn new(scope: ReplayScope, binding: &BindingIdentity) -> Self {
        let (profile_identity, route_identity) = match scope {
            ReplayScope::None | ReplayScope::Protocol => (None, None),
            ReplayScope::Profile => (Some(binding.profile_identity.clone()), None),
            ReplayScope::Route => (
                Some(binding.profile_identity.clone()),
                Some(binding.route_identity.clone()),
            ),
        };
        Self {
            scope,
            protocol_id: binding.protocol_id.clone(),
            profile_identity,
            route_identity,
        }
    }
}

/// Opaque adapter-owned replay material with explicit provenance metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpaqueReplayState {
    pub namespace: String,
    pub version: u32,
    pub producer: ReplayProducer,
    pub payload: Value,
}

impl OpaqueReplayState {
    pub fn new(
        namespace: impl Into<String>,
        version: u32,
        producer: ReplayProducer,
        payload: Value,
    ) -> Self {
        Self {
            namespace: namespace.into(),
            version,
            producer,
            payload,
        }
    }

    #[cfg(test)]
    pub fn payload_json(&self) -> Option<String> {
        serde_json::to_string(&self.payload).ok()
    }
}
