use crate::workspace::Workspace;
use anyhow::{Context, Result, bail};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Instruction {
    pub path: PathBuf,
    pub content: String,
}

pub(crate) fn load(config_dir: &Path, workspace: &Workspace) -> Result<Vec<Instruction>> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for directory in std::iter::once(config_dir).chain(workspace.project_directories()) {
        let source = directory.join("AGENTS.md");
        let metadata = match fs::symlink_metadata(&source) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            other => other.with_context(|| format!("failed to inspect {}", source.display()))?,
        };
        let path = source
            .canonicalize()
            .with_context(|| format!("failed to resolve {}", source.display()))?;
        if !seen.insert(path.clone()) {
            continue;
        }
        let metadata = if metadata.file_type().is_symlink() {
            fs::metadata(&path)
                .with_context(|| format!("failed to inspect {}", source.display()))?
        } else {
            metadata
        };
        if !metadata.is_file() {
            bail!(
                "instruction path is not a regular file: {}",
                source.display()
            );
        }
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", source.display()))?;
        files.push(Instruction { path, content });
    }
    Ok(files)
}
