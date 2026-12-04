use std::collections::HashMap;
use std::fs;
use std::io::Write as _;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tracing::warn;

pub(crate) const WORKER_ARG: &str = "__workspace-worker";
const MANIFEST_FILE: &str = "web_workspaces.json";
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_READY_LINE: usize = 64 * 1024;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WorkerBootstrap {
    pub workspace_id: String,
    pub config_path: PathBuf,
    pub installation_id: String,
    pub token: String,
    pub callback_url: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct WorkerReady {
    pub address: SocketAddr,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct WorkspaceView {
    pub id: String,
    pub name: String,
    pub path: String,
    pub status: String,
    pub error: Option<String>,
}

#[derive(Clone)]
pub(crate) struct WorkerEndpoint {
    pub(crate) address: SocketAddr,
    pub(crate) token: String,
}

pub(crate) struct WorkspaceManager {
    executable: PathBuf,
    config_dir: PathBuf,
    config_path: PathBuf,
    installation_id: String,
    callback_url: String,
    default_id: String,
    entries: StdMutex<HashMap<String, Arc<WorkspaceEntry>>>,
    manifest: StdMutex<()>,
}

struct WorkspaceEntry {
    id: String,
    name: String,
    path: PathBuf,
    state: Mutex<WorkspaceState>,
    spawn: Mutex<()>,
    cancelled: AtomicBool,
}

impl WorkspaceEntry {
    fn new(id: String, name: String, path: PathBuf) -> Self {
        Self {
            id,
            name,
            path,
            state: Mutex::new(WorkspaceState::default()),
            spawn: Mutex::new(()),
            cancelled: AtomicBool::new(false),
        }
    }

    fn view(&self, state: &WorkspaceState) -> WorkspaceView {
        WorkspaceView {
            id: self.id.clone(),
            name: self.name.clone(),
            path: self.path.display().to_string(),
            status: state.status.as_str().to_string(),
            error: state.last_error.clone(),
        }
    }
}

struct CancelGuard<'a> {
    entry: &'a WorkspaceEntry,
    armed: bool,
}

impl Drop for CancelGuard<'_> {
    fn drop(&mut self) {
        if self.armed {
            self.entry.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

struct WorkspaceState {
    runtime: Option<WorkerRuntime>,
    status: WorkspaceStatus,
    last_error: Option<String>,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            runtime: None,
            status: WorkspaceStatus::Stopped,
            last_error: None,
        }
    }
}

struct WorkerRuntime {
    child: Child,
    stdin: Option<ChildStdin>,
    address: SocketAddr,
    token: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WorkspaceStatus {
    Starting,
    Running,
    Stopping,
    Stopped,
    Failed,
}

impl WorkspaceStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Running => "running",
            Self::Stopping => "stopping",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}

#[derive(Serialize, Deserialize, Default)]
struct PersistedManifest {
    #[serde(default)]
    default_id: String,
    #[serde(default)]
    workspaces: Vec<PersistedWorkspace>,
}

#[derive(Serialize, Deserialize)]
struct PersistedWorkspace {
    id: String,
    name: String,
    path: PathBuf,
}

impl WorkspaceManager {
    pub(crate) fn new(
        config_dir: &Path,
        config_path: PathBuf,
        installation_id: String,
        callback_url: String,
        initial_workspace: PathBuf,
    ) -> Result<Self> {
        let executable =
            std::env::current_exe().context("failed to resolve current executable path")?;
        Self::with_executable(
            executable,
            config_dir,
            config_path,
            installation_id,
            callback_url,
            initial_workspace,
        )
    }

    fn with_executable(
        executable: PathBuf,
        config_dir: &Path,
        config_path: PathBuf,
        installation_id: String,
        callback_url: String,
        initial_workspace: PathBuf,
    ) -> Result<Self> {
        let initial = canonical_dir(&initial_workspace)?;
        let manifest_path = config_dir.join(MANIFEST_FILE);
        let persisted = load_manifest(&manifest_path)?;

        let mut entries: HashMap<String, Arc<WorkspaceEntry>> = HashMap::new();
        for workspace in persisted.workspaces {
            if entries.contains_key(&workspace.id) {
                continue;
            }
            let name = name_or(&workspace.name, &workspace.path);
            entries.insert(
                workspace.id.clone(),
                Arc::new(WorkspaceEntry::new(workspace.id, name, workspace.path)),
            );
        }

        let default_id = workspace_id(&initial);
        entries.entry(default_id.clone()).or_insert_with(|| {
            Arc::new(WorkspaceEntry::new(
                default_id.clone(),
                workspace_name(&initial),
                initial,
            ))
        });

        let manager = Self {
            executable,
            config_dir: config_dir.to_path_buf(),
            config_path,
            installation_id,
            callback_url,
            default_id,
            entries: StdMutex::new(entries),
            manifest: StdMutex::new(()),
        };
        manager.persist()?;
        Ok(manager)
    }

    pub async fn list(&self) -> Vec<WorkspaceView> {
        let entries: Vec<Arc<WorkspaceEntry>> = {
            let entries = self.entries.lock().expect("workspace registry poisoned");
            entries.values().cloned().collect()
        };
        let mut views = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut state = entry.state.lock().await;
            refresh(&entry, &mut state);
            views.push(entry.view(&state));
        }
        views.sort_by(|left, right| left.path.cmp(&right.path));
        views
    }

    pub(crate) fn default_id(&self) -> &str {
        &self.default_id
    }

    pub async fn open(&self, path: &str) -> Result<WorkspaceView> {
        let canonical = canonical_dir(Path::new(path))?;
        let entry = self.register(canonical)?;
        self.start(&entry.id).await
    }

    pub async fn start(&self, id: &str) -> Result<WorkspaceView> {
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        if !Arc::ptr_eq(&entry, &self.entry(id)?) {
            bail!("workspace registration changed; open it again");
        }
        {
            let mut state = entry.state.lock().await;
            refresh(&entry, &mut state);
            if state.runtime.is_some() {
                return Ok(entry.view(&state));
            }
            state.status = WorkspaceStatus::Starting;
            state.last_error = None;
        }

        let mut guard = CancelGuard {
            entry: &entry,
            armed: true,
        };
        let result = self.spawn_worker(&entry).await;
        let mut state = entry.state.lock().await;
        match result {
            Ok(runtime) => {
                state.runtime = Some(runtime);
                state.status = WorkspaceStatus::Running;
                guard.armed = false;
                Ok(entry.view(&state))
            }
            Err(error) => {
                state.status = WorkspaceStatus::Failed;
                state.last_error = Some(format!("{error:#}"));
                guard.armed = false;
                Err(error)
            }
        }
    }

    pub async fn endpoint(&self, id: &str) -> Result<WorkerEndpoint> {
        let entry = self.entry(id)?;
        let mut state = entry.state.lock().await;
        refresh(&entry, &mut state);
        match state.runtime.as_ref() {
            Some(runtime) => Ok(WorkerEndpoint {
                address: runtime.address,
                token: runtime.token.clone(),
            }),
            None => {
                let detail = state
                    .last_error
                    .as_deref()
                    .map(|error| format!(": {error}"))
                    .unwrap_or_default();
                Err(anyhow!("workspace {id} is not running{detail}"))
            }
        }
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        let mut runtime = {
            let mut state = entry.state.lock().await;
            refresh(&entry, &mut state);
            let Some(runtime) = state.runtime.take() else {
                return Ok(());
            };
            state.status = WorkspaceStatus::Stopping;
            runtime
        };
        runtime.stdin.take();

        let mut guard = CancelGuard {
            entry: &entry,
            armed: true,
        };
        let (status, error) = wait_for_exit(&mut runtime.child).await;
        let mut state = entry.state.lock().await;
        state.status = status;
        state.last_error = error.clone();
        guard.armed = false;
        match error {
            Some(message) => Err(anyhow!(message)),
            None => Ok(()),
        }
    }

    pub async fn remove(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        let mut state = entry.state.lock().await;
        refresh(&entry, &mut state);
        if state.runtime.is_some() {
            bail!("stop the workspace before removing it");
        }
        let _writing = self.manifest.lock().expect("workspace manifest poisoned");
        let mut entries = self.entries.lock().expect("workspace registry poisoned");
        if !entries
            .get(id)
            .is_some_and(|current| Arc::ptr_eq(current, &entry))
        {
            bail!("unknown workspace id {id}");
        }
        let retained: HashMap<_, _> = entries
            .iter()
            .filter(|(key, _)| key.as_str() != id)
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        self.write_entries(&retained)?;
        entries.remove(id);
        Ok(())
    }

    pub async fn shutdown(&self) {
        let entries: Vec<Arc<WorkspaceEntry>> = {
            let entries = self.entries.lock().expect("workspace registry poisoned");
            entries.values().cloned().collect()
        };
        let results = futures_util::future::join_all(
            entries
                .iter()
                .map(|entry| async move { (entry.id.as_str(), self.stop(&entry.id).await) }),
        )
        .await;
        for (id, result) in results {
            if let Err(error) = result {
                let message = format!("workspace {id} failed to stop: {error:#}");
                warn!("{}", message);
            }
        }
    }

    fn register(&self, canonical: PathBuf) -> Result<Arc<WorkspaceEntry>> {
        let id = workspace_id(&canonical);
        let entry = {
            let mut entries = self.entries.lock().expect("workspace registry poisoned");
            if let Some(entry) = entries.get(&id) {
                return Ok(entry.clone());
            }
            let entry = Arc::new(WorkspaceEntry::new(
                id.clone(),
                workspace_name(&canonical),
                canonical,
            ));
            entries.insert(id, entry.clone());
            entry
        };
        self.persist()?;
        Ok(entry)
    }

    fn entry(&self, id: &str) -> Result<Arc<WorkspaceEntry>> {
        let entries = self.entries.lock().expect("workspace registry poisoned");
        entries
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown workspace id {id}"))
    }

    fn persist(&self) -> Result<()> {
        let _writing = self.manifest.lock().expect("workspace manifest poisoned");
        let entries = self.entries.lock().expect("workspace registry poisoned");
        self.write_entries(&entries)
    }

    fn write_entries(&self, entries: &HashMap<String, Arc<WorkspaceEntry>>) -> Result<()> {
        let mut workspaces: Vec<PersistedWorkspace> = entries
            .values()
            .map(|entry| PersistedWorkspace {
                id: entry.id.clone(),
                name: entry.name.clone(),
                path: entry.path.clone(),
            })
            .collect();
        workspaces.sort_by(|left, right| left.path.cmp(&right.path));
        let manifest = PersistedManifest {
            default_id: self.default_id.clone(),
            workspaces,
        };
        write_manifest(&self.config_dir.join(MANIFEST_FILE), &manifest)
    }

    async fn spawn_worker(&self, entry: &WorkspaceEntry) -> Result<WorkerRuntime> {
        let canonical = canonical_dir(&entry.path)?;
        if canonical != entry.path {
            bail!(
                "workspace path changed since registration: {} resolved to {}",
                entry.path.display(),
                canonical.display()
            );
        }

        let token = random_token(32)?;
        let bootstrap = WorkerBootstrap {
            workspace_id: entry.id.clone(),
            config_path: self.config_path.clone(),
            installation_id: self.installation_id.clone(),
            token: token.clone(),
            callback_url: workspace_callback_url(&self.callback_url, &entry.id),
        };

        let mut command = Command::new(&self.executable);
        command
            .arg(WORKER_ARG)
            .current_dir(&entry.path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        let mut child = command.spawn().with_context(|| {
            format!(
                "failed to spawn workspace worker for {}",
                entry.path.display()
            )
        })?;

        let Some(mut stdin) = child.stdin.take() else {
            terminate(&mut child).await;
            bail!("failed to open workspace worker stdin");
        };
        let Some(stdout) = child.stdout.take() else {
            terminate(&mut child).await;
            bail!("failed to open workspace worker stdout");
        };

        let mut line =
            serde_json::to_vec(&bootstrap).context("failed to encode worker bootstrap")?;
        line.push(b'\n');
        let sent = async {
            stdin.write_all(&line).await?;
            stdin.flush().await
        }
        .await;
        if let Err(error) = sent {
            drop(stdin);
            terminate(&mut child).await;
            return Err(error).context("failed to send worker bootstrap");
        }

        let mut reader = BufReader::new(stdout);
        let mut ready_line = String::new();
        let read = tokio::time::timeout(
            READY_TIMEOUT,
            (&mut reader)
                .take(MAX_READY_LINE as u64)
                .read_line(&mut ready_line),
        )
        .await;
        let address = match read {
            Ok(Ok(0)) => {
                drop(stdin);
                terminate(&mut child).await;
                bail!("workspace worker exited before reporting ready (status unknown)");
            }
            Ok(Ok(_)) => match serde_json::from_str::<WorkerReady>(ready_line.trim()) {
                Ok(ready) => ready.address,
                Err(error) => {
                    drop(stdin);
                    terminate(&mut child).await;
                    bail!("workspace worker sent an invalid ready line: {error}");
                }
            },
            Ok(Err(error)) => {
                drop(stdin);
                terminate(&mut child).await;
                return Err(error).context("failed to read workspace worker ready line");
            }
            Err(_) => {
                drop(stdin);
                terminate(&mut child).await;
                bail!(
                    "workspace worker did not report ready within {}s",
                    READY_TIMEOUT.as_secs()
                );
            }
        };

        tokio::spawn(drain_stdout(reader));
        Ok(WorkerRuntime {
            child,
            stdin: Some(stdin),
            address,
            token,
        })
    }
}

fn refresh(entry: &WorkspaceEntry, state: &mut WorkspaceState) {
    if entry.cancelled.swap(false, Ordering::SeqCst) && state.runtime.is_none() {
        state.status = WorkspaceStatus::Failed;
        state.last_error = Some("workspace operation was cancelled".to_string());
    }
    let exited = match state.runtime.as_mut() {
        Some(runtime) => runtime.child.try_wait(),
        None => return,
    };
    match exited {
        Ok(Some(status)) => {
            state.runtime = None;
            if status.success() {
                state.status = WorkspaceStatus::Stopped;
                state.last_error = None;
            } else {
                state.status = WorkspaceStatus::Failed;
                state.last_error = Some(format!("worker exited with {status}"));
            }
        }
        Ok(None) => {}
        Err(error) => {
            state.last_error = Some(format!("failed to query worker status: {error}"));
        }
    }
}

async fn terminate(child: &mut Child) {
    let _ = child.start_kill();
    let _ = tokio::time::timeout(STOP_TIMEOUT, child.wait()).await;
}

async fn wait_for_exit(child: &mut Child) -> (WorkspaceStatus, Option<String>) {
    match tokio::time::timeout(STOP_TIMEOUT, child.wait()).await {
        Ok(Ok(status)) if status.success() => (WorkspaceStatus::Stopped, None),
        Ok(Ok(status)) => (
            WorkspaceStatus::Failed,
            Some(format!("worker exited with {status}")),
        ),
        Ok(Err(error)) => (
            WorkspaceStatus::Failed,
            Some(format!("failed to wait for workspace worker: {error}")),
        ),
        Err(_) => {
            let _ = child.start_kill();
            let message = match tokio::time::timeout(STOP_TIMEOUT, child.wait()).await {
                Ok(Ok(status)) => format!(
                    "worker did not exit within {}s; killed ({status})",
                    STOP_TIMEOUT.as_secs()
                ),
                Ok(Err(error)) => format!(
                    "worker did not exit within {}s; kill failed: {error}",
                    STOP_TIMEOUT.as_secs()
                ),
                Err(_) => format!(
                    "worker did not exit within {}s; kill did not complete",
                    STOP_TIMEOUT.as_secs()
                ),
            };
            (WorkspaceStatus::Failed, Some(message))
        }
    }
}

async fn drain_stdout(mut reader: BufReader<ChildStdout>) {
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line).await {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

fn canonical_dir(path: &Path) -> Result<PathBuf> {
    let canonical = path
        .canonicalize()
        .with_context(|| format!("failed to resolve workspace path {}", path.display()))?;
    if !canonical.is_dir() {
        bail!("workspace path is not a directory: {}", canonical.display());
    }
    Ok(canonical)
}

fn workspace_id(canonical: &Path) -> String {
    let mut hasher = Sha256::new();
    hasher.update(canonical.as_os_str().as_encoded_bytes());
    let digest = hasher.finalize();
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn workspace_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn name_or(candidate: &str, path: &Path) -> String {
    if candidate.is_empty() {
        workspace_name(path)
    } else {
        candidate.to_string()
    }
}

fn workspace_callback_url(base: &str, workspace_id: &str) -> String {
    format!(
        "{}/_internal/workspaces/{workspace_id}/push",
        base.trim_end_matches('/')
    )
}

fn random_token(byte_len: usize) -> Result<String> {
    let mut bytes = vec![0u8; byte_len];
    getrandom::fill(&mut bytes).context("failed to generate workspace token")?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn load_manifest(path: &Path) -> Result<PersistedManifest> {
    if !path.exists() {
        return Ok(PersistedManifest::default());
    }
    let raw =
        fs::read_to_string(path).with_context(|| format!("failed to read {}", path.display()))?;
    serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse workspace manifest {}", path.display()))
}

fn write_manifest(path: &Path, manifest: &PersistedManifest) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .with_context(|| format!("failed to create directory {}", parent.display()))?;
    let encoded =
        serde_json::to_vec_pretty(manifest).context("failed to serialize workspace manifest")?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent).with_context(|| {
        format!(
            "failed to create workspace manifest in {}",
            parent.display()
        )
    })?;
    tmp.write_all(&encoded)
        .context("failed to write workspace manifest")?;
    tmp.as_file()
        .sync_all()
        .context("failed to sync workspace manifest")?;
    tmp.persist(path)
        .map_err(|error| error.error)
        .with_context(|| format!("failed to replace {}", path.display()))?;
    Ok(())
}

#[cfg(test)]
#[path = "../../tests/internal/server/workspace_tests.rs"]
mod workspace_tests;
