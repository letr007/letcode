use super::files::{generate_session_id, session_path, unix_timestamp_ms};
use super::{TranscriptEvent, TranscriptRecord, journal};
use anyhow::{Context, Result, anyhow, ensure};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use super::journal::{
    FileJournalSink, JOURNAL_SCHEMA_VERSION, JOURNAL_TRANSACTION_COMMIT, JournalRecordEnvelope,
    JournalSink, JournalTransactionCommit, journal_scope_for, serialize_journal_record,
};
use super::record::normalize_transcript_event_for_v2;

type FailureHandler = Box<dyn FnOnce(&str) + Send>;

pub(crate) struct TranscriptWriterLock {
    _file: fs::File,
}

impl TranscriptWriterLock {
    pub(crate) fn try_acquire(transcript_path: &Path) -> Result<Option<Self>> {
        use fs4::fs_std::FileExt as _;

        let mut lock_path = transcript_path.as_os_str().to_os_string();
        lock_path.push(".lock");
        let lock_path = PathBuf::from(lock_path);
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock_path)
            .with_context(|| {
                format!(
                    "failed to open transcript writer lock {}",
                    lock_path.display()
                )
            })?;
        if !file.try_lock_exclusive().with_context(|| {
            format!(
                "failed to acquire transcript writer lock {}",
                lock_path.display()
            )
        })? {
            return Ok(None);
        }
        Ok(Some(Self { _file: file }))
    }

    fn acquire(transcript_path: &Path) -> Result<Self> {
        Self::try_acquire(transcript_path)?.ok_or_else(|| {
            anyhow!(
                "session transcript is already open for writing: {}",
                transcript_path.display()
            )
        })
    }
}

impl Drop for TranscriptWriterLock {
    fn drop(&mut self) {
        // Closing this descriptor alone does not release flock while a spawned
        // process still holds a fork-inherited copy before exec.
        if let Err(error) = fs4::fs_std::FileExt::unlock(&self._file) {
            tracing::warn!(%error, "failed to release transcript writer lock");
        }
    }
}

#[cfg(all(test, unix))]
#[path = "../../tests/internal/event_store/writer/writer_lock_tests.rs"]
mod writer_lock_tests;

pub struct EventWriter {
    session_id: String,
    path: PathBuf,
    sink: Option<Box<dyn JournalSink>>,
    writer_lock: Option<Arc<TranscriptWriterLock>>,
    pub(crate) sequence: u64,
    failure: Option<String>,
    on_failure: Option<FailureHandler>,
    records: Vec<TranscriptRecord>,
}

impl EventWriter {
    pub fn create(base_dir: impl AsRef<Path>) -> Result<Self> {
        fs::create_dir_all(base_dir.as_ref())?;

        let (session_id, file_path, file, writer_lock) = loop {
            let session_id = generate_session_id();
            let file_path = session_path(base_dir.as_ref(), &session_id);
            let Some(writer_lock) = TranscriptWriterLock::try_acquire(&file_path)? else {
                continue;
            };
            match OpenOptions::new()
                .create_new(true)
                .append(true)
                .open(&file_path)
            {
                Ok(file) => break (session_id, file_path, file, writer_lock),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error.into()),
            }
        };

        Ok(Self {
            session_id,
            path: file_path,
            sink: Some(Box::new(FileJournalSink(file))),
            writer_lock: Some(Arc::new(writer_lock)),
            sequence: 0,
            failure: None,
            on_failure: None,
            records: Vec::new(),
        })
    }

    pub(crate) fn open<T>(
        base_dir: &Path,
        session_id: &str,
        repair_partial_tail: bool,
        restore: impl FnOnce(&[TranscriptRecord]) -> Result<T>,
    ) -> Result<(Self, T)> {
        fs::create_dir_all(base_dir)?;
        let file_path = session_path(base_dir, session_id);
        let writer_lock = TranscriptWriterLock::acquire(&file_path)?;
        let (records, repair) =
            journal::read_for_append(&file_path, session_id, repair_partial_tail)?;
        let sequence = records.last().map_or(0, |record| record.sequence);
        let state = restore(&records)?;
        let mut file = OpenOptions::new().append(true).open(&file_path)?;
        if let Some(repair) = repair {
            repair.apply(&file_path, &mut file)?;
        }

        Ok((
            Self {
                session_id: session_id.to_string(),
                path: file_path,
                records,
                sink: Some(Box::new(FileJournalSink(file))),
                writer_lock: Some(Arc::new(writer_lock)),
                sequence,
                failure: None,
                on_failure: None,
            },
            state,
        ))
    }

    pub(crate) fn writer_lock(&self) -> Weak<TranscriptWriterLock> {
        self.writer_lock
            .as_ref()
            .map(Arc::downgrade)
            .unwrap_or_default()
    }

    pub(crate) fn on_io_failure(&mut self, handler: impl FnOnce(&str) + Send + 'static) {
        self.on_failure = Some(Box::new(handler));
    }

    pub(crate) fn io_failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    fn poison_after_io_failure(&mut self, error: &std::io::Error) {
        let failure = self.failure.insert(format!(
            "failed to write session log '{}': {error}",
            self.path.display()
        ));
        if let Some(report) = self.on_failure.take() {
            report(failure);
        }
        self.writer_lock.take();
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub(crate) fn in_memory(base_dir: &Path) -> Self {
        let session_id = generate_session_id();
        Self {
            path: session_path(base_dir, &session_id),
            session_id,
            sink: None,
            writer_lock: None,
            sequence: 0,
            failure: None,
            on_failure: None,
            records: Vec::new(),
        }
    }

    pub(crate) fn is_in_memory(&self) -> bool {
        self.sink.is_none()
    }

    #[cfg(test)]
    pub(crate) fn with_sink_for_test(sink: Box<dyn JournalSink>) -> Self {
        Self {
            session_id: "test-session".into(),
            path: PathBuf::from("unused.jsonl"),
            sink: Some(sink),
            ..Self::in_memory(Path::new(""))
        }
    }

    /// Records already written by this recorder, in append order.
    pub(crate) fn records(&self) -> &[TranscriptRecord] {
        &self.records
    }

    #[cfg(test)]
    pub(crate) fn replace_sink_for_test(&mut self, sink: Box<dyn JournalSink>) {
        self.sink = Some(sink);
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn append_record(
        &mut self,
        event: TranscriptEvent,
        context_branch_id: Option<String>,
    ) -> Result<&TranscriptRecord> {
        ensure!(
            self.failure.is_none(),
            "transcript recorder is poisoned after a previous I/O failure"
        );
        let event = normalize_transcript_event_for_v2(event)?;
        let sequence = self
            .sequence
            .checked_add(1)
            .ok_or_else(|| anyhow!("transcript sequence overflow"))?;
        let record = TranscriptRecord {
            session_id: self.session_id.clone(),
            sequence,
            timestamp_ms: unix_timestamp_ms(),
            context_branch_id,
            event,
        };

        let envelope = JournalRecordEnvelope {
            schema_version: JOURNAL_SCHEMA_VERSION,
            event_id: format!("{}:{sequence}", self.session_id),
            scope: journal_scope_for(&record),
            base_revision: sequence - 1,
            resulting_revision: sequence,
            transaction_id: None,
            transaction_index: None,
            transaction_count: None,
            record,
        };
        let mut line = serialize_journal_record(&envelope)?;
        line.push(b'\n');
        self.write(&line, requires_durable_commit(&envelope.record.event))?;
        self.sequence = sequence;
        let index = self.records.len();
        self.records.push(envelope.record);
        Ok(&self.records[index])
    }

    fn write(&mut self, buffer: &[u8], durable: bool) -> Result<()> {
        let Some(sink) = &mut self.sink else {
            return Ok(());
        };
        let result = sink
            .write_all(buffer)
            .and_then(|()| sink.flush())
            .and_then(|()| if durable { sink.sync_data() } else { Ok(()) });
        if let Err(error) = result {
            self.poison_after_io_failure(&error);
            return Err(error.into());
        }
        Ok(())
    }

    pub(crate) fn prepare_transaction(
        &mut self,
        events: Vec<(TranscriptEvent, Option<String>)>,
    ) -> Result<EventTransaction<'_>> {
        ensure!(
            self.failure.is_none(),
            "transcript recorder is poisoned after a previous I/O failure"
        );
        ensure!(
            !events.is_empty(),
            "transcript transaction must not be empty"
        );
        let count = events.len();
        let base_revision = self.sequence;
        let resulting_revision = base_revision
            .checked_add(
                u64::try_from(count).map_err(|_| anyhow!("transcript transaction is too large"))?,
            )
            .ok_or_else(|| anyhow!("transcript sequence overflow"))?;
        let transaction_id = format!(
            "{}:{}:{}",
            self.session_id,
            base_revision + 1,
            unix_timestamp_ms()
        );
        let timestamp_ms = unix_timestamp_ms();
        let mut buffer = Vec::new();
        let mut index_records = Vec::with_capacity(count);
        for (index, (event, context_branch_id)) in events.into_iter().enumerate() {
            let event = normalize_transcript_event_for_v2(event)?;
            let sequence = base_revision + u64::try_from(index).unwrap() + 1;
            let record = TranscriptRecord {
                session_id: self.session_id.clone(),
                sequence,
                timestamp_ms,
                context_branch_id,
                event,
            };
            let envelope = JournalRecordEnvelope {
                schema_version: JOURNAL_SCHEMA_VERSION,
                event_id: format!("{}:{sequence}", self.session_id),
                scope: journal_scope_for(&record),
                base_revision: sequence - 1,
                resulting_revision: sequence,
                transaction_id: Some(transaction_id.clone()),
                transaction_index: Some(index),
                transaction_count: Some(count),
                record,
            };
            buffer.extend(serialize_journal_record(&envelope)?);
            buffer.push(b'\n');
            index_records.push(envelope.record);
        }
        let commit = JournalTransactionCommit {
            schema_version: JOURNAL_SCHEMA_VERSION,
            journal_entry: JOURNAL_TRANSACTION_COMMIT.into(),
            transaction_id,
            transaction_count: count,
            base_revision,
            resulting_revision,
        };
        serde_json::to_writer(&mut buffer, &commit)?;
        buffer.push(b'\n');
        Ok(EventTransaction {
            writer: self,
            buffer,
            records: index_records,
            resulting_revision,
        })
    }
}

pub(crate) struct EventTransaction<'a> {
    writer: &'a mut EventWriter,
    buffer: Vec<u8>,
    records: Vec<TranscriptRecord>,
    resulting_revision: u64,
}

impl<'a> EventTransaction<'a> {
    pub(crate) fn records(&self) -> &[TranscriptRecord] {
        &self.records
    }

    pub(crate) fn commit(self) -> Result<&'a [TranscriptRecord]> {
        let writer = self.writer;
        writer.write(&self.buffer, true)?;
        writer.sequence = self.resulting_revision;
        let start = writer.records.len();
        writer.records.extend(self.records);
        Ok(&writer.records[start..])
    }
}

pub(crate) fn requires_durable_commit(event: &TranscriptEvent) -> bool {
    matches!(
        event,
        TranscriptEvent::SessionStarted { .. }
            | TranscriptEvent::SessionSubagentsPolicy { .. }
            | TranscriptEvent::SubagentActivated { .. }
            | TranscriptEvent::ModelChanged { .. }
            | TranscriptEvent::FastModeChanged { .. }
            | TranscriptEvent::ReasoningEffortChanged { .. }
            | TranscriptEvent::SubagentLifecycle { .. }
            | TranscriptEvent::SubagentResult { .. }
            | TranscriptEvent::ContextBranchCreated { .. }
            | TranscriptEvent::ContextBranchSummary { .. }
            | TranscriptEvent::ContextCheckout { .. }
            | TranscriptEvent::HistoryNavigation { .. }
            | TranscriptEvent::ContextExperimentStarted { .. }
            | TranscriptEvent::ContextNodeCreated { .. }
            | TranscriptEvent::ContextNodeLifecycle { .. }
            | TranscriptEvent::ContextViewOperationMetadata { .. }
            | TranscriptEvent::ContextSummaryArtifactMetadata { .. }
            | TranscriptEvent::FoldedOutputMetadata { .. }
            | TranscriptEvent::ContextExperimentReturned { .. }
            | TranscriptEvent::UserMessage { .. }
            | TranscriptEvent::AssistantTurn(_)
            | TranscriptEvent::AssistantMessage { .. }
            | TranscriptEvent::ReasoningMessage { .. }
            | TranscriptEvent::AssistantToolCallBatch { .. }
            | TranscriptEvent::ToolCallStarted { .. }
            | TranscriptEvent::ToolCallFinished { .. }
            | TranscriptEvent::ToolCallCancelled { .. }
            | TranscriptEvent::PermissionDecision { .. }
            | TranscriptEvent::PermissionModeChanged { .. }
            | TranscriptEvent::FakeClientChanged { .. }
            | TranscriptEvent::TodoSnapshot { .. }
            | TranscriptEvent::AutoContinueChanged { .. }
            | TranscriptEvent::AutoContinuationScheduled { .. }
            | TranscriptEvent::InternalContinuation { .. }
            | TranscriptEvent::TurnStarted(_)
            | TranscriptEvent::TurnFinalized(_)
            | TranscriptEvent::TurnInterrupted { .. }
            | TranscriptEvent::BackgroundShellStarted { .. }
            | TranscriptEvent::BackgroundShellFinished { .. }
            | TranscriptEvent::UserShellStarted { .. }
            | TranscriptEvent::UserShellFinished { .. }
            | TranscriptEvent::HistoryPublished(_)
            | TranscriptEvent::HistoryApplied(_)
            | TranscriptEvent::HistorianExchange(_)
            | TranscriptEvent::ContextCompaction(_)
    )
}
