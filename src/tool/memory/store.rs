use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const SCHEMA_VERSION: u32 = 4;

#[derive(Clone)]
pub(crate) struct MemoryStore {
    path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MemoryRecord {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub summary: String,
    pub status: String,
    pub session_id: String,
    pub branch_id: String,
    pub source_ids: Vec<String>,
    pub paths: Vec<String>,
    pub created_at_ms: u64,
    pub state: String,
    #[serde(default)]
    pub recall_count: u64,
    #[serde(default)]
    pub last_recalled_at: Option<u64>,
    #[serde(default)]
    pub curated_at_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct StoreStatus {
    pub state: String,
    pub active_memories: usize,
    pub tracked_sources: usize,
    pub pending_sources: usize,
    pub last_error: Option<String>,
}

impl MemoryStore {
    pub(crate) fn open(root: &Path, workspace: &Path) -> Result<Self> {
        let workspace = workspace
            .canonicalize()
            .context("failed to resolve project memory workspace")?;
        let project_key = format!(
            "{:x}",
            Sha256::digest(workspace.as_os_str().as_encoded_bytes())
        );
        let directory = root.join(project_key);
        std::fs::create_dir_all(&directory)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700))?;
        }
        let store = Self {
            path: directory.join("memory.sqlite"),
        };
        store.initialize()?;
        Ok(store)
    }

    fn initialize(&self) -> Result<()> {
        let mut connection = self.connect()?;
        connection.pragma_update(None, "journal_mode", "WAL")?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: u32 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        ensure!(
            version <= SCHEMA_VERSION,
            "unsupported project memory schema {version}"
        );
        if version == 0 {
            transaction.execute_batch(
                "CREATE TABLE sources (
                    session_id TEXT PRIMARY KEY,
                    path TEXT NOT NULL,
                    cursor INTEGER NOT NULL,
                    observed_sequence INTEGER NOT NULL,
                    retry_at_ms INTEGER NOT NULL DEFAULT 0,
                    last_error TEXT,
                    failure_count INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE memories (
                    id TEXT PRIMARY KEY,
                    kind TEXT NOT NULL,
                    title TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    status TEXT NOT NULL,
                    session_id TEXT NOT NULL,
                    branch_id TEXT NOT NULL,
                    source_ids_json TEXT NOT NULL,
                    paths_json TEXT NOT NULL,
                    created_at_ms INTEGER NOT NULL,
                    state TEXT NOT NULL,
                    recall_count INTEGER NOT NULL DEFAULT 0,
                    last_recalled_at INTEGER,
                    curated_at_ms INTEGER
                );
                CREATE INDEX memories_active_created
                    ON memories(state, created_at_ms DESC);",
            )?;
        } else {
            if version < 2 {
                transaction.execute_batch(
                    "ALTER TABLE sources
                        ADD COLUMN observed_sequence INTEGER NOT NULL DEFAULT 0;
                     UPDATE sources SET observed_sequence=cursor;",
                )?;
            }
            if version < 3 {
                transaction.execute_batch(
                    "ALTER TABLE memories ADD COLUMN recall_count INTEGER NOT NULL DEFAULT 0;
                     ALTER TABLE memories ADD COLUMN last_recalled_at INTEGER;
                     ALTER TABLE memories ADD COLUMN curated_at_ms INTEGER;",
                )?;
            }
            if version < 4 {
                transaction.execute_batch(
                    "ALTER TABLE sources ADD COLUMN failure_count INTEGER NOT NULL DEFAULT 0;",
                )?;
            }
        }
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.commit()?;
        Ok(())
    }

    fn connect(&self) -> Result<Connection> {
        let connection = Connection::open(&self.path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        Ok(connection)
    }

    /// 记录这些记忆刚被 memory__recall 返回过。失败只影响统计，不影响检索结果。
    pub(crate) fn record_recall(&self, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let mut connection = self.connect()?;
        let transaction =
            connection.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = now_ms();
        for id in ids {
            transaction.execute(
                "UPDATE memories SET recall_count=recall_count+1, last_recalled_at=?2
                 WHERE id=?1 AND state='active'",
                params![id, now],
            )?;
        }
        transaction.commit()?;
        Ok(())
    }

    pub(crate) fn query(
        &self,
        query: &crate::memory::MemoryRecallQuery,
    ) -> Result<Vec<MemoryRecord>> {
        let mut candidates = self.read_active(10_000)?;
        candidates.retain(|memory| {
            (query.kinds.is_empty()
                || query
                    .kinds
                    .iter()
                    .any(|kind| kind_name(*kind) == memory.kind))
                && (query.statuses.is_empty()
                    || query
                        .statuses
                        .iter()
                        .any(|status| status_name(*status) == memory.status))
                && (query.paths.is_empty()
                    || query.paths.iter().any(|path| {
                        memory.paths.iter().any(|candidate| {
                            candidate == path
                                || candidate.starts_with(&format!("{path}/"))
                                || path.starts_with(&format!("{candidate}/"))
                        })
                    }))
        });
        let text = query.query.as_deref().unwrap_or_default();
        let grams = query_grams(text);
        if grams.is_empty() && !text.trim().is_empty() {
            return Ok(Vec::new());
        }
        let candidates = candidates
            .into_iter()
            .map(|memory| {
                let fields = SearchFields::new(&memory);
                (memory, fields)
            })
            .collect::<Vec<_>>();
        let weights = gram_weights(&candidates, &grams);
        let mut ranked = candidates
            .into_iter()
            .filter_map(|(memory, fields)| {
                let score = memory_score(&fields, &grams, &weights);
                (grams.is_empty() || score > 0.0).then_some((score, memory))
            })
            .collect::<Vec<_>>();
        ranked.sort_by(|(left_score, left), (right_score, right)| {
            right_score
                .total_cmp(left_score)
                .then_with(|| right.created_at_ms.cmp(&left.created_at_ms))
                .then_with(|| left.id.cmp(&right.id))
        });
        Ok(ranked
            .into_iter()
            .take(query.limit.min(20))
            .map(|(_, memory)| memory)
            .collect())
    }

    pub(crate) fn status(&self) -> Result<StoreStatus> {
        let connection = self.connect()?;
        let active_memories = connection.query_row(
            "SELECT COUNT(*) FROM memories WHERE state='active'",
            [],
            |row| row.get(0),
        )?;
        let tracked_sources =
            connection.query_row("SELECT COUNT(*) FROM sources", [], |row| row.get(0))?;
        let state = if active_memories > 0 {
            "ready"
        } else if tracked_sources == 0 {
            "missing"
        } else {
            "empty"
        };
        Ok(StoreStatus {
            state: state.into(),
            active_memories,
            tracked_sources,
            pending_sources: 0,
            last_error: None,
        })
    }

    fn read_active(&self, limit: usize) -> Result<Vec<MemoryRecord>> {
        let connection = self.connect()?;
        let mut statement = connection.prepare(
            "SELECT id,kind,title,summary,status,session_id,branch_id,
                    source_ids_json,paths_json,created_at_ms,state,
                    recall_count,last_recalled_at,curated_at_ms
             FROM memories WHERE state='active'
             ORDER BY created_at_ms DESC,id LIMIT ?1",
        )?;
        let rows = statement.query_map([limit], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, String>(5)?,
                row.get::<_, String>(6)?,
                row.get::<_, String>(7)?,
                row.get::<_, String>(8)?,
                row.get::<_, u64>(9)?,
                row.get::<_, String>(10)?,
                row.get::<_, u64>(11)?,
                row.get::<_, Option<u64>>(12)?,
                row.get::<_, Option<u64>>(13)?,
            ))
        })?;
        rows.map(|row| {
            let (
                id,
                kind,
                title,
                summary,
                status,
                session_id,
                branch_id,
                source_ids_json,
                paths_json,
                created_at_ms,
                state,
                recall_count,
                last_recalled_at,
                curated_at_ms,
            ) = row?;
            Ok(MemoryRecord {
                id,
                kind,
                title,
                summary,
                status,
                session_id,
                branch_id,
                source_ids: serde_json::from_str(&source_ids_json)?,
                paths: serde_json::from_str(&paths_json)?,
                created_at_ms,
                state,
                recall_count,
                last_recalled_at,
                curated_at_ms,
            })
        })
        .collect()
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

fn kind_name(kind: crate::memory::MemoryKind) -> &'static str {
    match kind {
        crate::memory::MemoryKind::ExperimentResult => "experiment_result",
        crate::memory::MemoryKind::Decision => "decision",
        crate::memory::MemoryKind::Validation => "validation",
        crate::memory::MemoryKind::Diagnostic => "diagnostic",
    }
}

fn status_name(status: crate::memory::MemoryStatus) -> &'static str {
    match status {
        crate::memory::MemoryStatus::Active => "active",
        crate::memory::MemoryStatus::Useful => "useful",
        crate::memory::MemoryStatus::DeadEnd => "dead_end",
        crate::memory::MemoryStatus::Blocked => "blocked",
    }
}

const MAX_QUERY_TERMS: usize = 24;

fn query_grams(text: &str) -> Vec<String> {
    let mut grams = Vec::new();
    for term in text
        .split_whitespace()
        .filter(|term| !term.is_empty())
        .take(MAX_QUERY_TERMS)
    {
        let term = term.to_lowercase();
        let mut run = String::new();
        let mut run_is_han = None;
        for character in term.chars() {
            if ",;\"'`()[]{}，。；：！？、（）【】〔〕「」『』“”‘’《》〈〉…—–".contains(character)
            {
                push_grams(&mut grams, &run, run_is_han == Some(true));
                run.clear();
                run_is_han = None;
                continue;
            }
            let is_han = is_han(character);
            if run_is_han != Some(is_han) {
                push_grams(&mut grams, &run, run_is_han == Some(true));
                run.clear();
                run_is_han = Some(is_han);
            }
            run.push(character);
        }
        push_grams(&mut grams, &run, run_is_han == Some(true));
    }
    let mut seen = std::collections::HashSet::new();
    grams.retain(|gram| seen.insert(gram.clone()));
    grams
}

fn is_han(character: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&character)
}

fn push_grams(grams: &mut Vec<String>, run: &str, is_han: bool) {
    if run.is_empty() {
        return;
    }
    let characters = run.chars().collect::<Vec<_>>();
    if !is_han || characters.len() <= 2 {
        grams.push(run.to_string());
        return;
    }
    for pair in characters.windows(2) {
        grams.push(pair.iter().collect());
    }
}

/// 小写化后的可检索字段；文档频率与打分共用同一份，避免重复变换。
struct SearchFields {
    title: String,
    summary: String,
    paths: String,
}

impl SearchFields {
    fn new(memory: &MemoryRecord) -> Self {
        Self {
            title: memory.title.to_lowercase(),
            summary: memory.summary.to_lowercase(),
            paths: memory.paths.join(" ").to_lowercase(),
        }
    }

    fn contains(&self, gram: &str) -> bool {
        self.title.contains(gram) || self.summary.contains(gram) || self.paths.contains(gram)
    }
}

/// 文档频率取自本次候选集。中文长句会产生大量虚词二字组，不压低高频组时
/// 「命中很多常见组」会压过「命中稀有组」。
fn gram_weights(candidates: &[(MemoryRecord, SearchFields)], grams: &[String]) -> Vec<f64> {
    let total = candidates.len().max(1) as f64;
    grams
        .iter()
        .map(|gram| {
            let matching = candidates
                .iter()
                .filter(|(_, fields)| fields.contains(gram))
                .count() as f64;
            (1.0 + total / (1.0 + matching)).ln()
        })
        .collect()
}

fn memory_score(fields: &SearchFields, grams: &[String], weights: &[f64]) -> f64 {
    let mut score = 0.0;
    let mut matched_weight = 0.0;
    let mut total_weight = 0.0;
    for (gram, weight) in grams.iter().zip(weights) {
        let hits = u64::from(fields.title.contains(gram)) * 6
            + u64::from(fields.summary.contains(gram)) * 2
            + u64::from(fields.paths.contains(gram)) * 8;
        score += weight * hits as f64;
        total_weight += weight;
        if hits > 0 {
            matched_weight += weight;
        }
    }
    if total_weight == 0.0 {
        return 0.0;
    }
    score * matched_weight / total_weight
}

#[cfg(test)]
#[path = "../../../tests/internal/tool/memory/store/store_tests.rs"]
mod tests;
