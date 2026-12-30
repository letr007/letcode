use std::io::{Cursor, Read};
use std::path::{Component, Path};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use axum::routing::{MethodRouter, get};
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::fs::{Dir, OpenOptions};
use image::{ImageFormat, ImageReader};
use quick_xml::{Reader, events::Event};
use serde::Deserialize;

use super::{ApiError, AppState, media_response};
use crate::tool::MAX_READ_IMAGE_BYTES;

#[derive(Deserialize)]
struct ImageQuery {
    path: String,
}

pub(super) fn route(root: &Path) -> MethodRouter<AppState> {
    let root = match Dir::open_ambient_dir(root, cap_std::ambient_authority()) {
        Ok(root) => root,
        Err(error) => {
            tracing::warn!(%error, "cannot open workspace for image previews");
            return get(|| async { ApiError::internal("workspace directory unavailable") });
        }
    };
    get(serve).with_state(Arc::new(root))
}

async fn serve(
    State(root): State<Arc<Dir>>,
    Query(query): Query<ImageQuery>,
) -> Result<Response, ApiError> {
    let (mime, bytes) = tokio::task::spawn_blocking(move || read(&root, &query.path))
        .await
        .map_err(|_| ApiError::internal("workspace image read failed"))??;
    let mut response = media_response(mime, bytes, "private, no-store")?;
    response.headers_mut().insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    Ok(response)
}

fn read(root: &Dir, path: &str) -> Result<(&'static str, Vec<u8>), ApiError> {
    let invalid = || ApiError::bad_request("expected a workspace-relative image path");
    let missing = || ApiError::not_found("workspace image not found");
    let unsupported = || {
        ApiError::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "invalid_image",
            "unsupported or invalid image",
        )
    };
    let too_large = || {
        ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "image_too_large",
            "workspace image too large",
        )
    };
    if path.contains([':', '\\']) || path.chars().any(char::is_control) {
        return Err(invalid());
    }
    let path = Path::new(path);
    let mut parts = path.components();
    let Some(Component::Normal(leaf)) = parts.next_back() else {
        return Err(invalid());
    };
    let mut parent = None;
    for part in parts {
        match part {
            Component::CurDir => continue,
            Component::Normal(name) => {
                parent = Some(
                    parent
                        .as_ref()
                        .unwrap_or(root)
                        .open_dir_nofollow(name)
                        .map_err(|_| missing())?,
                );
            }
            _ => return Err(invalid()),
        }
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .ok_or_else(unsupported)?;
    let format = match ext.to_ascii_lowercase().as_str() {
        "png" => Some(ImageFormat::Png),
        "jpeg" | "jpg" => Some(ImageFormat::Jpeg),
        "gif" => Some(ImageFormat::Gif),
        "webp" => Some(ImageFormat::WebP),
        "svg" => None,
        _ => return Err(unsupported()),
    };
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_std::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = parent
        .as_ref()
        .unwrap_or(root)
        .open_with(leaf, &options)
        .map_err(|_| missing())?;
    let metadata = file.metadata().map_err(|_| missing())?;
    if !metadata.is_file() {
        return Err(missing());
    }
    if metadata.len() > MAX_READ_IMAGE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(MAX_READ_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| missing())?;
    if bytes.len() as u64 > MAX_READ_IMAGE_BYTES {
        return Err(too_large());
    }
    let mime = if let Some(format) = format {
        let reader = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .map_err(|_| unsupported())?;
        if reader.format() != Some(format) || reader.into_dimensions().is_err() {
            return Err(unsupported());
        }
        format.to_mime_type()
    } else if has_svg_root(&bytes) {
        "image/svg+xml"
    } else {
        return Err(unsupported());
    };
    Ok((mime, bytes))
}

fn has_svg_root(bytes: &[u8]) -> bool {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().trim_text(true);
    let mut found = false;
    loop {
        match reader.read_event() {
            Ok(Event::Comment(_) | Event::PI(_)) => continue,
            Ok(Event::Decl(_) | Event::DocType(_)) if !found => continue,
            Ok(Event::Empty(tag)) if !found && tag.name().as_ref() == b"svg" => found = true,
            Ok(Event::Start(tag)) if !found && tag.name().as_ref() == b"svg" => {
                if reader.read_to_end(tag.name()).is_err() {
                    return false;
                }
                found = true;
            }
            Ok(Event::Eof) => return found,
            _ => return false,
        }
    }
}
