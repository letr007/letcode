use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Context, Result};
use tokio::sync::oneshot;

use super::fold_artifact::COMMAND_ARTIFACT_DIR;

const LOG_WINDOW_BYTES: u64 = 32 * 1024 * 1024;
const INLINE_BUFFER_BYTES: usize = 64 * 1024;
pub(super) const TERMINAL_PREVIEW_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ShellTaskState {
    Running,
    Exited { code: Option<i32> },
    Killed { reason: String },
}

impl ShellTaskState {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Exited { .. } => "exited",
            Self::Killed { .. } => "killed",
        }
    }

    pub(crate) fn is_terminal(&self) -> bool {
        !matches!(self, Self::Running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShellPromotion {
    Registered,
    AlreadyCompleted,
    Rejected,
}

#[async_trait::async_trait]
pub(crate) trait ToolShellTasks: Send + Sync {
    fn reserve(&self, command: &str, title: Option<&str>) -> Result<ShellLaunch>;
    fn promote(&self, task_id: &str) -> Result<ShellPromotion>;
    fn failed(&self, task_id: &str, reason: &str);
    fn finished(&self, task_id: &str, terminal: ShellTerminal);
    fn discarded(&self, task_id: &str);
    fn output(&self, task_id: &str, offset: u64, max_bytes: usize) -> Result<ShellOutputChunk>;
    async fn wait(
        &self,
        task_id: &str,
        timeout: std::time::Duration,
        max_bytes: usize,
    ) -> Result<ShellOutputChunk>;
    fn cancel(&self, task_id: &str) -> bool;
}

pub(crate) struct ShellTerminal {
    pub code: Option<i32>,
    pub killed: Option<String>,
    pub duration_ms: u64,
    pub output_bytes: u64,
    pub output_path: Option<PathBuf>,
    pub preview: String,
}

pub(crate) struct ShellLaunch {
    pub task_id: String,
    pub(super) sink: Arc<Mutex<OutputSink>>,
    pub(super) cancel: oneshot::Receiver<()>,
    pub(super) finished: oneshot::Sender<()>,
}

pub(crate) struct ToolShellHandle {
    cancel: Option<oneshot::Sender<()>>,
    log: Arc<Mutex<LogState>>,
    finished: Option<oneshot::Receiver<()>>,
}

impl ToolShellHandle {
    pub(crate) fn prepare(task_id: String) -> (Self, ShellLaunch) {
        let sink = OutputSink::new(task_id.clone());
        let (cancel, cancelled) = oneshot::channel();
        let (finished, done) = oneshot::channel();
        let handle = Self {
            log: sink.state(),
            cancel: Some(cancel),
            finished: Some(done),
        };
        let launch = ShellLaunch {
            task_id,
            sink: Arc::new(Mutex::new(sink)),
            cancel: cancelled,
            finished,
        };
        (handle, launch)
    }

    pub(crate) fn cancel(&mut self) -> bool {
        self.cancel.take().is_some_and(|tx| tx.send(()).is_ok())
    }

    pub(crate) fn stop(&mut self) -> impl Future<Output = ()> + use<> {
        self.cancel();
        let finished = self.finished.take();
        async move {
            if let Some(finished) = finished {
                let _ = finished.await;
            }
        }
    }

    pub(crate) fn output(
        &self,
        state: ShellTaskState,
        offset: u64,
        max_bytes: usize,
    ) -> Result<ShellOutputChunk> {
        read_output_chunk(&self.log, state, offset, max_bytes)
    }
}

pub(super) struct ShellRun {
    pub tasks: Option<Arc<dyn ToolShellTasks>>,
    pub task_id: String,
    pub finished: Option<oneshot::Sender<()>>,
}

impl ShellRun {
    pub(super) fn failed(&mut self, error: &anyhow::Error) {
        if let Some(tasks) = self.tasks.take() {
            tasks.failed(&self.task_id, &format!("{error:#}"));
        }
    }

    pub(super) fn finish(mut self, terminal: ShellTerminal) {
        if let Some(tasks) = self.tasks.take() {
            tasks.finished(&self.task_id, terminal);
        }
    }
}

impl Drop for ShellRun {
    fn drop(&mut self) {
        if let Some(tasks) = self.tasks.take() {
            tasks.discarded(&self.task_id);
        }
        if let Some(done) = self.finished.take() {
            let _ = done.send(());
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Debug, Default)]
pub(super) struct LogState {
    path: Option<tempfile::TempPath>,
    dropped: u64,
    written: u64,
}

pub(super) struct OutputSink {
    task_id: String,
    buffer: Vec<u8>,
    file: Option<File>,
    state: Arc<Mutex<LogState>>,
}

impl OutputSink {
    pub(super) fn new(task_id: String) -> Self {
        Self {
            task_id,
            buffer: Vec::new(),
            file: None,
            state: Arc::new(Mutex::new(LogState::default())),
        }
    }

    pub(super) fn state(&self) -> Arc<Mutex<LogState>> {
        Arc::clone(&self.state)
    }

    pub(super) fn push(&mut self, bytes: &[u8]) -> Result<()> {
        if self.file.is_none() && self.buffer.len() + bytes.len() > INLINE_BUFFER_BYTES {
            self.persist()?;
        }
        if let Some(file) = self.file.as_mut() {
            let mut state = lock(&self.state);
            let length = bytes.len() as u64;
            if state.written + length > LOG_WINDOW_BYTES {
                file.rewind().context("failed to rewind shell output log")?;
                file.set_len(0)
                    .context("failed to truncate shell output log")?;
                state.dropped = state.dropped.saturating_add(state.written);
                state.written = 0;
                self.buffer.clear();
            }
            file.write_all(bytes)
                .context("failed to write shell output log")?;
            state.written += length;
        }
        self.buffer.extend_from_slice(bytes);
        if self.file.is_some() {
            self.buffer
                .drain(..self.buffer.len().saturating_sub(TERMINAL_PREVIEW_BYTES));
        }
        Ok(())
    }

    pub(super) fn persist(&mut self) -> Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        let dir = std::env::temp_dir().join(COMMAND_ARTIFACT_DIR);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create background log dir {}", dir.display()))?;
        let mut builder = tempfile::Builder::new();
        builder.prefix(&self.task_id).suffix(".log");
        #[cfg(unix)]
        builder.permissions(std::fs::Permissions::from_mode(0o600));
        let mut file = builder
            .tempfile_in(&dir)
            .with_context(|| format!("failed to create shell output log in {}", dir.display()))?;
        file.write_all(&self.buffer)
            .context("failed to seed shell output log")?;
        let (file, path) = file.into_parts();
        let mut state = lock(&self.state);
        state.path = Some(path);
        state.written = self.buffer.len() as u64;
        self.buffer
            .drain(..self.buffer.len().saturating_sub(TERMINAL_PREVIEW_BYTES));
        self.file = Some(file);
        Ok(())
    }

    pub(super) fn tail(&self, max_bytes: usize) -> String {
        let mut start = self.buffer.len().saturating_sub(max_bytes);
        while start < self.buffer.len() && is_continuation(self.buffer[start]) {
            start += 1;
        }
        String::from_utf8_lossy(&self.buffer[start..]).into_owned()
    }

    pub(super) fn total_bytes(&self) -> u64 {
        let state = lock(&self.state);
        state.dropped + state.written
    }

    pub(super) fn output_path(&self) -> Option<PathBuf> {
        lock(&self.state)
            .path
            .as_deref()
            .map(|path| path.to_path_buf())
    }
}

fn is_continuation(byte: u8) -> bool {
    byte & 0b1100_0000 == 0b1000_0000
}

pub(crate) struct ShellOutputChunk {
    pub state: ShellTaskState,
    pub window_start: u64,
    pub next_offset: u64,
    pub total_bytes: u64,
    pub output_path: Option<String>,
    pub text: String,
}

fn read_output_chunk(
    log: &Mutex<LogState>,
    state: ShellTaskState,
    offset: u64,
    max_bytes: usize,
) -> Result<ShellOutputChunk> {
    let log = lock(log);
    let window_start = log.dropped;
    let total_bytes = window_start + log.written;
    let Some(path) = log.path.as_deref() else {
        return Ok(ShellOutputChunk {
            state,
            window_start,
            next_offset: window_start,
            total_bytes,
            output_path: None,
            text: String::new(),
        });
    };
    let offset = offset.clamp(window_start, total_bytes);
    let available = (total_bytes - offset) as usize;
    let mut bytes = vec![0; available.min(max_bytes)];
    let mut file = File::open(path)
        .with_context(|| format!("failed to open shell output log {}", path.display()))?;
    file.seek(SeekFrom::Start(offset - window_start))
        .context("failed to seek in shell output log")?;
    file.read_exact(&mut bytes)
        .context("failed to read shell output log")?;
    let mut end = bytes.len();
    let mut start = 0;
    while start < end && is_continuation(bytes[start]) {
        start += 1;
    }
    if let Some(last) = bytes[..end]
        .iter()
        .rposition(|&byte| !is_continuation(byte))
        && let Err(error) = std::str::from_utf8(&bytes[last..end])
        && error.error_len().is_none()
    {
        if last > 0 {
            end = last;
        } else {
            // A short page must still advance by its first complete UTF-8 character.
            let width = bytes[0].leading_ones() as usize;
            bytes.resize(available.min(width), 0);
            file.read_exact(&mut bytes[end..])
                .context("failed to read shell output character")?;
            match std::str::from_utf8(&bytes) {
                Ok(_) => end = bytes.len(),
                Err(error) if error.error_len().is_none() && !state.is_terminal() => end = 0,
                Err(_) => {}
            }
        }
    }
    Ok(ShellOutputChunk {
        state,
        window_start,
        next_offset: offset + end as u64,
        total_bytes,
        output_path: Some(path.to_string_lossy().into_owned()),
        text: String::from_utf8_lossy(&bytes[start..end]).into_owned(),
    })
}

#[cfg(test)]
#[path = "../../tests/internal/tool/background/background_tests.rs"]
mod background_tests;
