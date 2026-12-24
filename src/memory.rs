use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use crate::request_builder::PromptMessage;

const MEMORY_FILE: &str = "MEMORY.md";
const WORKSPACE_FILE: &str = "workspace";

static CONFIGURED: LazyLock<Mutex<Option<MemoryFiles>>> = LazyLock::new(|| Mutex::new(None));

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
    user: String,
    project: String,
    user_limit: usize,
    project_limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProjectMemory {
    pub identity: PathBuf,
    pub content: Option<String>,
}

pub(crate) fn configure(files: Option<MemoryFiles>) {
    *CONFIGURED.lock().unwrap_or_else(|error| error.into_inner()) = files;
}

pub(crate) fn configured_files() -> Option<MemoryFiles> {
    CONFIGURED
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

pub(crate) fn read_configured_snapshot() -> Result<Option<MemorySnapshot>> {
    configured_files().map(|files| files.snapshot()).transpose()
}

impl MemoryFiles {
    pub(crate) fn new(
        config_dir: &Path,
        workspace: &Path,
        user_limit: usize,
        project_limit: usize,
    ) -> Result<Self> {
        Ok(Self {
            config_dir: config_dir.to_path_buf(),
            project_identity: project_identity(workspace)?,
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

    pub(crate) fn snapshot(&self) -> Result<MemorySnapshot> {
        Ok(MemorySnapshot {
            user: read_memory(&self.path(MemoryScope::User))?.unwrap_or_default(),
            project: read_memory(&self.path(MemoryScope::Project))?.unwrap_or_default(),
            user_limit: self.user_limit,
            project_limit: self.project_limit,
        })
    }

    pub(crate) fn read_project(&self, workspace: &Path) -> Result<ProjectMemory> {
        let identity = project_identity(workspace)?;
        let content = read_memory(&project_dir(&self.config_dir, &identity).join(MEMORY_FILE))?;
        Ok(ProjectMemory { identity, content })
    }

    pub(crate) fn edit(&self, scope: MemoryScope, edits: &[MemoryEdit]) -> Result<usize> {
        let path = self.path(scope);
        let current = read_memory(&path)?.unwrap_or_default();
        let updated = apply_edits(&current, edits)?;
        let chars = updated.chars().count();
        let limit = self.limit(scope);
        ensure!(
            chars <= limit,
            "{} memory would be {chars} characters, over the {limit} character limit; merge or remove entries in the same call",
            scope.name()
        );
        let directory = path.parent().expect("memory file has a parent directory");
        std::fs::create_dir_all(directory)
            .with_context(|| format!("failed to create {}", directory.display()))?;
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

impl MemorySnapshot {
    pub(crate) fn prompt_message(&self, session_id: Option<&str>) -> PromptMessage {
        let mut text = match session_id {
            Some(session_id) => format!("<memory session=\"{session_id}\">\n"),
            None => "<memory>\n".to_string(),
        };
        push_section(&mut text, "user_memory", &self.user, self.user_limit);
        text.push_str("\n\n");
        push_section(
            &mut text,
            "project_memory",
            &self.project,
            self.project_limit,
        );
        text.push_str("\n</memory>");
        PromptMessage::system(text)
    }
}

fn push_section(text: &mut String, tag: &str, content: &str, limit: usize) {
    let chars = content.chars().count();
    text.push_str(&format!("<{tag} chars=\"{chars}\" limit=\"{limit}\">\n"));
    if chars > limit {
        text.push_str("已超出上限，下次写入时先压缩到上限以内。\n");
    }
    text.push_str(content.trim_end());
    text.push_str(&format!("\n</{tag}>"));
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

/// Resolves the directory that identifies a project: the git common directory
/// shared by all worktrees, or the directory itself outside a repository.
pub(crate) fn project_identity(directory: &Path) -> Result<PathBuf> {
    let directory = directory
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", directory.display()))?;
    let Some(root) = directory
        .ancestors()
        .find(|ancestor| ancestor.join(".git").exists())
    else {
        return Ok(directory);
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
    let common_dir = if common_file.is_file() {
        git_dir.join(
            std::fs::read_to_string(&common_file)
                .with_context(|| format!("failed to read {}", common_file.display()))?
                .trim(),
        )
    } else {
        git_dir
    };
    common_dir
        .canonicalize()
        .with_context(|| format!("failed to resolve {}", common_dir.display()))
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
#[path = "../tests/internal/memory/tests.rs"]
mod tests;
