use super::{ModelFailure, OpaqueReplayState};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ModelTokenUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelEvent {
    MessageBoundary {
        item_id: String,
        phase: Option<String>,
    },
    ReasoningStarted {
        item_id: String,
    },
    ReasoningDelta {
        item_id: String,
        text: String,
    },
    ReasoningSummaryDelta {
        item_id: String,
        summary_index: u64,
        text: String,
    },
    ReasoningSummaryDone {
        item_id: String,
        summary_index: u64,
        text: String,
    },
    ReasoningDone {
        item_id: String,
        text: String,
        replay: Option<OpaqueReplayState>,
        progress_update: bool,
    },
    TextDelta {
        text: String,
    },
    HostedToolStarted {
        id: String,
        name: String,
    },
    HostedToolDone(Box<super::HostedToolCall>),
    ToolStarted {
        id: String,
        name: String,
    },
    ToolArgumentsDelta {
        id: String,
        delta: String,
    },
    ToolDone {
        id: String,
        name: String,
        arguments: Value,
    },
    Usage(ModelTokenUsage),
    Cache {
        hit: bool,
        read_tokens: u64,
        write_tokens: u64,
    },
    ResponseMetadata {
        response_id: String,
    },
    Terminal {
        status: TerminalStatus,
    },
    Failure(ModelFailure),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalStatus {
    Completed,
    ToolUse,
    Length,
    ContentFilter,
    Refusal,
    Pause,
    Incomplete,
}
