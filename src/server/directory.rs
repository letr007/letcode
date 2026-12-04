use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::Serialize;

#[derive(Serialize)]
pub(crate) struct DirectoryEntry {
    name: String,
    path: PathBuf,
}

#[derive(Serialize)]
pub(crate) struct DirectoryListing {
    path: PathBuf,
    parent: Option<PathBuf>,
    directories: Vec<DirectoryEntry>,
}

impl DirectoryListing {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        if !path.is_absolute() {
            bail!("directory path must be absolute");
        }
        let path = path
            .canonicalize()
            .with_context(|| format!("cannot open directory {}", path.display()))?;
        let entries = std::fs::read_dir(&path)
            .with_context(|| format!("cannot list directory {}", path.display()))?;
        let mut directories = Vec::new();
        for entry in entries {
            let entry = entry.context("cannot read directory entry")?;
            let entry_path = entry.path();
            if entry_path.is_dir() {
                directories.push(DirectoryEntry {
                    name: entry.file_name().to_string_lossy().into_owned(),
                    path: entry_path,
                });
            }
        }
        directories.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(Self {
            parent: path.parent().map(Path::to_path_buf),
            path,
            directories,
        })
    }
}
