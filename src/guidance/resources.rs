use super::instructions::{self, Instruction};
use crate::configuration::MemoryConfig;
use crate::guidance::memory::{MemoryFiles, MemorySnapshot};
use crate::guidance::skills::SkillRegistry;
use crate::workspace::Workspace;
use anyhow::Result;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(crate) struct Guidance {
    pub workspace: Arc<Workspace>,
    pub skills: Arc<SkillRegistry>,
    pub memory: Option<Arc<MemoryFiles>>,
    config_dir: PathBuf,
}

impl Guidance {
    pub(crate) fn load(
        workspace: Arc<Workspace>,
        config_dir: &Path,
        memory: &MemoryConfig,
    ) -> Result<Self> {
        let skills = Arc::new(SkillRegistry::load(config_dir, &workspace)?);
        let memory = if memory.enabled {
            Some(Arc::new(MemoryFiles::new(
                config_dir,
                &workspace,
                memory.user_limit,
                memory.project_limit,
            )?))
        } else {
            None
        };
        Ok(Self {
            workspace,
            skills,
            memory,
            config_dir: config_dir.to_owned(),
        })
    }

    pub(crate) fn instructions(&self) -> Result<Vec<Instruction>> {
        instructions::load(&self.config_dir, &self.workspace)
    }

    pub(crate) fn memory_snapshot(&self) -> (Option<MemorySnapshot>, Vec<String>) {
        let Some(files) = &self.memory else {
            return (None, Vec::new());
        };
        let (snapshot, errors) = files.snapshot();
        (
            Some(snapshot),
            errors
                .into_iter()
                .map(|error| format!("{error:#}"))
                .collect(),
        )
    }
}
