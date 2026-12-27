//! Provider-neutral model runtime used by production turns and helper calls.
//!
//! Protocol implementations are supplied explicitly through immutable bindings;
//! this module has no provider SDK or global mutable registry.
//!
//! The contract surface includes adapter validation and introspection APIs that
//! are not all called by the binary entrypoint.

pub(crate) mod adapters;
mod auth;
pub(crate) mod catalog;
pub(crate) mod chatgpt;
pub(crate) mod decorator;
mod endpoint;
mod event;
mod failure;
pub(crate) mod fake;
mod fingerprint;
pub(crate) mod fixture;
mod metadata;
mod protocol;
pub(crate) mod provider_models;
mod registry;
mod request;
pub(crate) mod retry;
mod route;
mod route_config;
pub(crate) mod runtime;
pub(crate) mod service_tier;
mod settings;
pub(crate) mod tool_schema;
mod transport;
pub(crate) mod websocket;

pub use crate::projection::protocol_frames::{
    BindingFlavor, BindingIdentity, HostedToolCall, OpaqueReplayState, ProfileIdentity, ProtocolId,
    ProtocolIdError, ReplayProducer, ReplayScope, RouteIdentity,
};
pub use auth::{AuthScheme, RuntimeAuthConfig};
pub use endpoint::{RuntimeEndpointOverride, RuntimeEndpoints};
pub use event::{ModelEvent, ModelTokenUsage, TerminalStatus};
pub use failure::{
    FailureKind, FailurePhase, FailureReason, ModelFailure, ModelFailureSummary, RetryHint,
};
pub use fingerprint::*;
pub use metadata::*;
pub use protocol::{
    GenerationSupport, ModelStreamDecoder, PersistentReasoning, ProfileSettings, ProtocolAdapter,
    ProtocolBindInput, ProtocolBinding, ProtocolSettings, RouteCapabilities,
};
pub use registry::*;
pub use request::*;
pub use retry::retry_hint_from_headers;
pub use route::{ResolvedModelRoute, ResolvedProvider, ResolvedRuntimeCatalog};
pub(crate) use route_config::validate_config_identifier;
pub use route_config::{
    ProviderReviewerBackend, RuntimeCacheConfig, RuntimeCapabilities, RuntimeConfig,
    RuntimeConfigError, RuntimeGenerationConfig, RuntimeGenerationDefaults, RuntimeModelConfig,
    RuntimeModelTransportConfig, RuntimeProviderConfig, RuntimeRetryConfig, RuntimeTransportConfig,
};
pub(crate) use settings::{ModelProviderSettings, ModelRetrySettings, resolve_model_catalog};
pub use transport::*;

#[cfg(test)]
#[path = "../tests/internal/model/model_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "../tests/internal/model/async_tools_tests.rs"]
mod async_tools_tests;
