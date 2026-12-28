mod cache;
mod capability;
mod kitty;
mod output;
mod sixel;

pub(super) use cache::{PreviewCache, PreviewSource, workspace_image_path};
pub(super) use capability::GraphicsMode;
pub(super) use output::Graphics;

pub(super) fn previewable(attachment: &crate::projection::user_content::UserAttachment) -> bool {
    matches!(
        attachment.mime.as_str(),
        "image/png" | "image/jpeg" | "image/webp" | "image/gif"
    ) && attachment.data_url.starts_with("data:image/")
}
