use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;
#[cfg(unix)]
use std::{
    fs::File,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

#[cfg(any(unix, windows))]
use anyhow::Context;
use anyhow::{Result, anyhow, bail};
#[cfg(unix)]
use tokio::io::AsyncWriteExt;

use super::paths::{ensure_inside_workspace, join_workspace_path};
use super::resource::{PermissionResource, path_preview};
use super::{ExternalWorkspaceAccess, ToolExecutionContext};

const WRITABLE_DESTINATION_CHANGED: &str = "writable destination changed after authorization";

/// A canonical, authorization-time binding for one writable filesystem leaf.
#[derive(Clone)]
pub(crate) struct PreparedWritableLeaf {
    workspace_root: PathBuf,
    destination: PathBuf,
    parent: PathBuf,
    #[cfg(unix)]
    leaf: std::ffi::OsString,
    #[cfg(unix)]
    parent_dev: u64,
    #[cfg(unix)]
    parent_ino: u64,
    #[cfg(windows)]
    parent_dir: Arc<cap_std::fs::Dir>,
    #[cfg(windows)]
    existing_file: Option<Arc<cap_std::fs::File>>,
}

impl PreparedWritableLeaf {
    pub(crate) fn destination(&self) -> &Path {
        &self.destination
    }

    #[cfg(windows)]
    fn leaf_name(&self) -> std::ffi::OsString {
        self.destination
            .file_name()
            .expect("prepared writable leaf has file name")
            .to_os_string()
    }

    pub(crate) fn external_workspace_access(&self) -> Option<ExternalWorkspaceAccess> {
        (!self.destination.starts_with(&self.workspace_root)).then(|| ExternalWorkspaceAccess {
            paths: vec![path_preview(&self.destination)],
        })
    }

    pub(crate) fn permission_resource(&self, tool: &str) -> PermissionResource {
        PermissionResource::ExactPath {
            tool: tool.into(),
            path: self.destination.clone(),
        }
    }

    fn validate_current_path(&self, workspace_root: &Path, raw_path: &str) -> Result<()> {
        let candidate = join_workspace_path(workspace_root, raw_path);
        let destination = current_writable_destination(&candidate)?;
        if workspace_root != self.workspace_root
            || destination != self.destination
            || destination.parent() != Some(self.parent.as_path())
            || !self.parent_instance_is_current()
        {
            bail!(WRITABLE_DESTINATION_CHANGED);
        }
        Ok(())
    }

    #[cfg(unix)]
    fn parent_instance_is_current(&self) -> bool {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&self.parent).is_ok_and(|metadata| {
            metadata.is_dir()
                && metadata.dev() == self.parent_dev
                && metadata.ino() == self.parent_ino
        })
    }

    #[cfg(windows)]
    fn parent_instance_is_current(&self) -> bool {
        // cap-std keeps the directory capability open without FILE_SHARE_DELETE,
        // so Windows cannot replace or rename this parent while authorization is live.
        self.parent_dir.dir_metadata().is_ok()
    }

    #[cfg(not(any(unix, windows)))]
    fn parent_instance_is_current(&self) -> bool {
        true
    }
}

impl std::fmt::Debug for PreparedWritableLeaf {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedWritableLeaf")
            .finish_non_exhaustive()
    }
}

pub(super) fn prepare_writable_leaf(root: &Path, path: &str) -> Result<PreparedWritableLeaf> {
    prepare_writable_leaf_platform(root, path)
}

#[cfg(unix)]
fn prepare_writable_leaf_platform(root: &Path, path: &str) -> Result<PreparedWritableLeaf> {
    use std::os::unix::fs::MetadataExt;

    let candidate = join_workspace_path(root, path);
    let destination = resolve_writable_leaf_destination(&candidate)?;
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("path has no parent: {}", destination.display()))?
        .to_path_buf();
    let leaf = destination
        .file_name()
        .ok_or_else(|| anyhow!("path has no file name: {}", destination.display()))?
        .to_os_string();
    let metadata = std::fs::metadata(&parent)
        .with_context(|| format!("parent directory does not exist: {}", parent.display()))?;
    if !metadata.is_dir() {
        bail!("parent is not a directory: {}", parent.display());
    }
    Ok(PreparedWritableLeaf {
        workspace_root: root.to_owned(),
        destination,
        parent,
        leaf,
        parent_dev: metadata.dev(),
        parent_ino: metadata.ino(),
    })
}

#[cfg(windows)]
fn prepare_writable_leaf_platform(root: &Path, path: &str) -> Result<PreparedWritableLeaf> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use cap_std::fs::OpenOptionsExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_READ, FILE_SHARE_WRITE};

    let candidate = join_workspace_path(root, path);
    let destination = resolve_writable_leaf_destination_windows(&candidate)?;
    let parent = destination
        .parent()
        .ok_or_else(|| anyhow!("path has no parent: {}", destination.display()))?
        .to_path_buf();
    if destination.file_name().is_none() {
        bail!("path has no file name: {}", destination.display());
    }
    let parent_dir = Arc::new(
        cap_std::fs::Dir::open_ambient_dir(&parent, cap_std::ambient_authority())
            .with_context(|| format!("failed to open parent directory {}", parent.display()))?,
    );
    let existing_file = match std::fs::symlink_metadata(&destination) {
        Ok(metadata) => {
            if metadata.file_type().is_symlink() || windows_metadata_is_reparse_point(&metadata) {
                bail!(
                    "writable destination cannot be a link or reparse point: {}",
                    destination.display()
                );
            }
            let mut options = cap_std::fs::OpenOptions::new();
            options
                .read(true)
                .write(true)
                .follow(FollowSymlinks::No)
                .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
            let file = parent_dir
                .open_with(
                    destination.file_name().expect("validated file name"),
                    &options,
                )
                .with_context(|| {
                    format!(
                        "failed to bind writable destination {}",
                        destination.display()
                    )
                })?;
            if windows_file_is_reparse_point(
                &file
                    .try_clone()
                    .context("failed to clone writable destination anchor")?
                    .into_std(),
            )? {
                bail!(
                    "writable destination cannot be a link or reparse point: {}",
                    destination.display()
                );
            }
            Some(Arc::new(file))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(error).with_context(|| {
                format!(
                    "failed to inspect writable destination: {}",
                    destination.display()
                )
            });
        }
    };
    Ok(PreparedWritableLeaf {
        workspace_root: root.to_owned(),
        destination,
        parent,
        parent_dir,
        existing_file,
    })
}

#[cfg(not(any(unix, windows)))]
fn prepare_writable_leaf_platform(_root: &Path, _path: &str) -> Result<PreparedWritableLeaf> {
    bail!("secure writable leaf authorization is unsupported on this platform")
}

#[cfg(windows)]
fn resolve_writable_leaf_destination_windows(candidate: &Path) -> Result<PathBuf> {
    let parent = candidate
        .parent()
        .ok_or_else(|| anyhow!("path has no parent: {}", candidate.display()))?
        .canonicalize()
        .with_context(|| format!("parent directory does not exist: {}", candidate.display()))?;
    let leaf = candidate
        .file_name()
        .ok_or_else(|| anyhow!("path has no file name: {}", candidate.display()))?;
    let resolved = parent.join(leaf);
    match std::fs::symlink_metadata(&resolved) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            bail!(
                "writable destination cannot be a link: {}",
                resolved.display()
            )
        }
        Ok(metadata) if windows_metadata_is_reparse_point(&metadata) => {
            bail!(
                "writable destination cannot be a reparse point: {}",
                resolved.display()
            )
        }
        Ok(_) => resolved.canonicalize().with_context(|| {
            format!(
                "failed to canonicalize writable destination: {}",
                resolved.display()
            )
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(resolved),
        Err(error) => Err(error).with_context(|| {
            format!(
                "failed to inspect writable destination: {}",
                resolved.display()
            )
        }),
    }
}

fn current_writable_destination(candidate: &Path) -> Result<PathBuf> {
    #[cfg(unix)]
    {
        resolve_writable_leaf_destination(candidate)
    }
    #[cfg(windows)]
    {
        resolve_writable_leaf_destination_windows(candidate)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(candidate.to_path_buf())
    }
}

#[cfg(unix)]
fn resolve_writable_leaf_destination(candidate: &Path) -> Result<PathBuf> {
    let mut current = candidate.to_path_buf();
    for _ in 0..40 {
        let parent = current
            .parent()
            .ok_or_else(|| anyhow!("path has no parent: {}", current.display()))?
            .canonicalize()
            .with_context(|| format!("parent directory does not exist: {}", current.display()))?;
        let leaf = current
            .file_name()
            .ok_or_else(|| anyhow!("path has no file name: {}", current.display()))?;
        let resolved = parent.join(leaf);
        match std::fs::symlink_metadata(&resolved) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                let target = std::fs::read_link(&resolved)
                    .with_context(|| format!("failed to read symlink: {}", resolved.display()))?;
                current = if target.is_absolute() {
                    target
                } else {
                    parent.join(target)
                };
            }
            Ok(_) => {
                return resolved.canonicalize().with_context(|| {
                    format!(
                        "failed to canonicalize writable destination: {}",
                        resolved.display()
                    )
                });
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(resolved),
            Err(error) => {
                return Err(error).with_context(|| {
                    format!(
                        "failed to inspect writable destination: {}",
                        resolved.display()
                    )
                });
            }
        }
    }
    bail!(
        "too many symlink levels while resolving writable destination: {}",
        candidate.display()
    )
}

pub(super) fn writable_leaf_for_execution(
    root: &Path,
    raw_path: &str,
    context: &ToolExecutionContext,
) -> Result<PreparedWritableLeaf> {
    let prepared = if let Some(prepared) = context.prepared_writable_leaf.clone() {
        prepared
            .validate_current_path(root, raw_path)
            .map_err(|_| anyhow!(WRITABLE_DESTINATION_CHANGED))?;
        prepared
    } else {
        prepare_writable_leaf(root, raw_path)?
    };
    if !context.allow_outside_workspace {
        ensure_inside_workspace(&prepared.workspace_root, &prepared.destination)?;
    }
    Ok(prepared)
}

#[cfg(unix)]
pub(super) fn open_bound_directory(path: &Path, dev: u64, ino: u64) -> Result<File> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::MetadataExt;

    let parent_c = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let parent_fd = unsafe {
        libc::open(
            parent_c.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
        )
    };
    if parent_fd < 0 {
        bail!(WRITABLE_DESTINATION_CHANGED);
    }
    let parent_file = unsafe { File::from_raw_fd(parent_fd) };
    let metadata = parent_file.metadata()?;
    if metadata.dev() != dev || metadata.ino() != ino {
        bail!(WRITABLE_DESTINATION_CHANGED);
    }
    Ok(parent_file)
}

#[cfg(unix)]
pub(super) async fn secure_write_writable_leaf(
    prepared: &PreparedWritableLeaf,
    content: &[u8],
    append: bool,
) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let parent_file =
        open_bound_directory(&prepared.parent, prepared.parent_dev, prepared.parent_ino)?;
    let leaf_c = std::ffi::CString::new(prepared.leaf.as_bytes())?;
    let flags = libc::O_WRONLY
        | libc::O_CREAT
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | if append {
            libc::O_APPEND
        } else {
            libc::O_TRUNC
        };
    let leaf_fd = unsafe { libc::openat(parent_file.as_raw_fd(), leaf_c.as_ptr(), flags, 0o666) };
    if leaf_fd < 0 {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::ELOOP)) {
            bail!(WRITABLE_DESTINATION_CHANGED);
        }
        return Err(error)
            .with_context(|| format!("failed to open file {}", prepared.destination.display()));
    }
    let owned = unsafe { OwnedFd::from_raw_fd(leaf_fd) };
    let mut file = tokio::fs::File::from_std(File::from(owned));
    file.write_all(content).await?;
    file.flush().await?;
    Ok(())
}

#[cfg(windows)]
pub(super) async fn secure_write_writable_leaf(
    prepared: &PreparedWritableLeaf,
    content: &[u8],
    append: bool,
) -> Result<()> {
    use cap_fs_ext::{FollowSymlinks, OpenOptionsFollowExt};
    use std::io::{Seek, SeekFrom, Write};

    if !prepared.parent_instance_is_current() {
        bail!(WRITABLE_DESTINATION_CHANGED);
    }

    let mut file = if let Some(existing_file) = &prepared.existing_file {
        existing_file
            .try_clone()
            .map(cap_std::fs::File::into_std)
            .map_err(|_| anyhow!(WRITABLE_DESTINATION_CHANGED))?
    } else {
        let mut options = cap_std::fs::OpenOptions::new();
        options
            .write(true)
            .create_new(true)
            .follow(FollowSymlinks::No);
        prepared
            .parent_dir
            .open_with(prepared.leaf_name(), &options)
            .map(cap_std::fs::File::into_std)
            .map_err(|_| anyhow!(WRITABLE_DESTINATION_CHANGED))?
    };
    if append {
        file.seek(SeekFrom::End(0))?;
    } else {
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
    }
    file.write_all(content)?;
    file.flush()?;
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub(super) async fn secure_write_writable_leaf(
    _prepared: &PreparedWritableLeaf,
    _content: &[u8],
    _append: bool,
) -> Result<()> {
    bail!("secure writable leaf authorization is unsupported on this platform")
}

#[cfg(windows)]
fn windows_metadata_is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(windows)]
fn windows_file_is_reparse_point(file: &std::fs::File) -> Result<bool> {
    use std::mem::size_of;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_ATTRIBUTE_TAG_INFO, FileAttributeTagInfo,
        GetFileInformationByHandleEx,
    };
    let mut information = FILE_ATTRIBUTE_TAG_INFO::default();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileAttributeTagInfo,
            (&mut information as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .context("failed to inspect Windows file attributes");
    }
    Ok(information.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}
