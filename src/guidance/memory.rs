use crate::workspace::Workspace;
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const MEMORY_FILE: &str = "MEMORY.md";
const WORKSPACE_FILE: &str = "workspace";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum MemoryScope {
    User,
    Project,
}

impl MemoryScope {
    fn name(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct MemoryEdit {
    pub find: String,
    pub replace: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemoryFiles {
    config_dir: PathBuf,
    project_identity: PathBuf,
    user_limit: usize,
    project_limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemorySnapshot {
    pub user: Option<MemorySection>,
    pub project: Option<MemorySection>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MemorySection {
    pub content: String,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectMemory {
    pub identity: PathBuf,
    pub content: Option<String>,
}

impl MemoryFiles {
    pub(crate) fn new(
        config_dir: &Path,
        workspace: &Workspace,
        user_limit: usize,
        project_limit: usize,
    ) -> Result<Self> {
        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            project_identity: workspace.project_identity()?,
            user_limit,
            project_limit,
        })
    }

    pub(crate) fn path(&self, scope: MemoryScope) -> PathBuf {
        match scope {
            MemoryScope::User => self.config_dir.join(MEMORY_FILE),
            MemoryScope::Project => {
                project_dir(&self.config_dir, &self.project_identity).join(MEMORY_FILE)
            }
        }
    }

    pub(crate) fn limit(&self, scope: MemoryScope) -> usize {
        match scope {
            MemoryScope::User => self.user_limit,
            MemoryScope::Project => self.project_limit,
        }
    }

    pub(crate) fn snapshot(&self) -> (MemorySnapshot, Vec<anyhow::Error>) {
        let mut errors = Vec::new();
        let mut read = |scope| match read_memory(&self.path(scope)) {
            Ok(content) => Some(MemorySection {
                content: content.unwrap_or_default(),
                limit: self.limit(scope),
            }),
            Err(error) => {
                errors.push(error);
                None
            }
        };
        let snapshot = MemorySnapshot {
            user: read(MemoryScope::User),
            project: read(MemoryScope::Project),
        };
        (snapshot, errors)
    }

    pub(crate) fn read_project(&self, workspace: &Path) -> Result<ProjectMemory> {
        let identity = Workspace::open(workspace)?.project_identity()?;
        let content = read_memory(&project_dir(&self.config_dir, &identity).join(MEMORY_FILE))?;
        Ok(ProjectMemory { identity, content })
    }

    pub(crate) fn edit(&self, scope: MemoryScope, edits: &[MemoryEdit]) -> Result<usize> {
        let path = self.path(scope);
        let directory = path.parent().expect("memory file has a parent directory");
        std::fs::create_dir_all(directory)
            .with_context(|| format!("failed to create {}", directory.display()))?;
        let _lock = crate::configuration::acquire_config_lock(&path)?;
        let current = read_memory(&path)?.unwrap_or_default();
        let updated = apply_edits(&current, edits)?;
        let chars = updated.chars().count();
        let limit = self.limit(scope);
        ensure!(
            chars <= limit,
            "{} memory would be {chars} characters, over the {limit} character limit; merge or remove entries in the same call",
            scope.name()
        );
        if scope == MemoryScope::Project {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
            }
            std::fs::write(
                directory.join(WORKSPACE_FILE),
                format!("{}\n", self.project_identity.display()),
            )?;
        }
        let staged = path.with_extension("md.tmp");
        std::fs::write(&staged, &updated)
            .with_context(|| format!("failed to write {}", staged.display()))?;
        crate::configuration::replace_file(&staged, &path)?;
        Ok(chars)
    }
}

pub(crate) fn apply_edits(content: &str, edits: &[MemoryEdit]) -> Result<String> {
    let mut staged = content.to_string();
    for (index, edit) in edits.iter().enumerate() {
        if edit.find.is_empty() {
            if !staged.is_empty() && !staged.ends_with('\n') {
                staged.push('\n');
            }
            staged.push_str(&edit.replace);
            if !staged.ends_with('\n') {
                staged.push('\n');
            }
            continue;
        }
        let matches = staged.matches(edit.find.as_str()).count();
        if matches != 1 {
            bail!("edit {index}: `find` matched {matches} times; it must match exactly once");
        }
        staged = staged.replacen(edit.find.as_str(), &edit.replace, 1);
    }
    Ok(staged)
}

fn project_dir(config_dir: &Path, identity: &Path) -> PathBuf {
    let key = format!(
        "{:x}",
        Sha256::digest(identity.as_os_str().as_encoded_bytes())
    );
    config_dir.join("memory").join(key)
}

fn read_memory(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(content) => Ok(Some(content)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("failed to read {}", path.display())),
    }
}

#[cfg(test)]
#[path = "../../tests/internal/guidance/memory/memory_tests.rs"]
mod tests;
