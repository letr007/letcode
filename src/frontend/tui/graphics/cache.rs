use std::{
    collections::VecDeque,
    io::{Cursor, Read},
    path::{Component, Path, PathBuf},
    thread::{self, JoinHandle},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageReader, Limits, RgbaImage, imageops};

use crate::projection::user_content::UserAttachment;

pub(crate) enum PreviewSource<'a> {
    Attachment(&'a UserAttachment),
    Workspace(&'a str),
}

impl PreviewSource<'_> {
    pub(crate) fn id(&self) -> String {
        match self {
            Self::Attachment(attachment) => attachment.id.clone(),
            Self::Workspace(path) => format!("workspace:{path}"),
        }
    }
}

pub(crate) fn workspace_image_path(dest: &str) -> bool {
    let path = Path::new(dest);
    !dest.contains([':', '\\'])
        && !dest.chars().any(char::is_control)
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
        && path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                matches!(
                    ext.to_ascii_lowercase().as_str(),
                    "png" | "jpg" | "jpeg" | "gif" | "webp"
                )
            })
}

fn workspace_bytes(root: &Path, path: &str) -> Option<Vec<u8>> {
    let file = root.join(path).canonicalize().ok()?;
    if !file.starts_with(root) || !file.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let limit = crate::tool::MAX_READ_IMAGE_BYTES;
    std::fs::File::open(file)
        .ok()?
        .take(limit + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= limit).then_some(bytes)
}

const CACHE_BYTES: usize = 32 * 1024 * 1024;
const MAX_PREVIEW_PIXELS: u32 = 2 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    id: String,
    size: (u16, u16),
}

struct Entry {
    key: Key,
    cell: (u16, u16),
    pixels: Option<RgbaImage>,
    number: u32,
}

#[derive(Default)]
pub(crate) struct PreviewCache {
    workspace: PathBuf,
    pub(super) cell: (u16, u16),
    entries: VecDeque<Entry>,
    pending: Option<JoinHandle<Entry>>,
    serial: u32,
}

impl PreviewCache {
    pub(super) fn new(workspace: &Path) -> Self {
        Self {
            workspace: workspace.to_owned(),
            ..Self::default()
        }
    }

    pub(super) fn begin_frame(&mut self, cell: (u16, u16)) {
        if self.cell != cell {
            self.entries.clear();
            self.cell = cell;
        }
        if self.pending.as_ref().is_some_and(JoinHandle::is_finished) {
            let Ok(entry) = self.pending.take().unwrap().join() else {
                return;
            };
            if entry.cell != cell {
                return;
            }
            let mut bytes = entry.pixels.as_ref().map_or(0, |image| image.len());
            self.entries.truncate(63);
            self.entries.retain(|old| {
                bytes += old.pixels.as_ref().map_or(0, |image| image.len());
                bytes <= CACHE_BYTES
            });
            self.entries.push_front(entry);
        }
    }

    pub(crate) fn request(&mut self, id: &str, source: PreviewSource<'_>, size: (u16, u16)) {
        if let Some(index) = self
            .entries
            .iter()
            .position(|entry| entry.key.id == id && entry.key.size == size)
        {
            let entry = self.entries.remove(index).unwrap();
            self.entries.push_front(entry);
        } else if self.pending.is_none() {
            self.serial = self.serial.wrapping_add(1).max(1);
            let number = self.serial;
            let cell = self.cell;
            let key = Key {
                id: id.to_owned(),
                size,
            };
            let load: Box<dyn FnOnce() -> Option<Vec<u8>> + Send> = match source {
                PreviewSource::Attachment(attachment) => {
                    let data = attachment.data_url.clone();
                    Box::new(move || STANDARD.decode(data.split_once(',')?.1).ok())
                }
                PreviewSource::Workspace(path) => {
                    let path = path.to_owned();
                    let root = self.workspace.clone();
                    Box::new(move || workspace_bytes(&root, &path))
                }
            };
            self.pending = Some(thread::spawn(move || Entry {
                pixels: load().and_then(|bytes| decode(bytes, size, cell)),
                key,
                number,
                cell,
            }));
        }
    }

    pub(super) fn find(&self, id: &str, size: (u16, u16)) -> Option<u32> {
        self.entries
            .iter()
            .find(|entry| entry.key.id == id && entry.key.size == size && entry.pixels.is_some())
            .map(|entry| entry.number)
    }

    pub(super) fn pixels(&self, number: u32) -> Option<&RgbaImage> {
        self.entries
            .iter()
            .find(|entry| entry.number == number)?
            .pixels
            .as_ref()
    }
}

fn decode(bytes: Vec<u8>, size: (u16, u16), cell: (u16, u16)) -> Option<RgbaImage> {
    let width = u32::from(size.0) * u32::from(cell.0);
    let height = u32::from(size.1) * u32::from(cell.1);
    if width.checked_mul(height)? > MAX_PREVIEW_PIXELS {
        return None;
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?.thumbnail(width, height).into_rgba8();
    let mut preview = RgbaImage::new(width, height);
    imageops::replace(
        &mut preview,
        &image,
        i64::from((width - image.width()) / 2),
        i64::from((height - image.height()) / 2),
    );
    Some(preview)
}

#[cfg(test)]
#[path = "../../../../tests/internal/frontend/tui/graphics/cache_tests.rs"]
mod tests;
