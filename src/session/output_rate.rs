use super::{SessionEvent, SessionTransportEvent};
use std::time::{Duration, Instant};

const MIN_DURATION: Duration = Duration::from_millis(500);
const UPDATE_INTERVAL: Duration = Duration::from_millis(250);

#[derive(Debug, Default)]
pub(crate) struct SessionOutputRate {
    sample: Option<Sample>,
    rate: Option<u64>,
}

#[derive(Debug)]
struct Sample {
    started_at: Instant,
    bytes: u64,
    smoothed: Option<f64>,
    updated_at: Option<Instant>,
}

impl Sample {
    fn new(now: Instant, previous: Option<u64>) -> Self {
        Self {
            started_at: now,
            bytes: 0,
            smoothed: previous.filter(|rate| *rate > 0).map(|rate| rate as f64),
            updated_at: None,
        }
    }
}

impl SessionOutputRate {
    pub(crate) fn new(rate: Option<u64>) -> Self {
        Self { sample: None, rate }
    }

    pub(crate) fn rate(&self) -> Option<u64> {
        self.rate
    }

    pub(crate) fn sampling(&self) -> bool {
        self.sample.is_some()
    }

    pub(crate) fn observe(&mut self, event: &SessionTransportEvent, now: Instant) {
        use SessionTransportEvent::*;
        match event {
            PreparedTokenUsage(_) | RetryStarted(_) => self.begin(now),
            UserMessage(_) | TurnFinished { .. } | Error(_) | Done | RetryScheduled(_) => {
                self.sample = None;
            }
            AssistantDelta(delta) => self.update(&delta.delta, now),
            ReasoningDelta(delta) => self.update(&delta.delta, now),
            ToolPending(tool) => self.update(&tool.name, now),
            ToolStarted(tool) => self.arguments(tool.arguments.as_deref(), now),
            TokenUsage(usage) => self.finish(usage.output_tokens, usage.output_duration_ms, now),
            SessionStarted { .. } | SessionResumed { .. } => *self = Self::default(),
            _ => {}
        }
    }

    pub(crate) fn observe_child(&mut self, event: &SessionEvent, now: Instant) {
        use SessionEvent::*;
        match event {
            TokenUsage(usage) if usage.prepared => self.begin(now),
            RetryStarted(_) => self.begin(now),
            UserMessage(_)
            | TurnFinished { .. }
            | Error(_)
            | Interrupted
            | Done
            | RetryScheduled(_) => {
                self.sample = None;
            }
            AssistantDelta(delta) => self.update(&delta.delta, now),
            ReasoningDelta(delta) => self.update(&delta.delta, now),
            ToolPending(tool) => self.update(&tool.name, now),
            ToolStarted(tool) => self.arguments(tool.arguments.as_deref(), now),
            TokenUsage(usage) => self.finish(usage.output_tokens, usage.output_duration_ms, now),
            _ => {}
        }
    }

    fn begin(&mut self, now: Instant) {
        self.sample = Some(Sample::new(now, self.rate));
    }

    fn arguments(&mut self, arguments: Option<&str>, now: Instant) {
        if self.sampling()
            && let Some(arguments) = arguments
        {
            self.update(arguments, now);
        }
    }

    fn update(&mut self, delta: &str, now: Instant) {
        let sample = self
            .sample
            .get_or_insert_with(|| Sample::new(now, self.rate));
        sample.bytes = sample.bytes.saturating_add(delta.len() as u64);
        let elapsed = now.saturating_duration_since(sample.started_at);
        if elapsed < MIN_DURATION
            || sample
                .updated_at
                .is_some_and(|last| now.saturating_duration_since(last) < UPDATE_INTERVAL)
        {
            return;
        }
        let estimate = sample.bytes.div_ceil(3) as f64 / elapsed.as_secs_f64();
        let rate = match sample.smoothed {
            Some(previous) => (previous * 0.75 + estimate * 0.25).min(previous * 2.0),
            None => estimate,
        };
        sample.smoothed = Some(rate);
        sample.updated_at = Some(now);
        self.rate = Some(rate.round() as u64);
    }

    fn finish(&mut self, tokens: u64, duration_ms: Option<u64>, now: Instant) {
        let sample = self.sample.take();
        let elapsed = duration_ms
            .map(Duration::from_millis)
            .or_else(|| sample.map(|sample| now.saturating_duration_since(sample.started_at)));
        if tokens > 0
            && let Some(elapsed) = elapsed
            && elapsed >= MIN_DURATION
        {
            self.rate = Some((tokens as f64 / elapsed.as_secs_f64()).round() as u64);
        }
    }
}
