//! Inline presentation for the line CLI.
//!
//! Output is append-only: status lines complete in place and are never redrawn
//! as a block, so the terminal keeps a scrollable transcript.

use crate::frontend::command::ToolsDisplayMode;
use crate::frontend::tui::i18n::{Language, Translator};
use crate::session::{ToolOutcome, TurnOutcome};
use crate::tool::ToolOutputStream;
use std::collections::HashMap;
use std::io::{self, IsTerminal, Write};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub(super) struct Palette {
    enabled: bool,
}

impl Palette {
    pub(super) fn auto() -> Self {
        let enabled = io::stdout().is_terminal()
            && std::env::var_os("NO_COLOR").is_none()
            && std::env::var("CLICOLOR").map_or(true, |value| value != "0")
            && std::env::var("TERM").map_or(true, |term| term != "dumb");
        Self { enabled }
    }

    fn paint(self, code: &str, text: &str) -> String {
        if self.enabled {
            format!("\x1b[{code}m{text}\x1b[0m")
        } else {
            text.to_string()
        }
    }

    fn dim(self, text: &str) -> String {
        self.paint("2", text)
    }

    fn bold(self, text: &str) -> String {
        self.paint("1", text)
    }

    fn accent(self, text: &str) -> String {
        self.paint("36", text)
    }

    fn success(self, text: &str) -> String {
        self.paint("32", text)
    }

    fn warning(self, text: &str) -> String {
        self.paint("33", text)
    }

    fn danger(self, text: &str) -> String {
        self.paint("31", text)
    }
}

pub(super) struct CliRenderer {
    palette: Palette,
    language: Language,
    animate: bool,
    activity: Option<ActivitySpinner>,
    tools: HashMap<String, ToolView>,
    at_line_start: bool,
    assistant_streaming: bool,
    turn_active: bool,
    error_printed: bool,
    tools_display: ToolsDisplayMode,
    usage: Option<(u64, u64, u64, u64)>,
}

struct ToolView {
    summary: String,
    started_at: Instant,
    header_printed: bool,
    at_line_start: bool,
}

impl CliRenderer {
    pub(super) fn new() -> Self {
        Self {
            palette: Palette::auto(),
            language: Language::En,
            animate: io::stdout().is_terminal(),
            activity: None,
            tools: HashMap::new(),
            at_line_start: true,
            assistant_streaming: false,
            turn_active: false,
            error_printed: false,
            tools_display: ToolsDisplayMode::Detailed,
            usage: None,
        }
    }

    pub(super) fn language(&self) -> Language {
        self.language
    }

    pub(super) fn set_language(&mut self, language: Language) {
        self.language = language;
    }

    pub(super) fn translator(&self) -> Translator {
        Translator::new(self.language)
    }

    pub(super) fn set_tools_display(&mut self, mode: ToolsDisplayMode) {
        self.tools_display = mode;
    }

    pub(super) fn tools_display(&self) -> ToolsDisplayMode {
        self.tools_display
    }

    pub(super) fn banner(&mut self, model: &str, session: &str) -> io::Result<()> {
        self.line(&format!(
            "{} {}",
            self.palette.bold("letcode"),
            self.palette.dim(model)
        ))?;
        self.line(
            &self.palette.dim(
                &self
                    .translator()
                    .t_fmt("cli.banner", &[("session", session)]),
            ),
        )
    }

    pub(super) fn prompt(&mut self) -> io::Result<()> {
        self.stop_activity()?;
        self.emit(&self.palette.accent("> "))
    }

    pub(super) fn clear_prompt_line(&mut self) -> io::Result<()> {
        self.emit("\n")
    }

    pub(super) fn turn_started(&mut self) -> io::Result<()> {
        self.turn_active = true;
        self.error_printed = false;
        self.usage = None;
        self.assistant_streaming = false;
        self.begin_activity(self.translator().t("cli.thinking"))
    }

    pub(super) fn begin_assistant(&mut self) -> io::Result<()> {
        self.stop_activity()?;
        if !self.assistant_streaming {
            self.ensure_newline()?;
            self.assistant_streaming = true;
        }
        Ok(())
    }

    pub(super) fn write_assistant(&mut self, delta: &str) -> io::Result<()> {
        self.emit(delta)
    }

    pub(super) fn finish_assistant(&mut self) -> io::Result<()> {
        self.ensure_newline()?;
        self.assistant_streaming = false;
        Ok(())
    }

    pub(super) fn tool_started(&mut self, call_id: &str, summary: &str) -> io::Result<()> {
        self.tools.insert(
            call_id.to_string(),
            ToolView {
                summary: summary.to_string(),
                started_at: Instant::now(),
                header_printed: false,
                at_line_start: true,
            },
        );
        self.assistant_streaming = false;
        self.turn_active = true;
        self.begin_activity(summary)
    }

    pub(super) fn tool_output(
        &mut self,
        call_id: &str,
        stream: ToolOutputStream,
        chunk: &str,
    ) -> io::Result<()> {
        self.stop_activity()?;
        self.assistant_streaming = false;
        if matches!(
            self.tools_display,
            ToolsDisplayMode::Result | ToolsDisplayMode::Compact
        ) {
            return Ok(());
        }

        let (summary, header_printed) = match self.tools.get(call_id) {
            Some(tool) => (tool.summary.clone(), tool.header_printed),
            None => (call_id.to_string(), false),
        };
        if !header_printed {
            self.ensure_newline()?;
            let header = format!(
                "{} {}",
                self.palette.accent("⏺"),
                self.palette.dim(&summary)
            );
            self.emit(&header)?;
            self.emit("\n")?;
            if let Some(tool) = self.tools.get_mut(call_id) {
                tool.header_printed = true;
                tool.at_line_start = true;
            }
        }

        let mut at_line_start = self
            .tools
            .get(call_id)
            .is_none_or(|tool| tool.at_line_start);
        let marker = if matches!(stream, ToolOutputStream::Stderr) {
            self.palette.danger("  │ ")
        } else {
            self.palette.dim("  │ ")
        };
        let text = prefix_lines(&mut at_line_start, &marker, chunk);
        self.emit(&text)?;
        if let Some(tool) = self.tools.get_mut(call_id) {
            tool.at_line_start = at_line_start;
        }
        Ok(())
    }

    pub(super) fn tool_finished(
        &mut self,
        call_id: &str,
        summary: &str,
        outcome: ToolOutcome,
    ) -> io::Result<()> {
        self.stop_activity()?;
        let success = matches!(outcome, ToolOutcome::Success);
        match self.tools.remove(call_id) {
            Some(tool) => {
                if !tool.at_line_start {
                    self.emit("\n")?;
                    self.at_line_start = true;
                }
                if success && tool.header_printed {
                    self.assistant_streaming = false;
                    return Ok(());
                }
                let duration = format_duration(tool.started_at.elapsed());
                self.write_status(success, &tool.summary, Some(&duration))?;
            }
            None => self.write_status(success, summary, None)?,
        }
        self.assistant_streaming = false;
        Ok(())
    }

    pub(super) fn tool_cancelled(&mut self, call_id: &str, name: &str) -> io::Result<()> {
        self.stop_activity()?;
        self.tools.remove(call_id);
        self.ensure_newline()?;
        self.assistant_streaming = false;
        let line = format!(
            "{} {}",
            self.palette.warning("✖"),
            self.palette.dim(
                &self
                    .translator()
                    .t_fmt("cli.tool_cancelled", &[("name", name)])
            )
        );
        self.emit(&line)?;
        self.emit("\n")
    }

    pub(super) fn notice(&mut self, message: &str) -> io::Result<()> {
        self.stop_activity()?;
        self.ensure_newline()?;
        self.assistant_streaming = false;
        let line = format!("{} {message}", self.palette.dim("•"));
        self.emit(&line)?;
        self.emit("\n")
    }

    pub(super) fn warning(&mut self, message: &str) -> io::Result<()> {
        self.stop_activity()?;
        self.ensure_newline()?;
        self.assistant_streaming = false;
        let line = format!("{} {message}", self.palette.warning("!"));
        self.emit(&line)?;
        self.emit("\n")
    }

    pub(super) fn error(&mut self, message: &str) -> io::Result<()> {
        self.stop_activity()?;
        self.ensure_newline()?;
        self.assistant_streaming = false;
        self.turn_active = true;
        self.error_printed = true;
        let line = format!("{} {message}", self.palette.danger("✖"));
        self.emit(&line)?;
        self.emit("\n")
    }

    pub(super) fn retry_scheduled(
        &mut self,
        retry: &crate::session::RetryLifecycleEvent,
    ) -> io::Result<()> {
        let t = self.translator();
        self.warning(&t.t_fmt(
            "runtime.retry_scheduled",
            &[
                ("reason", &t.model_failure_summary(retry.failure.summary())),
                ("seconds", &retry.delay_secs.to_string()),
                ("attempt", &retry.attempt.to_string()),
                ("max_attempts", &retry.max_attempts.to_string()),
            ],
        ))
    }

    pub(super) fn retry_started(&mut self) -> io::Result<()> {
        self.turn_active = true;
        self.begin_activity(self.translator().t("cli.retrying"))
    }

    pub(super) fn mark_turn_active(&mut self) {
        self.turn_active = true;
    }

    pub(super) fn record_usage(&mut self, used: u64, window: u64, input: u64, output: u64) {
        if used > 0 {
            self.usage = Some((used, window, input, output));
        }
    }

    pub(super) fn finish_turn(&mut self, outcome: Option<TurnOutcome>) -> io::Result<()> {
        if !self.turn_active {
            return Ok(());
        }
        self.stop_activity()?;
        self.ensure_newline()?;
        self.assistant_streaming = false;

        match outcome {
            Some(TurnOutcome::Interrupted) => {
                self.emit(
                    &self
                        .palette
                        .warning(&self.translator().t("cli.interrupted")),
                )?;
                self.emit("\n")?;
            }
            Some(TurnOutcome::Failed | TurnOutcome::Aborted) if !self.error_printed => {
                self.emit(&self.palette.danger(&self.translator().t("cli.turn_failed")))?;
                self.emit("\n")?;
            }
            Some(TurnOutcome::Failed | TurnOutcome::Aborted | TurnOutcome::Completed) | None => {}
        }

        if let Some((used, window, input, output)) = self.usage.take() {
            let line = if window > 0 {
                self.translator().t_fmt(
                    "cli.usage",
                    &[
                        ("input", &compact_count(input)),
                        ("output", &compact_count(output)),
                        ("used", &compact_count(used)),
                        ("window", &compact_count(window)),
                    ],
                )
            } else {
                format!("  ↑{} ↓{}", compact_count(input), compact_count(output))
            };
            self.emit(&self.palette.dim(&line))?;
            self.emit("\n")?;
        }

        self.emit("\n")?;
        self.turn_active = false;
        Ok(())
    }

    pub(super) fn stop_activity(&mut self) -> io::Result<()> {
        if let Some(activity) = self.activity.take() {
            activity.stop()?;
        }
        Ok(())
    }

    pub(super) fn line(&mut self, text: &str) -> io::Result<()> {
        self.stop_activity()?;
        self.ensure_newline()?;
        self.emit(text)?;
        self.emit("\n")
    }

    fn write_status(&mut self, ok: bool, summary: &str, duration: Option<&str>) -> io::Result<()> {
        self.ensure_newline()?;
        let mark = if ok {
            self.palette.success("✔")
        } else {
            self.palette.danger("✖")
        };
        let mut line = format!("{mark} {}", self.palette.dim(summary));
        if let Some(duration) = duration {
            line.push(' ');
            line.push_str(&self.palette.dim(&format!("({duration})")));
        }
        self.emit(&line)?;
        self.emit("\n")
    }

    fn begin_activity(&mut self, label: impl Into<String>) -> io::Result<()> {
        self.stop_activity()?;
        self.ensure_newline()?;
        if self.animate {
            self.activity = Some(ActivitySpinner::start(label.into(), self.palette));
        }
        Ok(())
    }

    fn ensure_newline(&mut self) -> io::Result<()> {
        if self.at_line_start {
            return Ok(());
        }
        self.emit("\n")
    }

    fn emit(&mut self, text: &str) -> io::Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let mut stdout = io::stdout();
        stdout.write_all(text.as_bytes())?;
        stdout.flush()?;
        self.at_line_start = text.ends_with('\n');
        Ok(())
    }
}

pub(super) fn prefix_lines(at_line_start: &mut bool, prefix: &str, chunk: &str) -> String {
    let mut out = String::with_capacity(chunk.len() + prefix.len());
    for ch in chunk.chars() {
        if *at_line_start {
            out.push_str(prefix);
            *at_line_start = false;
        }
        out.push(ch);
        if ch == '\n' {
            *at_line_start = true;
        }
    }
    out
}

fn format_duration(duration: Duration) -> String {
    let seconds = duration.as_secs_f64();
    if seconds < 60.0 {
        format!("{seconds:.1}s")
    } else {
        let total = duration.as_secs();
        format!("{}m{:02}s", total / 60, total % 60)
    }
}

fn compact_count(value: u64) -> String {
    const K: f64 = 1_000.0;
    const M: f64 = 1_000_000.0;

    if value >= 1_000_000 {
        format!("{:.1}M", value as f64 / M)
    } else if value >= 1_000 {
        format!("{:.1}K", value as f64 / K)
    } else {
        value.to_string()
    }
}

struct ActivitySpinner {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl ActivitySpinner {
    fn start(label: String, palette: Palette) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let label = crate::tool::format::truncate_label(&label, 60);
        let handle = thread::spawn(move || {
            const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            let started_at = Instant::now();
            let mut index = 0;
            while !thread_stop.load(Ordering::Relaxed) {
                let elapsed = palette.dim(&format!("{:.1}s", started_at.elapsed().as_secs_f64()));
                let mut stdout = io::stdout();
                let _ = write!(
                    stdout,
                    "\r\x1b[2K{} {} {elapsed}",
                    FRAMES[index % FRAMES.len()],
                    label
                );
                let _ = stdout.flush();
                index += 1;
                thread::sleep(Duration::from_millis(80));
            }
        });
        Self { stop, handle }
    }

    fn stop(self) -> io::Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.handle.join();
        let mut stdout = io::stdout();
        stdout.write_all(b"\r\x1b[2K")?;
        stdout.flush()
    }
}
