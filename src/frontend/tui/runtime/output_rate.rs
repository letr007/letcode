use super::*;
use crate::session::SessionOutputRate;

impl TuiRuntime {
    pub(super) fn observe_output_rate_transport_event(
        &mut self,
        event: &SessionTransportEvent,
        now: Instant,
    ) {
        let child = match event {
            SessionTransportEvent::ChildSessionEvent {
                child_session_id, ..
            } => Some(child_session_id.as_str()),
            _ => None,
        };
        let index = self
            .output_rate_samples
            .iter()
            .position(|s| s.child_session_id.as_deref() == child);
        let mut fresh;
        let meter = if let Some(index) = index {
            &mut self.output_rate_samples[index].meter
        } else {
            let previous = match child {
                Some(id) => self.state.child_output_token_rate(id),
                None => self.state.output_token_rate,
            };
            fresh = SessionOutputRate::new(previous);
            &mut fresh
        };
        let previous = meter.rate();
        match event {
            SessionTransportEvent::ChildSessionEvent { event, .. } => {
                meter.observe_child(event, now)
            }
            _ => meter.observe(event, now),
        }
        let rate = meter.rate();
        match (index, meter.sampling()) {
            (Some(index), false) => {
                self.output_rate_samples.swap_remove(index);
            }
            (None, true) => {
                let meter = std::mem::take(meter);
                self.output_rate_samples.push(OutputRateSample {
                    child_session_id: child.map(str::to_owned),
                    meter,
                });
            }
            _ => {}
        }
        if rate != previous {
            if let Some(id) = child {
                self.state.set_child_output_token_rate(id, rate);
            } else {
                self.state.set_output_token_rate(rate);
            }
        }
    }

    pub(super) fn sample_output_rate_graph(&mut self, now: Instant) {
        const SAMPLE_INTERVAL: Duration = Duration::from_millis(500);
        if self
            .last_output_rate_graph_sample_at
            .is_some_and(|last| now.saturating_duration_since(last) < SAMPLE_INTERVAL)
        {
            return;
        }
        self.last_output_rate_graph_sample_at = Some(now);
        let rate = if self.session_turn_active {
            self.state.active_output_token_rate()
        } else {
            None
        };
        self.state.push_output_rate_graph_sample(rate);
    }
}
