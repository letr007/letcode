use crate::model::ReasoningEffort;

pub(super) fn reasoning_effort(effort: &ReasoningEffort) -> String {
    match effort {
        ReasoningEffort::Minimal => "minimal".into(),
        ReasoningEffort::Low => "low".into(),
        ReasoningEffort::Medium => "medium".into(),
        ReasoningEffort::High => "high".into(),
        ReasoningEffort::Xhigh => "xhigh".into(),
        ReasoningEffort::Max => "max".into(),
        ReasoningEffort::Custom(value) => value.clone(),
        ReasoningEffort::None => "none".into(),
    }
}

pub(super) fn reasoning_summary(summary: crate::model::ReasoningSummary) -> &'static str {
    match summary {
        crate::model::ReasoningSummary::Auto => "auto",
        crate::model::ReasoningSummary::Concise => "concise",
        crate::model::ReasoningSummary::Detailed => "detailed",
    }
}

pub(super) fn text_verbosity(verbosity: crate::model::Verbosity) -> &'static str {
    match verbosity {
        crate::model::Verbosity::Low => "low",
        crate::model::Verbosity::Medium => "medium",
        crate::model::Verbosity::High => "high",
    }
}
