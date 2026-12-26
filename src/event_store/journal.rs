use anyhow::{Context, Result, anyhow, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::Path;

use super::record::{TranscriptEvent, TranscriptRecord, normalize_transcript_event_for_v2};

pub const JOURNAL_SCHEMA_VERSION: u32 = 2;
pub const LEGACY_JOURNAL_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalScope {
    Global,
    Branch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalRecordEnvelope {
    pub(crate) schema_version: u32,
    pub(crate) event_id: String,
    pub(crate) scope: JournalScope,
    pub(crate) base_revision: u64,
    pub(crate) resulting_revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transaction_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transaction_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) transaction_count: Option<usize>,
    #[serde(flatten)]
    pub(crate) record: TranscriptRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JournalTransactionCommit {
    pub(crate) schema_version: u32,
    pub(crate) journal_entry: String,
    pub(crate) transaction_id: String,
    pub(crate) transaction_count: usize,
    pub(crate) base_revision: u64,
    pub(crate) resulting_revision: u64,
}

pub(crate) const JOURNAL_TRANSACTION_COMMIT: &str = "transaction_commit";

pub trait JournalSink: Send {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn flush(&mut self) -> io::Result<()>;
    fn sync_data(&mut self) -> io::Result<()>;
}

pub struct FileJournalSink(pub(crate) std::fs::File);

impl JournalSink for FileJournalSink {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }

    fn sync_data(&mut self) -> io::Result<()> {
        self.0.sync_data()
    }
}

/// Logical checkpoint payloads own their frozen `schema_version` field. Keep
/// the existing journal field for every other event, but use a distinct outer
/// name for this one flattened payload so JSON never contains duplicate keys.
pub fn serialize_journal_record(envelope: &JournalRecordEnvelope) -> Result<Vec<u8>> {
    if !matches!(envelope.record.event, TranscriptEvent::LogicalCheckpoint(_)) {
        return Ok(serde_json::to_vec(envelope)?);
    }
    let mut value = serde_json::to_value(&envelope.record)?;
    let object = value
        .as_object_mut()
        .ok_or_else(|| anyhow!("serialized transcript record is not an object"))?;
    object.insert(
        "journal_schema_version".into(),
        Value::from(envelope.schema_version),
    );
    object.insert("event_id".into(), Value::from(envelope.event_id.clone()));
    object.insert("scope".into(), serde_json::to_value(envelope.scope)?);
    object.insert("base_revision".into(), Value::from(envelope.base_revision));
    object.insert(
        "resulting_revision".into(),
        Value::from(envelope.resulting_revision),
    );
    if let Some(value) = &envelope.transaction_id {
        object.insert("transaction_id".into(), Value::from(value.clone()));
    }
    if let Some(value) = envelope.transaction_index {
        object.insert("transaction_index".into(), Value::from(value));
    }
    if let Some(value) = envelope.transaction_count {
        object.insert("transaction_count".into(), Value::from(value));
    }
    Ok(serde_json::to_vec(&value)?)
}

pub fn read_records(path: impl AsRef<Path>) -> Result<Vec<TranscriptRecord>> {
    read_records_inner(path, false)
}

pub fn read_records_allow_partial_tail(path: impl AsRef<Path>) -> Result<Vec<TranscriptRecord>> {
    read_records_inner(path, true)
}

#[cfg(test)]
pub fn read_resumable_records(path: impl AsRef<Path>) -> Result<Vec<TranscriptRecord>> {
    let path = path.as_ref();
    let session_id = path.file_stem().and_then(|s| s.to_str()).unwrap();
    let (records, _) = read_for_append(path, session_id, false)?;
    Ok(records)
}

pub(super) enum TailRepair {
    Truncate(u64),
    AppendDelimiter,
}

impl TailRepair {
    pub(super) fn apply(self, path: &Path, append: &mut fs::File) -> Result<()> {
        match self {
            Self::Truncate(length) => {
                // Windows append handles lack FILE_WRITE_DATA, which set_len requires.
                let file = fs::OpenOptions::new().write(true).open(path)?;
                file.set_len(length)?;
                file.sync_data()?;
            }
            Self::AppendDelimiter => {
                append.write_all(b"\n")?;
                append.sync_data()?;
            }
        }
        Ok(())
    }
}

pub(super) fn read_for_append(
    path: &Path,
    session_id: &str,
    repair_partial_tail: bool,
) -> Result<(Vec<TranscriptRecord>, Option<TailRepair>)> {
    let bytes =
        fs::read(path).with_context(|| format!("failed to read transcript {}", path.display()))?;
    let mut content = bytes.as_slice();
    let mut repair = None;
    let mut incomplete = None;
    if !bytes.is_empty() && !bytes.ends_with(b"\n") {
        let start = bytes.iter().rposition(|&b| b == b'\n').map_or(0, |n| n + 1);
        match serde_json::from_slice::<serde::de::IgnoredAny>(&bytes[start..]) {
            Err(error) if error.is_eof() => {
                content = &bytes[..start];
                incomplete = Some(error);
            }
            Err(error) => return Err(error.into()),
            Ok(_) => repair = Some(TailRepair::AppendDelimiter),
        }
    }
    let content = std::str::from_utf8(content)?;
    let mut has_v1 = false;
    let parsed = parse_journal_content(path, content, false, |entry| {
        let envelope = entry.envelope.as_ref().ok_or_else(|| {
            anyhow!(
                "transcript {} uses an unenveloped legacy record; resume requires schema version {} or {}",
                path.display(),
                LEGACY_JOURNAL_SCHEMA_VERSION,
                JOURNAL_SCHEMA_VERSION
            )
        })?;
        if envelope.schema_version == JOURNAL_SCHEMA_VERSION {
            ensure!(
                !matches!(
                    envelope.record.event,
                    TranscriptEvent::AssistantMessage { .. }
                        | TranscriptEvent::AssistantToolCallBatch { .. }
                ),
                "transcript {} contains legacy assistant payload in schema version {}",
                path.display(),
                JOURNAL_SCHEMA_VERSION
            );
        } else {
            has_v1 = true;
        }
        ensure!(
            entry.record.session_id == session_id,
            "transcript contains records for a different session"
        );
        Ok(())
    })?;
    if let Some(offset) = parsed.uncommitted_offset {
        repair = Some(TailRepair::Truncate(offset as u64));
    } else {
        if let Some(error) = incomplete {
            if !repair_partial_tail {
                return Err(error.into());
            }
            repair = Some(TailRepair::Truncate(content.len() as u64));
        }
        ensure!(
            repair_partial_tail || !parsed.records.is_empty(),
            "transcript {} contains no resumable journal records",
            path.display()
        );
        ensure!(
            repair_partial_tail || !matches!(repair, Some(TailRepair::AppendDelimiter)),
            "transcript {} is missing its append delimiter",
            path.display()
        );
    }
    let mut records = parsed.records;
    if has_v1 {
        for record in &mut records {
            record.event = normalize_transcript_event_for_v2(record.event.clone())?;
        }
    }
    Ok((records, repair))
}

pub fn read_records_inner(
    path: impl AsRef<Path>,
    allow_partial_tail: bool,
) -> Result<Vec<TranscriptRecord>> {
    let path = path.as_ref();
    let content = fs::read_to_string(path)
        .with_context(|| format!("failed to read transcript {}", path.display()))?;
    parse_records_content(path, &content, allow_partial_tail)
}

pub fn parse_records_content(
    path: &Path,
    content: &str,
    allow_partial_tail: bool,
) -> Result<Vec<TranscriptRecord>> {
    Ok(parse_journal_content(path, content, allow_partial_tail, |_| Ok(()))?.records)
}

struct JournalContent {
    records: Vec<TranscriptRecord>,
    uncommitted_offset: Option<usize>,
}

fn parse_journal_content(
    path: &Path,
    content: &str,
    allow_partial_tail: bool,
    check_record: impl FnMut(&JournalEntry) -> Result<()>,
) -> Result<JournalContent> {
    let mut records = Vec::new();
    let uncommitted_offset = scan_journal(
        path,
        content.as_bytes(),
        allow_partial_tail,
        check_record,
        |record| records.push(record),
    )?;
    Ok(JournalContent {
        records,
        uncommitted_offset,
    })
}

pub(super) fn scan_journal(
    path: &Path,
    mut reader: impl BufRead,
    allow_partial_tail: bool,
    mut check_record: impl FnMut(&JournalEntry) -> Result<()>,
    mut emit: impl FnMut(TranscriptRecord),
) -> Result<Option<usize>> {
    let mut cursor = JournalCursor::default();
    let mut pending_transaction: Option<PendingTransaction> = None;
    let mut offset = 0;
    let mut line = String::new();
    for number in 1usize.. {
        line.clear();
        let bytes = reader
            .read_line(&mut line)
            .with_context(|| format!("failed to read transcript {}", path.display()))?;
        if bytes == 0 {
            break;
        }
        let line_start = offset;
        offset += bytes;
        if line.trim().is_empty() {
            continue;
        }

        match parse_journal_line(&line) {
            Ok(ParsedJournalLine::Record(entry)) => {
                check_record(&entry)?;
                cursor.validate(&entry)?;
                let transaction = transaction_fields(&entry.envelope)?;
                match transaction {
                    Some((transaction_id, transaction_index, transaction_count)) => {
                        ensure!(
                            transaction_count > 0,
                            "transcript transaction count must be positive"
                        );
                        let envelope = entry.envelope.as_ref().unwrap();
                        let pending =
                            pending_transaction.get_or_insert_with(|| PendingTransaction {
                                transaction_id: transaction_id.clone(),
                                transaction_count,
                                base_revision: envelope.base_revision,
                                schema_version: envelope.schema_version,
                                records: Vec::new(),
                                offset: line_start,
                            });
                        ensure!(
                            pending.transaction_id == transaction_id,
                            "transcript transaction is interrupted by a different transaction"
                        );
                        ensure!(
                            pending.transaction_count == transaction_count,
                            "transcript transaction count changes mid-transaction"
                        );
                        ensure!(
                            envelope.schema_version == pending.schema_version,
                            "transcript transaction schema version changes mid-transaction"
                        );
                        ensure!(
                            transaction_index == pending.records.len(),
                            "transcript transaction records are not contiguous"
                        );
                        ensure!(
                            transaction_index < transaction_count,
                            "transcript transaction index exceeds its count"
                        );
                        pending.records.push(entry.record);
                    }
                    None => {
                        ensure!(
                            pending_transaction.is_none(),
                            "transcript transaction is missing its commit marker before another record"
                        );
                        emit(entry.record);
                    }
                }
            }
            Ok(ParsedJournalLine::Commit(commit)) => {
                let pending = pending_transaction
                    .take()
                    .ok_or_else(|| anyhow!("transcript transaction commit has no records"))?;
                ensure_supported_discovery_schema(commit.schema_version)?;
                ensure!(
                    pending.schema_version == commit.schema_version,
                    "transcript transaction commit schema version does not match records"
                );
                ensure!(
                    commit.journal_entry == JOURNAL_TRANSACTION_COMMIT,
                    "unknown transcript journal entry '{}'",
                    commit.journal_entry
                );
                ensure!(
                    commit.transaction_id == pending.transaction_id,
                    "transcript transaction commit id does not match records"
                );
                ensure!(
                    commit.transaction_count == pending.transaction_count
                        && pending.records.len() == pending.transaction_count,
                    "transcript transaction commit count does not match records"
                );
                ensure!(
                    commit.base_revision == pending.base_revision,
                    "transcript transaction commit base revision does not match records"
                );
                let last_payload_revision = pending
                    .records
                    .last()
                    .ok_or_else(|| anyhow!("transcript transaction commit has no payload records"))?
                    .sequence;
                ensure!(
                    commit.resulting_revision == last_payload_revision,
                    "transcript transaction commit resulting revision does not match payload records"
                );
                ensure!(
                    Some(commit.resulting_revision)
                        == commit
                            .base_revision
                            .checked_add(commit.transaction_count as u64),
                    "transcript transaction commit revision does not match count"
                );
                for record in pending.records {
                    emit(record);
                }
            }
            Err(error) if allow_partial_tail && !line.ends_with('\n') => {
                tracing::debug!(
                    transcript = %path.display(),
                    line = number,
                    error = %error,
                    "ignored incomplete transcript tail while reading live transcript"
                );
                break;
            }
            Err(error) => {
                return Err(anyhow!(
                    "failed to parse line {} from transcript {}: {error:#}",
                    number,
                    path.display()
                ));
            }
        }
    }

    Ok(pending_transaction.map(|pending| pending.offset))
}

#[cfg(test)]
pub(crate) fn transcript_records_match(
    current: &[TranscriptRecord],
    expected: &[TranscriptRecord],
) -> Result<bool> {
    if current.len() != expected.len() {
        return Ok(false);
    }
    for (current, expected) in current.iter().zip(expected) {
        if serde_json::to_vec(current)? != serde_json::to_vec(expected)? {
            return Ok(false);
        }
    }
    Ok(true)
}

#[derive(Debug)]
pub(crate) struct JournalEntry {
    pub(crate) record: TranscriptRecord,
    pub(crate) envelope: Option<JournalRecordEnvelope>,
}

struct PendingTransaction {
    transaction_id: String,
    transaction_count: usize,
    base_revision: u64,
    schema_version: u32,
    records: Vec<TranscriptRecord>,
    offset: usize,
}

pub enum ParsedJournalLine {
    Record(JournalEntry),
    Commit(JournalTransactionCommit),
}

pub fn parse_journal_line(line: &str) -> Result<ParsedJournalLine> {
    let fields = journal_fields(line);
    if fields.journal_entry {
        return Ok(ParsedJournalLine::Commit(serde_json::from_str(line)?));
    }
    if fields.journal_schema_version || fields.schema_version {
        let envelope = parse_journal_envelope(line, fields.journal_schema_version)?;
        ensure_supported_discovery_schema(envelope.schema_version)?;
        Ok(ParsedJournalLine::Record(JournalEntry {
            record: envelope.record.clone(),
            envelope: Some(envelope),
        }))
    } else {
        Ok(ParsedJournalLine::Record(JournalEntry {
            record: serde_json::from_str(line)?,
            envelope: None,
        }))
    }
}

fn ensure_supported_discovery_schema(schema_version: u32) -> Result<()> {
    ensure!(
        matches!(
            schema_version,
            LEGACY_JOURNAL_SCHEMA_VERSION | JOURNAL_SCHEMA_VERSION
        ),
        "unsupported transcript journal schema version {schema_version}"
    );
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq)]
struct JournalFields {
    journal_entry: bool,
    journal_schema_version: bool,
    schema_version: bool,
}

// Locate the envelope fields in one pass, without allocating payload values.
// The selected serde parser still validates the complete JSON record.
fn journal_fields(line: &str) -> JournalFields {
    let mut fields = JournalFields::default();
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'{' | b'[' => depth += 1,
            b'}' | b']' => depth = depth.saturating_sub(1),
            b'"' => {
                let start = index + 1;
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                    } else if bytes[index] == b'"' {
                        break;
                    } else {
                        index += 1;
                    }
                }
                if index >= bytes.len() {
                    return fields;
                }
                let mut next = index + 1;
                while next < bytes.len() && bytes[next].is_ascii_whitespace() {
                    next += 1;
                }
                if depth == 1 && bytes.get(next) == Some(&b':') {
                    match &bytes[start..index] {
                        b"journal_entry" => fields.journal_entry = true,
                        b"journal_schema_version" => fields.journal_schema_version = true,
                        b"schema_version" => fields.schema_version = true,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
        index += 1;
    }
    fields
}

fn parse_journal_envelope(
    line: &str,
    has_journal_schema_version: bool,
) -> Result<JournalRecordEnvelope> {
    #[derive(Deserialize)]
    struct JournalMetadata {
        #[serde(rename = "journal_schema_version")]
        schema_version: u32,
        event_id: String,
        scope: JournalScope,
        base_revision: u64,
        resulting_revision: u64,
        #[serde(default)]
        transaction_id: Option<String>,
        #[serde(default)]
        transaction_index: Option<usize>,
        #[serde(default)]
        transaction_count: Option<usize>,
        timestamp_ms: u128,
    }

    let metadata: JournalMetadata = if has_journal_schema_version {
        serde_json::from_str(line)?
    } else {
        #[derive(Deserialize)]
        struct LegacyJournalMetadata {
            schema_version: u32,
            event_id: String,
            scope: JournalScope,
            base_revision: u64,
            resulting_revision: u64,
            #[serde(default)]
            transaction_id: Option<String>,
            #[serde(default)]
            transaction_index: Option<usize>,
            #[serde(default)]
            transaction_count: Option<usize>,
            timestamp_ms: u128,
        }
        let legacy: LegacyJournalMetadata = serde_json::from_str(line)?;
        JournalMetadata {
            schema_version: legacy.schema_version,
            event_id: legacy.event_id,
            scope: legacy.scope,
            base_revision: legacy.base_revision,
            resulting_revision: legacy.resulting_revision,
            transaction_id: legacy.transaction_id,
            transaction_index: legacy.transaction_index,
            transaction_count: legacy.transaction_count,
            timestamp_ms: legacy.timestamp_ms,
        }
    };
    let record: TranscriptRecord = serde_json::from_str(line)?;
    ensure!(
        metadata.timestamp_ms == record.timestamp_ms,
        "transcript journal timestamp metadata is inconsistent"
    );
    Ok(JournalRecordEnvelope {
        schema_version: metadata.schema_version,
        event_id: metadata.event_id,
        scope: metadata.scope,
        base_revision: metadata.base_revision,
        resulting_revision: metadata.resulting_revision,
        transaction_id: metadata.transaction_id,
        transaction_index: metadata.transaction_index,
        transaction_count: metadata.transaction_count,
        record,
    })
}

pub fn transaction_fields(
    envelope: &Option<JournalRecordEnvelope>,
) -> Result<Option<(String, usize, usize)>> {
    let Some(envelope) = envelope else {
        return Ok(None);
    };
    match (
        &envelope.transaction_id,
        envelope.transaction_index,
        envelope.transaction_count,
    ) {
        (None, None, None) => Ok(None),
        (Some(id), Some(index), Some(count)) => Ok(Some((id.clone(), index, count))),
        _ => Err(anyhow!(
            "transcript transaction fields must be present together"
        )),
    }
}

#[derive(Default)]
struct JournalCursor {
    session_id: Option<String>,
    previous_sequence: Option<u64>,
    saw_envelope: bool,
}

impl JournalCursor {
    fn validate(&mut self, entry: &JournalEntry) -> Result<()> {
        if let Some(expected) = &self.session_id {
            ensure!(
                entry.record.session_id == *expected,
                "transcript contains records from multiple sessions"
            );
        } else {
            self.session_id = Some(entry.record.session_id.clone());
        }
        if let Some(previous) = self.previous_sequence {
            ensure!(
                entry.record.sequence > previous,
                "transcript sequence must be strictly increasing"
            );
        }

        match &entry.envelope {
            Some(envelope) => {
                self.saw_envelope = true;
                ensure!(
                    envelope.event_id
                        == format!("{}:{}", entry.record.session_id, entry.record.sequence),
                    "transcript journal event_id does not match record identity"
                );
                ensure!(
                    envelope.scope == journal_scope_for(&entry.record),
                    "transcript journal scope does not match context_branch_id"
                );
                ensure!(
                    Some(envelope.resulting_revision) == envelope.base_revision.checked_add(1),
                    "transcript journal revisions must be consecutive"
                );
                ensure!(
                    envelope.resulting_revision == entry.record.sequence,
                    "transcript journal resulting_revision must equal sequence"
                );
                let expected_base = self.previous_sequence.unwrap_or(0);
                ensure!(
                    envelope.base_revision == expected_base,
                    "transcript journal base_revision is not continuous"
                );
            }
            None => {
                ensure!(
                    !self.saw_envelope,
                    "legacy transcript record cannot follow journal envelopes"
                );
            }
        }
        self.previous_sequence = Some(entry.record.sequence);
        Ok(())
    }
}

pub fn journal_scope_for(record: &TranscriptRecord) -> JournalScope {
    if record.context_branch_id.is_some() {
        JournalScope::Branch
    } else {
        JournalScope::Global
    }
}

#[cfg(test)]
#[path = "../../tests/internal/event_store/journal/journal_field_scan_tests.rs"]
mod field_scan_tests;
