use std::io::{self, IsTerminal, Stdout, Write};

use crossterm::cursor::{Hide, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
};
#[cfg(not(windows))]
use crossterm::event::{
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, SetTitle, disable_raw_mode, enable_raw_mode,
};
use ratatui::{Terminal, backend::CrosstermBackend};

pub type TuiTerminal = Terminal<CrosstermBackend<Stdout>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalStatus {
    Idle,
    Working,
    BlockedQuestion,
    BlockedPermission,
    Done,
    Error,
}

impl TerminalStatus {
    pub const fn osc7501_sequence(self) -> &'static str {
        match self {
            Self::Idle => "\x1b]7501;state=idle:app=letcode\x1b\\",
            Self::Working => "\x1b]7501;state=working:app=letcode\x1b\\",
            Self::BlockedQuestion => "\x1b]7501;state=blocked:kind=question:app=letcode\x1b\\",
            Self::BlockedPermission => "\x1b]7501;state=blocked:kind=permission:app=letcode\x1b\\",
            Self::Done => "\x1b]7501;state=done:app=letcode\x1b\\",
            Self::Error => "\x1b]7501;state=error:app=letcode\x1b\\",
        }
    }

    const fn is_transient(self) -> bool {
        matches!(
            self,
            Self::Working | Self::BlockedQuestion | Self::BlockedPermission
        )
    }
}

#[derive(Debug)]
struct TerminalStatusReporter {
    enabled: bool,
    last_status: Option<TerminalStatus>,
}

impl TerminalStatusReporter {
    fn new(enabled: bool) -> Self {
        Self {
            enabled,
            last_status: None,
        }
    }

    fn report(&mut self, writer: &mut impl Write, status: TerminalStatus) -> io::Result<()> {
        if !self.enabled || self.last_status == Some(status) {
            return Ok(());
        }

        writer.write_all(status.osc7501_sequence().as_bytes())?;
        writer.flush()?;
        self.last_status = Some(status);
        Ok(())
    }

    fn settle_on_exit(&mut self, writer: &mut impl Write) -> io::Result<()> {
        if self.last_status.is_some_and(TerminalStatus::is_transient) {
            self.report(writer, TerminalStatus::Idle)?;
        }
        Ok(())
    }
}

const RAW_MODE_BIT: u8 = 0b001;
const ALT_SCREEN_BIT: u8 = 0b010;
const MOUSE_CAPTURE_BIT: u8 = 0b100;
#[cfg(not(windows))]
const KEYBOARD_ENHANCEMENT_BIT: u8 = 0b1000;
const BRACKETED_PASTE_BIT: u8 = 0b1_0000;

/// RAII guard for TUI terminal ownership.
///
/// Once entered, callers should avoid any direct stdout writes until the guard is dropped.
/// This keeps raw-mode and ratatui rendering ownership centralized and avoids screen
/// corruption from concurrent output.
#[derive(Debug)]
pub struct TerminalGuard {
    init_bits: u8,
}

impl TerminalGuard {
    pub fn enter() -> io::Result<Self> {
        let mut guard = Self { init_bits: 0 };

        enable_raw_mode()?;
        guard.init_bits |= RAW_MODE_BIT;

        crossterm::execute!(io::stdout(), EnterAlternateScreen)?;
        guard.init_bits |= ALT_SCREEN_BIT;

        // kitty 键盘渐进增强协议（CSI > ... u）在 Windows 上不受 crossterm 0.28
        // 的 legacy Windows API 支持，启用会直接返回 Unsupported 错误，因此仅在
        // 非 Windows 平台启用。
        #[cfg(not(windows))]
        {
            crossterm::execute!(
                io::stdout(),
                PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
            )?;
            guard.init_bits |= KEYBOARD_ENHANCEMENT_BIT;
        }

        crossterm::execute!(io::stdout(), EnableMouseCapture)?;
        guard.init_bits |= MOUSE_CAPTURE_BIT;

        crossterm::execute!(io::stdout(), EnableBracketedPaste)?;
        guard.init_bits |= BRACKETED_PASTE_BIT;

        // 启用鼠标拖拽/移动跟踪（SGR 1003 模式）
        // EnableMouseCapture 只启用基本点击，不包括拖拽事件
        write!(io::stdout(), "\x1b[?1003h")?;
        io::stdout().flush()?;

        crossterm::execute!(io::stdout(), Hide)?;

        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = crossterm::execute!(io::stdout(), Show);

        if self.init_bits & MOUSE_CAPTURE_BIT != 0 {
            // 禁用鼠标移动跟踪
            let _ = write!(io::stdout(), "\x1b[?1003l");
            let _ = io::stdout().flush();
            let _ = crossterm::execute!(io::stdout(), DisableMouseCapture);
        }

        if self.init_bits & BRACKETED_PASTE_BIT != 0 {
            let _ = crossterm::execute!(io::stdout(), DisableBracketedPaste);
        }

        #[cfg(not(windows))]
        if self.init_bits & KEYBOARD_ENHANCEMENT_BIT != 0 {
            let _ = crossterm::execute!(io::stdout(), PopKeyboardEnhancementFlags);
        }

        if self.init_bits & ALT_SCREEN_BIT != 0 {
            let _ = crossterm::execute!(io::stdout(), LeaveAlternateScreen);
        }

        if self.init_bits & RAW_MODE_BIT != 0 {
            let _ = disable_raw_mode();
        }
    }
}

#[derive(Debug)]
pub struct OwnedTerminal {
    terminal: TuiTerminal,
    last_title: Option<String>,
    status_reporter: TerminalStatusReporter,
    _guard: TerminalGuard,
}

impl OwnedTerminal {
    pub fn new() -> io::Result<Self> {
        let guard = TerminalGuard::enter()?;
        let stdout_is_tty = io::stdout().is_terminal();
        let backend = CrosstermBackend::new(io::stdout());
        let mut terminal = Terminal::new(backend)?;
        terminal.clear()?;

        Ok(Self {
            terminal,
            last_title: None,
            status_reporter: TerminalStatusReporter::new(stdout_is_tty),
            _guard: guard,
        })
    }

    pub fn terminal_mut(&mut self) -> &mut TuiTerminal {
        &mut self.terminal
    }

    pub fn set_title(&mut self, title: &str) -> io::Result<()> {
        let title = sanitize_title(title);
        if self.last_title.as_deref() == Some(title.as_str()) {
            return Ok(());
        }

        let backend = self.terminal.backend_mut();
        crossterm::execute!(backend, SetTitle(&title))?;
        self.last_title = Some(title);
        Ok(())
    }

    pub fn set_status(&mut self, status: TerminalStatus) -> io::Result<()> {
        self.status_reporter
            .report(self.terminal.backend_mut(), status)
    }
}

impl Drop for OwnedTerminal {
    fn drop(&mut self) {
        let _ = self
            .status_reporter
            .settle_on_exit(self.terminal.backend_mut());
    }
}

fn sanitize_title(title: &str) -> String {
    title
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc7501_sequences_follow_protocol_format() {
        assert_eq!(
            TerminalStatus::Idle.osc7501_sequence(),
            "\x1b]7501;state=idle:app=letcode\x1b\\"
        );
        assert_eq!(
            TerminalStatus::Working.osc7501_sequence(),
            "\x1b]7501;state=working:app=letcode\x1b\\"
        );
        assert_eq!(
            TerminalStatus::BlockedQuestion.osc7501_sequence(),
            "\x1b]7501;state=blocked:kind=question:app=letcode\x1b\\"
        );
        assert_eq!(
            TerminalStatus::BlockedPermission.osc7501_sequence(),
            "\x1b]7501;state=blocked:kind=permission:app=letcode\x1b\\"
        );
        assert_eq!(
            TerminalStatus::Done.osc7501_sequence(),
            "\x1b]7501;state=done:app=letcode\x1b\\"
        );
        assert_eq!(
            TerminalStatus::Error.osc7501_sequence(),
            "\x1b]7501;state=error:app=letcode\x1b\\"
        );
    }

    #[test]
    fn status_reporter_deduplicates_and_respects_tty_gate() {
        let mut disabled_out = Vec::new();
        let mut disabled = TerminalStatusReporter::new(false);
        disabled
            .report(&mut disabled_out, TerminalStatus::Working)
            .expect("disabled write");
        disabled
            .settle_on_exit(&mut disabled_out)
            .expect("disabled settle");
        assert!(disabled_out.is_empty());

        let mut out = Vec::new();
        let mut reporter = TerminalStatusReporter::new(true);
        reporter
            .report(&mut out, TerminalStatus::Idle)
            .expect("initial idle");
        reporter
            .report(&mut out, TerminalStatus::Idle)
            .expect("duplicate idle");
        reporter
            .report(&mut out, TerminalStatus::BlockedQuestion)
            .expect("blocked question");
        reporter
            .report(&mut out, TerminalStatus::BlockedPermission)
            .expect("blocked permission");
        assert_eq!(
            String::from_utf8(out).expect("utf8"),
            concat!(
                "\x1b]7501;state=idle:app=letcode\x1b\\",
                "\x1b]7501;state=blocked:kind=question:app=letcode\x1b\\",
                "\x1b]7501;state=blocked:kind=permission:app=letcode\x1b\\",
            )
        );
    }

    #[test]
    fn status_reporter_settles_transient_to_idle_and_retains_final_states_on_drop() {
        for retained in [
            TerminalStatus::Idle,
            TerminalStatus::Done,
            TerminalStatus::Error,
        ] {
            let mut out = Vec::new();
            let mut reporter = TerminalStatusReporter::new(true);
            reporter.report(&mut out, retained).expect("report");
            out.clear();
            reporter
                .settle_on_exit(&mut out)
                .expect("retain final state");
            assert!(out.is_empty(), "{retained:?} should stay untouched on exit");
        }

        for transient in [
            TerminalStatus::Working,
            TerminalStatus::BlockedQuestion,
            TerminalStatus::BlockedPermission,
        ] {
            let mut out = Vec::new();
            let mut reporter = TerminalStatusReporter::new(true);
            reporter.report(&mut out, transient).expect("report");
            out.clear();
            reporter
                .settle_on_exit(&mut out)
                .expect("settle transient state");
            assert_eq!(
                String::from_utf8(out).expect("utf8"),
                TerminalStatus::Idle.osc7501_sequence(),
                "{transient:?} should settle to idle on exit"
            );
        }
    }
}
