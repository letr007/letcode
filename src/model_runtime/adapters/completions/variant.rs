use serde::Serialize;

use super::super::errors::unsupported;
use super::super::wire::reasoning_effort;
use super::binding::CompletionsSettings;
use crate::model_runtime::{BindingFlavor, ModelFailure, ModelRequestInput, ReasoningEffort};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompletionsFlavor {
    Standard,
    DeepSeek,
    Qwen,
    Kimi,
    Glm,
    Doubao,
    Minimax,
}

impl CompletionsFlavor {
    pub(super) fn parse(flavor: &BindingFlavor) -> Option<Self> {
        match flavor.as_str() {
            "standard" => Some(Self::Standard),
            "deepseek" => Some(Self::DeepSeek),
            "qwen" => Some(Self::Qwen),
            "kimi" => Some(Self::Kimi),
            "glm" => Some(Self::Glm),
            "doubao" => Some(Self::Doubao),
            "minimax" => Some(Self::Minimax),
            _ => None,
        }
    }

    pub(super) fn replay_namespace(self) -> Option<&'static str> {
        match self {
            Self::Standard => None,
            Self::DeepSeek => Some("completions.deepseek"),
            Self::Qwen => Some("completions.qwen"),
            Self::Kimi => Some("completions.kimi"),
            Self::Glm => Some("completions.glm"),
            Self::Doubao => Some("completions.doubao"),
            Self::Minimax => Some("completions.minimax"),
        }
    }

    pub(super) fn for_model(model: &str) -> Self {
        let model = super::super::model_id::normalize(model);
        if model == "deepseek" || model.starts_with("deepseek-") {
            Self::DeepSeek
        } else if model == "qwen"
            || model.strip_prefix("qwen").is_some_and(|suffix| {
                suffix.starts_with('-') || suffix.starts_with(|ch: char| ch.is_ascii_digit())
            })
            || model == "qwq"
            || model.starts_with("qwq-")
        {
            Self::Qwen
        } else if model == "kimi" || model.starts_with("kimi-") {
            Self::Kimi
        } else if model == "glm" || model.starts_with("glm-") {
            Self::Glm
        } else if model == "doubao" || model.starts_with("doubao-") {
            Self::Doubao
        } else if model == "minimax" || model.starts_with("minimax-") {
            Self::Minimax
        } else {
            Self::Standard
        }
    }

    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::DeepSeek => "deepseek",
            Self::Qwen => "qwen",
            Self::Kimi => "kimi",
            Self::Glm => "glm",
            Self::Doubao => "doubao",
            Self::Minimax => "minimax",
        }
    }

    pub(super) fn reasoning_efforts(
        self,
        model: &str,
        settings: &CompletionsSettings,
    ) -> &'static [&'static str] {
        let model = super::super::model_id::normalize(model);
        match self {
            Self::Standard => REASONING_EFFORTS_DEFAULT,
            Self::DeepSeek | Self::Doubao => REASONING_EFFORTS_FULL,
            Self::Qwen => {
                if settings.thinking_budget.is_some() {
                    &[]
                } else {
                    REASONING_EFFORTS_DEFAULT
                }
            }
            Self::Kimi => {
                if model.starts_with("kimi-k3") {
                    REASONING_EFFORTS_LOW_HIGH_MAX
                } else if model.starts_with("kimi-k2.7") {
                    &[]
                } else {
                    REASONING_EFFORTS_NONE
                }
            }
            Self::Glm => {
                if model.starts_with("glm-5.2")
                    || model.starts_with("glm-5.3")
                    || model.starts_with("glm-5.4")
                {
                    REASONING_EFFORTS_LOW_HIGH_MAX
                } else {
                    REASONING_EFFORTS_NONE
                }
            }
            Self::Minimax => {
                if matches!(model.as_str(), "minimax-m4" | "minimax-m3.1-flash") {
                    REASONING_EFFORTS_LOW_TO_MAX
                } else {
                    REASONING_EFFORTS_NONE
                }
            }
        }
    }

    pub(super) fn quota_unavailable(self, code: &str) -> bool {
        match self {
            Self::Kimi => code.eq_ignore_ascii_case("exceeded_current_quota_error"),
            Self::Glm => matches!(code, "1113" | "1309" | "1310" | "1311" | "1314" | "1315"),
            _ => false,
        }
    }

    pub(super) fn request_options(
        self,
        settings: &CompletionsSettings,
        input: &ModelRequestInput,
    ) -> Result<VariantOptions, ModelFailure> {
        let intent = &input.generation.reasoning;
        let effort = intent
            .effort
            .as_ref()
            .map(|effort| reasoning_effort(Some(effort)));
        let disabled = effort.as_deref() == Some("none");
        let requested = intent.enabled || effort.is_some();
        let model = super::super::model_id::normalize(&input.control.model);
        let mut options = VariantOptions::default();
        match self {
            Self::Standard => options.reasoning_effort = effort,
            Self::DeepSeek => {
                options.reasoning_effort =
                    intent.effort.as_ref().and_then(deepseek_reasoning_effort);
                options.thinking =
                    requested.then(|| Thinking::new(if disabled { "disabled" } else { "enabled" }));
            }
            Self::Qwen => {
                if settings.thinking_budget == Some(0) && model.starts_with("qwen4-max") {
                    return Err(unsupported(
                        "thinking_budget",
                        "qwen4-max requires a positive thinking_budget",
                    ));
                }
                if settings.thinking_budget.is_some() && effort.is_some() {
                    return Err(unsupported(
                        "thinking_budget",
                        "Qwen thinking_budget and reasoning_effort are mutually exclusive",
                    ));
                }
                options.enable_thinking =
                    (requested || settings.thinking_budget.is_some()).then_some(!disabled);
                options.reasoning_effort = effort.filter(|_| !disabled);
                options.thinking_budget = settings.thinking_budget;
                options.preserve_thinking = Some(settings.preserve_thinking.unwrap_or(true));
            }
            Self::Kimi => {
                if model.starts_with("kimi-k3") {
                    if input
                        .generation
                        .temperature
                        .is_some_and(|value| value != 1.0)
                    {
                        return Err(unsupported(
                            "temperature",
                            "Kimi K3 requires temperature 1.0",
                        ));
                    }
                    if effort
                        .as_deref()
                        .is_some_and(|value| !matches!(value, "low" | "high" | "max"))
                    {
                        return Err(unsupported(
                            "reasoning_effort",
                            "Kimi K3 accepts low, high, or max",
                        ));
                    }
                    options.reasoning_effort = effort;
                } else {
                    if effort.is_some() && !disabled {
                        return Err(unsupported(
                            "reasoning_effort",
                            "Kimi K2 uses a thinking switch, not reasoning effort",
                        ));
                    }
                    if disabled && model.starts_with("kimi-k2.7") {
                        return Err(unsupported(
                            "reasoning_effort",
                            "Kimi K2.7 Code always thinks",
                        ));
                    }
                    options.thinking = Some(Thinking {
                        mode: if disabled { "disabled" } else { "enabled" },
                        keep: (!disabled).then_some("all"),
                        clear_thinking: None,
                    });
                }
            }
            Self::Glm => {
                let always_thinks = model.starts_with("glm-5.3") || model.starts_with("glm-5.4");
                if always_thinks
                    && effort
                        .as_deref()
                        .is_some_and(|value| !matches!(value, "low" | "high" | "max"))
                {
                    return Err(unsupported(
                        "reasoning_effort",
                        "this GLM model accepts low, high, or max",
                    ));
                }
                if effort.is_some() && !disabled && !(always_thinks || model.starts_with("glm-5.2"))
                {
                    return Err(unsupported(
                        "reasoning_effort",
                        "GLM reasoning effort requires a model supporting that parameter",
                    ));
                }
                options.reasoning_effort = effort.filter(|_| !disabled);
                options.thinking = Some(Thinking {
                    mode: if disabled { "disabled" } else { "enabled" },
                    keep: None,
                    clear_thinking: Some(settings.clear_thinking.unwrap_or(false)),
                });
            }
            Self::Doubao => {
                options.reasoning_effort = effort;
                options.thinking = requested.then(|| {
                    Thinking::new(
                        if disabled || options.reasoning_effort.as_deref() == Some("minimal") {
                            "disabled"
                        } else {
                            "enabled"
                        },
                    )
                });
            }
            Self::Minimax => {
                let always_thinks = matches!(model.as_str(), "minimax-m4" | "minimax-m3.1-flash");
                if disabled && always_thinks {
                    return Err(unsupported(
                        "reasoning_effort",
                        "this MiniMax model always thinks",
                    ));
                }
                if !disabled
                    && effort.as_deref().is_some_and(|value| {
                        !matches!(value, "low" | "medium" | "high" | "xhigh" | "max")
                    })
                {
                    return Err(unsupported(
                        "reasoning_effort",
                        "MiniMax accepts low, medium, high, xhigh, or max",
                    ));
                }
                if !disabled && effort.is_some() && model == "minimax-m3" {
                    return Err(unsupported(
                        "reasoning_effort",
                        "MiniMax-M3 does not support tuning thinking depth",
                    ));
                }
                options.thinking = requested
                    .then(|| Thinking::new(if disabled { "disabled" } else { "adaptive" }));
                options.reasoning_effort = effort.filter(|_| !disabled);
                options.reasoning_split = Some(true);
            }
        }
        Ok(options)
    }
}

const REASONING_EFFORTS_DEFAULT: &[&str] = &["none", "minimal", "low", "medium", "high", "xhigh"];
const REASONING_EFFORTS_FULL: &[&str] =
    &["none", "minimal", "low", "medium", "high", "xhigh", "max"];
const REASONING_EFFORTS_LOW_TO_MAX: &[&str] = &["low", "medium", "high", "xhigh", "max"];
const REASONING_EFFORTS_LOW_HIGH_MAX: &[&str] = &["low", "high", "max"];
const REASONING_EFFORTS_NONE: &[&str] = &["none"];

#[derive(Debug, Default, Serialize)]
pub(super) struct VariantOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) reasoning_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<Thinking>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable_thinking: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking_budget: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    preserve_thinking: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_split: Option<bool>,
}

#[derive(Debug, Serialize)]
struct Thinking {
    #[serde(rename = "type")]
    mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    keep: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clear_thinking: Option<bool>,
}

impl Thinking {
    fn new(mode: &'static str) -> Self {
        Self {
            mode,
            keep: None,
            clear_thinking: None,
        }
    }
}

fn deepseek_reasoning_effort(effort: &ReasoningEffort) -> Option<String> {
    match effort {
        ReasoningEffort::None => None,
        ReasoningEffort::Minimal | ReasoningEffort::Low => Some("low".into()),
        ReasoningEffort::Medium | ReasoningEffort::High | ReasoningEffort::Xhigh => {
            Some("high".into())
        }
        ReasoningEffort::Max => Some("max".into()),
        ReasoningEffort::Custom(value) => Some(value.clone()),
    }
}
