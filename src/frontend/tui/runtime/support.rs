//! Runtime support statics, constants, and tiny helpers, independent of the
//! orchestrator. These hold no `TuiRuntime` state, so they live apart from the
//! God-file body.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::frontend::tui::i18n::Translator;
use crate::frontend::tui::state::McpDiscoveryState;
use crate::projection::user_content::{AttachmentMedia, AttachmentRejection, UserAttachment};

pub(crate) const TERMINAL_TITLE_TICKS_PER_FRAME: usize = 3;
const TERMINAL_TITLE_APP_NAME: &str = "LetCode";
const TERMINAL_TITLE_SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
const MCP_DISCOVERY_LOADING_DESCRIPTION: &str = "Discovering MCP servers";
static NEXT_SUBMISSION_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn mcp_discovery_description(discovery: McpDiscoveryState) -> Option<String> {
    match discovery {
        McpDiscoveryState::Loading => Some(MCP_DISCOVERY_LOADING_DESCRIPTION.into()),
        McpDiscoveryState::Ready => None,
    }
}

pub(crate) fn next_submission_id() -> String {
    format!(
        "user-submission-{}",
        NEXT_SUBMISSION_ID.fetch_add(1, Ordering::Relaxed)
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardPasteContext {
    Composer,
    Dialog,
    Question,
    Permission,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ClipboardPasteChoice {
    Image,
    Text,
    None,
}

pub(in crate::frontend::tui) fn write_clipboard(text: String) -> Result<(), &'static str> {
    arboard::Clipboard::new()
        .map_err(|_| "runtime.clipboard_unavailable")?
        .set_text(text)
        .map_err(|_| "runtime.copy_failed")
}

pub(crate) fn choose_clipboard_paste(
    context: ClipboardPasteContext,
    has_text: bool,
    has_image: bool,
) -> ClipboardPasteChoice {
    if matches!(context, ClipboardPasteContext::Composer) && has_image {
        ClipboardPasteChoice::Image
    } else if has_text {
        ClipboardPasteChoice::Text
    } else {
        ClipboardPasteChoice::None
    }
}

pub(crate) fn file_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned())
}

pub(crate) fn file_attachment(path: &Path, t: &Translator) -> Result<UserAttachment, String> {
    let rejection = |error| {
        t.t(match error {
            AttachmentRejection::UnsupportedType { .. }
            | AttachmentRejection::BinaryContent { .. } => "runtime.attachment_unsupported",
            AttachmentRejection::Empty => "runtime.attachment_empty",
            AttachmentRejection::BinaryTooLarge => "runtime.attachment_binary_limit",
            AttachmentRejection::TextTooLarge => "runtime.attachment_text_limit",
        })
    };
    let read_error = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => t.t("runtime.attachment_missing"),
        std::io::ErrorKind::PermissionDenied => t.t("runtime.attachment_denied"),
        _ => t.t_fmt(
            "runtime.attachment_read_failed",
            &[("error", &error.to_string())],
        ),
    };
    let media = AttachmentMedia::classify(file_label(path), "application/octet-stream")
        .map_err(rejection)?;
    let metadata = std::fs::metadata(path).map_err(read_error)?;
    if !metadata.is_file() {
        return Err(t.t("runtime.attachment_not_file"));
    }
    media.check_size(metadata.len()).map_err(rejection)?;
    let bytes = std::fs::read(path).map_err(read_error)?;
    media.into_attachment(&bytes).map_err(rejection)
}

/// Terminals deliver a file drop as a bracketed paste of shell-quoted absolute paths.
pub(crate) fn dropped_file_paths(text: &str) -> Option<Vec<PathBuf>> {
    let paths = split_shell_words(text)?
        .into_iter()
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    (!paths.is_empty()
        && paths
            .iter()
            .all(|path| path.is_absolute() && path.is_file()))
    .then_some(paths)
}

fn split_shell_words(text: &str) -> Option<Vec<String>> {
    let backslash_escapes = !cfg!(windows);
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '\'' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '\'' => break,
                        quoted => word.push(quoted),
                    }
                }
            }
            '"' => {
                in_word = true;
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' if backslash_escapes => match chars.next()? {
                            escaped @ ('"' | '\\' | '$' | '`') => word.push(escaped),
                            other => {
                                word.push('\\');
                                word.push(other);
                            }
                        },
                        quoted => word.push(quoted),
                    }
                }
            }
            '\\' if backslash_escapes => {
                in_word = true;
                word.push(chars.next()?);
            }
            separator if separator.is_whitespace() => {
                if in_word {
                    words.push(std::mem::take(&mut word));
                    in_word = false;
                }
            }
            other => {
                in_word = true;
                word.push(other);
            }
        }
    }
    if in_word {
        words.push(word);
    }
    Some(words)
}

pub(crate) fn format_terminal_title(
    session_title: Option<&str>,
    spinner_frame: Option<usize>,
) -> String {
    let title = match session_title.filter(|title| !title.trim().is_empty()) {
        Some(title) => format!("{TERMINAL_TITLE_APP_NAME} | {title}"),
        None => TERMINAL_TITLE_APP_NAME.to_string(),
    };
    match spinner_frame {
        Some(frame) => format!(
            "{} {title}",
            TERMINAL_TITLE_SPINNER[frame % TERMINAL_TITLE_SPINNER.len()]
        ),
        None => title,
    }
}
