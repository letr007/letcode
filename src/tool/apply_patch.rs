//! ApplyPatch secure batch authorization and execution.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::workspace::Workspace;
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use serde_json::{Value, json};

use crate::session::permission::{PermissionResource, path_preview};

use super::args::required_string;
use super::paths::join_workspace_path;
use super::{ExternalWorkspaceAccess, ToolExecutionContext, ToolHandler, ToolRegistry};

/// An opaque, authorization-time binding for an ApplyPatch batch.
#[derive(Clone)]
pub(crate) struct PreparedApplyPatch {
    inner: Arc<PreparedApplyPatchInner>,
}

impl std::fmt::Debug for PreparedApplyPatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedApplyPatch")
            .field("binding", &"<prepared_apply_patch>")
            .finish()
    }
}

const APPLY_PATCH_CHANGED: &str = "apply patch target changed after authorization";
const APPLY_PATCH_MODIFIED: &str = "apply patch target was concurrently modified";

struct ParsedApplyPatchEdit {
    path: String,
    find: String,
    replace: String,
    replace_all: bool,
}

struct PreparedApplyPatchInner {
    workspace_root: PathBuf,
    edit_paths: Vec<String>,
    edit_targets: Vec<PathBuf>,
    targets: BTreeMap<PathBuf, PreparedApplyPatchTarget>,
    #[cfg(unix)]
    parents: BTreeMap<PathBuf, PreparedApplyPatchParent>,
    #[cfg(test)]
    hook: std::sync::Mutex<Option<(ApplyPatchWorkerPoint, Box<dyn FnOnce() + Send>)>>,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ApplyPatchWorkerPoint {
    BeforeStagingValidation,
    BeforeBatchPrecommit,
    BeforeCommitOpen { path: PathBuf, ordinal: usize },
}

#[cfg(unix)]
struct PreparedApplyPatchParent {
    fd: OwnedFd,
    dev: u64,
    ino: u64,
}

#[cfg(unix)]
struct PreparedApplyPatchTarget {
    leaf: std::ffi::OsString,
    parent: PathBuf,
    fd: OwnedFd,
    dev: u64,
    ino: u64,
    size: i64,
    mtime: (i64, i64),
    ctime: (i64, i64),
    nlink: u64,
}

#[cfg(windows)]
struct PreparedApplyPatchTarget {
    file: File,
    parent: Arc<cap_std::fs::Dir>,
    leaf: std::ffi::OsString,
    volume_serial: u32,
    file_index: u64,
    size: u64,
    modified: Option<std::time::SystemTime>,
    created: Option<std::time::SystemTime>,
}

#[cfg(not(any(unix, windows)))]
struct PreparedApplyPatchTarget;

fn parse_apply_patch(args: &Value) -> Result<Vec<ParsedApplyPatchEdit>> {
    let edits = args
        .get("edits")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("missing or invalid array argument: edits"))?;
    if edits.is_empty() {
        bail!("edits cannot be empty");
    }
    edits
        .iter()
        .enumerate()
        .map(|(index, edit)| {
            let path = required_string(edit, "path")?.to_owned();
            let find = required_string(edit, "find")?.to_owned();
            let replace = required_string(edit, "replace")?.to_owned();
            let replace_all = edit
                .get("replace_all")
                .and_then(Value::as_bool)
                .ok_or_else(|| {
                    anyhow!("missing or invalid boolean argument: edits[{index}].replace_all")
                })?;
            if find.is_empty() {
                bail!("edits[{index}].find cannot be empty");
            }
            Ok(ParsedApplyPatchEdit {
                path,
                find,
                replace,
                replace_all,
            })
        })
        .collect()
}

pub(crate) fn prepare_apply_patch_targets(root: &Path, args: &Value) -> Result<PreparedApplyPatch> {
    let edits = parse_apply_patch(args)?;
    prepare_apply_patch_edits(root, &edits)
}

#[cfg(unix)]
fn prepare_apply_patch_edits(
    root: &Path,
    edits: &[ParsedApplyPatchEdit],
) -> Result<PreparedApplyPatch> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};

    let edit_paths = edits.iter().map(|edit| edit.path.clone()).collect();
    let mut edit_targets = Vec::with_capacity(edits.len());
    let mut canonical = BTreeSet::new();
    for edit in edits {
        let candidate = join_workspace_path(root, &edit.path);
        let target = candidate
            .canonicalize()
            .with_context(|| format!("path does not exist: {}", candidate.display()))?;
        edit_targets.push(target.clone());
        canonical.insert(target);
    }
    if canonical.len() > 64 {
        bail!("apply patch accepts at most 64 unique target files");
    }

    let mut parents = BTreeMap::new();
    let mut targets = BTreeMap::new();
    let mut identities = BTreeSet::new();
    for destination in canonical {
        let parent = destination
            .parent()
            .ok_or_else(|| anyhow!("path has no parent: {}", destination.display()))?
            .to_path_buf();
        let leaf = destination
            .file_name()
            .ok_or_else(|| anyhow!("path has no file name: {}", destination.display()))?
            .to_os_string();
        if !parents.contains_key(&parent) {
            let parent_c = std::ffi::CString::new(parent.as_os_str().as_bytes())?;
            let fd = unsafe {
                libc::open(
                    parent_c.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
            if fd < 0 {
                return Err(std::io::Error::last_os_error()).with_context(|| {
                    format!("failed to open parent directory {}", parent.display())
                });
            }
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            let metadata = File::from(fd.try_clone().map_err(|error| {
                apply_patch_io_error(&destination, "clone parent directory anchor", error)
            })?)
            .metadata()
            .map_err(|error| {
                apply_patch_io_error(&destination, "inspect parent directory", error)
            })?;
            parents.insert(
                parent.clone(),
                PreparedApplyPatchParent {
                    fd,
                    dev: metadata.dev(),
                    ino: metadata.ino(),
                },
            );
        }
        let anchor = parents.get(&parent).expect("inserted parent");
        let leaf_c = std::ffi::CString::new(leaf.as_bytes())?;
        let fd = unsafe {
            libc::openat(
                anchor.fd.as_raw_fd(),
                leaf_c.as_ptr(),
                libc::O_RDONLY | libc::O_NONBLOCK | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("failed to open file {}", destination.display()));
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let metadata = File::from(
            fd.try_clone()
                .map_err(|error| apply_patch_io_error(&destination, "clone file anchor", error))?,
        )
        .metadata()
        .map_err(|error| apply_patch_io_error(&destination, "inspect file", error))?;
        if !metadata.is_file() {
            bail!("edits path is not a file: {}", destination.display());
        }
        if !identities.insert((metadata.dev(), metadata.ino())) {
            bail!("apply patch targets alias the same existing file");
        }
        targets.insert(
            destination.clone(),
            PreparedApplyPatchTarget {
                leaf,
                parent,
                fd,
                dev: metadata.dev(),
                ino: metadata.ino(),
                size: metadata.size() as i64,
                mtime: (metadata.mtime(), metadata.mtime_nsec()),
                ctime: (metadata.ctime(), metadata.ctime_nsec()),
                nlink: metadata.nlink(),
            },
        );
    }
    Ok(PreparedApplyPatch {
        inner: Arc::new(PreparedApplyPatchInner {
            workspace_root: root.to_owned(),
            edit_paths,
            edit_targets,
            targets,
            parents,
            #[cfg(test)]
            hook: std::sync::Mutex::new(None),
        }),
    })
}

#[cfg(windows)]
fn prepare_apply_patch_edits(
    root: &Path,
    edits: &[ParsedApplyPatchEdit],
) -> Result<PreparedApplyPatch> {
    let edit_paths = edits.iter().map(|edit| edit.path.clone()).collect();
    let mut edit_targets = Vec::with_capacity(edits.len());
    let mut canonical = BTreeSet::new();
    for edit in edits {
        let candidate = join_workspace_path(root, &edit.path);
        let target = candidate
            .canonicalize()
            .with_context(|| format!("path does not exist: {}", candidate.display()))?;
        edit_targets.push(target.clone());
        canonical.insert(target);
    }
    if canonical.len() > 64 {
        bail!("apply patch accepts at most 64 unique target files");
    }

    let mut targets = BTreeMap::new();
    let mut identities = BTreeSet::new();
    for destination in canonical {
        let metadata = std::fs::symlink_metadata(&destination)
            .with_context(|| format!("failed to inspect file {}", destination.display()))?;
        if metadata.file_type().is_symlink() || windows_metadata_is_reparse_point(&metadata) {
            bail!("edits path cannot be a link: {}", destination.display());
        }
        let parent_path = destination
            .parent()
            .ok_or_else(|| anyhow!("path has no parent: {}", destination.display()))?;
        let leaf = destination
            .file_name()
            .ok_or_else(|| anyhow!("path has no file name: {}", destination.display()))?
            .to_os_string();
        let parent = Arc::new(
            cap_std::fs::Dir::open_ambient_dir(parent_path, cap_std::ambient_authority())
                .with_context(|| {
                    format!("failed to open parent directory {}", parent_path.display())
                })?,
        );
        let file = parent
            .open(&leaf)
            .with_context(|| format!("failed to open file {}", destination.display()))?
            .into_std();
        let metadata = file
            .metadata()
            .with_context(|| format!("failed to inspect file {}", destination.display()))?;
        if !metadata.is_file() || windows_metadata_is_reparse_point(&metadata) {
            bail!(
                "edits path is not a regular file: {}",
                destination.display()
            );
        }
        let (volume_serial, file_index) = windows_file_identity(&file)?;
        if !identities.insert((volume_serial, file_index)) {
            bail!("apply patch targets alias the same existing file");
        }
        targets.insert(
            destination,
            PreparedApplyPatchTarget {
                file,
                parent,
                leaf,
                volume_serial,
                file_index,
                size: metadata.len(),
                modified: metadata.modified().ok(),
                created: metadata.created().ok(),
            },
        );
    }
    Ok(PreparedApplyPatch {
        inner: Arc::new(PreparedApplyPatchInner {
            workspace_root: root.to_owned(),
            edit_paths,
            edit_targets,
            targets,
            #[cfg(test)]
            hook: std::sync::Mutex::new(None),
        }),
    })
}

#[cfg(not(any(unix, windows)))]
fn prepare_apply_patch_edits(
    _root: &Path,
    _edits: &[ParsedApplyPatchEdit],
) -> Result<PreparedApplyPatch> {
    bail!("secure apply patch authorization is unsupported on this platform")
}

impl PreparedApplyPatch {
    pub(crate) fn target_paths(&self) -> impl Iterator<Item = &Path> + '_ {
        self.inner.targets.keys().map(PathBuf::as_path)
    }

    pub(crate) fn external_workspace_access(&self) -> Option<ExternalWorkspaceAccess> {
        let paths: Vec<_> = self
            .inner
            .targets
            .keys()
            .filter(|path| !path.starts_with(&self.inner.workspace_root))
            .map(|path| path_preview(path))
            .collect();
        (!paths.is_empty()).then_some(ExternalWorkspaceAccess { paths })
    }

    pub(crate) fn permission_resource(&self, tool: &str) -> PermissionResource {
        PermissionResource::PatchTargets {
            tool: tool.into(),
            paths: self.inner.targets.keys().cloned().collect(),
        }
    }

    #[cfg(test)]
    pub(crate) fn set_worker_hook(
        &self,
        point: ApplyPatchWorkerPoint,
        hook: impl FnOnce() + Send + 'static,
    ) {
        *self.inner.hook.lock().expect("apply patch hook poisoned") = Some((point, Box::new(hook)));
    }

    #[cfg(test)]
    fn run_worker_hook(&self, point: ApplyPatchWorkerPoint) {
        let hook = {
            let mut hook = self.inner.hook.lock().expect("apply patch hook poisoned");
            hook.as_ref()
                .is_some_and(|(expected, _)| expected == &point)
                .then(|| hook.take().expect("hook checked").1)
        };
        if let Some(hook) = hook {
            hook();
        }
    }
}

fn prepared_apply_patch_for_execution(
    root: &Path,
    args: &Value,
    context: &ToolExecutionContext,
) -> Result<(Vec<ParsedApplyPatchEdit>, PreparedApplyPatch)> {
    let edits = parse_apply_patch(args)?;
    let prepared = match context.prepared_apply_patch() {
        Some(prepared) => prepared.clone(),
        None => prepare_apply_patch_edits(root, &edits)?,
    };
    if !context.allow_outside_workspace
        && prepared
            .target_paths()
            .any(|path| !path.starts_with(&prepared.inner.workspace_root))
    {
        bail!("path is outside workspace");
    }
    validate_apply_patch_mapping(&prepared, &edits)?;
    Ok((edits, prepared))
}

fn validate_apply_patch_mapping(
    prepared: &PreparedApplyPatch,
    edits: &[ParsedApplyPatchEdit],
) -> Result<()> {
    if edits.len() != prepared.inner.edit_targets.len()
        || edits
            .iter()
            .map(|edit| &edit.path)
            .ne(prepared.inner.edit_paths.iter())
    {
        bail!(APPLY_PATCH_CHANGED);
    }
    for expected in &prepared.inner.edit_targets {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let target = prepared
                .inner
                .targets
                .get(expected)
                .expect("prepared target");
            let parent = prepared
                .inner
                .parents
                .get(&target.parent)
                .expect("prepared parent");
            let metadata = std::fs::metadata(&target.parent).map_err(|error| {
                apply_patch_open_error(expected, "inspect parent directory", error)
            })?;
            if !metadata.is_dir() || metadata.dev() != parent.dev || metadata.ino() != parent.ino {
                bail!(APPLY_PATCH_CHANGED);
            }
            let leaf_metadata = std::fs::metadata(expected)
                .map_err(|error| apply_patch_open_error(expected, "inspect file", error))?;
            if !apply_patch_metadata_matches(target, &leaf_metadata) {
                bail!(APPLY_PATCH_CHANGED);
            }
        }
        #[cfg(windows)]
        {
            let target = prepared
                .inner
                .targets
                .get(expected)
                .expect("prepared target");
            let current =
                windows_open_patch_file(target, false).map_err(|_| anyhow!(APPLY_PATCH_CHANGED))?;
            if !windows_file_identity_matches(target, &current)? {
                bail!(APPLY_PATCH_CHANGED);
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn apply_patch_open_error(path: &Path, action: &str, error: std::io::Error) -> anyhow::Error {
    match error.raw_os_error() {
        Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => anyhow!(APPLY_PATCH_CHANGED),
        _ => anyhow!(error).context(format!("failed to {action} {}", path.display())),
    }
}

#[cfg(unix)]
fn apply_patch_io_error(path: &Path, action: &str, error: std::io::Error) -> anyhow::Error {
    anyhow!(error).context(format!("failed to {action} {}", path.display()))
}

#[cfg(unix)]
fn apply_patch_metadata_matches(
    target: &PreparedApplyPatchTarget,
    metadata: &std::fs::Metadata,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.is_file() && metadata.dev() == target.dev && metadata.ino() == target.ino
}

#[cfg(unix)]
fn apply_patch_version_matches(
    target: &PreparedApplyPatchTarget,
    metadata: &std::fs::Metadata,
) -> bool {
    use std::os::unix::fs::MetadataExt;
    metadata.size() as i64 == target.size
        && (metadata.mtime(), metadata.mtime_nsec()) == target.mtime
        && (metadata.ctime(), metadata.ctime_nsec()) == target.ctime
        && metadata.nlink() == target.nlink
}

#[cfg(unix)]
fn apply_patch_open(prepared: &PreparedApplyPatch, path: &Path, writable: bool) -> Result<File> {
    use std::os::unix::ffi::OsStrExt;
    let target = prepared.inner.targets.get(path).expect("prepared target");
    let parent = prepared
        .inner
        .parents
        .get(&target.parent)
        .expect("prepared parent");
    let parent_fd = parent
        .fd
        .try_clone()
        .map_err(|error| apply_patch_io_error(path, "clone parent directory anchor", error))?;
    let parent_metadata = File::from(parent_fd)
        .metadata()
        .map_err(|error| apply_patch_io_error(path, "inspect parent directory", error))?;
    use std::os::unix::fs::MetadataExt;
    if parent_metadata.dev() != parent.dev || parent_metadata.ino() != parent.ino {
        bail!(APPLY_PATCH_CHANGED);
    }
    let leaf = std::ffi::CString::new(target.leaf.as_bytes())?;
    let flags = if writable {
        libc::O_RDWR
    } else {
        libc::O_RDONLY
    } | libc::O_NONBLOCK
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW;
    let fd = unsafe { libc::openat(parent.fd.as_raw_fd(), leaf.as_ptr(), flags) };
    if fd < 0 {
        let open_error = std::io::Error::last_os_error();
        return Err(apply_patch_open_failure(
            parent,
            target,
            path,
            if writable {
                "open for writing"
            } else {
                "open for reading"
            },
            open_error,
        ));
    }
    let file = unsafe { File::from_raw_fd(fd) };
    let metadata = file
        .metadata()
        .map_err(|error| apply_patch_io_error(path, "inspect file", error))?;
    if !apply_patch_metadata_matches(target, &metadata) {
        bail!(APPLY_PATCH_CHANGED);
    }
    if !apply_patch_version_matches(target, &metadata) {
        bail!(APPLY_PATCH_MODIFIED);
    }
    Ok(file)
}

#[cfg(unix)]
fn apply_patch_open_failure(
    parent: &PreparedApplyPatchParent,
    target: &PreparedApplyPatchTarget,
    path: &Path,
    action: &str,
    open_error: std::io::Error,
) -> anyhow::Error {
    use std::os::unix::ffi::OsStrExt;

    let leaf = match std::ffi::CString::new(target.leaf.as_bytes()) {
        Ok(leaf) => leaf,
        Err(_) => return apply_patch_io_error(path, action, open_error),
    };
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    let result = unsafe {
        libc::fstatat(
            parent.fd.as_raw_fd(),
            leaf.as_ptr(),
            stat.as_mut_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if result < 0 {
        return match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ENOENT | libc::ENOTDIR | libc::ELOOP) => anyhow!(APPLY_PATCH_CHANGED),
            _ => apply_patch_io_error(path, action, open_error),
        };
    }
    let stat = unsafe { stat.assume_init() };
    let regular = (stat.st_mode & libc::S_IFMT) == libc::S_IFREG;
    #[allow(clippy::unnecessary_cast)]
    let stat_dev = stat.st_dev as u64;
    if !regular || stat_dev != target.dev || stat.st_ino != target.ino {
        anyhow!(APPLY_PATCH_CHANGED)
    } else {
        apply_patch_io_error(path, action, open_error)
    }
}

#[cfg(unix)]
fn apply_patch_read(
    file: &mut File,
    target: &PreparedApplyPatchTarget,
    path: &Path,
) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let before = file
        .metadata()
        .map_err(|error| apply_patch_io_error(path, "inspect file", error))?;
    if !apply_patch_metadata_matches(target, &before) {
        bail!(APPLY_PATCH_CHANGED);
    }
    if !apply_patch_version_matches(target, &before) {
        bail!(APPLY_PATCH_MODIFIED);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|error| apply_patch_io_error(path, "seek file", error))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| apply_patch_io_error(path, "read file", error))?;
    let after = file
        .metadata()
        .map_err(|error| apply_patch_io_error(path, "inspect file", error))?;
    if !apply_patch_metadata_matches(target, &after) {
        bail!(APPLY_PATCH_CHANGED);
    }
    if !apply_patch_version_matches(target, &after) {
        bail!(APPLY_PATCH_MODIFIED);
    }
    Ok(bytes)
}

async fn apply_patch(
    workspace: Arc<Workspace>,
    args: Value,
    context: ToolExecutionContext,
) -> Result<Value> {
    tokio::task::spawn_blocking(move || apply_patch_worker(workspace.root(), args, context)).await?
}

#[cfg(windows)]
fn windows_metadata_is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(windows)]
fn windows_open_patch_file(target: &PreparedApplyPatchTarget, writable: bool) -> Result<File> {
    let mut options = cap_std::fs::OpenOptions::new();
    options.read(true).write(writable);
    let file = target
        .parent
        .open_with(&target.leaf, &options)
        .map_err(|_| anyhow!(APPLY_PATCH_CHANGED))?
        .into_std();
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        bail!(APPLY_PATCH_CHANGED);
    }
    Ok(file)
}

#[cfg(windows)]
fn windows_file_identity(file: &File) -> Result<(u32, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut information = BY_HANDLE_FILE_INFORMATION::default();
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut information) };
    if ok == 0 {
        return Err(std::io::Error::last_os_error())
            .context("failed to inspect Windows file handle");
    }
    Ok((
        information.dwVolumeSerialNumber,
        ((information.nFileIndexHigh as u64) << 32) | information.nFileIndexLow as u64,
    ))
}

#[cfg(windows)]
fn windows_file_identity_matches(target: &PreparedApplyPatchTarget, file: &File) -> Result<bool> {
    let (volume_serial, file_index) = windows_file_identity(file)?;
    Ok(volume_serial == target.volume_serial && file_index == target.file_index)
}

#[cfg(windows)]
fn windows_file_version_matches(target: &PreparedApplyPatchTarget, file: &File) -> Result<bool> {
    let metadata = file.metadata()?;
    Ok(windows_file_identity_matches(target, file)?
        && metadata.len() == target.size
        && metadata.modified().ok() == target.modified
        && metadata.created().ok() == target.created)
}

#[cfg(windows)]
fn windows_file_identity_is_current(
    target: &PreparedApplyPatchTarget,
    writable: bool,
) -> Result<bool> {
    let file = windows_open_patch_file(target, writable)?;
    windows_file_identity_matches(target, &file)
}

#[cfg(windows)]
fn windows_read_patch_file(file: &mut File, target: &PreparedApplyPatchTarget) -> Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    if !windows_file_version_matches(target, file)? {
        bail!(APPLY_PATCH_MODIFIED);
    }
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if !windows_file_version_matches(target, file)? {
        bail!(APPLY_PATCH_MODIFIED);
    }
    Ok(bytes)
}

#[cfg(unix)]
fn apply_patch_worker(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    use std::io::{Seek, SeekFrom, Write};
    let (edits, prepared) = prepared_apply_patch_for_execution(root, &args, &context)?;
    let mut contents = BTreeMap::new();
    let mut originals = BTreeMap::new();
    for path in prepared.inner.targets.keys() {
        let target = prepared.inner.targets.get(path).expect("prepared target");
        let mut file = File::from(
            target
                .fd
                .try_clone()
                .map_err(|error| apply_patch_io_error(path, "open approved file", error))?,
        );
        let bytes = apply_patch_read(&mut file, target, path)?;
        let content = String::from_utf8(bytes)
            .with_context(|| format!("failed to read UTF-8 file {}", path.display()))?;
        originals.insert(path.clone(), content.clone());
        contents.insert(path.clone(), content);
    }
    #[cfg(test)]
    prepared.run_worker_hook(ApplyPatchWorkerPoint::BeforeStagingValidation);
    let mut results = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        let path = &prepared.inner.edit_targets[index];
        let content = contents.get_mut(path).expect("staged content");
        let matches = content.matches(&edit.find).count();
        let label = bound_display(&prepared.inner.workspace_root, path);
        if matches == 0 {
            bail!("edits[{index}] did not match any text in {label}");
        }
        if !edit.replace_all && matches != 1 {
            bail!(
                "edits[{index}] matched {matches} occurrences in {label}; provide more context or set replace_all=true"
            );
        }
        *content = if edit.replace_all {
            content.replace(&edit.find, &edit.replace)
        } else {
            content.replacen(&edit.find, &edit.replace, 1)
        };
        results
            .push(json!({"path": label, "replacements": matches, "replace_all": edit.replace_all}));
    }
    validate_apply_patch_mapping(&prepared, &edits)?;
    #[cfg(test)]
    prepared.run_worker_hook(ApplyPatchWorkerPoint::BeforeBatchPrecommit);
    for path in prepared.inner.targets.keys() {
        let target = prepared.inner.targets.get(path).expect("prepared target");
        let mut file = apply_patch_open(&prepared, path, false)?;
        let bytes = apply_patch_read(&mut file, target, path)?;
        if bytes != originals.get(path).expect("staged original").as_bytes() {
            bail!(APPLY_PATCH_MODIFIED);
        }
    }
    for (ordinal, (path, content)) in contents.iter().enumerate() {
        #[cfg(test)]
        prepared.run_worker_hook(ApplyPatchWorkerPoint::BeforeCommitOpen {
            path: path.clone(),
            ordinal,
        });
        #[cfg(not(test))]
        let _ = ordinal;
        let target = prepared.inner.targets.get(path).expect("prepared target");
        let mut file = apply_patch_open(&prepared, path, true)?;
        let current = apply_patch_read(&mut file, target, path)?;
        if current != originals.get(path).expect("staged original").as_bytes() {
            bail!(APPLY_PATCH_MODIFIED);
        }
        file.set_len(0)
            .map_err(|error| apply_patch_io_error(path, "write patched file", error))?;
        file.seek(SeekFrom::Start(0))
            .map_err(|error| apply_patch_io_error(path, "seek file", error))?;
        file.write_all(content.as_bytes())
            .map_err(|error| apply_patch_io_error(path, "write patched file", error))?;
        file.flush()
            .map_err(|error| apply_patch_io_error(path, "flush file", error))?;
        file.seek(SeekFrom::Start(0))
            .map_err(|error| apply_patch_io_error(path, "seek file", error))?;
        let mut verified = Vec::new();
        std::io::Read::read_to_end(&mut file, &mut verified)
            .map_err(|error| apply_patch_io_error(path, "verify file", error))?;
        if verified != content.as_bytes() {
            bail!("failed to write patched file {}", path.display());
        }
    }
    Ok(json!({"files_changed": contents.len(), "edits_applied": edits.len(), "edits": results}))
}

#[cfg(windows)]
fn apply_patch_worker(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let (edits, prepared) = prepared_apply_patch_for_execution(root, &args, &context)?;
    let mut contents = BTreeMap::new();
    let mut originals = BTreeMap::new();
    for (path, target) in &prepared.inner.targets {
        let mut file = target.file.try_clone()?;
        let bytes = windows_read_patch_file(&mut file, target)?;
        let content = String::from_utf8(bytes)
            .with_context(|| format!("failed to read UTF-8 file {}", path.display()))?;
        originals.insert(path.clone(), content.clone());
        contents.insert(path.clone(), content);
    }
    #[cfg(test)]
    prepared.run_worker_hook(ApplyPatchWorkerPoint::BeforeStagingValidation);
    let mut results = Vec::with_capacity(edits.len());
    for (index, edit) in edits.iter().enumerate() {
        let path = &prepared.inner.edit_targets[index];
        let content = contents.get_mut(path).expect("staged content");
        let matches = content.matches(&edit.find).count();
        let label = bound_display(&prepared.inner.workspace_root, path);
        if matches == 0 {
            bail!("edits[{index}] did not match any text in {label}");
        }
        if !edit.replace_all && matches != 1 {
            bail!(
                "edits[{index}] matched {matches} occurrences in {label}; provide more context or set replace_all=true"
            );
        }
        *content = if edit.replace_all {
            content.replace(&edit.find, &edit.replace)
        } else {
            content.replacen(&edit.find, &edit.replace, 1)
        };
        results
            .push(json!({"path": label, "replacements": matches, "replace_all": edit.replace_all}));
    }
    validate_apply_patch_mapping(&prepared, &edits)?;
    #[cfg(test)]
    prepared.run_worker_hook(ApplyPatchWorkerPoint::BeforeBatchPrecommit);
    for (path, target) in &prepared.inner.targets {
        let mut file = windows_open_patch_file(target, false)?;
        let bytes = windows_read_patch_file(&mut file, target)?;
        if bytes != originals.get(path).expect("staged original").as_bytes() {
            bail!(APPLY_PATCH_MODIFIED);
        }
    }
    for (ordinal, (path, content)) in contents.iter().enumerate() {
        #[cfg(test)]
        prepared.run_worker_hook(ApplyPatchWorkerPoint::BeforeCommitOpen {
            path: path.clone(),
            ordinal,
        });
        #[cfg(not(test))]
        let _ = ordinal;
        let target = prepared.inner.targets.get(path).expect("prepared target");
        if !windows_file_identity_is_current(target, true)? {
            bail!(APPLY_PATCH_CHANGED);
        }
        let mut file = windows_open_patch_file(target, true)?;
        let current = windows_read_patch_file(&mut file, target)?;
        if current != originals.get(path).expect("staged original").as_bytes() {
            bail!(APPLY_PATCH_MODIFIED);
        }
        file.set_len(0)?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(content.as_bytes())?;
        file.flush()?;
        file.seek(SeekFrom::Start(0))?;
        let mut verified = Vec::new();
        file.read_to_end(&mut verified)?;
        if verified != content.as_bytes() {
            bail!("failed to write patched file {}", path.display());
        }
    }
    Ok(json!({"files_changed": contents.len(), "edits_applied": edits.len(), "edits": results}))
}

#[cfg(not(any(unix, windows)))]
fn apply_patch_worker(root: &Path, args: Value, context: ToolExecutionContext) -> Result<Value> {
    let _ = prepared_apply_patch_for_execution(root, &args, &context)?;
    bail!("secure apply patch authorization is unsupported on this platform")
}

fn bound_display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .to_string()
}

struct ApplyPatchTool(Arc<Workspace>);

#[async_trait]
impl ToolHandler for ApplyPatchTool {
    fn name(&self) -> &'static str {
        "edit__apply_patch"
    }

    fn description(&self) -> &'static str {
        "Apply exact-match text replacements to existing UTF-8 files under the workspace. Each edit must provide the exact old text in `find` and replacement text in `replace`. By default use replace_all=false so the tool fails unless `find` matches exactly once. All edits are first validated against staged in-memory content before any file is written. After validation, files are written individually and non-transactionally, so I/O, timeout, cancellation, or process failure can leave previously written files changed. This is intended for precise, low-ambiguity code edits."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "edits": {
                    "type": "array",
                    "description": "Exact-match replacement edits. All edits are validated against staged in-memory content before any file is written. After validation, files are written individually and non-transactionally, so I/O, timeout, cancellation, or process failure can leave previously written files changed",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": {
                                "type": "string",
                                "description": "Existing UTF-8 file path relative to the current workspace"
                            },
                            "find": {
                                "type": "string",
                                "description": "Exact old text to replace. Include enough surrounding context to make it unique. Must not be empty"
                            },
                            "replace": {
                                "type": "string",
                                "description": "New text that replaces `find`"
                            },
                            "replace_all": {
                                "type": "boolean",
                                "description": "If false, fail unless `find` occurs exactly once. If true, replace every occurrence but still fail if there are zero matches"
                            }
                        },
                        "required": ["path", "find", "replace", "replace_all"],
                        "additionalProperties": false
                    }
                }
            },
            "required": ["edits"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        apply_patch(Arc::clone(&self.0), args, ToolExecutionContext::default()).await
    }

    async fn execute_with_context(
        &self,
        args: Value,
        context: ToolExecutionContext,
    ) -> Result<Value> {
        apply_patch(Arc::clone(&self.0), args, context).await
    }
}

pub(super) fn register(registry: &mut ToolRegistry) {
    registry.register(ApplyPatchTool(Arc::clone(registry.workspace())));
}
