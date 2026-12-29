use super::*;
use crate::event_store::{TurnFinalizedEvent, TurnStartedEvent};

fn record(ms: u128, event: TranscriptEvent) -> TranscriptRecord {
    TranscriptRecord {
        session_id: "timing".into(),
        sequence: ms as u64,
        timestamp_ms: ms,
        context_branch_id: None,
        event,
    }
}

#[test]
fn overlapping_requests_count_once_until_resolution_or_interruption() {
    let mut timing = TurnTiming::new(1_000);
    timing.set_waiting(true, 2_000);
    timing.set_waiting(true, 3_000);
    timing.set_waiting(false, 4_000);
    timing.set_waiting(true, 5_000);
    assert_eq!(timing.wait_ms(5_500), 2_500);
    timing.finish(TurnOutcome::Interrupted, 6_000);
    assert_eq!(timing.elapsed_ms(12_000), 5_000);
    assert_eq!(timing.wait_ms(12_000), 3_000);
    assert_eq!(timing.waiting_since_ms, None);
}

#[test]
fn history_pairs_turn_boundaries_and_omits_unknown_durations() {
    let mut history = TurnHistory::default();
    let start = || TranscriptEvent::TurnStarted(TurnStartedEvent { turn_id: 2 });
    let done = |turn_id| {
        TranscriptEvent::TurnFinalized(TurnFinalizedEvent {
            turn_id,
            outcome: "completed".into(),
            waiting_ms: Some(300),
            tool_call_count: 1,
            continuation_count: 0,
            write_effects: 0,
            validation_effects: 0,
            failed_validation_effects: 0,
            validation_advisory_emitted: false,
        })
    };
    assert!(history.apply(&record(500, done(2))).is_none());
    history.apply(&record(1_000, start()));
    assert!(history.apply(&record(1_500, done(1))).is_none());
    let timing = history.apply(&record(2_000, done(2))).unwrap();
    assert_eq!(timing.elapsed_ms(4_000), 1_000);
    assert_eq!(timing.waiting_ms, 300);
    assert_eq!(timing.outcome, Some(TurnOutcome::Completed));
    history.apply(&record(3_000, start()));
    assert!(history.apply(&record(2_900, done(2))).is_none());
    history.apply(&record(3_000, start()));
    let recovery = TranscriptEvent::TurnInterrupted {
        turn_id: Some(2),
        waiting_ms: None,
        failed: false,
    };
    assert!(history.apply(&record(90_000, recovery)).is_none());
}
