use anyhow::{Context, Result, bail};
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub(crate) struct Workspace {
    root: PathBuf,
    repository: Option<PathBuf>,
}

impl Workspace {
    pub(crate) fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let root = path
            .canonicalize()
            .with_context(|| format!("failed to resolve {}", path.display()))?;
        let repository = root
            .ancestors()
            .find(|dir| dir.join(".git").exists())
            .map(Path::to_owned);
        Ok(Self { root, repository })
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn repository_root(&self) -> &Path {
        self.repository.as_deref().unwrap_or(self.root())
    }

    pub(crate) fn project_directories(&self) -> Vec<&Path> {
        let mut directories = self
            .root
            .ancestors()
            .take_while(|path| path.starts_with(self.repository_root()))
            .collect::<Vec<_>>();
        directories.reverse();
        directories
    }

    pub(crate) fn project_identity(&self) -> Result<PathBuf> {
        let Some(root) = &self.repository else {
            return Ok(self.root.clone());
        };
        let marker = root.join(".git");
        if marker.is_dir() {
            return Ok(marker.canonicalize()?);
        }
        let text = std::fs::read_to_string(&marker)
            .with_context(|| format!("failed to read {}", marker.display()))?;
        let Some(git_dir) = text.trim().strip_prefix("gitdir:") else {
            bail!("{} does not name a gitdir", marker.display());
        };
        let git_dir = root.join(git_dir.trim());
        let common_file = git_dir.join("commondir");
        let common_dir = match std::fs::read_to_string(&common_file) {
            Ok(common) => git_dir.join(common.trim()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => git_dir,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to read {}", common_file.display()));
            }
        };
        common_dir
            .canonicalize()
            .with_context(|| format!("failed to resolve {}", common_dir.display()))
    }
}

#[cfg(test)]
#[path = "../../tests/internal/workspace/paths/paths_tests.rs"]
mod tests;
