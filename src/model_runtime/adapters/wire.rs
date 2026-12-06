use crate::model_runtime::ReasoningEffort;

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

pub(super) fn reasoning_summary(summary: crate::model_runtime::ReasoningSummary) -> &'static str {
    match summary {
        crate::model_runtime::ReasoningSummary::Auto => "auto",
        crate::model_runtime::ReasoningSummary::Concise => "concise",
        crate::model_runtime::ReasoningSummary::Detailed => "detailed",
    }
}

pub(super) fn text_verbosity(verbosity: crate::model_runtime::Verbosity) -> &'static str {
    match verbosity {
        crate::model_runtime::Verbosity::Low => "low",
        crate::model_runtime::Verbosity::Medium => "medium",
        crate::model_runtime::Verbosity::High => "high",
    }
}
