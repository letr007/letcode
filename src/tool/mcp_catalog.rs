use super::mcp::{McpTool, McpToolCatalogEntry};
use super::registry::{Handlers, insert_handler};
use super::{ToolHandler, ToolParallelism};
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::sync::watch;

pub(crate) struct ToolMcpCatalog {
    current: watch::Sender<Handlers>,
}

impl ToolMcpCatalog {
    pub(super) fn new() -> (Self, watch::Receiver<Handlers>) {
        let (current, receiver) = watch::channel(Handlers::new());
        (Self { current }, receiver)
    }

    pub(crate) fn remove(&self, names: &[String]) {
        self.current.send_modify(|handlers| {
            for name in names {
                handlers.remove(name);
            }
        });
    }

    pub(crate) fn replace(
        &self,
        previous: &[String],
        tools: &[Arc<McpTool>],
        overrides: &BTreeMap<String, ToolParallelism>,
    ) -> Vec<Result<McpToolCatalogEntry, (String, anyhow::Error)>> {
        let mut entries = Vec::with_capacity(tools.len());
        self.current.send_modify(|handlers| {
            for name in previous {
                handlers.remove(name);
            }
            for tool in tools {
                let entry = tool.catalog_entry();
                let name = tool.name().to_owned();
                entries.push(
                    insert_handler(handlers, overrides, tool.clone())
                        .map(|()| entry)
                        .map_err(|error| (name, error)),
                );
            }
        });
        entries
    }
}
