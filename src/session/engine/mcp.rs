use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use indexmap::IndexMap;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::{
    Agent, NoticeEvent, NoticeId, NoticeKind, SessionEngineConfig, SessionTransportEvent,
    SessionTransportEventSender,
};
use crate::configuration::McpServerConfig;
use crate::session::subscription::ApplyingChange;
use crate::tool::mcp::{
    McpServerCatalogEntry, McpServerDiscovery, McpServerStatus, McpSession, discover_server,
    discover_servers,
};
use crate::tool::mcp::{McpTool, McpToolCatalogEntry};
use crate::tool::{ToolHandler, ToolMcpCatalog, ToolParallelism};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase {
    Ready,
    Discovering,
    Updating,
}

struct Change {
    server: futures_util::future::BoxFuture<'static, McpServerDiscovery>,
    _applying: Option<ApplyingChange>,
}

struct Connection {
    session: McpSession,
    registered: Vec<String>,
    discovered: Vec<Arc<McpTool>>,
}

pub(super) struct McpRuntime {
    active: IndexMap<String, McpServerConfig>,
    discovery: Option<JoinHandle<()>>,
    incoming: mpsc::UnboundedReceiver<McpServerDiscovery>,
    statuses: HashMap<String, McpServerCatalogEntry>,
    connections: HashMap<String, Connection>,
    catalog: ToolMcpCatalog,
    overrides: BTreeMap<String, ToolParallelism>,
    change: Option<Change>,
}

impl McpRuntime {
    pub(super) fn start(agent: &mut Agent, config: &SessionEngineConfig) -> Self {
        let servers = config.mcp_config.clone();
        let workspace = Arc::clone(agent.workspace());
        let (send, incoming) = mpsc::unbounded_channel();
        let discovery = tokio::spawn(async move {
            discover_servers(servers, workspace.root(), |entry| {
                let _ = send.send(entry);
            })
            .await;
        });
        Self {
            active: config.mcp_config.clone(),
            discovery: Some(discovery),
            incoming,
            statuses: HashMap::new(),
            connections: HashMap::new(),
            catalog: agent.bind_mcp_catalog(),
            overrides: agent.tool_parallelism_overrides().clone(),
            change: None,
        }
    }

    pub(super) fn phase(&self) -> Phase {
        if self.change.is_some() {
            Phase::Updating
        } else if self.discovery.is_some() {
            Phase::Discovering
        } else {
            Phase::Ready
        }
    }

    pub(super) async fn next(&mut self) -> Option<McpServerDiscovery> {
        match &mut self.change {
            Some(change) => Some(change.server.as_mut().await),
            None => self.incoming.recv().await,
        }
    }

    async fn finish(&mut self, stop: bool) -> Result<()> {
        if let Some(task) = self.discovery.take() {
            if stop {
                task.abort();
            }
            if let Err(error) = task.await
                && !error.is_cancelled()
            {
                return Err(anyhow!("MCP discovery task failed: {error}"));
            }
        }
        Ok(())
    }

    pub(super) async fn shutdown(&mut self) -> Result<()> {
        self.change.take();
        let result = self.finish(true).await;
        while let Ok(entry) = self.incoming.try_recv() {
            if let Some(session) = entry.session {
                session.shutdown().await;
            }
        }
        for (_, connection) in self.connections.drain() {
            connection.session.shutdown().await;
        }
        result
    }

    pub(super) async fn drive<T>(
        &mut self,
        events: &SessionTransportEventSender,
        operation: impl Future<Output = T>,
    ) -> T {
        tokio::pin!(operation);
        while self.discovery.is_some() {
            tokio::select! {
                entry = self.next() => self.receive(events, entry).await,
                result = &mut operation => return result,
            }
        }
        operation.await
    }

    pub(super) async fn receive(
        &mut self,
        events: &SessionTransportEventSender,
        entry: Option<McpServerDiscovery>,
    ) {
        if let Some(entry) = entry {
            let server = self.install_server(events, entry).await;
            self.statuses.insert(server.name.clone(), server.clone());
            if let Some(_change) = self.change.take() {
                let _ = events.send(SessionTransportEvent::McpServerUpdated(server));
                return;
            }
        } else {
            if let Err(error) = self.finish(false).await {
                let _ = events.send(SessionTransportEvent::McpDiagnostic(NoticeEvent::new(
                    error.to_string(),
                    NoticeKind::RecoverableError,
                )));
            }
            if !self.active.is_empty() {
                return;
            }
        }
        self.publish(events);
    }

    fn publish(&self, events: &SessionTransportEventSender) {
        let servers = self
            .active
            .keys()
            .filter_map(|name| self.statuses.get(name).cloned())
            .collect();
        let _ = events.send(SessionTransportEvent::McpToolsDiscovered(servers));
    }

    pub(super) fn reload_parallelism(
        &mut self,
        agent: &mut Agent,
        events: &SessionTransportEventSender,
    ) {
        let overrides = agent.tool_parallelism_overrides();
        if &self.overrides == overrides {
            return;
        }
        let mut changed = false;
        for name in self.active.keys() {
            let Some(connection) = self.connections.get_mut(name) else {
                continue;
            };
            if !connection
                .discovered
                .iter()
                .any(|tool| self.overrides.get(tool.name()) != overrides.get(tool.name()))
            {
                continue;
            }
            let tools = connection.register(&self.catalog, overrides, events);
            self.statuses
                .get_mut(name)
                .expect("connected server")
                .status = McpServerStatus::Online { tools };
            changed = true;
        }
        self.overrides.clone_from(overrides);
        if changed {
            agent.refresh_mcp_catalog();
            self.publish(events);
        }
    }

    pub(super) fn toggle(
        &mut self,
        agent: &Agent,
        events: &SessionTransportEventSender,
        config: &mut SessionEngineConfig,
        server_name: String,
        applying: Option<ApplyingChange>,
    ) {
        let Some(server_config) = self.active.get(&server_name) else {
            let _ = events.send(SessionTransportEvent::McpServerUpdating {
                name: server_name.clone(),
                updating: false,
            });
            let _ = events.send(SessionTransportEvent::McpDiagnostic(
                NoticeEvent::new(
                    format!("No configuration found for MCP server '{server_name}'. Check the MCP settings."),
                    NoticeKind::RecoverableError,
                )
                .with_message_id(NoticeId::McpServerNotConfigured)
                .with_args([("server", server_name)]),
            ));
            return;
        };
        let _ = events.send(SessionTransportEvent::McpServerUpdating {
            name: server_name.clone(),
            updating: true,
        });
        let enabled = !server_config.enabled;
        let persisted_config = match crate::configuration::persist_mcp_server_enabled(
            &config.mcp_config_path,
            &server_name,
            enabled,
        ) {
            Ok(config) => config,
            Err(error) => {
                let _ = events.send(SessionTransportEvent::McpServerUpdating {
                    name: server_name.clone(),
                    updating: false,
                });
                let _ = events.send(SessionTransportEvent::McpDiagnostic(
                    NoticeEvent::new(
                        format!("Could not save settings for MCP server '{server_name}'. The change was not applied.\n{error:#}"),
                        NoticeKind::RecoverableError,
                    )
                    .with_message_id(NoticeId::McpSettingsSaveFailed)
                    .with_args([("server", server_name), ("error", format!("{error:#}"))]),
                ));
                return;
            }
        };

        config
            .mcp_config
            .insert(server_name.clone(), persisted_config.clone());
        self.active
            .insert(server_name.clone(), persisted_config.clone());
        let workspace = Arc::clone(agent.workspace());
        self.change = Some(Change {
            server: Box::pin(async move {
                discover_server(server_name, persisted_config, workspace.root()).await
            }),
            _applying: applying,
        });
    }

    async fn install_server(
        &mut self,
        events: &SessionTransportEventSender,
        server_discovery: McpServerDiscovery,
    ) -> McpServerCatalogEntry {
        let McpServerDiscovery {
            mut server,
            session,
            tools,
        } = server_discovery;
        if let McpServerStatus::Offline { message } = &server.status {
            let _ = events.send(SessionTransportEvent::McpDiagnostic(
                NoticeEvent::new(
                    format!(
                        "Could not load tools from MCP server '{}'.\n{message}",
                        server.name
                    ),
                    NoticeKind::RecoverableError,
                )
                .with_message_id(NoticeId::McpToolsUnavailable)
                .with_args([("server", server.name.clone()), ("error", message.clone())]),
            ));
        }
        let mut registered = Vec::new();
        if let Some(previous) = self.connections.remove(&server.name) {
            registered = previous.registered;
            previous.session.shutdown().await;
        }
        if let Some(session) = session {
            let mut connection = Connection {
                session,
                registered,
                discovered: tools.into_iter().map(Arc::new).collect(),
            };
            server.status = McpServerStatus::Online {
                tools: connection.register(&self.catalog, &self.overrides, events),
            };
            self.connections.insert(server.name.clone(), connection);
        } else if !registered.is_empty() {
            self.catalog.remove(&registered);
        }
        server
    }
}

impl Connection {
    fn register(
        &mut self,
        catalog: &ToolMcpCatalog,
        overrides: &BTreeMap<String, ToolParallelism>,
        events: &SessionTransportEventSender,
    ) -> Arc<[McpToolCatalogEntry]> {
        let outcomes = catalog.replace(&self.registered, &self.discovered, overrides);
        self.registered.clear();
        let mut tools = Vec::new();
        for outcome in outcomes {
            match outcome {
                Ok(entry) => {
                    self.registered.push(entry.name.clone());
                    tools.push(entry);
                }
                Err((tool_name, error)) => {
                    let _ = events.send(SessionTransportEvent::McpDiagnostic(
                        NoticeEvent::new(
                            format!("MCP tool '{tool_name}' could not be loaded and is unavailable.\n{error:#}"),
                            NoticeKind::RecoverableError,
                        )
                        .with_message_id(NoticeId::McpToolRegistrationFailed)
                        .with_args([("tool", tool_name), ("error", format!("{error:#}"))]),
                    ));
                }
            }
        }
        tools.into()
    }
}
