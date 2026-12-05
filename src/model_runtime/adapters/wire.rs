pub(super) fn reasoning_effort(effort: Option<&crate::model_runtime::ReasoningEffort>) -> String {
    match effort {
        Some(crate::model_runtime::ReasoningEffort::Minimal) => "minimal".into(),
        Some(crate::model_runtime::ReasoningEffort::Low) => "low".into(),
        Some(crate::model_runtime::ReasoningEffort::Medium) => "medium".into(),
        Some(crate::model_runtime::ReasoningEffort::High) => "high".into(),
        Some(crate::model_runtime::ReasoningEffort::Xhigh) => "xhigh".into(),
        Some(crate::model_runtime::ReasoningEffort::Max) => "max".into(),
        Some(crate::model_runtime::ReasoningEffort::Custom(value)) => value.clone(),
        Some(crate::model_runtime::ReasoningEffort::None) => "none".into(),
        None => "medium".into(),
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
