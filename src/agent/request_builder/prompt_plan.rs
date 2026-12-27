use crate::agent::request_builder::{
    BudgetReport, HistoryItem, ModelRequestMetadata, PromptMessage, PromptMessageOrigin,
    PromptRole, ProtectedContextPolicy, ToolSpec, estimate_history_item_tokens,
};
use crate::event_store::PromptCompositionEntry;
use crate::projection::protocol_frames::{ProtocolFrame, ProtocolFrameItem};
use crate::projection::runtime_context::{
    PromptContributorKind, RuntimeFrameProvenance, RuntimeSnapshot, RuntimeSource,
};
use crate::projection::user_content::{UserAttachment, UserMessageContent};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptSegmentRole {
    System,
    Developer,
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptSegmentStability {
    Stable,
    Volatile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptSegmentRetention {
    Required,
    Retained,
    Droppable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct PromptSegmentProtection {
    pub current_turn: bool,
    pub protocol_boundary: bool,
    pub retained: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PromptTokenEstimate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PromptCacheBoundaryKind {
    StablePrefixEnd,
    VolatileRegionStart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PromptCacheMetadata {
    pub cache_eligible: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boundary: Option<PromptCacheBoundaryKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prefix_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PromptSegmentSource {
    pub order: u32,
    pub contributor_kind: PromptContributorKind,
    pub provenance: RuntimeFrameProvenance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PromptContributor {
    pub id: String,
    pub kind: PromptContributorKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub order: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segment_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PromptSegment {
    pub id: String,
    pub order: u32,
    pub role: PromptSegmentRole,
    pub contributor_id: String,
    pub source: PromptSegmentSource,
    pub stability: PromptSegmentStability,
    pub retention: PromptSegmentRetention,
    pub protection: PromptSegmentProtection,
    pub cache: PromptCacheMetadata,
    pub tokens: PromptTokenEstimate,
    pub text: String,
    pub content: PromptSegmentContent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum PromptSegmentContent {
    Text {
        text: String,
    },
    UserContent {
        content: UserMessageContent,
    },
    AssistantToolCalls {
        parts: Vec<crate::projection::protocol_frames::AssistantPart>,
    },
    ToolOutput {
        call_id: String,
        output_json: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<UserAttachment>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PromptPlan {
    pub model_id: String,
    pub contributors: Vec<PromptContributor>,
    pub segments: Vec<PromptSegment>,
    pub stable_prefix_end: Option<usize>,
    /// Internal canonical cache boundaries, excluded from transcript and
    /// provider schemas.
    pub kernel_end_exclusive: usize,
    pub envelope_end_exclusive: usize,
}

/// Pure prompt selection boundary. It derives all provider-visible material
/// from an immutable runtime snapshot and never mutates session state.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct PromptPlanner;

#[derive(Debug, Clone)]
pub(crate) struct PromptPlannerInput<'a> {
    pub model: &'a ModelRequestMetadata,
    pub model_id: &'a str,
    pub prelude: &'a [PromptMessage],
    pub snapshot: &'a RuntimeSnapshot,
    pub history_prefix: &'a [ProtocolFrame],
    pub tools: &'a [ToolSpec],
    pub protected_context_policy: ProtectedContextPolicy,
}

#[derive(Debug, Clone)]
pub(crate) struct PlannedPrompt {
    pub prompt_plan: PromptPlan,
    pub budget: BudgetReport,
}

impl PromptPlanner {
    pub(crate) fn plan(input: PromptPlannerInput<'_>) -> anyhow::Result<PlannedPrompt> {
        Self::plan_with_budget_enforcement(input, true)
    }

    pub(crate) fn plan_for_usage_estimate(
        input: PromptPlannerInput<'_>,
    ) -> anyhow::Result<PlannedPrompt> {
        Self::plan_with_budget_enforcement(input, false)
    }

    fn plan_with_budget_enforcement(
        input: PromptPlannerInput<'_>,
        enforce_budget: bool,
    ) -> anyhow::Result<PlannedPrompt> {
        input.snapshot.validate_references()?;
        let mut frames = super::provider_visible_protocol_frames(input.snapshot);
        if !input.history_prefix.is_empty() {
            frames.splice(..0, input.history_prefix.iter().cloned());
            for (index, frame) in frames.iter_mut().enumerate() {
                frame.history_index = index;
            }
        }
        super::project_model_images(&mut frames, input.model);
        let history = super::history_items_from_frames(&frames);
        let protected_start = super::protected_start_index_for_snapshot(input.snapshot, &frames);
        let transcript = super::validate_history_items_complete(&history, Some(protected_start))?;
        let protected_start =
            super::history_budget::expand_protected_start_to_group_with_transcript(
                &transcript,
                protected_start,
            )?;
        super::validate_model_metadata(input.model)?;
        let protected_tokens = super::estimate_history_tokens(&history[protected_start..]);
        let (selected_frames, mut budget) = super::history_budget::retain_history(
            input.prelude,
            &frames,
            &transcript,
            protected_start,
            protected_tokens,
            input.model,
            input.tools,
        );
        if enforce_budget {
            super::ensure_protected_context_within_budget(
                budget.input_budget_tokens,
                budget.estimated_prelude_tokens,
                protected_tokens,
            )?;
        }
        budget.protected_reserve_tokens = input.protected_context_policy.reserve_tokens;
        budget.protected_safe_ceiling_tokens = budget
            .input_budget_tokens
            .saturating_sub(budget.estimated_prelude_tokens)
            .saturating_sub(budget.protected_reserve_tokens);
        budget.estimated_unaddressable_protected_tokens = protected_tokens;

        let mut prelude = input.prelude.to_vec();
        prelude.sort_by_key(|message| {
            !matches!(
                message.origin,
                PromptMessageOrigin::StaticPrelude | PromptMessageOrigin::SkillCatalog
            )
        });
        let prompt_plan = build_prompt_plan(PromptPlanBuildInput {
            model_id: input.model_id,
            prelude: &prelude,
            snapshot: input.snapshot,
            selected_frames,
            segment_order_offset: 0,
            protected_suffix_len: history.len() - protected_start,
        });
        Ok(PlannedPrompt {
            prompt_plan,
            budget,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct PromptPlanTokenReport {
    pub total_prompt_tokens: u64,
    pub stable_prompt_tokens: u64,
    pub volatile_prompt_tokens: u64,
    pub cacheable_prefix_tokens: u64,
    pub stable_after_boundary_tokens: u64,
    pub first_volatile_index: Option<usize>,
}

impl PromptPlan {
    pub(crate) fn recompute_cache_metadata(&mut self) {
        self.stable_prefix_end = None;
        for segment in &mut self.segments {
            segment.cache = PromptCacheMetadata {
                cache_eligible: false,
                boundary: None,
                prefix_hash: None,
            };
        }
        let stable_prefix_len = self.cacheable_prefix_len();
        if let Some(stable_end) = stable_prefix_len.checked_sub(1) {
            let prefix_hash = stable_hash_input(
                &self.segments[..=stable_end]
                    .iter()
                    .map(|segment| format!("{}:{}", segment.id, segment.text))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            self.stable_prefix_end = Some(stable_end);
            self.segments[stable_end].cache.boundary =
                Some(PromptCacheBoundaryKind::StablePrefixEnd);
            self.segments[stable_end].cache.prefix_hash = Some(prefix_hash.clone());
            if let Some(segment) = self.segments.get_mut(stable_end + 1) {
                segment.cache.boundary = Some(PromptCacheBoundaryKind::VolatileRegionStart);
                segment.cache.prefix_hash = Some(prefix_hash);
            }
        }
        for segment in self.segments.iter_mut().take(stable_prefix_len) {
            segment.cache.cache_eligible = true;
        }
    }
    pub(crate) fn estimated_input_tokens(&self) -> u64 {
        self.segments
            .iter()
            .map(|segment| segment.tokens.estimated_input_tokens.unwrap_or(0))
            .sum()
    }

    pub(crate) fn cacheable_prefix_len(&self) -> usize {
        self.segments
            .iter()
            .take_while(|segment| segment.stability == PromptSegmentStability::Stable)
            .count()
    }

    pub(crate) fn token_report(&self) -> PromptPlanTokenReport {
        let mut report = PromptPlanTokenReport::default();
        let prefix_len = self.cacheable_prefix_len();
        report.first_volatile_index = self
            .segments
            .iter()
            .position(|segment| segment.stability == PromptSegmentStability::Volatile);
        for (index, segment) in self.segments.iter().enumerate() {
            let tokens = segment.tokens.estimated_input_tokens.unwrap_or(0);
            report.total_prompt_tokens += tokens;
            if segment.stability == PromptSegmentStability::Stable {
                report.stable_prompt_tokens += tokens;
            } else {
                report.volatile_prompt_tokens += tokens;
            }
            if index < prefix_len {
                report.cacheable_prefix_tokens += tokens;
            }
        }
        report.stable_after_boundary_tokens = report
            .stable_prompt_tokens
            .saturating_sub(report.cacheable_prefix_tokens);
        report
    }

    pub(crate) fn composition(
        &self,
        tool_breakdown: super::ToolTokenBreakdown,
    ) -> Vec<PromptCompositionEntry> {
        let mut entries = Vec::<PromptCompositionEntry>::new();
        for segment in &self.segments {
            let category = composition_category(segment.source.contributor_kind).to_string();
            let tokens = segment.tokens.estimated_input_tokens.unwrap_or(0);
            if let Some(entry) = entries.iter_mut().find(|entry| entry.category == category) {
                entry.estimated_tokens = entry.estimated_tokens.saturating_add(tokens);
                entry.segments = entry.segments.saturating_add(1);
            } else {
                entries.push(PromptCompositionEntry {
                    category,
                    estimated_tokens: tokens,
                    segments: 1,
                });
            }
        }
        for (category, tokens) in [
            ("tools_builtin", tool_breakdown.builtin),
            ("tools_mcp", tool_breakdown.mcp),
        ] {
            if tokens > 0 {
                entries.push(PromptCompositionEntry {
                    category: category.into(),
                    estimated_tokens: tokens,
                    segments: 1,
                });
            }
        }
        entries
    }

    pub(crate) fn stable_prefix_hash(&self) -> Option<&str> {
        self.segments.iter().find_map(|segment| {
            (segment.cache.boundary == Some(PromptCacheBoundaryKind::StablePrefixEnd))
                .then_some(segment.cache.prefix_hash.as_deref())
                .flatten()
        })
    }

    pub(crate) fn segment(&self, id: &str) -> Option<&PromptSegment> {
        self.segments.iter().find(|segment| segment.id == id)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PromptPlanBuildInput<'a> {
    pub model_id: &'a str,
    pub prelude: &'a [PromptMessage],
    pub snapshot: &'a RuntimeSnapshot,
    pub selected_frames: &'a [ProtocolFrame],
    pub segment_order_offset: usize,
    pub protected_suffix_len: usize,
}

pub(crate) fn build_prompt_plan_suffix(
    model_id: &str,
    snapshot: &RuntimeSnapshot,
    selected_frames: &[ProtocolFrame],
    segment_order_offset: usize,
) -> PromptPlan {
    let mut suffix = build_prompt_plan(PromptPlanBuildInput {
        model_id,
        prelude: &[],
        snapshot,
        selected_frames,
        segment_order_offset,
        protected_suffix_len: selected_frames.len(),
    });
    canonicalize_prompt_plan_preserving_offset(&mut suffix, segment_order_offset);
    suffix
}

pub(crate) fn build_prompt_plan(input: PromptPlanBuildInput<'_>) -> PromptPlan {
    let mut builder = PromptPlanBuilder::new(input.model_id, input.segment_order_offset);

    for message in input.prelude {
        let classification = classify_prelude_message(message);
        builder.push_segment(NewPromptSegment {
            contributor_kind: classification.kind,
            contributor_label: classification.label,
            role: classification.role,
            stability: classification.stability,
            retention: PromptSegmentRetention::Required,
            protection: PromptSegmentProtection {
                retained: true,
                ..PromptSegmentProtection::default()
            },
            provenance: RuntimeFrameProvenance::new(classification.source),
            source_key: Some(message_stable_key(message)),
            source_label: Some("prelude".to_string()),
            token_estimate: estimate_prompt_message_tokens(message),
            text: message.text.clone(),
            content: PromptSegmentContent::Text {
                text: message.text.clone(),
            },
        });
    }

    let protected_suffix_len = input.protected_suffix_len.min(input.selected_frames.len());
    let current_turn_start = input
        .selected_frames
        .len()
        .saturating_sub(protected_suffix_len);

    for (index, frame) in input.selected_frames.iter().enumerate() {
        let provenance = frame.source_provenance.clone().or_else(|| {
            frame.runtime_frame_id.and_then(|id| {
                input
                    .snapshot
                    .frames
                    .iter()
                    .find(|candidate| candidate.id == id)
                    .map(|runtime_frame| runtime_frame.provenance.clone())
            })
        });
        let classification =
            classify_history_frame(frame, index >= current_turn_start, provenance.as_ref());
        let provenance =
            provenance.unwrap_or_else(|| RuntimeFrameProvenance::new(classification.source));
        builder.push_segment(NewPromptSegment {
            contributor_kind: classification.kind,
            contributor_label: classification.label,
            role: classification.role,
            stability: classification.stability,
            retention: classification.retention,
            protection: PromptSegmentProtection {
                current_turn: index >= current_turn_start,
                protocol_boundary: (matches!(&frame.item, ProtocolFrameItem::AssistantTurn { .. })
                    && frame.item.assistant_has_calls())
                    || matches!(frame.item, ProtocolFrameItem::ToolOutput { .. }),
                retained: true,
            },
            provenance,
            source_key: Some(
                frame
                    .runtime_frame_id
                    .map(|id| id.as_u64().to_string())
                    .unwrap_or_else(|| frame.stable_prompt_key()),
            ),
            source_label: Some(frame.prompt_source_label().to_string()),
            token_estimate: Some(estimate_history_item_tokens(&frame.item)),
            text: history_item_text(&frame.item),
            content: history_item_content(&frame.item),
        });
    }

    builder.finish()
}

fn canonicalize_prompt_plan_preserving_offset(plan: &mut PromptPlan, order_offset: usize) {
    let mut history = Vec::new();
    let mut current = Vec::new();
    for segment in plan.segments.drain(..) {
        if segment.protection.current_turn
            || segment.source.contributor_kind == PromptContributorKind::CurrentTurn
        {
            current.push(segment);
        } else {
            history.push(segment);
        }
    }
    history.append(&mut current);
    for (index, segment) in history.iter_mut().enumerate() {
        let order = order_offset.saturating_add(index) as u32;
        segment.order = order;
        segment.source.order = order;
        segment.stability = PromptSegmentStability::Volatile;
    }
    plan.segments = history;
    plan.kernel_end_exclusive = 0;
    plan.envelope_end_exclusive = 0;
    for contributor in &mut plan.contributors {
        contributor.segment_ids.clear();
    }
    for segment in &plan.segments {
        if let Some(contributor) = plan
            .contributors
            .iter_mut()
            .find(|contributor| contributor.id == segment.contributor_id)
        {
            contributor.segment_ids.push(segment.id.clone());
        }
    }
    plan.contributors
        .retain(|contributor| !contributor.segment_ids.is_empty());
    for (index, contributor) in plan.contributors.iter_mut().enumerate() {
        contributor.order = order_offset.saturating_add(index) as u32;
    }
    plan.recompute_cache_metadata();
}

/// Normalize the sole canonical prompt projection after selection.
pub(crate) fn canonicalize_prompt_plan(mut plan: PromptPlan) -> PromptPlan {
    let mut kernel = Vec::new();
    let mut envelope = Vec::new();
    let mut durable = Vec::new();
    let mut history = Vec::new();
    let mut current = Vec::new();
    for segment in plan.segments.drain(..) {
        if matches!(
            segment.content,
            PromptSegmentContent::AssistantToolCalls { .. }
                | PromptSegmentContent::ToolOutput { .. }
        ) {
            if segment.protection.current_turn {
                current.push(segment);
            } else {
                history.push(segment);
            }
        } else if matches!(
            segment.source.contributor_kind,
            PromptContributorKind::SystemPrelude
                | PromptContributorKind::DeveloperPrelude
                | PromptContributorKind::SkillMaterial
        ) && segment.stability == PromptSegmentStability::Stable
        {
            kernel.push(segment);
        } else if segment.source.source_label.as_deref() == Some("prelude") {
            envelope.push(segment);
        } else if matches!(
            segment.source.contributor_kind,
            PromptContributorKind::ContextMaterial | PromptContributorKind::ContextIndex
        ) {
            durable.push(segment);
        } else if segment.protection.current_turn
            || segment.source.contributor_kind == PromptContributorKind::CurrentTurn
        {
            current.push(segment);
        } else {
            history.push(segment);
        }
    }
    let kernel_end_exclusive = kernel.len();
    // The envelope contains prelude envelope material, which precedes kernel
    // material in provider order.
    let envelope_end_exclusive = kernel.len() + envelope.len();
    kernel.append(&mut envelope);
    kernel.append(&mut durable);
    kernel.append(&mut history);
    kernel.append(&mut current);
    for (order, segment) in kernel.iter_mut().enumerate() {
        segment.order = order as u32;
        segment.source.order = order as u32;
        // A cold canonical request caches only its kernel. Subsequent epoch previews
        // promote committed segments explicitly.
        segment.stability = if order < kernel_end_exclusive {
            PromptSegmentStability::Stable
        } else {
            PromptSegmentStability::Volatile
        };
    }
    plan.segments = kernel;
    plan.kernel_end_exclusive = kernel_end_exclusive;
    plan.envelope_end_exclusive = envelope_end_exclusive;
    plan.recompute_cache_metadata();
    plan
}

struct PromptPlanBuilder {
    model_id: String,
    segment_order_offset: usize,
    contributors: Vec<PromptContributor>,
    segments: Vec<PromptSegment>,
}

impl PromptPlanBuilder {
    fn new(model_id: &str, segment_order_offset: usize) -> Self {
        Self {
            model_id: model_id.to_string(),
            segment_order_offset,
            contributors: Vec::new(),
            segments: Vec::new(),
        }
    }

    fn ensure_contributor(
        &mut self,
        kind: PromptContributorKind,
        label: Option<String>,
        provenance: RuntimeFrameProvenance,
    ) -> String {
        let source_id = provenance.source_id.clone().unwrap_or_default();
        let seed = format!(
            "contributor:{kind:?}:{}:{}",
            label.clone().unwrap_or_default(),
            source_id
        );
        let id = stable_hash_input(&seed);
        if !self
            .contributors
            .iter()
            .any(|contributor| contributor.id == id)
        {
            self.contributors.push(PromptContributor {
                id: id.clone(),
                kind,
                label,
                order: self
                    .segment_order_offset
                    .saturating_add(self.contributors.len()) as u32,
                segment_ids: Vec::new(),
            });
        }
        id
    }

    fn push_segment(&mut self, new_segment: NewPromptSegment) {
        let contributor_id = self.ensure_contributor(
            new_segment.contributor_kind,
            new_segment.contributor_label,
            new_segment.provenance.clone(),
        );
        let order = self
            .segment_order_offset
            .saturating_add(self.segments.len()) as u32;
        let segment_id = stable_hash_input(&format!(
            "segment:{}:{:?}:{:?}:{}:{}",
            order,
            new_segment.role,
            new_segment.contributor_kind,
            new_segment.source_key.clone().unwrap_or_default(),
            new_segment.text
        ));
        self.segments.push(PromptSegment {
            id: segment_id.clone(),
            order,
            role: new_segment.role,
            contributor_id: contributor_id.clone(),
            source: PromptSegmentSource {
                order,
                contributor_kind: new_segment.contributor_kind,
                provenance: new_segment.provenance,
                source_key: new_segment.source_key,
                source_label: new_segment.source_label,
            },
            stability: new_segment.stability,
            retention: new_segment.retention,
            protection: new_segment.protection,
            cache: PromptCacheMetadata {
                cache_eligible: false,
                boundary: None,
                prefix_hash: None,
            },
            tokens: PromptTokenEstimate {
                estimated_input_tokens: new_segment.token_estimate,
                budget_input_tokens: new_segment.token_estimate,
                actual_input_tokens: None,
            },
            text: new_segment.text,
            content: new_segment.content,
        });
        if let Some(contributor) = self
            .contributors
            .iter_mut()
            .find(|contributor| contributor.id == contributor_id)
        {
            contributor.segment_ids.push(segment_id);
        }
    }

    fn finish(mut self) -> PromptPlan {
        let stable_prefix_len = self
            .segments
            .iter()
            .take_while(|segment| segment.stability == PromptSegmentStability::Stable)
            .count();
        let stable_prefix_end = match stable_prefix_len {
            0 => None,
            len if len == self.segments.len() => len.checked_sub(1),
            len => len.checked_sub(1),
        };
        if let Some(stable_end) = stable_prefix_end {
            let prefix_hash = stable_hash_input(
                &self.segments[..=stable_end]
                    .iter()
                    .map(|segment| format!("{}:{}", segment.id, segment.text))
                    .collect::<Vec<_>>()
                    .join("\n"),
            );
            if let Some(segment) = self.segments.get_mut(stable_end) {
                segment.cache.boundary = Some(PromptCacheBoundaryKind::StablePrefixEnd);
                segment.cache.prefix_hash = Some(prefix_hash.clone());
            }
            if let Some(segment) = self.segments.get_mut(stable_end + 1) {
                segment.cache.boundary = Some(PromptCacheBoundaryKind::VolatileRegionStart);
                segment.cache.prefix_hash = Some(prefix_hash);
            }
        }
        for segment in self.segments.iter_mut().take(stable_prefix_len) {
            segment.cache.cache_eligible = true;
        }
        PromptPlan {
            model_id: self.model_id,
            contributors: self.contributors,
            segments: self.segments,
            stable_prefix_end,
            kernel_end_exclusive: 0,
            envelope_end_exclusive: 0,
        }
    }
}

struct NewPromptSegment {
    contributor_kind: PromptContributorKind,
    contributor_label: Option<String>,
    role: PromptSegmentRole,
    stability: PromptSegmentStability,
    retention: PromptSegmentRetention,
    protection: PromptSegmentProtection,
    provenance: RuntimeFrameProvenance,
    source_key: Option<String>,
    source_label: Option<String>,
    token_estimate: Option<u64>,
    text: String,
    content: PromptSegmentContent,
}

struct PreludeClassification {
    kind: PromptContributorKind,
    label: Option<String>,
    role: PromptSegmentRole,
    stability: PromptSegmentStability,
    source: RuntimeSource,
}

struct HistoryClassification {
    kind: PromptContributorKind,
    label: Option<String>,
    role: PromptSegmentRole,
    stability: PromptSegmentStability,
    retention: PromptSegmentRetention,
    source: RuntimeSource,
}

fn composition_category(kind: PromptContributorKind) -> &'static str {
    match kind {
        PromptContributorKind::SystemPrelude | PromptContributorKind::DeveloperPrelude => "system",
        PromptContributorKind::SkillMaterial => "skills",
        PromptContributorKind::RuntimeContext
        | PromptContributorKind::ContextMaterial
        | PromptContributorKind::ContextIndex
        | PromptContributorKind::TranscriptFrame
        | PromptContributorKind::CurrentTurn
        | PromptContributorKind::Other => "messages",
    }
}

fn classify_prelude_message(message: &PromptMessage) -> PreludeClassification {
    let (kind, label, stability, source) = match message.origin {
        PromptMessageOrigin::StaticPrelude => match message.role {
            PromptRole::System => (
                PromptContributorKind::SystemPrelude,
                "system_prelude",
                PromptSegmentStability::Stable,
                RuntimeSource::PromptContributor,
            ),
            PromptRole::Developer => (
                PromptContributorKind::DeveloperPrelude,
                "developer_prelude",
                PromptSegmentStability::Stable,
                RuntimeSource::PromptContributor,
            ),
        },
        PromptMessageOrigin::SkillCatalog => (
            PromptContributorKind::SkillMaterial,
            "skill_catalog",
            PromptSegmentStability::Stable,
            RuntimeSource::PromptContributor,
        ),
        PromptMessageOrigin::RuntimeClock => (
            PromptContributorKind::RuntimeContext,
            "runtime_clock",
            PromptSegmentStability::Volatile,
            RuntimeSource::ContextView,
        ),
        PromptMessageOrigin::RuntimeContextView => (
            PromptContributorKind::RuntimeContext,
            "runtime_context_view",
            PromptSegmentStability::Volatile,
            RuntimeSource::ContextView,
        ),
    };
    PreludeClassification {
        kind,
        label: Some(label.to_string()),
        role: match message.role {
            PromptRole::System => PromptSegmentRole::System,
            PromptRole::Developer => PromptSegmentRole::Developer,
        },
        stability,
        source,
    }
}

fn classify_history_frame(
    frame: &ProtocolFrame,
    current_turn: bool,
    provenance: Option<&RuntimeFrameProvenance>,
) -> HistoryClassification {
    let (role, default_source, retention) = match &frame.item {
        ProtocolFrameItem::ContextSummary { text } if text.starts_with("[Session history]\n") => (
            PromptSegmentRole::User,
            RuntimeSource::SummaryArtifact,
            PromptSegmentRetention::Retained,
        ),
        ProtocolFrameItem::ContextSummary { .. } => (
            PromptSegmentRole::Developer,
            RuntimeSource::SummaryArtifact,
            PromptSegmentRetention::Retained,
        ),
        ProtocolFrameItem::UserMessage { .. } => (
            PromptSegmentRole::User,
            RuntimeSource::Transcript,
            PromptSegmentRetention::Retained,
        ),
        ProtocolFrameItem::InternalContinuation { .. } => (
            PromptSegmentRole::User,
            RuntimeSource::Transcript,
            PromptSegmentRetention::Retained,
        ),
        ProtocolFrameItem::UserShell { .. } => (
            PromptSegmentRole::User,
            RuntimeSource::Transcript,
            PromptSegmentRetention::Retained,
        ),
        item @ ProtocolFrameItem::AssistantTurn { .. } => (
            PromptSegmentRole::Assistant,
            RuntimeSource::Transcript,
            if item.assistant_has_calls() {
                PromptSegmentRetention::Required
            } else {
                PromptSegmentRetention::Retained
            },
        ),
        ProtocolFrameItem::ToolOutput { .. } => (
            PromptSegmentRole::Tool,
            RuntimeSource::Transcript,
            PromptSegmentRetention::Required,
        ),
    };

    // Context indexes are durable provider-visible frames regardless of
    // whether they were materialized by the runtime view or restored from
    // history. Handle them before mutable-runtime classification.
    if let ProtocolFrameItem::ContextSummary { text } = &frame.item
        && text.starts_with("[Context: Index]")
    {
        return HistoryClassification {
            kind: PromptContributorKind::ContextIndex,
            label: Some("context_index".to_string()),
            role: PromptSegmentRole::Developer,
            stability: PromptSegmentStability::Volatile,
            retention: PromptSegmentRetention::Retained,
            source: provenance.map_or(RuntimeSource::ContextView, |provenance| provenance.source),
        };
    }

    if let Some(provenance) = provenance
        && is_mutable_runtime_projection(provenance.source)
    {
        return HistoryClassification {
            kind: runtime_projection_contributor_kind(provenance.source),
            label: Some(runtime_projection_label(provenance.source).to_string()),
            role,
            stability: PromptSegmentStability::Volatile,
            retention,
            source: provenance.source,
        };
    }

    if provenance.is_none_or(|provenance| provenance.source == RuntimeSource::Derived)
        && let ProtocolFrameItem::ContextSummary { text } = &frame.item
        && let Some((kind, label)) = classify_context_label(text)
    {
        let contributor_kind = if current_turn {
            PromptContributorKind::CurrentTurn
        } else {
            kind
        };
        return HistoryClassification {
            kind: contributor_kind,
            label: Some(label.to_string()),
            role: PromptSegmentRole::Developer,
            stability: PromptSegmentStability::Volatile,
            retention: PromptSegmentRetention::Retained,
            source: RuntimeSource::ContextView,
        };
    }

    HistoryClassification {
        kind: if current_turn {
            PromptContributorKind::CurrentTurn
        } else {
            PromptContributorKind::TranscriptFrame
        },
        label: Some(if current_turn {
            "current_turn".to_string()
        } else {
            frame.prompt_source_label().to_string()
        }),
        role,
        stability: if current_turn {
            PromptSegmentStability::Volatile
        } else {
            PromptSegmentStability::Stable
        },
        retention,
        source: provenance.map_or(default_source, |provenance| provenance.source),
    }
}

fn is_mutable_runtime_projection(source: RuntimeSource) -> bool {
    matches!(
        source,
        RuntimeSource::ContextView
            | RuntimeSource::ContextTree
            | RuntimeSource::SummaryArtifact
            | RuntimeSource::SessionState
    )
}

fn runtime_projection_contributor_kind(source: RuntimeSource) -> PromptContributorKind {
    match source {
        RuntimeSource::SummaryArtifact => PromptContributorKind::ContextMaterial,
        RuntimeSource::ContextView | RuntimeSource::ContextTree | RuntimeSource::SessionState => {
            PromptContributorKind::RuntimeContext
        }
        RuntimeSource::Transcript | RuntimeSource::PromptContributor | RuntimeSource::Derived => {
            unreachable!("only mutable runtime projections are classified here")
        }
    }
}

fn runtime_projection_label(source: RuntimeSource) -> &'static str {
    match source {
        RuntimeSource::ContextView => "runtime_context",
        RuntimeSource::ContextTree => "runtime_context_tree",
        RuntimeSource::SummaryArtifact => "context_summaries",
        RuntimeSource::SessionState => "session_state",
        RuntimeSource::Transcript | RuntimeSource::PromptContributor | RuntimeSource::Derived => {
            unreachable!("only mutable runtime projections are classified here")
        }
    }
}

fn classify_context_label(text: &str) -> Option<(PromptContributorKind, &'static str)> {
    if text.starts_with("[Context: Hard Context]") || text.starts_with("[Context: Pinned Context]")
    {
        Some((PromptContributorKind::RuntimeContext, "runtime_context"))
    } else if text.starts_with("[Context: Index]") {
        Some((PromptContributorKind::ContextIndex, "context_index"))
    } else if text.starts_with("[Context: Active Tail]")
        || text.starts_with("[Context: Opened Details]")
    {
        Some((PromptContributorKind::CurrentTurn, "current_turn_context"))
    } else if text.starts_with("[Context: Summaries]") {
        Some((PromptContributorKind::ContextMaterial, "context_summaries"))
    } else {
        None
    }
}

fn history_item_text(item: &HistoryItem) -> String {
    match item {
        HistoryItem::ContextSummary { text } => render_context_summary(text),
        HistoryItem::UserMessage { content } => content.prompt_plan_text(),
        HistoryItem::InternalContinuation { text } => text.clone(),
        HistoryItem::UserShell { text } => text.clone(),
        HistoryItem::AssistantTurn { .. } => {
            let reasoning = item.assistant_reasoning();
            let text = item.assistant_text();
            let calls_text = item
                .assistant_calls()
                .map(|call| format!("{} {} {}", call.call_id, call.name, call.arguments_json))
                .collect::<Vec<_>>()
                .join("\n");
            [
                (!reasoning.is_empty()).then_some(reasoning.as_str()),
                text.as_deref(),
                (!calls_text.is_empty()).then_some(calls_text.as_str()),
            ]
            .into_iter()
            .flatten()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
        }
        HistoryItem::ToolOutput {
            call_id,
            output_json,
            attachments,
        } => format!(
            "{call_id}\n{output_json}{}",
            attachments
                .iter()
                .map(UserAttachment::prompt_plan_placeholder)
                .collect::<Vec<_>>()
                .join("\n")
        ),
    }
}

fn render_context_summary(text: &str) -> String {
    format!("以下是当前会话的结构化摘要：\n\n{text}")
}

fn history_item_content(item: &HistoryItem) -> PromptSegmentContent {
    match item {
        HistoryItem::ContextSummary { text } => PromptSegmentContent::Text {
            text: render_context_summary(text),
        },
        HistoryItem::InternalContinuation { text } => {
            PromptSegmentContent::Text { text: text.clone() }
        }
        HistoryItem::UserShell { text } => PromptSegmentContent::Text { text: text.clone() },
        HistoryItem::UserMessage { content } => PromptSegmentContent::UserContent {
            content: content.clone(),
        },
        HistoryItem::AssistantTurn { parts }
            if item.assistant_has_calls() || parts.iter().any(|part| {
                matches!(
                    part,
                    crate::projection::protocol_frames::AssistantPart::Reasoning { .. }
                        | crate::projection::protocol_frames::AssistantPart::HostedTool(_)
                        | crate::projection::protocol_frames::AssistantPart::MessageBoundary { .. }
                )
            }) =>
        {
            PromptSegmentContent::AssistantToolCalls {
                parts: parts.clone(),
            }
        }
        HistoryItem::AssistantTurn { .. } => PromptSegmentContent::Text {
            text: item.assistant_text().unwrap_or_default(),
        },
        HistoryItem::ToolOutput {
            call_id,
            output_json,
            attachments,
        } => PromptSegmentContent::ToolOutput {
            call_id: call_id.clone(),
            output_json: output_json.clone(),
            attachments: attachments.clone(),
        },
    }
}

fn estimate_prompt_message_tokens(message: &PromptMessage) -> Option<u64> {
    Some(super::estimate_prompt_message_tokens(message))
}

fn message_stable_key(message: &PromptMessage) -> String {
    stable_hash_input(&format!("prelude:{:?}:{}", message.role, message.text))
}

fn stable_hash_input(input: &str) -> String {
    // Segment identities are opaque, deterministic SHA-256 values. Prefix
    // fingerprints themselves are generated from provider-rendered input.
    crate::model::sha256_hex(input.as_bytes())
}

#[cfg(test)]
#[path = "../../../tests/internal/agent/request_builder/prompt_plan/prompt_plan_tests.rs"]
mod tests;
