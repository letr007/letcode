use super::*;
use crate::agent::{
    LlmRequestTelemetry, LlmRequestTelemetryPhase, ProviderUsageCompleteness, TokenUsageEstimate,
};
use crate::configuration::ApiProtocol;
use crate::event_store::TurnStartedEvent;
use crate::session::TranscriptRecorder;
use std::sync::Arc;

fn telemetry(
    phase: LlmRequestTelemetryPhase,
    usage: Option<TokenUsageEstimate>,
) -> LlmRequestTelemetry {
    LlmRequestTelemetry {
        logical_request_id: "turn-1-iteration-1".into(),
        turn_id: 1,
        iteration: 1,
        attempt: 1,
        phase,
        model: "test-model".into(),
        protocol: ApiProtocol::Anthropic,
        context_window_tokens: 1_000,
        input_budget_tokens: 800,
        estimated_request_tokens: 0,
        estimated_prelude_tokens: 0,
        estimated_protected_tokens: 0,
        protected_safe_ceiling_tokens: 0,
        protected_reserve_tokens: 0,
        estimated_unaddressable_protected_tokens: 0,
        estimated_retained_history_tokens: 0,
        estimated_tools_tokens: 0,
        estimated_required_fallback_tokens: 0,
        original_history_items: 0,
        retained_history_items: 0,
        dropped_history_items: 0,
        truncated: false,
        prompt_segment_count: 0,
        prompt_contributor_count: 0,
        prompt_composition: Vec::new(),
        prompt_stable_prefix_hash: None,
        cache_first_volatile_index: None,
        cache_configured: false,
        cache_hint_serialized: false,
        cache_retention_sent: None,
        cache_stable_prefix_segments: 0,
        cache_stable_prompt_tokens: 0,
        cache_volatile_prompt_tokens: 0,
        cacheable_prefix_tokens: 0,
        cache_stable_after_boundary_tokens: 0,
        local_prefix_fingerprint: None,
        routing_key: None,
        tool_call_count_before: 0,
        tool_definitions_count: 0,
        adjacent_lcp_units: None,
        adjacent_lcp_bytes: None,
        adjacent_lcp_estimated_tokens: None,
        current_unit_count: 0,
        first_breaker: None,
        cohort_comparable: false,
        cohort_changed: false,
        usage_completeness: if usage.is_some() {
            ProviderUsageCompleteness::Complete
        } else {
            ProviderUsageCompleteness::UsageMissing
        },
        usage,
        cache_write_tokens: Some(5),
        provider_response_id: None,
        error_class: None,
    }
}

fn usage(input_tokens: u64, cached_tokens: u64, output_tokens: u64) -> TokenUsageEstimate {
    TokenUsageEstimate {
        used_tokens: input_tokens + output_tokens,
        context_window_tokens: 1_000,
        input_tokens,
        output_tokens,
        cached_tokens,
    }
}

fn record_request(recorder: &mut TranscriptRecorder, usage: Option<TokenUsageEstimate>) {
    let prepared = telemetry(LlmRequestTelemetryPhase::Prepared, None);
    recorder.record_llm_request_telemetry(prepared).unwrap();
    let completed = telemetry(LlmRequestTelemetryPhase::Completed, usage);
    recorder.record_llm_request_telemetry(completed).unwrap();
}

#[test]
fn standalone_request_telemetry_flushes_each_record() {
    let calls = Arc::default();
    let sink = crate::event_store::tests::sync_failing_sink(Arc::clone(&calls));
    let mut recorder = TranscriptRecorder::with_sink_for_test(sink);
    record_request(&mut recorder, None);
    assert_eq!(*calls.lock().unwrap(), ["write", "flush", "write", "flush"]);
}

#[test]
fn child_usage_counts_toward_the_parent_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path();

    let mut child = TranscriptRecorder::create(child_sessions_dir(base)).unwrap();
    child
        .record_turn_started(TurnStartedEvent { turn_id: 1 })
        .unwrap();
    record_request(&mut child, Some(usage(50, 0, 5)));

    let mut parent = TranscriptRecorder::create(base).unwrap();
    parent.record_session_workspace("/work").unwrap();
    parent
        .record_turn_started(TurnStartedEvent { turn_id: 1 })
        .unwrap();
    record_request(&mut parent, Some(usage(100, 40, 10)));
    record_request(&mut parent, None);
    parent
        .record_subagent_started(
            "run-1",
            parent.session_id().to_string(),
            "root",
            child.session_id().to_string(),
            "explorer",
            "explore",
            1,
        )
        .unwrap();

    let mut other = TranscriptRecorder::create(base).unwrap();
    other.record_session_workspace("/other").unwrap();
    record_request(&mut other, Some(usage(7, 0, 1)));

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let query = UsageStatsQuery {
        since_ms: None,
        until_ms: now_ms + HOUR_MS,
        utc_offset_minutes: 0,
        workspace: Some("/work".into()),
    };
    let stats = usage_stats(base, &query).unwrap();

    assert_eq!(
        stats.total,
        TokenUsage {
            requests: 3,
            unreported_requests: 1,
            input_tokens: 150,
            cached_input_tokens: 40,
            cache_write_tokens: 10,
            output_tokens: 15,
        }
    );
    assert_eq!(stats.turns, 1);
    assert_eq!(stats.sessions, 1);
    assert_eq!(stats.current_streak_days, 1);
    assert_eq!(stats.workspaces.len(), 1);
    assert_eq!(stats.workspaces[0].workspace.as_deref(), Some("/work"));

    let all = usage_stats(
        base,
        &UsageStatsQuery {
            workspace: None,
            ..query
        },
    )
    .unwrap();
    assert_eq!(all.total.input_tokens, 157);
    assert_eq!(all.sessions, 2);
}
