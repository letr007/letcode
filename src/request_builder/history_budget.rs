use anyhow::Result;

use crate::protocol_frames::{ProtocolTranscript, canonical_compaction_boundary_with_transcript};

use super::{
    BudgetReport, ModelRequestMetadata, PromptMessage, ProtocolFrame, ToolSpec, ToolTokenBreakdown,
    effective_input_budget_tokens_for_tool_tokens, estimate_history_item_tokens,
    estimate_prelude_tokens, estimate_tool_token_breakdown, history_items_from_frames,
    validate_history_items_complete,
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

pub(super) fn retain_history(
    prelude: &[PromptMessage],
    history: &[ProtocolFrame],
    protected_start_index: usize,
    protected_tokens: u64,
    model: &ModelRequestMetadata,
    tools: &[ToolSpec],
    required_fallback_tokens: u64,
) -> (Vec<ProtocolFrame>, BudgetReport) {
    let history_len = history.len();
    let protected_start = protected_start_index.min(history_len);
    let (older, protected) = history.split_at(protected_start);

    let prelude_tokens = estimate_prelude_tokens(prelude);
    let context_window = model.context_window_tokens();
    let tool_breakdown = if model.supports_tools {
        estimate_tool_token_breakdown(tools)
    } else {
        ToolTokenBreakdown::default()
    };
    let tools_tokens = tool_breakdown.total();
    let input_budget = effective_input_budget_tokens_for_tool_tokens(model, tools_tokens);

    let mut retained_older = Vec::new();
    let mut retained_older_tokens = 0_u64;

    let fixed_tokens = prelude_tokens
        .saturating_add(protected_tokens)
        .saturating_add(required_fallback_tokens);

    if fixed_tokens < input_budget {
        for unit in retention_units(older).into_iter().rev() {
            let cost = estimate_protocol_frame_tokens(unit);
            let next = fixed_tokens
                .saturating_add(retained_older_tokens)
                .saturating_add(cost);
            if next > input_budget {
                break;
            }
            retained_older.extend(unit.iter().cloned().rev());
            retained_older_tokens = retained_older_tokens.saturating_add(cost);
        }
        retained_older.reverse();
    }

    let mut retained = Vec::with_capacity(retained_older.len() + protected.len());
    retained.extend(retained_older.iter().cloned());
    retained.extend(protected.iter().cloned());
    let retained_history_items = retained.len();
    let dropped_history_items = history_len.saturating_sub(retained_history_items);
    let retained_tokens = estimate_protocol_frame_tokens(&retained);
    let estimated_request_tokens = prelude_tokens
        .saturating_add(required_fallback_tokens)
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
            estimated_required_fallback_tokens: required_fallback_tokens,
            original_history_items: history_len,
            retained_history_items,
            dropped_history_items,
            truncated: dropped_history_items > 0,
            plan_total_prompt_tokens: 0,
            plan_stable_prompt_tokens: 0,
            plan_volatile_prompt_tokens: 0,
            plan_cacheable_prefix_tokens: 0,
            plan_stable_after_boundary_tokens: 0,
        },
    )
}

/// A tool-call batch and all of its outputs are retained atomically.
fn retention_units(frames: &[ProtocolFrame]) -> Vec<&[ProtocolFrame]> {
    let transcript = validate_history_items_complete(&history_items_from_frames(frames), None)
        .expect("history was validated before retention");
    let mut group_end_by_start = std::collections::BTreeMap::new();
    for group in transcript.tool_call_groups {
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
        .map(|frame| estimate_history_item_tokens(&frame.to_history_item()))
        .sum()
}

pub(super) fn fact_budget_tokens(context_window_tokens: u64) -> u64 {
    context_window_tokens
        .saturating_mul(15)
        .saturating_div(100)
        .clamp(512, 3_000)
}
