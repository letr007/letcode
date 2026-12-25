//! File-system tool handlers (list/read/write/append/mkdir).

use std::path::Path;
use std::sync::Arc;

use crate::workspace::Workspace;
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::fs;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::args::{optional_usize, required_string};
use super::paths::{display_workspace_relative, existing_workspace_path, new_workspace_path};
use super::{
    DEFAULT_READ_LINE_LIMIT, MAX_READ_BYTES, MAX_READ_IMAGE_BYTES, MAX_READ_LINE_LIMIT,
    MAX_READ_PDF_BYTES, ToolExecutionContext, ToolHandler, ToolParallelism, ToolRegistry,
    ToolResult, secure_write_writable_leaf, writable_leaf_for_execution,
};

/// Entries per `fs__list` page unless the caller asks for fewer.
const DEFAULT_LIST_ENTRIES: usize = 200;

/// Ceiling for `limit`: a dependency tree must not drain the context window.
const MAX_LIST_ENTRIES: usize = 1000;

struct ListDirTool(Arc<Workspace>);

#[async_trait]
impl ToolHandler for ListDirTool {
    fn name(&self) -> &'static str {
        "fs__list"
    }

    fn description(&self) -> &'static str {
        "List one directory, subdirectories first and then by name. Returns `total` for the whole directory plus one page of entries starting at `offset`; when `truncated` is true, `next_offset` continues the listing. Use workspace-relative paths by default; external paths require explicit authorization."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Directory path relative to the current workspace, e.g. '.' or 'src'"
                },
                "offset": {
                    "type": "integer",
                    "description": "Number of entries to skip. Use 0 for the first page and `next_offset` from a truncated result to continue."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum entries to return. Use 200 for a typical listing. Capped by the application."
                }
            },
            "required": ["path", "offset", "limit"],
            "additionalProperties": false
        })
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        list_dir(self.0.root(), args, ToolExecutionContext::default()).await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        list_dir(self.0.root(), args, context).await
    }
}

struct ReadFileTool(Arc<Workspace>);

#[async_trait]
impl ToolHandler for ReadFileTool {
    fn name(&self) -> &'static str {
        "fs__read"
    }

    fn description(&self) -> &'static str {
        "Read a UTF-8 text file or supported image. Text reads use 1-based line offset and line limits; image reads return the image as multimodal content. Use workspace-relative paths by default; external paths require explicit authorization."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path relative to the current workspace"
                },
                "offset": {
                    "type": "integer",
                    "description": "1-based line number to start reading from. Use 1 to read from the beginning."
                },
                "limit": {
                    "type": "integer",
                    "description": "Maximum number of lines to read. Use 200 for a typical first read. Capped by the application."
                }
            },
            "required": ["path", "offset", "limit"],
            "additionalProperties": false
        })
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        read_file(self.0.root(), args, ToolExecutionContext::default())
            .await
            .and_then(|output| {
                output
                    .data
                    .ok_or_else(|| anyhow!("fs__read returned no data"))
            })
    }

    async fn execute_tool_result(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<ToolResult> {
        read_file(self.0.root(), args, context).await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        self.execute_tool_result(args, context)
            .await
            .and_then(|output| {
                output
                    .data
                    .ok_or_else(|| anyhow!("fs__read returned no data"))
            })
    }
}

struct WriteFileTool(Arc<Workspace>);

#[async_trait]
impl ToolHandler for WriteFileTool {
    fn name(&self) -> &'static str {
        "fs__write"
    }

    fn description(&self) -> &'static str {
        "Create or overwrite a UTF-8 text file. Use workspace-relative paths by default; external paths require explicit authorization."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path relative to the current workspace"
                },
                "content": {
                    "type": "string",
                    "description": "Full file content to write"
                }
            },
            "required": ["path", "content"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        write_file(self.0.root(), args, ToolExecutionContext::default()).await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        write_file(self.0.root(), args, context).await
    }
}

struct AppendFileTool(Arc<Workspace>);

#[async_trait]
impl ToolHandler for AppendFileTool {
    fn name(&self) -> &'static str {
        "fs__append"
    }

    fn description(&self) -> &'static str {
        "Append UTF-8 text to a file. Use workspace-relative paths by default; external paths require explicit authorization."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "File path relative to the current workspace"
                },
                "content": {
                    "type": "string",
                    "description": "Text to append"
                }
            },
            "required": ["path", "content"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        append_file(self.0.root(), args, ToolExecutionContext::default()).await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        append_file(self.0.root(), args, context).await
    }
}

struct MkdirTool(Arc<Workspace>);

#[async_trait]
impl ToolHandler for MkdirTool {
    fn name(&self) -> &'static str {
        "fs__mkdir"
    }

    fn description(&self) -> &'static str {
        "Create a directory, including missing parent directories. Use workspace-relative paths by default; external paths require explicit authorization."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": {
                    "type": "string",
                    "description": "Directory path relative to the current workspace"
                }
            },
            "required": ["path"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        mkdir(self.0.root(), args, ToolExecutionContext::default()).await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        mkdir(self.0.root(), args, context).await
    }
}

async fn list_dir(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    let path = existing_workspace_path(root, required_string(&args, "path")?, &context)?;
    let offset = optional_usize(&args, "offset").unwrap_or(0);
    let limit = optional_usize(&args, "limit")
        .unwrap_or(DEFAULT_LIST_ENTRIES)
        .clamp(1, MAX_LIST_ENTRIES);

    let mut entries = fs::read_dir(&path)
        .await
        .with_context(|| format!("failed to read directory {}", path.display()))?;

    // `read_dir` already reports the kind, so only the returned page is stat'ed.
    let mut listing = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let kind = directory_entry_kind(&entry).await;
        listing.push((entry.file_name(), entry.path(), kind));
    }
    let total = listing.len();

    // Paging needs a stable order, and `read_dir` order varies between runs.
    listing.sort_by(|left, right| (left.2 != "dir", &left.0).cmp(&(right.2 != "dir", &right.0)));

    let mut result = Vec::new();
    for (name, entry_path, kind) in listing.into_iter().skip(offset).take(limit) {
        // `symlink_metadata` keeps a symlink's own size and tolerates a dead target.
        let bytes = fs::symlink_metadata(&entry_path)
            .await
            .map(|metadata| metadata.len())
            .unwrap_or(0);
        result.push(json!({
            "name": name.to_string_lossy(),
            "path": display_workspace_relative(root, &entry_path)?,
            "kind": kind,
            "bytes": bytes,
        }));
    }

    let returned = result.len();
    let next_offset = offset.saturating_add(returned);
    let truncated = next_offset < total;
    let mut payload = json!({
        "entries": result,
        "total": total,
        "returned": returned,
        "truncated": truncated,
    });
    if truncated {
        payload["next_offset"] = json!(next_offset);
    }
    Ok(payload)
}

/// `read_dir` already reported the type, so this adds no lookup of its own.
async fn directory_entry_kind(entry: &fs::DirEntry) -> &'static str {
    match entry.file_type().await {
        Ok(file_type) if file_type.is_symlink() => "symlink",
        Ok(file_type) if file_type.is_dir() => "dir",
        Ok(file_type) if file_type.is_file() => "file",
        _ => "other",
    }
}

async fn read_file(root: &Path, args: Value, context: ToolExecutionContext) -> Result<ToolResult> {
    let path = existing_workspace_path(root, required_string(&args, "path")?, &context)?;
    let metadata = fs::metadata(&path).await?;
    if !metadata.is_file() {
        bail!("path is not a file: {}", path.display());
    }

    if let Some(mime) = supported_image_mime(&path) {
        if !context.allow_tool_result_images {
            return Ok(ToolResult::err_with_data(
                "fs__read",
                "the current model does not support image tool results; image was not read",
                json!({
                    "path": display_workspace_relative(root, &path)?,
                    "kind": "image",
                    "mime": mime,
                    "bytes": metadata.len(),
                }),
            ));
        }
        return read_image_file(root, &path, &metadata, mime).await;
    }

    if is_pdf_path(&path) {
        if !context.allow_tool_result_pdf {
            return Ok(ToolResult::err_with_data(
                "fs__read",
                "the current model does not support PDF tool results; PDF was not read",
                json!({
                    "path": display_workspace_relative(root, &path)?,
                    "kind": "pdf",
                    "mime": "application/pdf",
                    "bytes": metadata.len(),
                }),
            ));
        }
        return read_pdf_file(root, &path, &metadata).await;
    }

    let offset = optional_usize(&args, "offset").unwrap_or(1);
    if offset == 0 {
        bail!("offset must be >= 1");
    }

    let limit = optional_usize(&args, "limit")
        .unwrap_or(DEFAULT_READ_LINE_LIMIT)
        .clamp(1, MAX_READ_LINE_LIMIT);

    let file = fs::File::open(&path)
        .await
        .with_context(|| format!("failed to open file {}", path.display()))?;
    let reader = BufReader::new(file);
    let mut lines = reader.lines();

    let mut line_number = 0usize;
    let mut lines_read = 0usize;
    let mut content = String::new();
    let mut content_bytes = 0usize;
    let mut has_more = false;
    let mut byte_truncated = false;

    while let Some(line) = lines
        .next_line()
        .await
        .with_context(|| format!("failed to read UTF-8 line from {}", path.display()))?
    {
        line_number += 1;

        if line_number < offset {
            continue;
        }

        if lines_read >= limit {
            has_more = true;
            break;
        }

        let line_with_newline = format!("{line}\n");
        let line_bytes = line_with_newline.len();
        if content_bytes + line_bytes > MAX_READ_BYTES {
            if lines_read == 0 {
                bail!(
                    "line {} exceeds max read bytes ({}) in {}",
                    line_number,
                    MAX_READ_BYTES,
                    path.display()
                );
            }
            byte_truncated = true;
            has_more = true;
            break;
        }

        content.push_str(&line_with_newline);
        content_bytes += line_bytes;
        lines_read += 1;
    }

    let end_line = if lines_read == 0 {
        Value::Null
    } else {
        json!(offset + lines_read - 1)
    };
    let next_offset = if has_more {
        json!(offset + lines_read)
    } else {
        Value::Null
    };

    Ok(ToolResult::ok(
        "fs__read",
        json!({
            "path": display_workspace_relative(root, &path)?,
            "content": content,
            "offset": offset,
            "limit": limit,
            "start_line": offset,
            "end_line": end_line,
            "lines_read": lines_read,
            "next_offset": next_offset,
            "has_more": has_more,
            "truncated": has_more || byte_truncated,
            "content_bytes": content_bytes,
            "total_bytes": metadata.len(),
        }),
    ))
}

fn image_bytes_match_mime(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "image/png" => bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "image/jpeg" => bytes.starts_with(&[0xFF, 0xD8, 0xFF]),
        "image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "image/webp" => bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP",
        _ => false,
    }
}

fn supported_image_mime(path: &Path) -> Option<&'static str> {
    match path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("png") => Some("image/png"),
        Some("jpg" | "jpeg") => Some("image/jpeg"),
        Some("webp") => Some("image/webp"),
        Some("gif") => Some("image/gif"),
        _ => None,
    }
}

async fn read_image_file(
    root: &Path,
    path: &Path,
    metadata: &std::fs::Metadata,
    mime: &str,
) -> Result<ToolResult> {
    if metadata.len() > MAX_READ_IMAGE_BYTES {
        bail!(
            "image exceeds max read bytes ({MAX_READ_IMAGE_BYTES}) in {}",
            path.display()
        );
    }
    let bytes = fs::read(path)
        .await
        .with_context(|| format!("failed to read image {}", path.display()))?;
    if !image_bytes_match_mime(mime, &bytes) {
        bail!("image bytes do not match {mime}: {}", path.display());
    }
    let display_path = display_workspace_relative(root, path)?;
    let label = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("image")
        .to_string();
    let image = crate::projection::user_content::UserAttachment::from_bytes(label, mime, &bytes);
    Ok(ToolResult::ok(
        "fs__read",
        json!({
            "path": display_path,
            "kind": "image",
            "mime": mime,
            "bytes": bytes.len(),
        }),
    )
    .with_attachments(vec![image]))
}

fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

async fn read_pdf_file(
    root: &Path,
    path: &Path,
    metadata: &std::fs::Metadata,
) -> Result<ToolResult> {
    if metadata.len() > MAX_READ_PDF_BYTES {
        bail!(
            "PDF exceeds max read bytes ({MAX_READ_PDF_BYTES}) in {}",
            path.display()
        );
    }
    let bytes = fs::read(path)
        .await
        .with_context(|| format!("failed to read PDF {}", path.display()))?;
    if !bytes.starts_with(b"%PDF-") {
        bail!(
            "file bytes do not match application/pdf: {}",
            path.display()
        );
    }
    let display_path = display_workspace_relative(root, path)?;
    let label = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("document.pdf")
        .to_string();
    let attachment = crate::projection::user_content::UserAttachment::from_bytes(
        label,
        "application/pdf",
        &bytes,
    );
    Ok(ToolResult::ok(
        "fs__read",
        json!({
            "path": display_path,
            "kind": "pdf",
            "mime": "application/pdf",
            "bytes": bytes.len(),
        }),
    )
    .with_attachments(vec![attachment]))
}

async fn write_file(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    let raw_path = required_string(&args, "path")?;
    let content = required_string(&args, "content")?;
    let prepared = writable_leaf_for_execution(root, raw_path, &context)?;
    let path = prepared.destination.clone();
    secure_write_writable_leaf(&prepared, content.as_bytes(), false).await?;

    Ok(json!({
        "path": display_workspace_relative(root, &path)?,
        "bytes_written": content.len(),
    }))
}

async fn append_file(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    let raw_path = required_string(&args, "path")?;
    let content = required_string(&args, "content")?;
    let prepared = writable_leaf_for_execution(root, raw_path, &context)?;
    let path = prepared.destination.clone();
    secure_write_writable_leaf(&prepared, content.as_bytes(), true).await?;

    Ok(json!({
        "path": display_workspace_relative(root, &path)?,
        "bytes_appended": content.len(),
    }))
}

async fn mkdir(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    let raw_path = required_string(&args, "path")?;
    let path = new_workspace_path(root, raw_path, &context)?;

    if let Some(super::bound_path::BoundPath::Directory(directory)) = context.bound_path {
        let target = path.clone();
        tokio::task::spawn_blocking(move || directory.create(&target))
            .await?
            .map_err(|error| {
                anyhow::anyhow!("failed to create directory {}: {error}", path.display())
            })?;
    } else {
        fs::create_dir_all(&path)
            .await
            .with_context(|| format!("failed to create directory {}", path.display()))?;
    }

    Ok(json!({
        "path": display_workspace_relative(root, &path)?,
        "created": true,
    }))
}

pub(super) fn register(registry: &mut ToolRegistry) {
    registry.register(ListDirTool(Arc::clone(registry.workspace())));
    registry.register(ReadFileTool(Arc::clone(registry.workspace())));
    registry.register(WriteFileTool(Arc::clone(registry.workspace())));
    registry.register(AppendFileTool(Arc::clone(registry.workspace())));
    registry.register(MkdirTool(Arc::clone(registry.workspace())));
}
