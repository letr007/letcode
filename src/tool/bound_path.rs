use super::ExternalWorkspaceAccess;
use super::paths::{join_workspace_path, syntactic_outside_workspace_label};
use super::resource::{PermissionResource, path_preview};
use crate::tool::names;
use anyhow::{Context, Result, ensure};
use serde_json::Value;
use std::path::{Path, PathBuf};
#[cfg(windows)]
use std::sync::Arc;

const CHANGED: &str = "path changed after authorization";

#[derive(Clone, Debug)]
pub(crate) enum BoundPath {
    Existing(Option<PathBuf>),
    Directory(BoundDirectory),
}

impl BoundPath {
    pub(super) fn prepare(root: &Path, name: &str, args: &Value) -> Result<Option<Self>> {
        let raw = args.get("path").and_then(Value::as_str);
        let path = match name {
            names::TOOL_FS_MKDIR => {
                return raw
                    .map(|path| {
                        BoundDirectory::prepare(&join_workspace_path(root, path))
                            .map(Self::Directory)
                    })
                    .transpose();
            }
            names::TOOL_SEARCH_RG => raw.unwrap_or("."),
            names::TOOL_FS_READ
            | names::TOOL_FS_LIST
            | names::TOOL_CODE_AST_SEARCH
            | names::TOOL_CODE_AST_REPLACE_PREVIEW => {
                let Some(path) = raw else { return Ok(None) };
                path
            }
            _ => return Ok(None),
        };
        Ok(Some(Self::Existing(
            join_workspace_path(root, path).canonicalize().ok(),
        )))
    }

    pub(super) fn destination(&self) -> Option<&Path> {
        match self {
            Self::Existing(path) => path.as_deref(),
            Self::Directory(directory) => Some(&directory.destination),
        }
    }

    pub(super) fn external(&self, root: &Path, args: &Value) -> Option<ExternalWorkspaceAccess> {
        let syntactic = || {
            let raw = args.get("path").and_then(Value::as_str).unwrap_or(".");
            syntactic_outside_workspace_label(root, raw, &join_workspace_path(root, raw))
        };
        let label = match self.destination() {
            Some(path) => (!path.starts_with(root)
                || matches!(self, Self::Directory(_)) && syntactic().is_some())
            .then(|| path_preview(path)),
            None => syntactic(),
        }?;
        Some(ExternalWorkspaceAccess { paths: vec![label] })
    }

    pub(super) fn resource(&self, name: &str) -> Option<PermissionResource> {
        let path = self.destination()?.to_owned();
        match self {
            Self::Directory(directory) => {
                if directory.ancestor != path && path.parent() != Some(directory.ancestor.as_path())
                {
                    return None;
                }
                Some(PermissionResource::ExactPath {
                    tool: name.into(),
                    path,
                })
            }
            Self::Existing(_) if name == names::TOOL_FS_READ && !path.is_dir() => {
                Some(PermissionResource::ExactPath {
                    tool: name.into(),
                    path,
                })
            }
            Self::Existing(_) => Some(PermissionResource::Directory {
                tool: name.into(),
                path,
            }),
        }
    }

    pub(super) fn verify(&self, current: Option<&Path>) -> Result<()> {
        ensure!(self.destination() == current, CHANGED);
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BoundDirectory {
    ancestor: PathBuf,
    destination: PathBuf,
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    handle: Arc<cap_std::fs::Dir>,
}

fn resolve_directory(path: &Path) -> Result<(PathBuf, PathBuf)> {
    let mut current = path;
    let mut suffix = Vec::new();
    loop {
        match std::fs::symlink_metadata(current) {
            Ok(_) => {
                let ancestor = current.canonicalize()?;
                let mut destination = ancestor.clone();
                for component in suffix.into_iter().rev() {
                    destination.push(component);
                }
                return Ok((ancestor, destination));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                suffix.push(
                    current
                        .file_name()
                        .context("cannot resolve missing directory")?,
                );
                current = current.parent().context("directory has no parent")?;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

impl BoundDirectory {
    fn prepare(path: &Path) -> Result<Self> {
        let (ancestor, destination) = resolve_directory(path)?;
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        #[cfg(unix)]
        let metadata = ancestor.metadata()?;
        Ok(Self {
            #[cfg(unix)]
            dev: metadata.dev(),
            #[cfg(unix)]
            ino: metadata.ino(),
            #[cfg(windows)]
            handle: Arc::new(cap_std::fs::Dir::open_ambient_dir(
                &ancestor,
                cap_std::ambient_authority(),
            )?),
            ancestor,
            destination,
        })
    }

    pub(super) fn create(&self, path: &Path) -> Result<()> {
        let (_, current) = resolve_directory(path)?;
        ensure!(self.destination == current, CHANGED);
        self.create_suffix(self.destination.strip_prefix(&self.ancestor)?)
    }

    #[cfg(unix)]
    fn create_suffix(&self, suffix: &Path) -> Result<()> {
        use std::ffi::CString;
        use std::os::fd::{AsRawFd, FromRawFd};
        use std::os::unix::ffi::OsStrExt;
        let mut parent =
            super::writable_leaf::open_bound_directory(&self.ancestor, self.dev, self.ino)?;
        let mut parts = suffix.iter().peekable();
        while let Some(part) = parts.next() {
            let name = CString::new(part.as_bytes())?;
            if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o777) } == 0 {
                if parts.peek().is_none() {
                    return Ok(());
                }
            } else {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::AlreadyExists {
                    return Err(error.into());
                }
            }
            let next = unsafe {
                libc::openat(
                    parent.as_raw_fd(),
                    name.as_ptr(),
                    libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC | libc::O_NOFOLLOW,
                )
            };
            if next < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            parent = unsafe { std::fs::File::from_raw_fd(next) };
        }
        Ok(())
    }

    #[cfg(windows)]
    fn create_suffix(&self, suffix: &Path) -> Result<()> {
        use cap_fs_ext::DirExt;
        let mut parent = self.handle.try_clone()?;
        let mut parts = suffix.iter().peekable();
        while let Some(part) = parts.next() {
            match parent.create_dir(part) {
                Ok(()) if parts.peek().is_none() => return Ok(()),
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            parent = parent.open_dir_nofollow(part)?;
        }
        Ok(())
    }

    #[cfg(not(any(unix, windows)))]
    fn create_suffix(&self, _: &Path) -> Result<()> {
        Ok(std::fs::create_dir_all(&self.destination)?)
    }
}
