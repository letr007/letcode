use serde::{Deserialize, Serialize};
use serde_json::Value;

pub(super) const SNAPSHOT_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelMetadata {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub context: Option<u64>,
    #[serde(default)]
    pub input: Option<u64>,
    #[serde(default)]
    pub output: Option<u64>,
    #[serde(default)]
    pub tools: Option<bool>,
    #[serde(default)]
    pub reasoning: Option<bool>,
    #[serde(default)]
    pub input_images: Option<bool>,
    #[serde(default)]
    pub input_pdf: Option<bool>,
    #[serde(default)]
    pub temperature: Option<bool>,
    #[serde(default)]
    pub top_p: Option<bool>,
    #[serde(default)]
    pub structured_output: Option<bool>,
    #[serde(default)]
    pub reasoning_efforts: Vec<String>,
    #[serde(default)]
    pub reasoning_default: Option<ReasoningDefault>,
    #[serde(default)]
    pub service_tiers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReasoningDefault {
    pub kind: String,
    pub value: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Snapshot {
    pub schema_version: u32,
    pub source: Source,
    pub models: Vec<SnapshotModel>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Source {
    pub name: String,
    pub license: String,
    pub retrieved_at: String,
    pub models_url: String,
    pub api_url: String,
    pub v2_providers: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct SnapshotModel {
    pub lab: String,
    pub aliases: Vec<String>,
    #[serde(flatten)]
    pub metadata: ModelMetadata,
}
