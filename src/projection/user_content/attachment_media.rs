use std::fmt;
use std::path::Path;

use super::{UserAttachment, is_plain_text_mime};

pub const MAX_BINARY_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_TEXT_ATTACHMENT_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentRejection {
    UnsupportedType { mime: String },
    Empty,
    BinaryTooLarge,
    TextTooLarge,
    BinaryContent { label: String },
}

impl fmt::Display for AttachmentRejection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedType { mime } => write!(
                f,
                "unsupported media type: {mime} (supported: image, PDF, plain text)"
            ),
            Self::Empty => f.write_str("attachment is empty"),
            Self::BinaryTooLarge => f.write_str("attachment exceeds 20 MB limit"),
            Self::TextTooLarge => f.write_str("text file exceeds 512 KB limit"),
            Self::BinaryContent { label } => write!(
                f,
                "unsupported binary file: {label} (supported: image, PDF, plain text)"
            ),
        }
    }
}

impl std::error::Error for AttachmentRejection {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentMedia {
    label: String,
    mime: String,
}

impl AttachmentMedia {
    pub fn classify(label: impl Into<String>, raw_mime: &str) -> Result<Self, AttachmentRejection> {
        let label = label.into();
        let mime = infer_media_mime(&label, raw_mime);
        if is_blocked_binary_mime(&mime) || is_blocked_binary_extension(&label) {
            return Err(AttachmentRejection::UnsupportedType { mime });
        }
        Ok(Self { label, mime })
    }

    fn is_binary(&self) -> bool {
        self.mime.starts_with("image/") || self.mime == "application/pdf"
    }

    pub fn check_size(&self, size_bytes: u64) -> Result<(), AttachmentRejection> {
        let (limit, rejection) = if self.is_binary() {
            (
                MAX_BINARY_ATTACHMENT_BYTES,
                AttachmentRejection::BinaryTooLarge,
            )
        } else {
            (MAX_TEXT_ATTACHMENT_BYTES, AttachmentRejection::TextTooLarge)
        };
        if size_bytes > limit as u64 {
            Err(rejection)
        } else {
            Ok(())
        }
    }

    pub fn into_attachment(self, bytes: &[u8]) -> Result<UserAttachment, AttachmentRejection> {
        if bytes.is_empty() {
            return Err(AttachmentRejection::Empty);
        }
        self.check_size(bytes.len() as u64)?;
        let mut mime = self.mime.clone();
        if !self.is_binary() {
            if !looks_like_utf8_text(bytes) {
                return Err(AttachmentRejection::BinaryContent { label: self.label });
            }
            if !is_plain_text_mime(&mime) {
                mime = "text/plain".to_string();
            }
        }
        Ok(UserAttachment::from_bytes(self.label, mime, bytes))
    }
}

fn infer_media_mime(label: &str, raw_mime: &str) -> String {
    let trimmed = raw_mime
        .split(';')
        .next()
        .unwrap_or(raw_mime)
        .trim()
        .to_ascii_lowercase();
    if is_supported_media_mime(&trimmed) {
        return trimmed;
    }
    let ext = Path::new(label)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("png") => "image/png".to_string(),
        Some("jpg" | "jpeg") => "image/jpeg".to_string(),
        Some("webp") => "image/webp".to_string(),
        Some("gif") => "image/gif".to_string(),
        Some("svg") => "image/svg+xml".to_string(),
        Some("heic") => "image/heic".to_string(),
        Some("pdf") => "application/pdf".to_string(),
        Some("json" | "jsonl") => "application/json".to_string(),
        Some("xml") => "application/xml".to_string(),
        Some("yaml" | "yml") => "text/yaml".to_string(),
        Some("toml") => "text/plain".to_string(),
        Some("md" | "markdown") => "text/markdown".to_string(),
        Some("csv") => "text/csv".to_string(),
        Some("tsv") => "text/tab-separated-values".to_string(),
        Some("html" | "htm") => "text/html".to_string(),
        Some("css" | "scss") => "text/css".to_string(),
        Some(
            "txt" | "log" | "ini" | "cfg" | "conf" | "env" | "diff" | "patch" | "rst" | "org"
            | "tex" | "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "py" | "go" | "java"
            | "kt" | "swift" | "c" | "cc" | "cpp" | "h" | "hpp" | "cs" | "rb" | "php" | "sh"
            | "bash" | "zsh" | "fish" | "ps1" | "sql" | "graphql" | "proto",
        ) => "text/plain".to_string(),
        _ => trimmed,
    }
}

fn is_blocked_binary_mime(mime: &str) -> bool {
    mime.starts_with("audio/")
        || mime.starts_with("video/")
        || mime.starts_with("font/")
        || mime.starts_with("application/vnd.")
        || matches!(
            mime,
            "application/zip"
                | "application/x-zip-compressed"
                | "application/gzip"
                | "application/x-gzip"
                | "application/x-tar"
                | "application/x-7z-compressed"
                | "application/x-rar-compressed"
                | "application/msword"
                | "application/rtf"
                | "application/wasm"
                | "application/x-executable"
                | "application/x-mach-binary"
                | "application/x-dosexec"
        )
}

fn is_blocked_binary_extension(label: &str) -> bool {
    let ext = Path::new(label)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    matches!(
        ext.as_deref(),
        Some(
            "mp3"
                | "wav"
                | "ogg"
                | "m4a"
                | "flac"
                | "aac"
                | "mp4"
                | "webm"
                | "mov"
                | "avi"
                | "mkv"
                | "doc"
                | "docx"
                | "xls"
                | "xlsx"
                | "ppt"
                | "pptx"
                | "odt"
                | "ods"
                | "odp"
                | "zip"
                | "tar"
                | "gz"
                | "tgz"
                | "bz2"
                | "xz"
                | "7z"
                | "rar"
                | "exe"
                | "dll"
                | "so"
                | "dylib"
                | "dmg"
                | "iso"
                | "wasm"
                | "bin"
                | "o"
                | "a"
                | "class"
                | "pyc"
                | "ttf"
                | "otf"
                | "woff"
                | "woff2"
                | "sqlite"
                | "db"
        )
    )
}

fn looks_like_utf8_text(bytes: &[u8]) -> bool {
    if std::str::from_utf8(bytes).is_err() {
        return false;
    }
    !bytes
        .iter()
        .any(|&b| matches!(b, 0x00..=0x08 | 0x0B | 0x0E..=0x1A | 0x1C..=0x1F | 0x7F))
}

fn is_supported_media_mime(mime: &str) -> bool {
    mime.starts_with("image/") || mime == "application/pdf" || is_plain_text_mime(mime)
}
