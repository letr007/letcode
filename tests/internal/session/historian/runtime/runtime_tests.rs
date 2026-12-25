use super::*;
use crate::agent::historian::FailureClass;

fn quiet_sender() -> SubagentEventSender {
    SubagentEventSender::new(
        Arc::new(|_| Ok(())),
        Arc::new(|_| Ok(())),
        Arc::new(|_, _, _, _, _, _| Box::pin(async { Ok(String::new()) })),
    )
}

fn runtime(dir: &std::path::Path) -> HistorianRuntime {
    let recorder = TranscriptRecorder::create(dir).expect("recorder");
    HistorianRuntime::new(
        SubagentPool::new(),
        dir.to_path_buf(),
        Arc::new(Mutex::new(recorder)),
        quiet_sender(),
        Arc::new(|_: HistorianOutput| {}),
    )
}

#[test]
fn pass_limit_only_shrinks_as_oversized_rejections_repeat() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime(dir.path());
    assert_eq!(runtime.pass_limit(), None);
    runtime.reduce_pass_limit(600);
    assert_eq!(runtime.pass_limit(), Some(300));
    runtime.reduce_pass_limit(600);
    assert_eq!(runtime.pass_limit(), Some(300));
    runtime.reduce_pass_limit(80);
    assert_eq!(runtime.pass_limit(), Some(40));
    runtime.reduce_pass_limit(1);
    assert_eq!(runtime.pass_limit(), Some(1));
}

#[test]
fn a_published_pass_forgets_the_ceiling() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime(dir.path());
    runtime.reduce_pass_limit(600);
    assert_eq!(runtime.pass_limit(), Some(300));
    runtime.clear_pass_limit();
    assert_eq!(runtime.pass_limit(), None);
}

#[test]
fn failure_tracking_is_scoped_to_the_failing_region() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime(dir.path());
    assert!(!runtime.exhausted(Some("raw:1")));
    for _ in 0..MAX_HISTORIAN_ATTEMPTS {
        runtime.record_failure(HistorianFailure {
            first_source_id: Some("raw:1".into()),
            source_len: 600,
            class: FailureClass::Contract,
            failed_model: None,
            is_fallback: false,
            attempts: 0,
            failed_at: Instant::now(),
            message: "cancelled".into(),
        });
    }
    assert_eq!(
        runtime.failure().map(|failure| failure.attempts),
        Some(MAX_HISTORIAN_ATTEMPTS)
    );
    assert_eq!(
        runtime.failure().map(|failure| failure.source_len),
        Some(600)
    );
    // The region that keeps failing stops being re-issued; a later region is
    // still worth an attempt.
    assert!(runtime.exhausted(Some("raw:1")));
    assert!(!runtime.exhausted(Some("raw:9")));
    assert!(!runtime.exhausted(None));
    runtime.clear_failure();
    assert!(runtime.failure().is_none());
    assert!(!runtime.exhausted(Some("raw:1")));
}

#[test]
fn a_parked_region_is_offered_again_after_the_cooldown() {
    let dir = tempfile::tempdir().expect("temp dir");
    let runtime = runtime(dir.path());
    let failure = |at: Instant| HistorianFailure {
        first_source_id: Some("raw:1".into()),
        source_len: 600,
        class: FailureClass::Transport,
        failed_model: None,
        is_fallback: false,
        attempts: 0,
        failed_at: at,
        message: "cancelled".into(),
    };
    runtime.record_failure(failure(Instant::now()));
    let current = runtime.failure().unwrap();
    assert!(current.defer_background_retry(Some("raw:1")));
    assert!(!current.defer_background_retry(Some("raw:2")));
    runtime.clear_failure();
    // A stale series does not carry over: this attempt starts a new one.
    runtime.record_failure(failure(Instant::now() - HISTORIAN_RETRY_COOLDOWN));
    assert!(
        !runtime
            .failure()
            .unwrap()
            .defer_background_retry(Some("raw:1"))
    );
    assert_eq!(runtime.failure().map(|failure| failure.attempts), Some(1));
    assert!(!runtime.exhausted(Some("raw:1")));
    runtime.record_failure(failure(Instant::now()));
    runtime.record_failure(failure(Instant::now()));
    assert_eq!(
        runtime.failure().map(|failure| failure.attempts),
        Some(2),
        "the region is offered again instead of staying parked for the session"
    );
    runtime.record_failure(failure(Instant::now()));
    assert_eq!(
        runtime.failure().map(|failure| failure.attempts),
        Some(MAX_HISTORIAN_ATTEMPTS)
    );
    assert!(runtime.exhausted(Some("raw:1")));
}

#[test]
fn historian_overflow_shrinks_first_and_cancellation_disarms_the_retry() {
    let dir = tempfile::tempdir().unwrap();
    let runtime = runtime(dir.path());
    let route = crate::configuration::ModelRoute::new("test", "small");
    let failure = HistorianFailure {
        first_source_id: Some("raw:1".into()),
        source_len: 10,
        class: FailureClass::Overflow,
        failed_model: Some(route.clone()),
        is_fallback: false,
        attempts: 0,
        failed_at: Instant::now(),
        message: "context_too_large".into(),
    };
    runtime.record_failure(failure.clone());
    assert!(runtime.failure().unwrap().fallback_candidate().is_none());
    runtime.record_failure(HistorianFailure {
        source_len: 5,
        ..failure
    });
    assert_eq!(
        runtime.failure().unwrap().fallback_candidate(),
        Some(&route)
    );
    runtime.cancel();
    assert!(runtime.failure().unwrap().fallback_candidate().is_none());
}
