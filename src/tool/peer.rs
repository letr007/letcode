use anyhow::Result;
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;

use super::{ToolHandler, ToolParallelism};
use crate::tool_names;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct PeerAddress {
    pub instance_id: String,
    pub session_id: String,
    pub generation: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct PeerInfo {
    pub address: PeerAddress,
    pub endpoint: String,
    pub workspace: Option<PathBuf>,
    pub title: Option<String>,
}

#[async_trait]
pub(crate) trait ToolPeers: Send + Sync {
    fn peers(&self) -> Result<(PeerInfo, Vec<PeerInfo>)>;
    async fn send(&self, to: PeerAddress, message: String) -> Result<()>;
}

pub(crate) fn tools<T: ToolPeers + Clone + 'static>(
    client: T,
) -> (impl ToolHandler, impl ToolHandler) {
    (PeerDiscoverTool(client.clone()), PeerSendTool(client))
}

struct PeerDiscoverTool<T>(T);
struct PeerSendTool<T>(T);

#[async_trait]
impl<T: ToolPeers> ToolHandler for PeerDiscoverTool<T> {
    fn name(&self) -> &'static str {
        tool_names::TOOL_PEER_DISCOVER
    }

    fn description(&self) -> &'static str {
        "Discover other registered local letcode main sessions sharing this configuration directory. Returns their reply addresses, workspaces and titles. Registrations may be stale; sending can fail."
    }

    fn parameters(&self) -> Value {
        json!({"type": "object", "properties": {}, "required": [], "additionalProperties": false})
    }

    fn parallelism(&self) -> ToolParallelism {
        ToolParallelism::Parallel
    }

    async fn execute(&self, _args: Value) -> Result<Value> {
        let (own, mut peers) = self.0.peers()?;
        peers.retain(|peer| peer.address.instance_id != own.address.instance_id);
        peers.sort_by_key(|peer| peer.workspace != own.workspace);
        Ok(json!({"self": own.address, "peers": peers}))
    }
}

#[derive(Deserialize)]
struct SendArguments {
    to: PeerAddress,
    message: String,
}

#[async_trait]
impl<T: ToolPeers> ToolHandler for PeerSendTool<T> {
    fn name(&self) -> &'static str {
        tool_names::TOOL_PEER_SEND
    }

    fn description(&self) -> &'static str {
        "Send a text message to another local letcode main session over a single short connection. Use its address from peer__discover or an incoming message. Returns after the local write, without delivery confirmation or waiting for a reply. The recipient can reply with peer__send; continue your work or finish normally."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "to": {
                    "type": "object",
                    "properties": {
                        "instance_id": {"type": "string"},
                        "session_id": {"type": "string"},
                        "generation": {"type": "integer", "minimum": 0}
                    },
                    "required": ["instance_id", "session_id", "generation"],
                    "additionalProperties": false
                },
                "message": {"type": "string", "description": "Text to send; identify the requested work and whether a reply is needed"}
            },
            "required": ["to", "message"],
            "additionalProperties": false
        })
    }

    async fn execute(&self, args: Value) -> Result<Value> {
        let args: SendArguments = serde_json::from_value(args)?;
        self.0.send(args.to, args.message).await?;
        Ok(json!({"status": "written"}))
    }
}

#[cfg(test)]
#[path = "../../tests/internal/tool/peer/tests.rs"]
mod tests;
