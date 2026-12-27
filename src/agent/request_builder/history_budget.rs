use anyhow::Result;

use crate::projection::protocol_frames::{
    ProtocolTranscript, canonical_compaction_boundary_with_transcript,
};

use super::{
    BudgetReport, ModelRequestMetadata, PromptMessage, ProtocolFrame, ToolSpec, ToolTokenBreakdown,
    effective_input_budget_tokens_for_tool_tokens, estimate_history_item_tokens,
    estimate_prelude_tokens, estimate_tool_token_breakdown,
};

pub(super) fn ensure_protected_context_within_budget(
    input_budget: u64,
    prelude_tokens: u64,
    protected_tokens: u64,
) -> Result<()> {
    let fixed_tokens = prelude_tokens.saturating_add(protected_tokens);
    if fixed_tokens > input_budget {
        anyhow::bail!(
            "protected current context exceeds input budget: protected/current context tokens ({fixed_tokens}) exceed budget ({input_budget}); prelude={prelude_tokens}, protected={protected_tokens}"
        );
    }
    Ok(())
}

pub(super) fn validate_model_metadata(model: &ModelRequestMetadata) -> Result<()> {
    if let Some(input_limit) = model.input_limit
        && input_limit == 0
    {
        anyhow::bail!("model.input_limit must be greater than 0");
    }
    if let Some(output_limit) = model.output_limit
        && output_limit == 0
    {
        anyhow::bail!("model.output_limit must be greater than 0");
    }
    if let Some(effective_input_limit_tokens) = model.effective_input_limit_tokens
        && effective_input_limit_tokens == 0
    {
        anyhow::bail!("model.effective_input_limit_tokens must be greater than 0");
    }
    if let Some(max_output_tokens) = model.max_output_tokens
        && max_output_tokens > u32::MAX as u64
    {
        anyhow::bail!("model.max_output_tokens must be at most {}", u32::MAX);
    }
    if let Some(temperature) = model.temperature {
        validate_f32_range("model.temperature", temperature, 0.0, 2.0)?;
    }
    if let Some(top_p) = model.top_p {
        validate_f32_range("model.top_p", top_p, 0.0, 1.0)?;
    }
    Ok(())
}

fn validate_f32_range(label: &str, value: f32, min: f32, max: f32) -> Result<()> {
    if !value.is_finite() || value < min || value > max {
        anyhow::bail!("{label} must be between {min} and {max}");
    }
    Ok(())
}

pub(super) fn retain_history<'a>(
    prelude: &[PromptMessage],
    history: &'a [ProtocolFrame],
    transcript: &ProtocolTranscript,
    protected_start: usize,
    protected_tokens: u64,
    model: &ModelRequestMetadata,
    tools: &[ToolSpec],
) -> (&'a [ProtocolFrame], BudgetReport) {
    let prelude_tokens = estimate_prelude_tokens(prelude);
    let context_window = model.context_window_tokens();
    let tool_breakdown = if model.supports_tools {
        estimate_tool_token_breakdown(tools)
    } else {
        ToolTokenBreakdown::default()
    };
    let tools_tokens = tool_breakdown.total();
    let input_budget = effective_input_budget_tokens_for_tool_tokens(model, tools_tokens);

    let mut retained_start = protected_start;
    let mut retained_tokens = protected_tokens;
    for unit in retention_units(&history[..protected_start], transcript)
        .into_iter()
        .rev()
    {
        let next = retained_tokens.saturating_add(estimate_protocol_frame_tokens(unit));
        if prelude_tokens.saturating_add(next) > input_budget {
            break;
        }
        retained_start -= unit.len();
        retained_tokens = next;
    }
    let retained = &history[retained_start..];
    let estimated_request_tokens = prelude_tokens
        .saturating_add(retained_tokens)
        .saturating_add(tools_tokens);

    (
        retained,
        BudgetReport {
            context_window_tokens: context_window,
            input_budget_tokens: input_budget,
            estimated_request_tokens,
            estimated_prelude_tokens: prelude_tokens,
            estimated_protected_tokens: protected_tokens,
            protected_safe_ceiling_tokens: 0,
            protected_reserve_tokens: 0,
            estimated_unaddressable_protected_tokens: 0,
            estimated_retained_history_tokens: retained_tokens,
            estimated_tools_tokens: tools_tokens,
            estimated_tool_breakdown: tool_breakdown,
            estimated_required_fallback_tokens: 0,
            original_history_items: history.len(),
            retained_history_items: retained.len(),
            dropped_history_items: retained_start,
            truncated: retained_start > 0,
            plan_total_prompt_tokens: 0,
            plan_stable_prompt_tokens: 0,
            plan_volatile_prompt_tokens: 0,
            plan_cacheable_prefix_tokens: 0,
            plan_stable_after_boundary_tokens: 0,
        },
    )
}

/// A tool-call batch and all of its outputs are retained atomically.
fn retention_units<'a>(
    frames: &'a [ProtocolFrame],
    transcript: &ProtocolTranscript,
) -> Vec<&'a [ProtocolFrame]> {
    let mut group_end_by_start = std::collections::BTreeMap::new();
    for group in &transcript.tool_call_groups {
        let end = group
            .tool_output_indexes
            .iter()
            .copied()
            .max()
            .unwrap_or(group.assistant_index);
        group_end_by_start.insert(group.assistant_index, end);
    }
    let mut units = Vec::new();
    let mut index = 0;
    while index < frames.len() {
        let end = group_end_by_start.get(&index).copied().unwrap_or(index);
        units.push(&frames[index..=end]);
        index = end + 1;
    }
    units
}

pub(super) fn expand_protected_start_to_group_with_transcript(
    transcript: &ProtocolTranscript,
    protected_start: usize,
) -> Result<usize> {
    canonical_compaction_boundary_with_transcript(transcript, protected_start)
}

fn estimate_protocol_frame_tokens(frames: &[ProtocolFrame]) -> u64 {
    frames
        .iter()
        .map(|frame| estimate_history_item_tokens(&frame.item))
        .sum()
}

pub(super) fn fact_budget_tokens(context_window_tokens: u64) -> u64 {
    context_window_tokens
        .saturating_mul(15)
        .saturating_div(100)
        .clamp(512, 3_000)
}
