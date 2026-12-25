use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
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

impl Drop for LogState {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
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
    path: Option<PathBuf>,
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

    pub(super) fn push(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if self.file.is_some() {
            self.write_to_file(bytes);
            return;
        }
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() > INLINE_BUFFER_BYTES {
            let _ = self.persist();
        }
    }

    pub(super) fn persist(&mut self) -> Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        let dir = std::env::temp_dir().join(COMMAND_ARTIFACT_DIR);
        std::fs::create_dir_all(&dir)
            .with_context(|| format!("failed to create background log dir {}", dir.display()))?;
        let path = dir.join(format!("{}.log", self.task_id));
        let mut file = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .with_context(|| format!("failed to open background log {}", path.display()))?;
        file.write_all(&self.buffer)
            .with_context(|| format!("failed to seed background log {}", path.display()))?;
        let written = self.buffer.len() as u64;
        self.buffer.clear();
        {
            let mut state = lock(&self.state);
            state.path = Some(path);
            state.written = written;
            state.dropped = 0;
        }
        self.file = Some(file);
        Ok(())
    }

    pub(super) fn tail(&mut self, max_bytes: usize) -> String {
        if self.file.is_some() {
            let path = lock(&self.state).path.clone();
            if let Some(path) = path {
                return read_tail(&path, max_bytes).unwrap_or_default();
            }
            return String::new();
        }
        let len = self.buffer.len();
        let mut start = len.saturating_sub(max_bytes);
        while start < len && !is_char_boundary(&self.buffer, start) {
            start += 1;
        }
        String::from_utf8_lossy(&self.buffer[start..]).into_owned()
    }

    pub(super) fn total_bytes(&self) -> u64 {
        let state = lock(&self.state);
        state.dropped + state.written
    }

    pub(super) fn output_path(&self) -> Option<PathBuf> {
        lock(&self.state).path.clone()
    }

    fn write_to_file(&mut self, bytes: &[u8]) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let mut state = lock(&self.state);
        let len = bytes.len() as u64;
        if state.written > 0
            && state.written.saturating_add(len) > LOG_WINDOW_BYTES
            && file.set_len(0).is_ok()
            && file.seek(SeekFrom::Start(0)).is_ok()
        {
            state.dropped = state.dropped.saturating_add(state.written);
            state.written = 0;
        }
        if file.write_all(bytes).is_ok() {
            state.written = state.written.saturating_add(len);
        }
    }
}

fn read_tail(path: &PathBuf, max_bytes: usize) -> Result<String> {
    let bytes = std::fs::read(path)?;
    let start = bytes.len().saturating_sub(max_bytes);
    let mut start = start;
    while start < bytes.len() && !is_char_boundary(&bytes, start) {
        start += 1;
    }
    Ok(String::from_utf8_lossy(&bytes[start..]).into_owned())
}

fn is_char_boundary(bytes: &[u8], index: usize) -> bool {
    if index == 0 || index >= bytes.len() {
        return true;
    }
    bytes[index] & 0b1100_0000 != 0b1000_0000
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
    let (path, dropped, written) = {
        let log = lock(log);
        (log.path.clone(), log.dropped, log.written)
    };
    let window_start = dropped;
    let end = dropped.saturating_add(written);
    let Some(path) = path else {
        return Ok(ShellOutputChunk {
            state,
            window_start,
            next_offset: window_start,
            total_bytes: window_start,
            output_path: None,
            text: String::new(),
        });
    };
    let bytes = std::fs::read(&path)
        .with_context(|| format!("failed to read background log {}", path.display()))?;
    let begin = offset.max(window_start).saturating_sub(window_start) as usize;
    let begin = begin.min(bytes.len());
    let limit = bytes.len().min(begin.saturating_add(max_bytes));
    let mut begin = begin;
    while begin < limit && !is_char_boundary(&bytes, begin) {
        begin += 1;
    }
    let mut limit = limit;
    while limit > begin && !is_char_boundary(&bytes, limit) {
        limit -= 1;
    }
    let text = String::from_utf8_lossy(&bytes[begin..limit]).into_owned();
    Ok(ShellOutputChunk {
        state,
        window_start,
        next_offset: window_start.saturating_add(limit as u64),
        total_bytes: end,
        output_path: Some(path.to_string_lossy().to_string()),
        text,
    })
}
