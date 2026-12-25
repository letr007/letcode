mod control;
pub(crate) mod events;
mod governance;
mod pool;
mod result;
mod route_factory;
pub(crate) mod swarm;
pub use swarm::SwarmMember;

pub(crate) use control::SubagentControl;
pub use governance::SubagentRunGovernance;
pub(crate) use pool::SubagentCancelOutcome;
pub(crate) use pool::generate_run_id as generate_message_id;
pub(crate) use pool::{
    MessageDelegateFactory, MessageHost, PreparedSwarm, SubagentCapacityExceeded,
};
pub use pool::{SubagentJob, SubagentPool};
pub(crate) use result::REPORT_PROMPT;
pub use result::{
    StructuredSubagentResult, SubagentFailureKind, SubagentRunSummary, SubagentStatus,
    try_parse_structured_subagent_result,
};
pub use route_factory::ExpertRouteFactory;

#[cfg(test)]
use crate::agent::{Agent, AgentFactory, AgentTemplate, PrimaryRouteFactory, SubagentChildFactory};
#[cfg(test)]
use crate::configuration::{ModelRoute, ProviderConfig, RetryConfig};
#[cfg(test)]
use crate::session::TranscriptRecorder;
#[cfg(test)]
use crate::tool::NormalizedSubagentInput;
#[cfg(test)]
use anyhow::Result;
#[cfg(test)]
use futures_util::FutureExt;
#[cfg(test)]
use pool::generate_run_id;
#[cfg(test)]
use result::{build_completed_summary, build_runtime_summary, classify_failure_status};
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::{Arc, Mutex};

#[cfg(test)]
#[path = "../../tests/internal/session/subagent/subagent_tests.rs"]
mod tests;
