use crate::event_store::{TranscriptEvent, TranscriptRecord, unix_timestamp_ms};
use crate::session::TurnOutcome;

pub(crate) fn now_ms() -> u64 {
    unix_timestamp_ms() as u64
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct TurnTiming {
    pub started_at_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    pub waiting_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting_since_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<TurnOutcome>,
}

impl TurnTiming {
    pub(crate) fn new(started_at_ms: u64) -> Self {
        Self {
            started_at_ms,
            finished_at_ms: None,
            waiting_ms: 0,
            waiting_since_ms: None,
            outcome: None,
        }
    }

    pub(crate) fn elapsed_ms(&self, now: u64) -> u64 {
        self.finished_at_ms
            .unwrap_or(now)
            .saturating_sub(self.started_at_ms)
    }

    pub(crate) fn wait_ms(&self, now: u64) -> u64 {
        let current = self
            .waiting_since_ms
            .map_or(0, |since| now.saturating_sub(since));
        self.waiting_ms
            .saturating_add(current)
            .min(self.elapsed_ms(now))
    }

    pub(crate) fn set_waiting(&mut self, waiting: bool, now: u64) {
        if waiting {
            self.waiting_since_ms.get_or_insert(now);
        } else {
            self.waiting_ms = self.wait_ms(now);
            self.waiting_since_ms = None;
        }
    }

    pub(crate) fn finish(&mut self, outcome: TurnOutcome, now: u64) {
        self.set_waiting(false, now);
        self.finished_at_ms = Some(now.max(self.started_at_ms));
        self.outcome = Some(outcome);
    }
}

#[derive(Default)]
pub(crate) struct TurnHistory {
    active: Option<(u64, TurnTiming)>,
}

impl TurnHistory {
    pub(crate) fn apply(&mut self, record: &TranscriptRecord) -> Option<TurnTiming> {
        let timestamp = u64::try_from(record.timestamp_ms).ok().filter(|ms| *ms > 0);
        let (turn_id, outcome, waiting_ms) = match &record.event {
            TranscriptEvent::TurnStarted(event) => {
                self.active = timestamp.map(|ms| (event.turn_id, TurnTiming::new(ms)));
                return None;
            }
            TranscriptEvent::TurnFinalized(event) => {
                let outcome = match event.outcome.as_str() {
                    "completed" => TurnOutcome::Completed,
                    "failed" => TurnOutcome::Failed,
                    "interrupted" => TurnOutcome::Interrupted,
                    "aborted" => TurnOutcome::Aborted,
                    _ => return None,
                };
                (Some(event.turn_id), outcome, event.waiting_ms)
            }
            TranscriptEvent::TurnInterrupted {
                turn_id,
                failed,
                waiting_ms,
            } => {
                // Recovery records the interruption at reopen, not at the actual stop.
                if waiting_ms.is_none() {
                    if turn_id.is_none() || turn_id == &self.active.map(|(id, _)| id) {
                        self.active = None;
                    }
                    return None;
                }
                (
                    *turn_id,
                    if *failed {
                        TurnOutcome::Failed
                    } else {
                        TurnOutcome::Interrupted
                    },
                    *waiting_ms,
                )
            }
            _ => return None,
        };
        let (id, mut timing) = self.active?;
        if turn_id.is_some_and(|value| value != id) {
            return None;
        }
        self.active = None;
        let end = timestamp.filter(|ms| *ms >= timing.started_at_ms)?;
        timing.waiting_ms = waiting_ms.unwrap_or_default();
        timing.finish(outcome, end);
        Some(timing)
    }
}

#[cfg(test)]
#[path = "../../tests/internal/projection/timing_tests.rs"]
mod tests;
