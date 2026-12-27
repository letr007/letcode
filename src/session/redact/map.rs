use crate::event_store::TranscriptWriterLock;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use anyhow::{Context, Result};

pub(crate) type Values = HashMap<String, String>;

pub(crate) enum Map {
    Memory(Arc<Values>),
    File(FileMap),
}

pub(crate) struct FileMap {
    path: PathBuf,
    writer: Weak<TranscriptWriterLock>,
    values: Option<Arc<Values>>,
}

impl Map {
    pub(super) fn new(
        sessions_dir: &Path,
        session_id: &str,
        writer: Weak<TranscriptWriterLock>,
    ) -> Self {
        Self::File(FileMap {
            path: sessions_dir.join("maps").join(format!("{session_id}.json")),
            writer,
            values: None,
        })
    }

    pub(super) fn snapshot(&mut self) -> Result<Arc<Values>> {
        match self {
            Self::Memory(values) => Ok(Arc::clone(values)),
            Self::File(map) => map.snapshot(),
        }
    }

    pub(super) fn add(&mut self, values: &Values) -> Result<()> {
        match self {
            Self::Memory(current) => {
                Arc::make_mut(current).extend(values.clone());
                Ok(())
            }
            Self::File(map) => map.add(values),
        }
    }
}

impl FileMap {
    fn read(&self) -> Result<Arc<Values>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Arc::default()),
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", self.path.display()));
            }
        };
        let values = serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing {}", self.path.display()))?;
        Ok(Arc::new(values))
    }

    pub(super) fn snapshot(&mut self) -> Result<Arc<Values>> {
        if self.writer.strong_count() == 0 {
            return self.read();
        }
        if let Some(values) = &self.values {
            return Ok(Arc::clone(values));
        }
        let values = self.read()?;
        self.values = Some(Arc::clone(&values));
        Ok(values)
    }

    pub(super) fn add(&mut self, values: &Values) -> Result<()> {
        if values.is_empty() {
            return Ok(());
        }
        let _writer = self
            .writer
            .upgrade()
            .context("the session writer is closed")?;
        let mut next = match self.values.take() {
            Some(current) => current,
            None => self.read()?,
        };
        if values
            .iter()
            .any(|(key, value)| next.get(key) != Some(value))
        {
            Arc::make_mut(&mut next).extend(values.clone());
            self.write(&next)?;
        }
        self.values = Some(next);
        Ok(())
    }

    fn write(&self, values: &Values) -> Result<()> {
        let parent = self
            .path
            .parent()
            .context("the session map has no directory")?;
        std::fs::create_dir_all(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent)
            .with_context(|| format!("creating a temporary map in {}", parent.display()))?;
        serde_json::to_writer(&mut temporary, values)
            .with_context(|| format!("writing {}", self.path.display()))?;
        temporary
            .persist(&self.path)
            .with_context(|| format!("replacing {}", self.path.display()))?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../../tests/internal/session/redact/map/map_tests.rs"]
mod tests;
