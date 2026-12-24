//! Token usage statistics projected from session transcripts.
//!
//! Every live, child and archived transcript folds into UTC hour buckets cached
//! in `usage-stats-index.json`, stamped with `(size, mtime_ms)` so only changed
//! transcripts are rescanned. Queries aggregate the buckets into local days with
//! one fixed UTC offset, so days across a DST change shift by the DST delta.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::de::IgnoredAny;
use serde::{Deserialize, Serialize};

use super::archive_index::{CHILDREN_DIR, TRANSCRIPT_SUFFIX, archive_dir};
use super::child_sessions_dir;
use super::session_index::{file_stamp, write_sidecar};

const INDEX_FILE: &str = "usage-stats-index.json";
const INDEX_VERSION: u32 = 1;
const HOUR_MS: u128 = 3_600_000;
const DAY_MS: i128 = 86_400_000;

/// Provider-reported usage of completed model requests. `input_tokens`
/// includes cache reads and writes; adapters normalize every protocol to it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenUsage {
    pub requests: u64,
    /// Completed requests whose provider reported no usage.
    pub unreported_requests: u64,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
}

impl TokenUsage {
    pub fn total_tokens(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    fn add(&mut self, other: &Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.unreported_requests = self
            .unreported_requests
            .saturating_add(other.unreported_requests);
        self.input_tokens = self.input_tokens.saturating_add(other.input_tokens);
        self.cached_input_tokens = self
            .cached_input_tokens
            .saturating_add(other.cached_input_tokens);
        self.cache_write_tokens = self
            .cache_write_tokens
            .saturating_add(other.cache_write_tokens);
        self.output_tokens = self.output_tokens.saturating_add(other.output_tokens);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ModelHour {
    hour: u64,
    model: String,
    usage: TokenUsage,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TurnHour {
    hour: u64,
    turns: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ToolHour {
    hour: u64,
    name: String,
    calls: u64,
    failed: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct TranscriptUsage {
    size: u64,
    mtime_ms: u128,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    children: Vec<String>,
    #[serde(default)]
    models: Vec<ModelHour>,
    #[serde(default)]
    turns: Vec<TurnHour>,
    #[serde(default)]
    tools: Vec<ToolHour>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct UsageIndexFile {
    version: u32,
    #[serde(default)]
    transcripts: BTreeMap<String, TranscriptUsage>,
}

#[derive(Default)]
struct UsageAcc {
    workspace: Option<String>,
    children: BTreeSet<String>,
    models: BTreeMap<(u64, String), TokenUsage>,
    turns: BTreeMap<u64, u64>,
    tools: BTreeMap<(u64, String), (u64, u64)>,
}

#[derive(Deserialize)]
struct LineHeader {
    journal_entry: Option<IgnoredAny>,
    transaction_id: Option<IgnoredAny>,
    timestamp_ms: Option<u128>,
    kind: Option<String>,
}

const USAGE_KINDS: [&str; 5] = [
    "session_workspace",
    "subagent_started",
    "turn_started",
    "tool_call_finished",
    "llm_request_telemetry",
];

/// Event fields of the kinds in `USAGE_KINDS`; events are flattened into the
/// journal line, so these sit beside `kind`.
#[derive(Deserialize)]
struct UsageEvent {
    root: Option<String>,
    child_session_id: Option<String>,
    name: Option<String>,
    ok: Option<bool>,
    phase: Option<String>,
    model: Option<String>,
    provider_input_tokens: Option<u64>,
    provider_output_tokens: Option<u64>,
    provider_cached_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
}

struct UsageLine {
    hour: u64,
    kind: String,
    event: UsageEvent,
}

impl UsageAcc {
    fn fold(&mut self, UsageLine { hour, kind, event }: UsageLine) {
        match kind.as_str() {
            "session_workspace" => self.workspace = event.root,
            "subagent_started" => self.children.extend(event.child_session_id),
            "turn_started" => *self.turns.entry(hour).or_default() += 1,
            "tool_call_finished" => {
                let (calls, failed) = self
                    .tools
                    .entry((hour, event.name.unwrap_or_default()))
                    .or_default();
                *calls += 1;
                if event.ok == Some(false) {
                    *failed += 1;
                }
            }
            "llm_request_telemetry" if event.phase.as_deref() == Some("completed") => {
                let usage = self
                    .models
                    .entry((hour, event.model.unwrap_or_default()))
                    .or_default();
                usage.requests += 1;
                match (event.provider_input_tokens, event.provider_output_tokens) {
                    (Some(input), Some(output)) => usage.add(&TokenUsage {
                        input_tokens: input,
                        cached_input_tokens: event.provider_cached_tokens.unwrap_or(0),
                        cache_write_tokens: event.cache_write_tokens.unwrap_or(0),
                        output_tokens: output,
                        ..TokenUsage::default()
                    }),
                    _ => usage.unreported_requests += 1,
                }
            }
            _ => {}
        }
    }

    fn finish(self, size: u64, mtime_ms: u128) -> TranscriptUsage {
        TranscriptUsage {
            size,
            mtime_ms,
            workspace: self.workspace,
            children: self.children.into_iter().collect(),
            models: self
                .models
                .into_iter()
                .map(|((hour, model), usage)| ModelHour { hour, model, usage })
                .collect(),
            turns: self
                .turns
                .into_iter()
                .map(|(hour, turns)| TurnHour { hour, turns })
                .collect(),
            tools: self
                .tools
                .into_iter()
                .map(|((hour, name), (calls, failed))| ToolHour {
                    hour,
                    name,
                    calls,
                    failed,
                })
                .collect(),
        }
    }
}

struct TranscriptFile {
    key: String,
    session_id: String,
    child: bool,
    compressed: bool,
    path: PathBuf,
}

/// Live transcripts first, so an archived copy of a live session is skipped.
fn transcript_files(base_dir: &Path) -> Result<Vec<TranscriptFile>> {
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

fn scan_transcript(file: &TranscriptFile, size: u64, mtime_ms: u128) -> Result<TranscriptUsage> {
    let input = File::open(&file.path)
        .with_context(|| format!("failed to read transcript {}", file.path.display()))?;
    let mut acc = UsageAcc::default();
    if file.compressed {
        let decoder = zstd::stream::read::Decoder::new(BufReader::new(input))?;
        fold_committed_lines(BufReader::new(decoder), &file.path, &mut acc)?;
    } else {
        fold_committed_lines(BufReader::new(input), &file.path, &mut acc)?;
    }
    Ok(acc.finish(size, mtime_ms))
}

/// Mirrors the listing scan: transactional records count once their commit
/// line arrives, and an incomplete transaction tail is skipped.
fn fold_committed_lines(reader: impl BufRead, path: &Path, acc: &mut UsageAcc) -> Result<()> {
    let mut pending: Option<Vec<UsageLine>> = None;
    for line in reader.lines() {
        let line = line.with_context(|| format!("failed to read transcript {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let parse_error = || format!("failed to parse transcript {}", path.display());
        let header: LineHeader = serde_json::from_str(&line).with_context(parse_error)?;
        if header.journal_entry.is_some() {
            for pending_line in pending.take().into_iter().flatten() {
                acc.fold(pending_line);
            }
            continue;
        }
        let usage_line = match header.kind {
            Some(kind) if USAGE_KINDS.contains(&kind.as_str()) => Some(UsageLine {
                hour: (header.timestamp_ms.unwrap_or(0) / HOUR_MS) as u64,
                kind,
                event: serde_json::from_str(&line).with_context(parse_error)?,
            }),
            _ => None,
        };
        if header.transaction_id.is_some() {
            pending.get_or_insert_with(Vec::new).extend(usage_line);
        } else {
            pending = None;
            if let Some(usage_line) = usage_line {
                acc.fold(usage_line);
            }
        }
    }
    Ok(())
}

/// Scans stale transcripts on all cores. `stable` is false when a transcript
/// changed while it was scanned, so its result must not be cached.
fn scan_in_parallel(
    stale: Vec<(TranscriptFile, u64, u128)>,
) -> Result<Vec<(TranscriptFile, TranscriptUsage, bool)>> {
    let workers = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(stale.len().max(1));
    let mut chunks: Vec<Vec<(TranscriptFile, u64, u128)>> =
        (0..workers).map(|_| Vec::new()).collect();
    for (index, entry) in stale.into_iter().enumerate() {
        chunks[index % workers].push(entry);
    }
    std::thread::scope(|scope| {
        let handles = chunks
            .into_iter()
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .into_iter()
                        .map(|(file, size, mtime_ms)| {
                            let usage = scan_transcript(&file, size, mtime_ms)?;
                            let stable = file_stamp(&file.path)? == (size, mtime_ms);
                            Ok((file, usage, stable))
                        })
                        .collect::<Result<Vec<_>>>()
                })
            })
            .collect::<Vec<_>>();
        let mut scanned = Vec::new();
        for handle in handles {
            let results = handle
                .join()
                .unwrap_or_else(|payload| std::panic::resume_unwind(payload))?;
            scanned.extend(results);
        }
        Ok(scanned)
    })
}

fn load_index(base_dir: &Path) -> BTreeMap<String, TranscriptUsage> {
    fs::read(base_dir.join(INDEX_FILE))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<UsageIndexFile>(&bytes).ok())
        .filter(|index| index.version == INDEX_VERSION)
        .map(|index| index.transcripts)
        .unwrap_or_default()
}

fn load_usage(base_dir: &Path) -> Result<Vec<(TranscriptFile, TranscriptUsage)>> {
    let mut cached = load_index(base_dir);
    let cached_count = cached.len();
    let mut loaded = Vec::new();
    let mut stale = Vec::new();

    for file in transcript_files(base_dir)? {
        let (size, mtime_ms) = file_stamp(&file.path)?;
        match cached.remove(&file.key) {
            Some(usage) if usage.size == size && usage.mtime_ms == mtime_ms => {
                loaded.push((file, usage));
            }
            _ => stale.push((file, size, mtime_ms)),
        }
    }

    let dirty = !stale.is_empty();
    let mut uncacheable = HashSet::new();
    for (file, usage, stable) in scan_in_parallel(stale)? {
        if !stable {
            uncacheable.insert(file.key.clone());
        }
        loaded.push((file, usage));
    }

    if dirty || loaded.len() != cached_count {
        let index = UsageIndexFile {
            version: INDEX_VERSION,
            transcripts: loaded
                .iter()
                .filter(|(file, _)| !uncacheable.contains(&file.key))
                .map(|(file, usage)| (file.key.clone(), usage.clone()))
                .collect(),
        };
        // The index is a cache; the stats below never depend on it being saved.
        let _ = serde_json::to_vec(&index)
            .map_err(anyhow::Error::from)
            .and_then(|bytes| write_sidecar(base_dir, INDEX_FILE, &bytes));
    }
    Ok(loaded)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageStatsQuery {
    pub since_ms: Option<u128>,
    pub until_ms: u128,
    pub utc_offset_minutes: i32,
    /// Canonical workspace root, as recorded by `SessionWorkspace`.
    pub workspace: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct UsageStats {
    pub total: TokenUsage,
    pub turns: u64,
    pub sessions: u64,
    pub active_days: u64,
    pub current_streak_days: u64,
    pub longest_streak_days: u64,
    /// Active local days in ascending order.
    pub days: Vec<DailyUsage>,
    pub models: Vec<ModelUsage>,
    pub workspaces: Vec<WorkspaceUsage>,
    pub tools: Vec<ToolUsage>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DailyUsage {
    /// Local days since 1970-01-01.
    pub day: i64,
    pub usage: TokenUsage,
    pub turns: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelUsage {
    pub model: String,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WorkspaceUsage {
    pub workspace: Option<String>,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolUsage {
    pub name: String,
    pub calls: u64,
    pub failed: u64,
}

/// Number of Monday-first weeks a report covers, ending with the current week.
pub const REPORT_WEEKS: i64 = 53;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UsageReport {
    pub all: UsageStats,
    /// Present when the report was requested for a workspace.
    pub workspace: Option<UsageStats>,
    /// Local days since 1970-01-01.
    pub today: i64,
}

pub fn usage_report(
    base_dir: &Path,
    workspace: Option<String>,
    utc_offset_minutes: i32,
    now_ms: u128,
) -> Result<UsageReport> {
    let offset_ms = i128::from(utc_offset_minutes) * 60_000;
    let today = (now_ms as i128 + offset_ms).div_euclid(DAY_MS) as i64;
    let first_day = today - (today + 3).rem_euclid(7) - 7 * (REPORT_WEEKS - 1);
    let query = UsageStatsQuery {
        since_ms: Some((i128::from(first_day) * DAY_MS - offset_ms).max(0) as u128),
        until_ms: now_ms + 1,
        utc_offset_minutes,
        workspace: None,
    };
    let all = usage_stats(base_dir, &query)?;
    let workspace = workspace
        .map(|workspace| {
            usage_stats(
                base_dir,
                &UsageStatsQuery {
                    workspace: Some(workspace),
                    ..query
                },
            )
        })
        .transpose()?;
    Ok(UsageReport {
        all,
        workspace,
        today,
    })
}

pub fn usage_stats(base_dir: &Path, query: &UsageStatsQuery) -> Result<UsageStats> {
    if !base_dir.exists() {
        return Ok(UsageStats::default());
    }
    Ok(aggregate(&load_usage(base_dir)?, query))
}

/// Child transcripts belong to the workspace of the session that spawned them.
fn effective_workspaces(
    entries: &[(TranscriptFile, TranscriptUsage)],
) -> HashMap<&str, Option<&str>> {
    let children: HashMap<&str, &TranscriptUsage> = entries
        .iter()
        .filter(|(file, _)| file.child)
        .map(|(file, usage)| (file.session_id.as_str(), usage))
        .collect();
    let mut inherited: HashMap<&str, &str> = HashMap::new();
    let mut pending: Vec<(&str, &str)> = entries
        .iter()
        .filter(|(file, _)| !file.child)
        .filter_map(|(_, usage)| usage.workspace.as_deref().map(|root| (usage, root)))
        .flat_map(|(usage, root)| usage.children.iter().map(move |id| (id.as_str(), root)))
        .collect();
    while let Some((child_id, root)) = pending.pop() {
        if inherited.contains_key(child_id) {
            continue;
        }
        inherited.insert(child_id, root);
        if let Some(usage) = children.get(child_id) {
            pending.extend(usage.children.iter().map(|id| (id.as_str(), root)));
        }
    }
    entries
        .iter()
        .map(|(file, usage)| {
            let own = usage.workspace.as_deref();
            let workspace = if file.child {
                inherited.get(file.session_id.as_str()).copied().or(own)
            } else {
                own
            };
            (file.key.as_str(), workspace)
        })
        .collect()
}

fn aggregate(entries: &[(TranscriptFile, TranscriptUsage)], query: &UsageStatsQuery) -> UsageStats {
    let workspaces_by_key = effective_workspaces(entries);
    let offset_ms = i128::from(query.utc_offset_minutes) * 60_000;
    let local_day = |ms: u128| (ms as i128 + offset_ms).div_euclid(DAY_MS) as i64;
    let in_range = |hour: u64| {
        let start = u128::from(hour) * HOUR_MS;
        query.since_ms.is_none_or(|since| start >= since) && start < query.until_ms
    };

    let mut stats = UsageStats::default();
    let mut days: BTreeMap<i64, DailyUsage> = BTreeMap::new();
    let mut models: HashMap<&str, TokenUsage> = HashMap::new();
    let mut workspaces: HashMap<Option<&str>, TokenUsage> = HashMap::new();
    let mut tools: HashMap<&str, (u64, u64)> = HashMap::new();

    for (file, usage) in entries {
        let workspace = workspaces_by_key[file.key.as_str()];
        if query
            .workspace
            .as_deref()
            .is_some_and(|filter| workspace != Some(filter))
        {
            continue;
        }
        let mut active = false;
        for entry in usage.models.iter().filter(|entry| in_range(entry.hour)) {
            active = true;
            stats.total.add(&entry.usage);
            models.entry(&entry.model).or_default().add(&entry.usage);
            workspaces.entry(workspace).or_default().add(&entry.usage);
            let day = local_day(u128::from(entry.hour) * HOUR_MS);
            days.entry(day).or_default().usage.add(&entry.usage);
        }
        if !file.child {
            for entry in usage.turns.iter().filter(|entry| in_range(entry.hour)) {
                active = true;
                stats.turns += entry.turns;
                let day = local_day(u128::from(entry.hour) * HOUR_MS);
                days.entry(day).or_default().turns += entry.turns;
            }
            if active {
                stats.sessions += 1;
            }
        }
        for entry in usage.tools.iter().filter(|entry| in_range(entry.hour)) {
            let (calls, failed) = tools.entry(&entry.name).or_default();
            *calls += entry.calls;
            *failed += entry.failed;
        }
    }

    stats.days = days
        .into_iter()
        .map(|(day, mut daily)| {
            daily.day = day;
            daily
        })
        .collect();
    stats.active_days = stats.days.len() as u64;
    let (current, longest) = streaks(&stats.days, local_day(query.until_ms));
    stats.current_streak_days = current;
    stats.longest_streak_days = longest;

    stats.models = models
        .into_iter()
        .map(|(model, usage)| ModelUsage {
            model: model.to_string(),
            usage,
        })
        .collect();
    stats.models.sort_by(|left, right| {
        right
            .usage
            .total_tokens()
            .cmp(&left.usage.total_tokens())
            .then_with(|| left.model.cmp(&right.model))
    });
    stats.workspaces = workspaces
        .into_iter()
        .map(|(workspace, usage)| WorkspaceUsage {
            workspace: workspace.map(str::to_string),
            usage,
        })
        .collect();
    stats.workspaces.sort_by(|left, right| {
        right
            .usage
            .total_tokens()
            .cmp(&left.usage.total_tokens())
            .then_with(|| left.workspace.cmp(&right.workspace))
    });
    stats.tools = tools
        .into_iter()
        .map(|(name, (calls, failed))| ToolUsage {
            name: name.to_string(),
            calls,
            failed,
        })
        .collect();
    stats.tools.sort_by(|left, right| {
        right
            .calls
            .cmp(&left.calls)
            .then_with(|| left.name.cmp(&right.name))
    });
    stats
}

/// The current streak stays alive through today until the day ends unused.
fn streaks(days: &[DailyUsage], today: i64) -> (u64, u64) {
    let mut longest = 0;
    let mut run = 0;
    let mut previous = None;
    for daily in days {
        run = if previous == Some(daily.day - 1) {
            run + 1
        } else {
            1
        };
        longest = longest.max(run);
        previous = Some(daily.day);
    }
    let current = match previous {
        Some(last) if last == today || last == today - 1 => run,
        _ => 0,
    };
    (current, longest)
}

#[cfg(test)]
#[path = "../../tests/internal/event_store/usage_stats/usage_stats_tests.rs"]
mod tests;
