use crate::projection::timing::TurnTiming;
use crate::session::TurnOutcome;

use super::{i18n::Translator, measure::display_width};

pub(super) const SLOW_MS: u64 = 3_000;

pub(super) fn live_duration(ms: u64) -> String {
    let seconds = ms / 1_000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {:02}s", seconds / 60, seconds % 60),
        _ => format!(
            "{}h {:02}m {:02}s",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        ),
    }
}

pub(super) fn finished_duration(ms: u64) -> String {
    if ms < 1_000 {
        "<1s".into()
    } else {
        live_duration(ms)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TurnSummary {
    pub outcome: TurnOutcome,
    pub timing: Option<TurnTiming>,
    pub has_process: bool,
    pub expanded: bool,
}

impl TurnSummary {
    pub(super) fn visible(self, result: bool) -> bool {
        (result && (self.has_process || self.outcome != TurnOutcome::Completed))
            || self.timing.is_some_and(|timing| {
                self.outcome != TurnOutcome::Completed || timing.elapsed_ms(0) >= SLOW_MS
            })
    }

    pub(super) fn label(self, result: bool, translator: &Translator, width: usize) -> String {
        let toggle = result && self.has_process;
        let mut text = String::new();
        if toggle {
            text.push_str(if self.expanded { "▴ " } else { "▸ " });
        }
        let status = match self.outcome {
            TurnOutcome::Interrupted => "status.interrupted",
            TurnOutcome::Failed => "status.failed",
            TurnOutcome::Aborted => "timing.aborted",
            TurnOutcome::Completed => "timing.elapsed",
        };
        if let Some(timing) = self.timing {
            let status = translator.t(status);
            let duration = finished_duration(timing.elapsed_ms(0));
            if display_width(&text) + display_width(&status) + 1 + duration.len() > width {
                return format!("{text}{duration} · {status}");
            }
            text.push_str(&status);
            text.push(' ');
            text.push_str(&duration);
            if timing.waiting_ms > 0 {
                text.push_str(" · ");
                text.push_str(&translator.t("timing.waited"));
                text.push(' ');
                text.push_str(&finished_duration(timing.waiting_ms));
            }
        } else if self.outcome != TurnOutcome::Completed {
            text.push_str(&translator.t(status));
        }
        if toggle {
            if self.timing.is_some() || self.outcome != TurnOutcome::Completed {
                text.push_str(" · ");
            }
            text.push_str(&translator.t(if self.expanded {
                "timing.collapse"
            } else {
                "timing.process"
            }));
        }
        if toggle
            && self.expanded
            && let Some(timing) = self.timing
            && let Some(start) = super::render::local_timestamp(timing.started_at_ms)
            && let Some(end) = timing
                .finished_at_ms
                .and_then(super::render::local_timestamp)
        {
            let stamp = |value: &libc::tm| {
                format!(
                    "{:02}:{:02}:{:02}",
                    value.tm_hour, value.tm_min, value.tm_sec
                )
            };
            let range = if (start.tm_year, start.tm_yday) == (end.tm_year, end.tm_yday) {
                format!(" · {}–{}", stamp(&start), stamp(&end))
            } else {
                format!(
                    " · {:02}-{:02} {} – {:02}-{:02} {}",
                    start.tm_mon + 1,
                    start.tm_mday,
                    stamp(&start),
                    end.tm_mon + 1,
                    end.tm_mday,
                    stamp(&end)
                )
            };
            if display_width(&text) + display_width(&range) <= width {
                text.push_str(&range);
            }
        }
        text
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ToolTiming {
    pub started_at_ms: Option<u64>,
    pub finished_at_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    pub live: bool,
}

impl ToolTiming {
    pub(super) fn start(record_ms: Option<u64>) -> Self {
        Self {
            started_at_ms: Some(record_ms.unwrap_or_else(crate::projection::timing::now_ms))
                .filter(|&ts| ts > 0),
            live: record_ms.is_none(),
            ..Self::default()
        }
    }

    pub(super) fn finish(&mut self, record_ms: Option<u64>) {
        self.live = false;
        self.finished_at_ms =
            Some(record_ms.unwrap_or_else(crate::projection::timing::now_ms)).filter(|&ts| ts > 0);
    }

    pub(super) fn include(&mut self, other: Self) {
        self.started_at_ms = self
            .started_at_ms
            .zip(other.started_at_ms)
            .map(|(a, b)| a.min(b));
        self.finished_at_ms = self
            .finished_at_ms
            .zip(other.finished_at_ms)
            .map(|(a, b)| a.max(b));
        self.duration_ms = None;
        self.live |= other.live;
    }

    pub(super) fn label(self, failed: bool, show_live: bool) -> Option<String> {
        if self.live {
            let ms = crate::projection::timing::now_ms().saturating_sub(self.started_at_ms?);
            return (show_live || ms >= SLOW_MS).then(|| live_duration(ms));
        }
        let ms = self
            .duration_ms
            .or_else(|| self.finished_at_ms?.checked_sub(self.started_at_ms?))?;
        (failed || ms >= SLOW_MS).then(|| finished_duration(ms))
    }
}
