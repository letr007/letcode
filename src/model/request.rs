use super::{OpaqueReplayState, service_tier};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

/// Typed, provider-neutral semantic request input.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequestInput {
    pub control: RequestControl,
    pub segments: Vec<ControlSegment>,
    pub segment_origins: Vec<String>,
    pub messages: Vec<ModelMessage>,
    pub message_origins: Vec<String>,
    pub tools: Vec<ToolDefinition>,
    pub generation: GenerationSettings,
    pub cache: CacheIntent,
}

impl ModelRequestInput {
    pub fn new(model: impl Into<String>, messages: Vec<ModelMessage>) -> Self {
        Self {
            control: RequestControl::new(model),
            segments: Vec::new(),
            segment_origins: Vec::new(),
            messages,
            message_origins: Vec::new(),
            tools: Vec::new(),
            generation: GenerationSettings::default(),
            cache: CacheIntent::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestControl {
    pub model: String,
    pub stream: bool,
}

impl RequestControl {
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            stream: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlSegment {
    pub kind: ControlSegmentKind,
    pub text: String,
}

impl ControlSegment {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            kind: ControlSegmentKind::System,
            text: text.into(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSegmentKind {
    System,
    Developer,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelMessage {
    pub role: MessageRole,
    pub content: Vec<ContentPart>,
}

impl ModelMessage {
    pub fn text(role: MessageRole, text: impl Into<String>) -> Self {
        Self {
            role,
            content: vec![ContentPart::Text(text.into())],
        }
    }

    #[cfg(test)]
    pub fn user_image(media_type: impl Into<String>, data: impl Into<Vec<u8>>) -> Self {
        Self {
            role: MessageRole::User,
            content: vec![ContentPart::Image {
                media_type: media_type.into(),
                data: data.into(),
            }],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageRole {
    User,
    Assistant,
    Tool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContentPart {
    HostedTool(Box<super::HostedToolCall>),
    MessageBoundary {
        item_id: String,
        phase: Option<String>,
    },
    Text(String),
    Image {
        media_type: String,
        data: Vec<u8>,
    },
    File {
        filename: String,
        media_type: String,
        data: Vec<u8>,
    },
    Reasoning {
        item_id: String,
        text: String,
        replay: Option<OpaqueReplayState>,
        progress_update: bool,
    },
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
    ToolResult {
        id: String,
        content: Vec<ContentPart>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
    pub strict: bool,
    pub async_call: bool,
}

impl ToolDefinition {
    #[cfg(test)]
    pub fn new(name: impl Into<String>, description: impl Into<String>, parameters: Value) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
            strict: true,
            async_call: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StablePrefixMetadata {
    pub segment_count: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GenerationSettings {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub max_output_tokens: Option<u32>,
    pub stop_sequences: Vec<String>,
    pub reasoning: ReasoningIntent,
    pub summary: Option<ReasoningSummary>,
    pub verbosity: Option<Verbosity>,
    pub parallel_tool_calls: Option<bool>,
    pub service_tier: Option<service_tier::ServiceTier>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReasoningIntent {
    pub enabled: bool,
    pub effort: Option<ReasoningEffort>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ReasoningEffort {
    #[default]
    None,
    Minimal,
    Low,
    Medium,
    High,
    Xhigh,
    Max,
    Custom(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReasoningSummary {
    Auto,
    Concise,
    Detailed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verbosity {
    Low,
    Medium,
    High,
}

/// Request-side cache intent. The adapter derives the provider cache key from
/// route-bound identity alone, so it stays constant as the cached prefix grows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CacheIntent {
    pub enabled: bool,
    pub namespace: Option<String>,
    pub retention: Option<CacheRetention>,
    pub stable_prefix: Option<StablePrefixMetadata>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CacheRetention {
    InMemory,
    #[serde(rename = "24h")]
    TwentyFourHours,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResponseMode {
    Sse,
    Json,
    WebSocket,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedHttpRequest {
    pub url: String,
    pub protocol_headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
    pub prompt_unit_origins: Vec<Vec<String>>,
    pub response_mode: ResponseMode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRequestInspection {
    pub request_shape: Vec<u8>,
    pub prompt_units: Vec<PreparedPromptUnitInspection>,
    pub cache: PreparedRequestCacheInspection,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreparedPromptUnitInspection {
    pub identity: Vec<u8>,
    pub semantic_segment_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PreparedRequestCacheInspection {
    pub hint_serialized: bool,
    pub retention_sent: Option<CacheRetention>,
    pub local_prefix_fingerprint: Option<String>,
    pub routing_key: Option<String>,
}
