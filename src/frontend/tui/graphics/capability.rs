use crate::frontend::tui::terminal_input::{TerminalCapabilities, TerminalProbeRequest};
use crossterm::terminal::{WindowSize, window_size};
use std::io::{self, IsTerminal};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Protocol {
    Kitty,
    Sixel,
}

#[derive(Clone, Copy)]
pub(crate) enum GraphicsMode {
    Auto,
    Forced(Protocol),
    Disabled,
}

impl GraphicsMode {
    pub(crate) fn from_env() -> Self {
        if !io::stdout().is_terminal() {
            return Self::Disabled;
        }
        Self::from_override(std::env::var("LETCODE_GRAPHICS").ok().as_deref())
    }

    fn from_override(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            None => Self::Auto,
            Some(s) if s.eq_ignore_ascii_case("kitty") => Self::Forced(Protocol::Kitty),
            Some(s) if s.eq_ignore_ascii_case("sixel") => Self::Forced(Protocol::Sixel),
            Some(_) => Self::Disabled,
        }
    }

    pub(crate) fn probe_request(self) -> TerminalProbeRequest {
        TerminalProbeRequest {
            graphics: matches!(self, Self::Auto),
            cell_size: !matches!(self, Self::Disabled)
                && std::env::var_os("LETCODE_CELL_SIZE").is_none(),
        }
    }

    pub(crate) fn select_protocol(self, capabilities: &TerminalCapabilities) -> Option<Protocol> {
        match self {
            Self::Forced(protocol) => Some(protocol),
            Self::Auto if capabilities.kitty => Some(Protocol::Kitty),
            Self::Auto if capabilities.sixel => Some(Protocol::Sixel),
            Self::Auto | Self::Disabled => None,
        }
    }
}

pub(crate) fn cell_size(protocol: Protocol, measured: Option<(u16, u16)>) -> Option<(u16, u16)> {
    resolve_size(
        protocol,
        measured,
        |name| std::env::var(name).ok(),
        || window_size().ok(),
    )
}

fn windows_terminal(var: &impl Fn(&str) -> Option<String>) -> bool {
    let has = |name| var(name).is_some_and(|value| !value.trim().is_empty());
    let term = var("TERM").unwrap_or_default().to_ascii_lowercase();
    if term.starts_with("screen")
        || term.starts_with("tmux")
        || has("TMUX")
        || has("STY")
        || has("ZELLIJ")
    {
        return false;
    }
    match var("TERM_PROGRAM")
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "windowsterminal" | "windows terminal" => true,
        "" => has("WT_SESSION"),
        _ => false,
    }
}

fn resolve_size(
    protocol: Protocol,
    measured: Option<(u16, u16)>,
    var: impl Fn(&str) -> Option<String>,
    window: impl FnOnce() -> Option<WindowSize>,
) -> Option<(u16, u16)> {
    if let Some(value) = var("LETCODE_CELL_SIZE") {
        let (width, height) = value.split_once(['x', 'X'])?;
        let (width, height) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
        return (width > 0 && height > 0).then_some((width, height));
    }
    if protocol == Protocol::Sixel && windows_terminal(&var) {
        // Windows Terminal 按每格 10×20 虚拟像素缩放 Sixel，见 microsoft/terminal#17504。
        return Some((10, 20));
    }
    let size = window().and_then(|size| {
        let width = size.width.checked_div(size.columns)?;
        let height = size.height.checked_div(size.rows)?;
        (width > 0 && height > 0).then_some((width, height))
    });
    size.or(measured)
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/graphics/capability_tests.rs"]
mod tests;
