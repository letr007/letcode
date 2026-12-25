use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Result, anyhow};
use indexmap::IndexMap;
use tokio::task::JoinSet;

use super::{
    Agent, NoticeEvent, NoticeId, NoticeKind, SessionEngineConfig, SessionTransportEvent,
    SessionTransportEventSender,
};
use crate::configuration::McpServerConfig;
use crate::tool::ToolHandler;
use crate::tool::mcp::{
    McpServerCatalogEntry, McpServerDiscovery, McpServerStatus, McpSession, discover_servers,
};

struct Connection {
    session: McpSession,
    tools: Vec<String>,
}

impl Connection {
    async fn close(self, agent: &mut Agent) {
        for name in self.tools {
            agent.unregister_tool(&name);
        }
        self.session.shutdown().await;
    }
}

#[derive(Default)]
pub(super) struct McpRuntime {
    active: IndexMap<String, McpServerConfig>,
    discovery: JoinSet<Vec<McpServerDiscovery>>,
    connections: HashMap<String, Connection>,
    failure: Option<anyhow::Error>,
}

impl McpRuntime {
    pub(super) fn start(&mut self, agent: &Agent, config: &SessionEngineConfig) {
        self.active.clone_from(&config.mcp_config);
        let servers = self.active.clone();
        let workspace = Arc::clone(agent.workspace());
        self.discovery
            .spawn(async move { discover_servers(&servers, workspace.root()).await });
    }

    pub(super) fn discovering(&self) -> bool {
        !self.discovery.is_empty()
    }

    pub(super) async fn next(&mut self) -> Option<Vec<McpServerDiscovery>> {
        match self.discovery.join_next().await? {
            Ok(result) => Some(result),
            Err(error) => {
                if !error.is_cancelled() {
                    self.failure = Some(anyhow!("MCP discovery task failed: {error}"));
                }
                None
            }
        }
    }

    pub(super) async fn release(&mut self, agent: &mut Agent) {
        self.discovery.abort_all();
        if let Some(discovery) = self.next().await {
            for entry in discovery {
                if let Some(session) = entry.session {
                    session.shutdown().await;
                }
            }
        }
        for (_, connection) in self.connections.drain() {
            connection.close(agent).await;
        }
    }

    pub(super) async fn shutdown(mut self, agent: &mut Agent) -> Result<()> {
        self.release(agent).await;
        self.failure.map_or(Ok(()), Err)
    }

    pub(super) async fn install(
        &mut self,
        agent: &mut Agent,
        events: &SessionTransportEventSender,
        discovery: Vec<McpServerDiscovery>,
    ) {
        let mut servers = Vec::with_capacity(discovery.len());
        for entry in discovery {
            servers.push(self.install_server(agent, events, entry).await);
        }
        let _ = events.send(SessionTransportEvent::McpToolsDiscovered(servers));
    }

    pub(super) async fn toggle(
        &mut self,
        agent: &mut Agent,
        events: &SessionTransportEventSender,
        config: &mut SessionEngineConfig,
        server_name: String,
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
        let one_server = IndexMap::from([(server_name, persisted_config)]);
        let discovery = discover_servers(&one_server, agent.workspace().root())
            .await
            .into_iter()
            .next()
            .expect("one server configured");
        let server = self.install_server(agent, events, discovery).await;
        let _ = events.send(SessionTransportEvent::McpServerUpdated(server));
    }

    async fn install_server(
        &mut self,
        agent: &mut Agent,
        events: &SessionTransportEventSender,
        server_discovery: McpServerDiscovery,
    ) -> McpServerCatalogEntry {
        if let Some(previous) = self.connections.remove(&server_discovery.server.name) {
            previous.close(agent).await;
        }
        let McpServerDiscovery {
            mut server,
            session,
            tools,
        } = server_discovery;
        let mut catalog_tools = Vec::new();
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
        for tool in tools {
            let tool_name = tool.name().to_string();
            let catalog_entry = tool.catalog_entry();
            if let Err(error) = agent.try_register_tool(tool) {
                let _ = events.send(SessionTransportEvent::McpDiagnostic(
                    NoticeEvent::new(
                        format!("MCP tool '{tool_name}' could not be loaded and is unavailable.\n{error:#}"),
                        NoticeKind::RecoverableError,
                    )
                    .with_message_id(NoticeId::McpToolRegistrationFailed)
                    .with_args([("tool", tool_name), ("error", format!("{error:#}"))]),
                ));
            } else {
                registered.push(tool_name);
                catalog_tools.push(catalog_entry);
            }
        }
        if matches!(server.status, McpServerStatus::Online { .. }) {
            server.status = McpServerStatus::Online {
                tool_count: registered.len(),
            };
        }

        if let Some(session) = session {
            self.connections.insert(
                server.name.clone(),
                Connection {
                    session,
                    tools: registered,
                },
            );
        }
        let _ = events.send(SessionTransportEvent::McpServerToolsUpdated {
            name: server.name.clone(),
            tools: catalog_tools,
        });
        server
    }
}
