use super::{
    ParsedJournalLine, TranscriptEvent, TranscriptRecord, parse_journal_line, session_index,
    transaction_fields,
};
use anyhow::{Context, Result};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSummary {
    pub session_id: String,
    pub record_count: usize,
    pub first_timestamp_ms: Option<u128>,
    pub last_timestamp_ms: Option<u128>,
    pub model: Option<String>,
    pub title: Option<String>,
    pub last_user_summary: Option<String>,
    pub last_assistant_summary: Option<String>,
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildSessionSummary {
    pub parent_session_id: String,
    pub parent_run_id: String,
    pub child_session_id: String,
    pub agent_name: String,
    pub status: String,
    pub summary: String,
    pub timestamp_ms: u128,
    /// Stable pool slot assigned at first create (1-based). Never renumbered.
    pub pool_ordinal: u32,
}

pub fn sort_child_session_summaries(children: &mut [ChildSessionSummary]) {
    children.sort_by(|left, right| {
        // Prefer stable pool ordinal; fall back to time/id for legacy rows (ordinal 0).
        match (left.pool_ordinal == 0, right.pool_ordinal == 0) {
            (false, false) => left
                .pool_ordinal
                .cmp(&right.pool_ordinal)
                .then_with(|| left.timestamp_ms.cmp(&right.timestamp_ms))
                .then_with(|| left.child_session_id.cmp(&right.child_session_id)),
            (false, true) => std::cmp::Ordering::Less,
            (true, false) => std::cmp::Ordering::Greater,
            (true, true) => left
                .timestamp_ms
                .cmp(&right.timestamp_ms)
                .then_with(|| left.child_session_id.cmp(&right.child_session_id)),
        }
    });
}

pub fn list_sessions(base_dir: impl AsRef<Path>) -> Result<Vec<SessionSummary>> {
    let base_dir = base_dir.as_ref();

    if !base_dir.exists() {
        return Ok(Vec::new());
    }

    session_index::list_sessions_with_index(base_dir, summarize_session_file)
}

#[derive(Default)]
struct SessionSummaryAcc {
    record_count: usize,
    first_timestamp_ms: Option<u128>,
    last_timestamp_ms: Option<u128>,
    model: Option<String>,
    title: Option<String>,
    last_user_summary: Option<String>,
    last_assistant_summary: Option<String>,
    workspace: Option<String>,
    has_content: bool,
}

fn fold_session_summary(acc: &mut SessionSummaryAcc, record: &TranscriptRecord) {
    acc.record_count = acc.record_count.saturating_add(1);
    if acc.first_timestamp_ms.is_none() {
        acc.first_timestamp_ms = Some(record.timestamp_ms);
    }
    acc.last_timestamp_ms = Some(record.timestamp_ms);
    match &record.event {
        TranscriptEvent::SessionStarted { model } => acc.model = Some(model.clone()),
        TranscriptEvent::SessionWorkspace { root } => acc.workspace = Some(root.clone()),
        TranscriptEvent::ModelChanged { new_model, .. } => acc.model = Some(new_model.clone()),
        TranscriptEvent::SessionTitle { title } => acc.title = Some(title.clone()),
        TranscriptEvent::UserMessage { content } => {
            acc.has_content = true;
            acc.last_user_summary = Some(summarize_text(&content.display_text()));
        }
        TranscriptEvent::AssistantTurn(turn) => {
            acc.has_content = true;
            if let Some(text) = turn.display_text() {
                acc.last_assistant_summary = Some(summarize_text(&text));
            }
        }
        TranscriptEvent::AssistantMessage { content } => {
            acc.has_content = true;
            acc.last_assistant_summary = Some(summarize_text(content));
        }
        event if event.is_session_content() => acc.has_content = true,
        _ => {}
    }
}

/// Lightweight listing scan: stream lines, accept committed transactions without
/// digest/revision hardening, and never retain the full record list.
pub(super) fn summarize_session_file(
    path: &Path,
    session_id: String,
) -> Result<Option<SessionSummary>> {
    let file = File::open(path)
        .with_context(|| format!("failed to read transcript {}", path.display()))?;
    summarize_session_reader(BufReader::new(file), session_id, path)
}

/// Summarize a transcript from any reader, so an archived transcript can be
/// summarized through its decompressor without materializing the file.
pub(crate) fn summarize_session_reader(
    reader: impl BufRead,
    session_id: String,
    path: &Path,
) -> Result<Option<SessionSummary>> {
    let mut acc = SessionSummaryAcc::default();
    let mut pending: Option<Vec<TranscriptRecord>> = None;

    for line in reader.lines() {
        let line = line.with_context(|| format!("failed to read transcript {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }

        match parse_journal_line(&line) {
            Ok(ParsedJournalLine::Record(entry)) => {
                let transactional = transaction_fields(&entry.envelope)?.is_some();
                if transactional {
                    pending.get_or_insert_with(Vec::new).push(entry.record);
                } else {
                    // A non-transactional record closes any incomplete transaction tail.
                    pending = None;
                    fold_session_summary(&mut acc, &entry.record);
                }
            }
            Ok(ParsedJournalLine::Commit(_)) => {
                if let Some(entries) = pending.take() {
                    for record in entries {
                        fold_session_summary(&mut acc, &record);
                    }
                }
            }
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to parse transcript {}", path.display()));
            }
        }
    }

    if !acc.has_content {
        return Ok(None);
    }

    Ok(Some(SessionSummary {
        session_id,
        record_count: acc.record_count,
        first_timestamp_ms: acc.first_timestamp_ms,
        last_timestamp_ms: acc.last_timestamp_ms,
        model: acc.model,
        title: acc.title,
        last_user_summary: acc.last_user_summary,
        last_assistant_summary: acc.last_assistant_summary,
        workspace: acc.workspace,
    }))
}

pub fn resolve_session_id(
    sessions: &[SessionSummary],
    query: &str,
) -> std::result::Result<String, Vec<String>> {
    let matches = sessions
        .iter()
        .filter(|session| session.session_id.starts_with(query))
        .map(|session| session.session_id.clone())
        .collect::<Vec<_>>();

    if matches.len() == 1 {
        Ok(matches[0].clone())
    } else {
        Err(matches)
    }
}

pub(crate) fn summarize_text(content: &str) -> String {
    let single_line = content.split_whitespace().collect::<Vec<_>>().join(" ");
    truncate_text(&single_line, 80)
}

pub(crate) fn truncate_text(content: &str, max_chars: usize) -> String {
    let mut truncated = content.chars().take(max_chars).collect::<String>();
    if content.chars().count() > max_chars {
        truncated.push('…');
    }
    truncated
}
