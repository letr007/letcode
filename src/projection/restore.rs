#[cfg(test)]
use crate::event_store::{ConversationMessage, ConversationRole};
use crate::event_store::{TranscriptEvent, TranscriptRecord};
use crate::request_builder::{HistoryItem, HistoryToolCall};
use crate::workflow_state::{AutoContinueState, TodoItem};
use anyhow::{Context, Result};
#[cfg(test)]
use anyhow::{anyhow, ensure};
#[cfg(test)]
use serde_json::Value;

pub(crate) fn restore_subagents_policy(
    records: &[TranscriptRecord],
) -> Result<crate::configuration::SubagentsConfig> {
    let mut restored = None;
    for record in records {
        if let TranscriptEvent::SessionSubagentsPolicy { policy } = &record.event {
            policy
                .validate()
                .context("invalid session subagents policy")?;
            if restored.is_some_and(|previous| previous != policy) {
                anyhow::bail!("conflicting session subagents policy snapshots");
            }
            restored = Some(policy);
        }
    }
    Ok(restored.cloned().unwrap_or_default())
}

#[cfg(test)]
pub(crate) fn restore_session_history(records: &[TranscriptRecord]) -> Result<Vec<HistoryItem>> {
    super::validate_context_projection_events(records)?;
    Ok(super::restore_session_history_projection(records))
}

#[cfg(test)]
pub(crate) fn restore_session_protocol_frames(
    records: &[TranscriptRecord],
) -> Result<Vec<crate::protocol_frames::ProtocolFrame>> {
    super::restore_session_protocol_frames_projection(records)
}

#[cfg(test)]
pub(crate) fn restore_runtime_snapshot(
    records: &[TranscriptRecord],
) -> Result<crate::runtime_context::RuntimeSnapshot> {
    let session_id = records
        .first()
        .map(|record| record.session_id.clone())
        .unwrap_or_else(|| "restored-session".into());
    Ok(super::project_runtime_restore_snapshot(
        session_id,
        records.to_vec(),
        super::SessionContextCursor {
            branch_id: None,
            leaf_sequence: None,
        },
        &[],
    )?
    .snapshot)
}

#[cfg(test)]
pub(crate) fn restore_compacted_conversation_messages(
    records: &[TranscriptRecord],
) -> Result<Vec<ConversationMessage>> {
    Ok(restore_session_history(records)?
        .into_iter()
        .filter_map(history_item_to_conversation_message)
        .collect())
}

#[cfg(test)]
pub(crate) fn restore_conversation_messages(
    records: &[TranscriptRecord],
) -> Result<Vec<ConversationMessage>> {
    restore_compacted_conversation_messages(records)
}

pub fn restore_latest_model(records: &[TranscriptRecord]) -> Option<String> {
    super::restore_latest_model_projection(records)
}

#[cfg(test)]
pub fn restore_latest_permission_mode(records: &[TranscriptRecord]) -> Option<String> {
    records.iter().rev().find_map(|record| match &record.event {
        TranscriptEvent::PermissionModeChanged { new_mode, .. } => Some(new_mode.clone()),
        _ => None,
    })
}

pub fn restore_latest_fake_client(records: &[TranscriptRecord]) -> Option<crate::fake::FakeClient> {
    super::restore_latest_fake_client_projection(records)
}

pub fn restore_latest_reasoning_effort(
    records: &[TranscriptRecord],
    model_id: &str,
) -> Option<crate::request_builder::ModelReasoningEffort> {
    super::restore_latest_reasoning_effort_projection(records, model_id)
}

pub fn restore_latest_todo_snapshot(records: &[TranscriptRecord]) -> Option<Vec<TodoItem>> {
    let projection = super::project_workflow_state(records);
    projection.has_todos.then_some(projection.state.todos)
}

pub fn restore_latest_auto_continue_state(
    records: &[TranscriptRecord],
) -> Option<AutoContinueState> {
    let projection = super::project_workflow_state(records);
    projection
        .has_auto_continue
        .then_some(projection.state.auto_continue)
}

#[cfg(test)]
pub(crate) fn restore_max_turn_id(records: &[TranscriptRecord]) -> u64 {
    super::restore_max_turn_id_projection(records)
}

pub(crate) fn append_history_item_from_transcript_record(
    record: &TranscriptRecord,
) -> Option<HistoryItem> {
    match &record.event {
        TranscriptEvent::UserMessage { content } => {
            Some(HistoryItem::user_content(content.clone()))
        }
        TranscriptEvent::AssistantTurn(turn) => Some(HistoryItem::AssistantTurn {
            parts: turn.parts.clone(),
        }),
        TranscriptEvent::AssistantMessage { content } => {
            Some(HistoryItem::assistant(content.clone()))
        }
        TranscriptEvent::InternalContinuation { text, .. } => {
            Some(HistoryItem::internal_continuation(text.clone()))
        }
        TranscriptEvent::AssistantToolCallBatch {
            text,
            reasoning_content,
            reasoning_wire,
            calls,
        } => {
            let mut parts = Vec::new();
            if let Some(text) = text {
                parts.push(crate::protocol_frames::AssistantPart::Text { text: text.clone() });
            }
            let replay = reasoning_wire.as_deref().and_then(
                crate::protocol_frames::OpaqueReplayState::from_anthropic_thinking_blocks_json,
            );
            if reasoning_content.is_some() || replay.is_some() {
                parts.push(crate::protocol_frames::AssistantPart::Reasoning {
                    item_id: None,
                    text: reasoning_content.clone().unwrap_or_default(),
                    replay,
                    progress_update: false,
                });
            }
            parts.extend(
                calls
                    .iter()
                    .cloned()
                    .map(crate::protocol_frames::AssistantPart::ToolCall),
            );
            Some(HistoryItem::AssistantTurn { parts })
        }
        TranscriptEvent::ToolCallStarted {
            call_id,
            name,
            args,
        } => Some(HistoryItem::AssistantTurn {
            parts: vec![crate::protocol_frames::AssistantPart::ToolCall(
                HistoryToolCall {
                    call_id: call_id.clone(),
                    name: name.clone(),
                    arguments_json: args.to_string(),
                },
            )],
        }),
        TranscriptEvent::ToolCallFinished {
            call_id, output, ..
        } => Some(HistoryItem::ToolOutput {
            call_id: call_id.clone(),
            output_json: serde_json::to_string(&output.for_text_history())
                .unwrap_or_else(|_| "null".to_string()),
            attachments: output.attachments.clone(),
        }),
        TranscriptEvent::ToolCallCancelled { .. } => None,
        TranscriptEvent::UserShellFinished {
            command, result, ..
        } => Some(HistoryItem::UserShell {
            text: format_user_shell_history_text(command, result),
        }),
        TranscriptEvent::UserShellStarted { .. } => None,
        TranscriptEvent::ContextExperimentReturned {
            branch_id,
            outcome,
            summary,
            next_action,
            had_writes,
            ..
        } => Some(HistoryItem::context_summary(
            format_context_experiment_return(
                branch_id,
                outcome,
                summary,
                next_action.as_deref(),
                *had_writes,
            ),
        )),
        _ => None,
    }
}

pub(crate) fn format_user_shell_history_text(
    command: &str,
    result: &std::result::Result<crate::tool::command::ShellResult, String>,
) -> String {
    let mut text = String::from("The following shell command was executed by the user:");
    text.push_str(&format!("\ncommand: {command}"));
    match result {
        Err(error) => text.push_str(&format!("\nerror: {error}")),
        Ok(shell) => {
            if shell.cancelled {
                text.push_str("\nstatus: cancelled");
            }
            text.push_str(&match shell.exit_code {
                Some(code) => format!("\nexit code: {code}"),
                None => "\nexit code: unknown".to_string(),
            });
            append_shell_output_section(&mut text, "stdout", &shell.stdout);
            append_shell_output_section(&mut text, "stderr", &shell.stderr);
        }
    }
    text
}

fn append_shell_output_section(
    text: &mut String,
    label: &str,
    output: &crate::tool::command::ShellOutput,
) {
    if output.text.is_empty() {
        text.push_str(&format!("\n{label}: (empty)"));
    } else {
        text.push_str(&format!("\n{label}:\n{}", output.text));
    }
    if output.truncated {
        match &output.local_path {
            Some(path) => text.push_str(&format!(
                "\n{label} was truncated; full output: {}",
                path.display()
            )),
            None => text.push_str(&format!("\n{label} was truncated")),
        }
    }
}

#[cfg(test)]
fn required_metadata_string(metadata: &Value, field: &str) -> Result<String> {
    metadata
        .get(field)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
        .ok_or_else(|| anyhow!("invalid pending metadata: missing string field '{field}'"))
}

#[cfg(test)]
fn optional_metadata_string(metadata: &Value, field: &str) -> Option<String> {
    metadata
        .get(field)
        .and_then(Value::as_str)
        .map(ToOwned::to_owned)
}

#[cfg(test)]
fn optional_metadata_u32(metadata: &Value, field: &str) -> Result<Option<u32>> {
    metadata
        .get(field)
        .map(|value| match value {
            Value::Null => Ok(None),
            Value::Number(number) => number
                .as_u64()
                .ok_or_else(|| anyhow!("invalid pending metadata: field '{field}' must be u32"))
                .and_then(|value| {
                    u32::try_from(value).map_err(|_| {
                        anyhow!("invalid pending metadata: field '{field}' exceeds u32")
                    })
                })
                .map(Some),
            _ => Err(anyhow!(
                "invalid pending metadata: field '{field}' must be u32 or null"
            )),
        })
        .transpose()
        .map(|value| value.flatten())
}

#[cfg(test)]
fn optional_metadata_u64(metadata: &Value, field: &str) -> Result<Option<u64>> {
    metadata
        .get(field)
        .map(|value| match value {
            Value::Null => Ok(None),
            Value::Number(number) => number
                .as_u64()
                .ok_or_else(|| anyhow!("invalid pending metadata: field '{field}' must be u64"))
                .map(Some),
            _ => Err(anyhow!(
                "invalid pending metadata: field '{field}' must be u64 or null"
            )),
        })
        .transpose()
        .map(|value| value.flatten())
}

#[cfg(test)]
pub(crate) fn history_item_to_conversation_message(
    item: HistoryItem,
) -> Option<ConversationMessage> {
    match item {
        HistoryItem::ContextSummary { text } => Some(ConversationMessage {
            role: ConversationRole::Summary,
            content: text,
        }),
        HistoryItem::UserMessage { content } => Some(ConversationMessage {
            role: ConversationRole::User,
            content: content.display_text(),
        }),
        HistoryItem::InternalContinuation { text } => Some(ConversationMessage {
            role: ConversationRole::User,
            content: text,
        }),
        HistoryItem::UserShell { text } => Some(ConversationMessage {
            role: ConversationRole::User,
            content: text,
        }),
        item @ HistoryItem::AssistantTurn { .. } if !item.assistant_has_calls() => {
            item.assistant_text().map(|text| ConversationMessage {
                role: ConversationRole::Assistant,
                content: text,
            })
        }
        HistoryItem::AssistantTurn { .. } | HistoryItem::ToolOutput { .. } => None,
    }
}

#[cfg(test)]
#[path = "../../tests/internal/projection/restore/restore_tests.rs"]
mod tests;

pub fn format_context_experiment_return(
    branch_id: &str,
    outcome: &str,
    summary: &str,
    next_action: Option<&str>,
    had_writes: bool,
) -> String {
    let mut text = format!("Returned from context experiment {branch_id} ({outcome}): {summary}");
    if let Some(next_action) = next_action {
        text.push_str(&format!(" Next action: {next_action}."));
    }
    if had_writes {
        text.push_str(" Context restored, files were NOT reverted.");
    }
    text
}
