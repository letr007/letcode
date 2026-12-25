pub(crate) mod archive;
pub(crate) mod archive_index;
mod catalog;
mod files;
mod journal;
mod read;
mod record;
mod session_index;
mod summary;
mod writer;

pub use crate::projection::runtime_context::{HistoryArchive, HistoryPublication};
pub(crate) use catalog::{TranscriptFile, transcript_files};
#[cfg(test)]
pub(crate) use files::read_child_session_records;
pub(crate) use files::{child_session_exists, child_session_path, remove_session_index_row};
pub use files::{child_sessions_dir, remove_empty_session_file, workspace_root};
#[cfg(test)]
pub(crate) use record::{
    AutoContinueState, CompactionCheckpoint, CompactionFileOperations,
    LogicalCheckpointRetainedItemV1,
};
pub use record::{
    BackgroundShellResult, ContextCompactionEvent, ConversationMessage, ConversationRole,
    HistorianExchangeEvent, HistoryNavigationOperation, LlmRequestErrorClass, LlmRequestTelemetry,
    LlmRequestTelemetryPhase, NormalizedSubagentInput, ProviderUsageCompleteness,
    StructuredSubagentResult, SubagentFailureKind, SubagentJob, SubagentRunSummary, SubagentStatus,
    SwarmMember, TokenUsageEstimate, ToolError, ToolExecutionSummaryEvent, ToolResult,
    TranscriptAssistantTurn, TranscriptEvent, TranscriptRecord, TurnFinalizedEvent,
    TurnStartedEvent, ValidationAdvisory,
};
pub use record::{
    InternalContinuationSource, LogicalCheckpointAuditSourceV1, LogicalCheckpointEventV1,
    LogicalCheckpointRetainedKindV1, LogicalCheckpointSourceSpanV1,
};
pub(crate) use record::{
    record_is_session_content, record_is_session_title, record_is_user_message,
};
pub(crate) use session_index::write_sidecar;
pub(crate) use summary::summarize_session_reader;
pub use summary::{
    ChildSessionSummary, SessionSummary, list_sessions, resolve_session_id,
    sort_child_session_summaries,
};

pub(crate) use crate::projection::context_tree::state::ROOT_CONTEXT_BRANCH_ID;
#[cfg(test)]
pub use journal::read_resumable_records;
#[cfg(test)]
pub(crate) use journal::{
    JOURNAL_SCHEMA_VERSION, JOURNAL_TRANSACTION_COMMIT, JournalRecordEnvelope, JournalScope,
    JournalSink, JournalTransactionCommit, LEGACY_JOURNAL_SCHEMA_VERSION, journal_scope_for,
    serialize_journal_record, transcript_records_match,
};
pub(crate) use journal::{
    ParsedJournalLine, parse_journal_line, parse_records_content, transaction_fields,
};
pub use journal::{read_records, read_records_allow_partial_tail};
pub(crate) use read::{
    any_record_where, read_child_session_records_allow_partial_tail,
    read_main_session_records_allow_partial_tail, read_session_history,
};
pub(crate) use summary::truncate_text;
#[cfg(test)]
pub(crate) use tests::sync_failing_sink;
pub(crate) use writer::{EventTransaction, EventWriter, TranscriptWriterLock};

#[cfg(test)]
use crate::agent::request_builder::{HistoryItem, HistoryToolCall};
#[cfg(test)]
use crate::projection::context_tree::state::{
    ContextBlockRef, ContextNodeId, ContextNodeStatus, ContextSourceRef, ContextTreeOp,
};
#[cfg(test)]
use crate::projection::user_content::UserMessageContent;
#[cfg(test)]
use crate::projection::workflow_state::TodoItem;
pub(crate) use files::unix_timestamp_ms;
#[cfg(test)]
use serde_json::Value;
#[cfg(test)]
use std::fs::OpenOptions;
#[cfg(test)]
use std::io::{self, Write};
#[cfg(test)]
use std::{fs, path::PathBuf};
#[cfg(test)]
use summary::summarize_session_file;

#[cfg(test)]
#[path = "../tests/internal/event_store/event_store_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/internal/event_store/event_store_user_shell_tests.rs"]
mod user_shell_tests;
