use std::collections::HashSet;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use super::archive_index::{CHILDREN_DIR, TRANSCRIPT_SUFFIX, archive_dir};
use super::journal::scan_journal;
use super::{TranscriptRecord, child_sessions_dir};

pub(crate) struct TranscriptFile {
    pub key: String,
    pub session_id: String,
    pub child: bool,
    compressed: bool,
    path: PathBuf,
}

/// Live transcripts first, so an archived copy of a live session is skipped.
pub(crate) fn transcript_files(base_dir: &Path) -> Result<Vec<TranscriptFile>> {
    let archive = archive_dir(base_dir);
    let sources = [
        (base_dir.to_path_buf(), "", false, false),
        (child_sessions_dir(base_dir), "children/", true, false),
        (archive.clone(), "archive/", false, true),
        (archive.join(CHILDREN_DIR), "archive/children/", true, true),
    ];
    let mut live = HashSet::new();
    let mut files = Vec::new();
    for (dir, prefix, child, compressed) in sources {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("failed to read directory {}", dir.display()));
            }
        };
        let suffix = if compressed {
            TRANSCRIPT_SUFFIX
        } else {
            ".jsonl"
        };
        for entry in entries {
            let entry = entry?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(session_id) = name.strip_suffix(suffix) else {
                continue;
            };
            if compressed {
                if live.contains(&(child, session_id.to_string())) {
                    continue;
                }
            } else {
                live.insert((child, session_id.to_string()));
            }
            files.push(TranscriptFile {
                key: format!("{prefix}{name}"),
                session_id: session_id.to_string(),
                child,
                compressed,
                path: entry.path(),
            });
        }
    }
    Ok(files)
}

impl TranscriptFile {
    pub(crate) fn stamp(&self) -> Result<(u64, u128)> {
        super::session_index::file_stamp(&self.path)
    }

    pub(crate) fn for_each_record(&self, emit: impl FnMut(TranscriptRecord)) -> Result<()> {
        let input = fs::File::open(&self.path)
            .with_context(|| format!("failed to read transcript {}", self.path.display()))?;
        let scan = |reader: &mut dyn BufRead| {
            scan_journal(&self.path, reader, !self.compressed, |_| Ok(()), emit).map(|_| ())
        };
        if self.compressed {
            let decoder = zstd::stream::read::Decoder::new(input)?;
            scan(&mut BufReader::new(decoder))
        } else {
            scan(&mut BufReader::new(input))
        }
    }
}
