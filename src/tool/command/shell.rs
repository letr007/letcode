use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::AsyncReadExt;
use tokio::sync::oneshot;

use super::super::process_tree::ManagedChild;
use super::{StreamAccumulator, StreamOutput, spawn_workspace_shell};
use crate::tool::{ToolOutputEmitter, ToolOutputStream};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShellResult {
    pub shell: String,
    pub exit_code: Option<i32>,
    pub cancelled: bool,
    pub stdout: ShellOutput,
    pub stderr: ShellOutput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ShellOutput {
    pub text: String,
    pub truncated: bool,
    pub local_path: Option<PathBuf>,
}

impl From<StreamOutput> for ShellOutput {
    fn from(output: StreamOutput) -> Self {
        Self {
            text: output.text,
            truncated: output.truncated,
            local_path: output.local_path.map(PathBuf::from),
        }
    }
}

pub(crate) struct ShellProcess {
    shell: &'static str,
    child: ManagedChild,
}

impl ShellProcess {
    pub(crate) fn spawn(command: &str, root: &Path) -> Result<Self> {
        let (shell, child) = spawn_workspace_shell(command, root)
            .with_context(|| format!("failed to spawn shell command: {command}"))?;
        Ok(Self { shell, child })
    }

    pub(crate) async fn run(
        mut self,
        mut cancel: oneshot::Receiver<()>,
        emit: ToolOutputEmitter<'_>,
    ) -> Result<ShellResult> {
        let mut stdout = self
            .child
            .take_stdout()
            .ok_or_else(|| anyhow!("failed to capture command stdout"))?;
        let mut stderr = self
            .child
            .take_stderr()
            .ok_or_else(|| anyhow!("failed to capture command stderr"))?;
        let mut stdout_acc = StreamAccumulator::new();
        let mut stderr_acc = StreamAccumulator::new();
        let mut stdout_utf8 = Utf8Decoder::default();
        let mut stderr_utf8 = Utf8Decoder::default();
        let mut stdout_buf = [0u8; 8192];
        let mut stderr_buf = [0u8; 8192];
        let mut stdout_open = true;
        let mut stderr_open = true;
        let mut cancelled = false;

        while stdout_open || stderr_open {
            tokio::select! {
                _ = &mut cancel, if !cancelled => {
                    cancelled = true;
                    break;
                }
                read = stdout.read(&mut stdout_buf), if stdout_open => {
                    let read = read.context("failed to read command stdout")?;
                    stdout_open = read > 0;
                    if stdout_open {
                        let text = stdout_utf8.push(&stdout_buf[..read]);
                        emit_chunk(ToolOutputStream::Stdout, text, &mut stdout_acc, &mut *emit)?;
                    }
                }
                read = stderr.read(&mut stderr_buf), if stderr_open => {
                    let read = read.context("failed to read command stderr")?;
                    stderr_open = read > 0;
                    if stderr_open {
                        let text = stderr_utf8.push(&stderr_buf[..read]);
                        emit_chunk(ToolOutputStream::Stderr, text, &mut stderr_acc, &mut *emit)?;
                    }
                }
            }
        }

        let mut status = None;
        if !cancelled {
            tokio::select! {
                result = self.child.wait() => {
                    status = Some(result.context("failed to wait for shell exit")?);
                }
                _ = &mut cancel => {
                    cancelled = true;
                }
            }
        }
        let status = match status {
            Some(status) => status,
            None => self
                .child
                .terminate_and_wait()
                .await
                .context("failed to terminate shell after cancel")?,
        };
        self.child.disarm();
        close_stream(
            ToolOutputStream::Stdout,
            &mut stdout_acc,
            &mut stdout_utf8,
            &mut *emit,
        )?;
        close_stream(
            ToolOutputStream::Stderr,
            &mut stderr_acc,
            &mut stderr_utf8,
            &mut *emit,
        )?;

        Ok(ShellResult {
            shell: self.shell.to_string(),
            exit_code: status.code(),
            cancelled,
            stdout: ShellOutput::from(stdout_acc.output),
            stderr: ShellOutput::from(stderr_acc.output),
        })
    }
}

fn emit_chunk(
    stream: ToolOutputStream,
    text: String,
    acc: &mut StreamAccumulator,
    emit: ToolOutputEmitter<'_>,
) -> Result<()> {
    if text.is_empty() {
        return Ok(());
    }
    acc.push(&text);
    emit(stream, text)
}

fn close_stream(
    stream: ToolOutputStream,
    acc: &mut StreamAccumulator,
    decoder: &mut Utf8Decoder,
    emit: ToolOutputEmitter<'_>,
) -> Result<()> {
    let rest = decoder.finish();
    emit_chunk(stream, rest, acc, emit)
}

#[derive(Default)]
struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.pending.extend_from_slice(bytes);
        let mut text = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(valid) => {
                    text.push_str(valid);
                    self.pending.clear();
                    break;
                }
                Err(error) => {
                    let valid = error.valid_up_to();
                    text.push_str(std::str::from_utf8(&self.pending[..valid]).unwrap_or_default());
                    match error.error_len() {
                        Some(len) => {
                            text.push_str(&String::from_utf8_lossy(
                                &self.pending[valid..valid + len],
                            ));
                            self.pending.drain(..valid + len);
                        }
                        None => {
                            self.pending.drain(..valid);
                            break;
                        }
                    }
                }
            }
        }
        text
    }

    fn finish(&mut self) -> String {
        let text = String::from_utf8_lossy(&self.pending).into_owned();
        self.pending.clear();
        text
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/tool/command/shell_tests.rs"]
mod shell_tests;
