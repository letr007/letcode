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
const REMOTE_PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const REMOTE_START_TIMEOUT: Duration = Duration::from_secs(40);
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct WorkspaceView {
    pub id: String,
    pub name: String,
    pub path: String,
    pub status: String,
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remote_client_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RemoteWorkspaceSummary {
    pub id: String,
    pub name: String,
    pub path: String,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, skip_serializing)]
    remote_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RemoteServerProbe {
    pub url: String,
    pub version: String,
    pub protocol_version: u32,
    pub default_workspace_id: Option<String>,
    pub workspaces: Vec<RemoteWorkspaceSummary>,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct OpenRemoteWorkspaceInput {
    pub url: String,
    pub token: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Clone)]
pub(crate) struct WorkerEndpoint {
    pub(crate) base_url: String,
    pub(crate) token: String,
    pub(crate) remote: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct RemoteClient {
    token: String,
    name: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct RemoteClientView {
    id: String,
    url: String,
    name: Option<String>,
}

#[derive(Clone)]
struct RemoteConfig {
    url: String,
    client: Arc<RemoteClient>,
    workspace_id: Option<String>,
}

pub(crate) struct WorkspaceManager {
    executable: PathBuf,
    config_dir: PathBuf,
    config_path: PathBuf,
    installation_id: String,
    callback_url: String,
    default_id: String,
    client: reqwest::Client,
    entries: StdMutex<HashMap<String, Arc<WorkspaceEntry>>>,
    clients: StdMutex<HashMap<String, Arc<RemoteClient>>>,
    remote_updates: Mutex<()>,
}

struct WorkspaceEntry {
    id: String,
    name: StdMutex<String>,
    path: StdMutex<PathBuf>,
    remote: Option<StdMutex<RemoteConfig>>,
    state: Mutex<WorkspaceState>,
    spawn: Mutex<()>,
    cancelled: AtomicBool,
}

impl WorkspaceEntry {
    fn new_local(id: String, name: String, path: PathBuf) -> Self {
        Self {
            id,
            name: StdMutex::new(name),
            path: StdMutex::new(path),
            remote: None,
            state: Mutex::new(WorkspaceState::default()),
            spawn: Mutex::new(()),
            cancelled: AtomicBool::new(false),
        }
    }

    fn new_remote(id: String, name: String, path: PathBuf, remote: RemoteConfig) -> Self {
        Self {
            id,
            name: StdMutex::new(name),
            path: StdMutex::new(path),
            remote: Some(StdMutex::new(remote)),
            state: Mutex::new(WorkspaceState::default()),
            spawn: Mutex::new(()),
            cancelled: AtomicBool::new(false),
        }
    }

    fn is_remote(&self) -> bool {
        self.remote.is_some()
    }

    fn remote_config(&self) -> Option<RemoteConfig> {
        self.remote
            .as_ref()
            .map(|config| config.lock().expect("remote config poisoned").clone())
    }

    fn current_name(&self) -> String {
        self.name.lock().expect("workspace name poisoned").clone()
    }

    fn current_path(&self) -> PathBuf {
        self.path.lock().expect("workspace path poisoned").clone()
    }

    fn view(&self, state: &WorkspaceState) -> WorkspaceView {
        let remote = self.remote_config();
        WorkspaceView {
            id: self.id.clone(),
            name: self.current_name(),
            path: dunce::simplified(&self.current_path())
                .display()
                .to_string(),
            status: state.status.as_str().to_string(),
            error: state.last_error.clone(),
            remote_url: remote.as_ref().map(|cfg| cfg.url.clone()),
            remote_client_name: remote.as_ref().and_then(|cfg| cfg.client.name.clone()),
            remote_workspace_id: remote.and_then(|cfg| cfg.workspace_id),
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
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    clients: HashMap<String, RemoteClient>,
}

#[derive(Serialize, Deserialize)]
struct PersistedWorkspace {
    id: String,
    name: String,
    path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    remote: Option<PersistedRemoteWorkspace>,
}

#[derive(Clone, Serialize, Deserialize)]
struct PersistedRemoteWorkspace {
    url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace_id: Option<String>,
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

        let mut clients: HashMap<_, _> = persisted
            .clients
            .into_iter()
            .map(|(url, client)| (url, Arc::new(client)))
            .collect();
        let mut entries: HashMap<String, Arc<WorkspaceEntry>> = HashMap::new();
        for workspace in persisted.workspaces {
            if entries.contains_key(&workspace.id) {
                continue;
            }
            let name = name_or(&workspace.name, &workspace.path);
            let entry = match workspace.remote {
                Some(remote) => WorkspaceEntry::new_remote(
                    workspace.id.clone(),
                    name,
                    workspace.path,
                    RemoteConfig {
                        client: match clients.get(&remote.url) {
                            Some(client) => client.clone(),
                            None => {
                                let client = Arc::new(RemoteClient {
                                    token: remote
                                        .token
                                        .context("missing remote client in workspace manifest")?,
                                    name: None,
                                });
                                clients.insert(remote.url.clone(), client.clone());
                                client
                            }
                        },
                        url: remote.url,
                        workspace_id: remote.workspace_id,
                    },
                ),
                None => WorkspaceEntry::new_local(workspace.id.clone(), name, workspace.path),
            };
            entries.insert(workspace.id, Arc::new(entry));
        }

        let default_id = workspace_id(&initial);
        entries.entry(default_id.clone()).or_insert_with(|| {
            Arc::new(WorkspaceEntry::new_local(
                default_id.clone(),
                workspace_name(&initial),
                initial,
            ))
        });

        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .build()
            .context("failed to initialize workspace HTTP client")?;

        let manager = Self {
            executable,
            config_dir: config_dir.to_path_buf(),
            config_path,
            installation_id,
            callback_url,
            default_id,
            client,
            entries: StdMutex::new(entries),
            clients: StdMutex::new(clients),
            remote_updates: Mutex::new(()),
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
        views.sort_by(|left, right| {
            left.remote_url
                .is_some()
                .cmp(&right.remote_url.is_some())
                .then_with(|| left.path.cmp(&right.path))
                .then_with(|| left.id.cmp(&right.id))
        });
        views
    }

    pub(crate) fn default_id(&self) -> &str {
        &self.default_id
    }

    pub(crate) fn is_remote(&self, id: &str) -> bool {
        self.entry(id).is_ok_and(|entry| entry.is_remote())
    }

    pub async fn open(&self, path: &str) -> Result<WorkspaceView> {
        let canonical = canonical_dir(Path::new(path))?;
        let entry = self.register(canonical)?;
        self.start(&entry.id).await
    }

    pub async fn probe_remote(&self, raw_url: &str, raw_token: &str) -> Result<RemoteServerProbe> {
        let url = normalize_remote_url(raw_url)?;
        let token = normalize_remote_token(raw_token)?;
        let health = fetch_remote_health(&self.client, &url).await?;
        let (default_workspace_id, workspaces) =
            fetch_remote_workspaces(&self.client, &url, &token).await?;
        Ok(RemoteServerProbe {
            url,
            version: health.version,
            protocol_version: health.protocol_version,
            default_workspace_id,
            workspaces,
        })
    }

    pub async fn open_remote(&self, input: OpenRemoteWorkspaceInput) -> Result<WorkspaceView> {
        let _update = self.remote_updates.lock().await;
        let url = normalize_remote_url(&input.url)?;
        let token = normalize_remote_token(&input.token)?;
        let requested_path = input
            .path
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let requested_ws_id = input
            .workspace_id
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if let Some(ws_id) = requested_ws_id {
            validate_remote_workspace_id(ws_id)?;
        }

        let (remote_ws_id, remote_name, remote_path) = if let Some(path) = requested_path {
            let opened = open_remote_server_workspace(&self.client, &url, &token, path).await?;
            validate_remote_workspace_id(&opened.id)?;
            (Some(opened.id), opened.name, opened.path)
        } else if let Some(ws_id) = requested_ws_id {
            let started = start_remote_server_workspace(&self.client, &url, &token, ws_id).await?;
            validate_remote_workspace_id(&started.id)?;
            (Some(started.id), started.name, started.path)
        } else {
            let _ = fetch_remote_health(&self.client, &url).await?;
            let (default_id, workspaces) =
                fetch_remote_workspaces(&self.client, &url, &token).await?;
            if let Some(default_id) = default_id {
                let target = workspaces
                    .iter()
                    .find(|ws| ws.id == default_id)
                    .or_else(|| workspaces.first())
                    .cloned()
                    .ok_or_else(|| anyhow!("remote server reported no workspaces"))?;
                if target.status == "running" {
                    validate_remote_workspace_id(&target.id)?;
                    (Some(target.id), target.name, target.path)
                } else {
                    let started =
                        start_remote_server_workspace(&self.client, &url, &token, &target.id)
                            .await?;
                    validate_remote_workspace_id(&started.id)?;
                    (Some(started.id), started.name, started.path)
                }
            } else if let Some(single) = workspaces.into_iter().next() {
                (None, single.name, single.path)
            } else {
                bail!("remote server reported no workspaces");
            }
        };

        let display_name = input
            .name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                if remote_name.is_empty() {
                    remote_host_label(&url)
                } else {
                    remote_name
                }
            });
        let display_path = if remote_path.trim().is_empty() {
            PathBuf::from(&url)
        } else {
            PathBuf::from(remote_path)
        };
        let remote_cfg = RemoteConfig {
            url: url.clone(),
            client: Arc::new(RemoteClient { token, name: None }),
            workspace_id: remote_ws_id,
        };
        self.mount_opened(remote_cfg, display_name, display_path)
            .await
    }

    pub async fn open_on_client(&self, id: &str, path: &str) -> Result<WorkspaceView> {
        let _update = self.remote_updates.lock().await;
        let mut remote = self.remote_mount(id)?;
        let opened =
            open_remote_server_workspace(&self.client, &remote.url, &remote.client.token, path)
                .await?;
        validate_remote_workspace_id(&opened.id)?;
        remote.workspace_id = Some(opened.id);
        self.mount_opened(remote, opened.name, PathBuf::from(opened.path))
            .await
    }

    async fn mount_opened(
        &self,
        remote_cfg: RemoteConfig,
        display_name: String,
        display_path: PathBuf,
    ) -> Result<WorkspaceView> {
        let url = remote_cfg.url.clone();
        let id = remote_workspace_entry_id(&url, remote_cfg.workspace_id.as_deref());
        let mut mounts = vec![WorkspaceEntry::new_remote(
            id.clone(),
            display_name,
            display_path,
            remote_cfg.clone(),
        )];
        {
            let entries = self.entries.lock().expect("workspace registry poisoned");
            for old in entries.values().filter(|entry| entry.id != id) {
                if let Some(mut cfg) = old.remote_config().filter(|cfg| cfg.url == url) {
                    cfg.client = remote_cfg.client.clone();
                    mounts.push(WorkspaceEntry::new_remote(
                        old.id.clone(),
                        old.current_name(),
                        old.current_path(),
                        cfg,
                    ));
                }
            }
        }
        self.replace_remote(&url, Some(remote_cfg.client), mounts)?;
        let entry = self.entry(&id)?;
        let _spawn = entry.spawn.lock().await;
        let mut state = entry.state.lock().await;
        state.status = WorkspaceStatus::Running;
        state.last_error = None;
        Ok(entry.view(&state))
    }

    pub async fn connect_remote(
        &self,
        input: OpenRemoteWorkspaceInput,
    ) -> Result<Vec<WorkspaceView>> {
        let _update = self.remote_updates.lock().await;
        let url = normalize_remote_url(&input.url)?;
        let client = Arc::new(RemoteClient {
            token: normalize_remote_token(&input.token)?,
            name: input
                .name
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty()),
        });
        if let Some(path) = input
            .path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
        {
            open_remote_server_workspace(&self.client, &url, &client.token, path).await?;
        }
        self.load_remote_directory(&url, client).await
    }

    pub fn remote_clients(&self) -> Vec<RemoteClientView> {
        let clients = self.clients.lock().expect("workspace clients poisoned");
        clients
            .iter()
            .map(|(url, client)| RemoteClientView {
                id: remote_workspace_entry_id(url, None),
                url: url.clone(),
                name: client.name.clone(),
            })
            .collect()
    }

    fn remote_mount(&self, id: &str) -> Result<RemoteConfig> {
        if let Ok(entry) = self.entry(id) {
            return entry.remote_config().context("not a remote workspace");
        }
        let clients = self.clients.lock().expect("workspace clients poisoned");
        let (url, client) = clients
            .iter()
            .find(|(url, _)| remote_workspace_entry_id(url, None) == id)
            .context("unknown remote client")?;
        Ok(RemoteConfig {
            url: url.clone(),
            client: client.clone(),
            workspace_id: None,
        })
    }

    pub(crate) fn remote_client_endpoint(&self, id: &str) -> Result<WorkerEndpoint> {
        let cfg = self.remote_mount(id)?;
        Ok(WorkerEndpoint {
            base_url: cfg.url,
            token: cfg.client.token.clone(),
            remote: true,
        })
    }

    pub async fn sync_remote(&self, id: &str) -> Result<Vec<WorkspaceView>> {
        let _update = self.remote_updates.lock().await;
        let remote = self.remote_mount(id)?;
        self.load_remote_directory(&remote.url, remote.client).await
    }

    pub async fn disconnect_remote(&self, id: &str) -> Result<()> {
        let _update = self.remote_updates.lock().await;
        self.replace_remote(&self.remote_mount(id)?.url, None, Vec::new())
    }

    async fn load_remote_directory(
        &self,
        url: &str,
        client: Arc<RemoteClient>,
    ) -> Result<Vec<WorkspaceView>> {
        let (default_id, workspaces) =
            fetch_remote_workspaces(&self.client, url, &client.token).await?;
        let mut mounts = Vec::with_capacity(workspaces.len());
        let mut states = Vec::with_capacity(workspaces.len());
        for workspace in workspaces {
            let workspace_id = if default_id.is_some() {
                validate_remote_workspace_id(&workspace.id)?;
                Some(workspace.id)
            } else {
                None
            };
            let id = remote_workspace_entry_id(url, workspace_id.as_deref());
            let remote = RemoteConfig {
                url: url.to_owned(),
                client: client.clone(),
                workspace_id,
            };
            let path = PathBuf::from(workspace.path);
            states.push((id.clone(), workspace.status, workspace.error));
            mounts.push(WorkspaceEntry::new_remote(
                id,
                name_or(&workspace.name, &path),
                path,
                remote,
            ));
        }
        self.replace_remote(url, Some(client), mounts)?;
        for (id, status, error) in states {
            let entry = self.entry(&id)?;
            let Ok(_guard) = entry.spawn.try_lock() else {
                continue;
            };
            let mut state = entry.state.lock().await;
            state.status = match status.as_str() {
                "running" => WorkspaceStatus::Running,
                "failed" => WorkspaceStatus::Failed,
                "starting" => WorkspaceStatus::Starting,
                "stopping" => WorkspaceStatus::Stopping,
                _ => WorkspaceStatus::Stopped,
            };
            state.last_error = error;
        }
        Ok(self
            .list()
            .await
            .into_iter()
            .filter(|ws| ws.remote_url.as_deref() == Some(url))
            .collect())
    }

    pub async fn start(&self, id: &str) -> Result<WorkspaceView> {
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        if !Arc::ptr_eq(&entry, &self.entry(id)?) {
            bail!("workspace registration changed; open it again");
        }
        if let Some(remote) = entry.remote_config() {
            {
                let mut state = entry.state.lock().await;
                if state.status == WorkspaceStatus::Running {
                    return Ok(entry.view(&state));
                }
                state.status = WorkspaceStatus::Starting;
                state.last_error = None;
            }
            let result = verify_or_start_remote(&self.client, &remote).await;
            let mut state = entry.state.lock().await;
            match result {
                Ok(()) => {
                    state.status = WorkspaceStatus::Running;
                    state.last_error = None;
                    return Ok(entry.view(&state));
                }
                Err(error) => {
                    state.status = WorkspaceStatus::Failed;
                    state.last_error = Some(format!("{error:#}"));
                    return Err(error);
                }
            }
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
        if let Some(remote) = entry.remote_config() {
            if state.status != WorkspaceStatus::Running {
                let detail = state
                    .last_error
                    .as_deref()
                    .map(|error| format!(": {error}"))
                    .unwrap_or_default();
                return Err(anyhow!("workspace {id} is not connected{detail}"));
            }
            return Ok(WorkerEndpoint {
                base_url: remote_endpoint_base(&remote),
                token: remote.client.token.clone(),
                remote: true,
            });
        }
        refresh(&entry, &mut state);
        match state.runtime.as_ref() {
            Some(runtime) => Ok(WorkerEndpoint {
                base_url: format!("http://{}", runtime.address),
                token: runtime.token.clone(),
                remote: false,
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

    pub async fn stop_remote(&self, id: &str) -> Result<()> {
        let _update = self.remote_updates.lock().await;
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        let cfg = entry.remote_config().context("not a remote workspace")?;
        let ws = cfg
            .workspace_id
            .context("remote server does not support workspace management")?;
        let response = self
            .client
            .post(format!("{}/v1/workspaces/{ws}/stop", cfg.url))
            .bearer_auth(&cfg.client.token)
            .timeout(REMOTE_PROBE_TIMEOUT)
            .send()
            .await?;
        if !response.status().is_success() {
            bail!(
                "failed to stop remote workspace ({})",
                read_remote_error(response).await
            );
        }
        let mut state = entry.state.lock().await;
        state.status = WorkspaceStatus::Stopped;
        state.last_error = None;
        Ok(())
    }

    pub async fn stop(&self, id: &str) -> Result<()> {
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        if entry.is_remote() {
            let mut state = entry.state.lock().await;
            state.status = WorkspaceStatus::Stopped;
            state.last_error = None;
            return Ok(());
        }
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

    pub async fn remove_remote(&self, id: &str) -> Result<()> {
        let _update = self.remote_updates.lock().await;
        self.remove_entry(id, true).await
    }

    pub async fn remove(&self, id: &str) -> Result<()> {
        self.remove_entry(id, false).await
    }

    async fn remove_entry(&self, id: &str, on_server: bool) -> Result<()> {
        let entry = self.entry(id)?;
        let _spawn = entry.spawn.lock().await;
        let mut state = entry.state.lock().await;
        refresh(&entry, &mut state);
        if state.runtime.is_some() || state.status == WorkspaceStatus::Running {
            bail!("stop the workspace before removing it");
        }
        if on_server {
            let cfg = entry.remote_config().context("not a remote workspace")?;
            let ws = cfg
                .workspace_id
                .context("remote server does not support workspace management")?;
            let response = self
                .client
                .delete(format!("{}/v1/workspaces/{ws}", cfg.url))
                .bearer_auth(&cfg.client.token)
                .timeout(REMOTE_PROBE_TIMEOUT)
                .send()
                .await?;
            if !response.status().is_success() {
                bail!(
                    "failed to remove remote workspace ({})",
                    read_remote_error(response).await
                );
            }
        }
        let clients = self.clients.lock().expect("workspace clients poisoned");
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
        self.write_entries(&retained, &clients)?;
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
            let entry = Arc::new(WorkspaceEntry::new_local(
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

    fn replace_remote(
        &self,
        url: &str,
        client: Option<Arc<RemoteClient>>,
        mounts: Vec<WorkspaceEntry>,
    ) -> Result<()> {
        let mut clients = self.clients.lock().expect("workspace clients poisoned");
        let mut updated = clients.clone();
        match client {
            Some(client) => {
                updated.insert(url.to_string(), client);
            }
            None => {
                updated.remove(url);
            }
        }
        let mut entries = self.entries.lock().expect("workspace registry poisoned");
        let mut next = entries.clone();
        next.retain(|_, entry| !entry.remote_config().is_some_and(|cfg| cfg.url == url));
        for mount in mounts {
            next.insert(mount.id.clone(), Arc::new(mount));
        }
        self.write_entries(&next, &updated)?;
        *clients = updated;
        for (id, mount) in &mut next {
            if let Some(existing) = entries.get(id).filter(|old| !Arc::ptr_eq(old, mount)) {
                *existing.name.lock().expect("workspace name poisoned") = mount.current_name();
                *existing.path.lock().expect("workspace path poisoned") = mount.current_path();
                if let (Some(cfg), Some(remote)) = (&existing.remote, mount.remote_config()) {
                    *cfg.lock().expect("remote config poisoned") = remote;
                }
                *mount = existing.clone();
            }
        }
        *entries = next;
        Ok(())
    }

    fn entry(&self, id: &str) -> Result<Arc<WorkspaceEntry>> {
        let entries = self.entries.lock().expect("workspace registry poisoned");
        entries
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown workspace id {id}"))
    }

    fn persist(&self) -> Result<()> {
        let clients = self.clients.lock().expect("workspace clients poisoned");
        let entries = self.entries.lock().expect("workspace registry poisoned");
        self.write_entries(&entries, &clients)
    }

    fn write_entries(
        &self,
        entries: &HashMap<String, Arc<WorkspaceEntry>>,
        clients: &HashMap<String, Arc<RemoteClient>>,
    ) -> Result<()> {
        let clients = clients
            .iter()
            .map(|(url, cfg)| (url.clone(), (**cfg).clone()))
            .collect();
        let mut workspaces: Vec<PersistedWorkspace> = entries
            .values()
            .map(|entry| PersistedWorkspace {
                id: entry.id.clone(),
                name: entry.current_name(),
                path: entry.current_path(),
                remote: entry.remote_config().map(|cfg| PersistedRemoteWorkspace {
                    url: cfg.url,
                    token: None,
                    workspace_id: cfg.workspace_id,
                }),
            })
            .collect();
        workspaces.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.id.cmp(&right.id))
        });
        let manifest = PersistedManifest {
            default_id: self.default_id.clone(),
            workspaces,
            clients,
        };
        write_manifest(&self.config_dir.join(MANIFEST_FILE), &manifest)
    }

    async fn spawn_worker(&self, entry: &WorkspaceEntry) -> Result<WorkerRuntime> {
        let entry_path = entry.current_path();
        let canonical = canonical_dir(&entry_path)?;
        if canonical != entry_path {
            bail!(
                "workspace path changed since registration: {} resolved to {}",
                entry_path.display(),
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
            .current_dir(&entry_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        let mut child = command.spawn().with_context(|| {
            format!(
                "failed to spawn workspace worker for {}",
                entry_path.display()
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

fn remote_workspace_entry_id(url: &str, remote_workspace_id: Option<&str>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"remote\0");
    hasher.update(url.as_bytes());
    hasher.update(b"\0");
    hasher.update(remote_workspace_id.unwrap_or("").as_bytes());
    let digest = hasher.finalize();
    digest
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn normalize_remote_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("remote server URL must not be empty");
    }
    let url = reqwest::Url::parse(trimmed)
        .with_context(|| format!("invalid remote server URL '{trimmed}'"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("remote server URL must use http:// or https://");
    }
    if url.host_str().is_none_or(|host| host.is_empty()) {
        bail!("remote server URL must include a host");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("remote server URL must not embed credentials");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("remote server URL must not include a query string or fragment");
    }
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn normalize_remote_token(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("remote server token must not be empty");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("remote server token contains invalid characters");
    }
    Ok(trimmed.to_string())
}

fn validate_remote_workspace_id(id: &str) -> Result<()> {
    if id.is_empty()
        || id.contains('/')
        || id.contains('\\')
        || id.contains("..")
        || id.contains('?')
        || id.contains('#')
        || id.chars().any(char::is_whitespace)
    {
        bail!("invalid remote workspace id '{id}'");
    }
    Ok(())
}

fn remote_host_label(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|parsed| {
            let host = parsed.host_str()?;
            Some(match parsed.port() {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            })
        })
        .unwrap_or_else(|| url.to_string())
}

fn remote_endpoint_base(remote: &RemoteConfig) -> String {
    match remote.workspace_id.as_deref() {
        Some(ws_id) if !ws_id.is_empty() => format!("{}/w/{ws_id}", remote.url),
        _ => remote.url.clone(),
    }
}

#[derive(Deserialize)]
struct RemoteHealthPayload {
    ok: bool,
    version: String,
    protocol_version: u32,
}

#[derive(Deserialize)]
struct RemoteWorkspacesPayload {
    default_workspace_id: String,
    workspaces: Vec<RemoteWorkspaceSummary>,
}

#[derive(Deserialize)]
struct RemoteStatePayload {
    workspace_name: String,
    workspace_dir: String,
}

async fn read_remote_error(response: reqwest::Response) -> String {
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(message) = value.get("message").and_then(serde_json::Value::as_str)
    {
        return format!("HTTP {status}: {message}");
    }
    let trimmed = text.trim();
    if trimmed.is_empty() {
        format!("HTTP {status}")
    } else {
        format!(
            "HTTP {status}: {}",
            trimmed.chars().take(200).collect::<String>()
        )
    }
}

async fn fetch_remote_health(client: &reqwest::Client, url: &str) -> Result<RemoteHealthPayload> {
    let response = client
        .get(format!("{url}/v1/health"))
        .timeout(REMOTE_PROBE_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed to reach remote server {url}"))?;
    if !response.status().is_success() {
        bail!(
            "remote health check failed ({})",
            read_remote_error(response).await
        );
    }
    let payload: RemoteHealthPayload = response
        .json()
        .await
        .context("remote server returned an invalid /v1/health response")?;
    if !payload.ok {
        bail!("remote server reported unhealthy status");
    }
    Ok(payload)
}

async fn fetch_remote_workspaces(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> Result<(Option<String>, Vec<RemoteWorkspaceSummary>)> {
    let response = client
        .get(format!("{url}/v1/workspaces"))
        .bearer_auth(token)
        .timeout(REMOTE_PROBE_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed to query workspaces on {url}"))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED
        || response.status() == reqwest::StatusCode::FORBIDDEN
    {
        bail!("remote server rejected authentication token");
    }
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        let state = fetch_remote_state(client, url, token).await?;
        return Ok((
            None,
            vec![RemoteWorkspaceSummary {
                id: String::new(),
                remote_url: None,
                name: state.workspace_name,
                path: state.workspace_dir,
                status: "running".to_string(),
                error: None,
            }],
        ));
    }
    if !response.status().is_success() {
        bail!(
            "failed to list remote workspaces ({})",
            read_remote_error(response).await
        );
    }
    let payload: RemoteWorkspacesPayload = response
        .json()
        .await
        .context("remote server returned an invalid /v1/workspaces response")?;
    let workspaces = payload
        .workspaces
        .into_iter()
        .filter(|ws| ws.remote_url.is_none())
        .collect();
    Ok((Some(payload.default_workspace_id), workspaces))
}

async fn fetch_remote_state(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> Result<RemoteStatePayload> {
    let response = client
        .get(format!("{url}/v1/state"))
        .bearer_auth(token)
        .timeout(REMOTE_PROBE_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed to query state on {url}"))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED
        || response.status() == reqwest::StatusCode::FORBIDDEN
    {
        bail!("remote server rejected authentication token");
    }
    if !response.status().is_success() {
        bail!(
            "remote state check failed ({})",
            read_remote_error(response).await
        );
    }
    response
        .json()
        .await
        .context("remote server returned an invalid /v1/state response")
}

async fn open_remote_server_workspace(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    path: &str,
) -> Result<RemoteWorkspaceSummary> {
    let response = client
        .post(format!("{url}/v1/workspaces"))
        .bearer_auth(token)
        .timeout(REMOTE_START_TIMEOUT)
        .json(&serde_json::json!({ "path": path }))
        .send()
        .await
        .with_context(|| format!("failed to open workspace '{path}' on {url}"))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED
        || response.status() == reqwest::StatusCode::FORBIDDEN
    {
        bail!("remote server rejected authentication token");
    }
    if !response.status().is_success() {
        bail!(
            "failed to open remote workspace ({})",
            read_remote_error(response).await
        );
    }
    response
        .json()
        .await
        .context("remote server returned an invalid workspace payload")
}

async fn start_remote_server_workspace(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    workspace_id: &str,
) -> Result<RemoteWorkspaceSummary> {
    let response = client
        .post(format!("{url}/v1/workspaces/{workspace_id}/start"))
        .bearer_auth(token)
        .timeout(REMOTE_START_TIMEOUT)
        .send()
        .await
        .with_context(|| format!("failed to start remote workspace {workspace_id} on {url}"))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED
        || response.status() == reqwest::StatusCode::FORBIDDEN
    {
        bail!("remote server rejected authentication token");
    }
    if !response.status().is_success() {
        bail!(
            "failed to start remote workspace ({})",
            read_remote_error(response).await
        );
    }
    response
        .json()
        .await
        .context("remote server returned an invalid workspace payload")
}

async fn verify_or_start_remote(client: &reqwest::Client, remote: &RemoteConfig) -> Result<()> {
    match remote.workspace_id.as_deref() {
        Some(ws_id) if !ws_id.is_empty() => {
            let _ = start_remote_server_workspace(client, &remote.url, &remote.client.token, ws_id)
                .await?;
        }
        _ => {
            let _ = fetch_remote_state(client, &remote.url, &remote.client.token).await?;
        }
    }
    Ok(())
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tmp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))
            .context("failed to set workspace manifest permissions")?;
    }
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
