mod agents;
mod document;
mod fake;
mod global;
mod memory;
mod model;
mod permissions;
mod persistence;
mod schema;
mod schema_gen;
mod server;
mod snapshot;
mod tools;
mod value;
mod watcher;

pub use crate::model::{
    ApiProtocol, PromptCacheRetention, ProviderConfig, RuntimeRetryConfig as RetryConfig,
};
#[cfg(test)]
pub use crate::model::{ModelConfig, PromptCacheConfig, ProviderAuthMode};
pub use agents::*;
pub use document::*;
pub use fake::*;
pub use global::{CompactionConfig, GlobalConfig, SubmitWhileRunning};
pub(crate) use global::{SessionArchiveConfig, default_log_file};
pub use memory::MemoryConfig;
pub use model::{ModelRoute, provider_api_key_env_var};
pub(crate) use permissions::jev_review_for_route;
pub use permissions::{JevReviewConfig, PermissionMode, PermissionsConfig};
pub(crate) use persistence::{
    ConfigConflict, ConfigDocument, acquire_config_lock, read_config_document, replace_file,
    resolve_config_target, save_config_document, sensitive_field, update_config_document,
};
#[allow(unused_imports)]
pub use persistence::{
    ConfigEntry, ConfigEntryKind, ConfigScalar, config_array_in, config_entries_in,
    config_value_in, leaf_config_entry, persist_expert_settings, persist_mcp_server_enabled,
    persist_redact_switch, remove_config_table, set_config_item, set_config_scalar,
    toggle_redact_switch,
};
#[cfg(test)]
pub use schema::schema_keys;
pub(crate) use schema::{declared_default, field_kind};
pub use schema::{
    default_value, entry_tables, field_enum, field_is_array, field_schema, schema_properties,
    table_accepts_entries,
};
pub(crate) use schema_gen::{SCHEMA_FILE, generate_schema};
pub use server::ServerConfig;
pub use snapshot::AppConfig;
pub use tools::{
    McpLocalServerConfig, McpRemoteServerConfig, McpServerConfig, McpTransportConfig,
    ToolParallelism, ToolsConfig,
};
pub(crate) use watcher::{ConfigSnapshot, ConfigSubscription, ConfigUpdate, Configuration};

pub(crate) const DEFAULT_TOOL_TIMEOUT_SECS: u64 = 60;
pub(crate) const DEFAULT_SERVER_BIND: &str = "127.0.0.1:8765";
pub(crate) const DEFAULT_SERVER_PUSH_ENABLED: bool = true;
pub(crate) const DEFAULT_SERVER_PUSH_IDLE_DELAY_SECS: u64 = 5;
pub(crate) const DEFAULT_MEMORY_ENABLED: bool = true;
pub(crate) const DEFAULT_MEMORY_USER_LIMIT: usize = 1000;
pub(crate) const DEFAULT_MEMORY_PROJECT_LIMIT: usize = 2000;
const DEFAULT_REDACT: bool = true;

/// Reasoning levels the runtime names; providers may also accept their own.
pub const REASONING_EFFORTS: [&str; 7] =
    ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

#[cfg(test)]
#[path = "../tests/internal/configuration/configuration_tests.rs"]
mod tests;
