use std::io::{self, IsTerminal};

use crossterm::terminal::{WindowSize, window_size};

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Protocol {
    Kitty,
    Sixel,
}

enum Host {
    KittyCompatible,
    WindowsTerminal,
}

pub(crate) fn detect() -> Option<Protocol> {
    if !io::stdout().is_terminal() {
        return None;
    }
    protocol_from_env(env)
}

pub(crate) fn cell_size(protocol: Protocol) -> Option<(u16, u16)> {
    resolve_size(protocol, env, || window_size().ok())
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn protocol_from_env(var: impl Fn(&str) -> Option<String>) -> Option<Protocol> {
    if let Some(value) = var("LETCODE_GRAPHICS") {
        return match value.trim().to_ascii_lowercase().as_str() {
            "kitty" => Some(Protocol::Kitty),
            "sixel" => Some(Protocol::Sixel),
            _ => None,
        };
    }
    Some(match host(var)? {
        Host::KittyCompatible => Protocol::Kitty,
        Host::WindowsTerminal => Protocol::Sixel,
    })
}

fn host(var: impl Fn(&str) -> Option<String>) -> Option<Host> {
    let has = |name| var(name).is_some_and(|value| !value.trim().is_empty());
    let term = var("TERM").unwrap_or_default().to_ascii_lowercase();
    if term == "dumb"
        || term.starts_with("screen")
        || term.starts_with("tmux")
        || has("TMUX")
        || has("STY")
        || has("ZELLIJ")
    {
        return None;
    }

    let program = var("TERM_PROGRAM").unwrap_or_default().to_ascii_lowercase();
    match program.trim() {
        "ghostty" | "kitty" => Some(Host::KittyCompatible),
        "windowsterminal" | "windows terminal" => Some(Host::WindowsTerminal),
        "" => match term.as_str() {
            "xterm-ghostty" | "ghostty" | "xterm-kitty" | "kitty" => Some(Host::KittyCompatible),
            _ if has("KITTY_WINDOW_ID") || has("GHOSTTY_RESOURCES_DIR") => {
                Some(Host::KittyCompatible)
            }
            _ if has("WT_SESSION") => Some(Host::WindowsTerminal),
            _ => None,
        },
        _ => None,
    }
}

fn resolve_size(
    protocol: Protocol,
    var: impl Fn(&str) -> Option<String>,
    window: impl FnOnce() -> Option<WindowSize>,
) -> Option<(u16, u16)> {
    let (width, height) = if let Some(value) = var("LETCODE_CELL_SIZE") {
        let (width, height) = value.split_once(['x', 'X'])?;
        (width.trim().parse().ok()?, height.trim().parse().ok()?)
    } else if protocol == Protocol::Sixel && matches!(host(var), Some(Host::WindowsTerminal)) {
        // Windows Terminal 按每格 10×20 虚拟像素缩放 Sixel，见 microsoft/terminal#17504。
        (10, 20)
    } else {
        let size = window()?;
        (
            size.width.checked_div(size.columns)?,
            size.height.checked_div(size.rows)?,
        )
    };
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/graphics/capability_tests.rs"]
mod tests;
