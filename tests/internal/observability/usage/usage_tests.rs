use super::*;
use crate::agent::{
    LlmRequestTelemetry, LlmRequestTelemetryPhase, ProviderUsageCompleteness, TokenUsageEstimate,
};
use crate::configuration::ApiProtocol;
use crate::event_store::{TurnStartedEvent, child_sessions_dir};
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
        duration_ms: None,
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
        cache_write_tokens: usage.as_ref().map(|_| 5),
        usage,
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
    let sink = crate::event_store::sync_failing_sink(Arc::clone(&calls));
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
            unknown_cache_input_tokens: 0,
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

#[test]
fn usage_counts_only_committed_turns_and_reports_a_corrupt_commit() {
    use crate::event_store::archive_index;
    let source = tempfile::tempdir().unwrap();
    let mut writer = TranscriptRecorder::create(source.path()).unwrap();
    record_request(&mut writer, Some(usage(17, 2, 4)));
    writer
        .append_transaction(vec![
            (
                TranscriptEvent::UserMessage {
                    content: "hello".into(),
                },
                None,
            ),
            (
                TranscriptEvent::TurnStarted(TurnStartedEvent { turn_id: 1 }),
                None,
            ),
        ])
        .unwrap();
    let journal = fs::read_to_string(writer.path())
        .unwrap()
        .lines()
        .collect::<Vec<_>>()
        .join("\r\n");
    let (pending, commit) = journal.rsplit_once("\r\n").unwrap();
    let mut invalid: serde_json::Value = serde_json::from_str(commit).unwrap();
    invalid["transaction_count"] = 1.into();

    let stats = |content: &str, archived: bool| {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        if archived {
            archive_index::ensure_archive_subdirs(root).unwrap();
            let archive = archive_index::transcript_path(root, writer.session_id());
            fs::write(archive, zstd::encode_all(content.as_bytes(), 1).unwrap()).unwrap();
        } else {
            fs::write(root.join(writer.path().file_name().unwrap()), content).unwrap();
        }
        usage_stats(
            root,
            &UsageStatsQuery {
                since_ms: None,
                until_ms: crate::event_store::unix_timestamp_ms() + HOUR_MS,
                utc_offset_minutes: 0,
                workspace: None,
            },
        )
    };

    for archived in [false, true] {
        let before = stats(pending, archived).unwrap();
        assert_eq!((before.total.requests, before.turns), (1, 0));
        let after = stats(&journal, archived).unwrap();
        assert_eq!((after.total.requests, after.turns), (1, 1));
        assert!(stats(&format!("{pending}\r\n{invalid}\r\n"), archived).is_err());
    }
    let partial = format!("{journal}\r\n{{");
    assert_eq!(stats(&partial, false).unwrap().turns, 1);
    assert!(stats(&partial, true).is_err());
}

#[test]
fn reported_usage_survives_retry_interruption_and_archive_changes() {
    use crate::event_store::archive_index;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut writer = TranscriptRecorder::create(root).unwrap();
    writer.record_session_workspace("/work").unwrap();
    let mut failed = telemetry(LlmRequestTelemetryPhase::Failed, Some(usage(11, 0, 3)));
    failed.usage_completeness = ProviderUsageCompleteness::CacheDetailsMissing;
    writer.record_llm_request_telemetry(failed).unwrap();
    let report = || {
        usage_report(
            root,
            Some("/work".into()),
            0,
            crate::event_store::unix_timestamp_ms(),
        )
        .unwrap()
    };
    let initial = report();
    assert_eq!(initial.all.total.requests, 1);
    assert_eq!(initial.all.total.unknown_cache_input_tokens, 11);

    let mut interrupted = telemetry(LlmRequestTelemetryPhase::Interrupted, Some(usage(15, 9, 2)));
    interrupted.attempt = 2;
    writer.record_llm_request_telemetry(interrupted).unwrap();
    let mut recovered = telemetry(LlmRequestTelemetryPhase::Completed, Some(usage(19, 13, 7)));
    recovered.logical_request_id = "turn-1-iteration-2".into();
    recovered.iteration = 2;
    writer.record_llm_request_telemetry(recovered).unwrap();

    let live = writer.path().to_owned();
    let archive = archive_index::transcript_path(root, writer.session_id());
    drop(writer);
    let total = report().all.total;
    assert_eq!(total.requests, 3);
    assert_eq!(total.input_tokens, 45);
    assert_eq!(total.output_tokens, 12);
    assert_eq!(total.cached_input_tokens, 22);
    assert_eq!(total.unknown_cache_input_tokens, 11);

    archive_index::ensure_archive_subdirs(root).unwrap();
    fs::write(
        &archive,
        zstd::encode_all(fs::File::open(&live).unwrap(), 1).unwrap(),
    )
    .unwrap();
    assert_eq!(report().all.total, total);
    fs::remove_file(&live).unwrap();
    assert_eq!(report().workspace.unwrap().total, total);
    fs::write(
        &live,
        zstd::decode_all(fs::File::open(&archive).unwrap()).unwrap(),
    )
    .unwrap();
    fs::remove_file(archive).unwrap();
    assert_eq!(report().all.total, total);
    fs::remove_file(live).unwrap();
    assert_eq!(report().all.total, TokenUsage::default());
}
