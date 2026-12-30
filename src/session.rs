pub(crate) mod authorization;
pub mod auto_review;
mod child;
pub mod child_view;
pub mod command;
pub mod coordinator;
pub mod engine;
pub mod event;
pub(crate) mod fast_mode;
mod handle;
pub(crate) mod historian;
pub(crate) mod interaction;
pub mod interrupt;
pub(crate) mod journal;
pub mod lifecycle;
mod list;
mod manager;
mod navigation;
pub(crate) mod output;
mod output_rate;
pub(crate) mod peer;
pub(crate) mod permission;
mod query;
mod queue;
mod recorder;
pub(crate) mod redact;
pub mod restore;
pub mod runner;
pub(crate) mod scheduler;
pub mod settings;
mod startup;
pub(crate) mod subagent;
mod subscription;
pub(crate) mod tasks;

#[cfg(test)]
#[path = "../tests/internal/session/service_tier_fixture.rs"]
mod service_tier_fixture;

#[cfg(test)]
pub(crate) use child::register_test_child;
pub(crate) use child::{ChildLease, ChildOwner, ChildSubscription};
#[cfg(test)]
pub(crate) use child_view::project_parent_session_view;
pub(crate) use command::ActiveTurnCommandDisposition;
pub use command::{ChildNavigation, SessionCommand};
pub use coordinator::SessionCoordinator;
pub use engine::{
    SessionEngine, SessionEngineConfig, SessionEngineIngress, SessionEngineProjection,
};
pub use event::{
    AssistantDeltaEvent, ErrorEvent, ErrorId, NoticeEvent, NoticeId, NoticeKind,
    PermissionDecision, PermissionRequestEvent, PermissionResolutionEvent, ProcessIssueEvent,
    ReasoningDeltaEvent, ReasoningDoneEvent, RetryLifecycleEvent, RuntimeContextDisposition,
    RuntimeContextUpdatedEvent, SessionEvent, TodoSnapshotEvent, TokenUsageEvent,
    ToolCancelledEvent, ToolFinishedEvent, ToolOutcome, ToolOutputDeltaEvent, ToolPendingEvent,
    ToolStartedEvent, TurnOutcome, UserMessageEvent,
};
pub(crate) use handle::{SessionHandle, SessionInstanceId};
#[cfg(test)]
pub(crate) use recorder::ActiveContextExperiment;
pub(crate) use recorder::{TranscriptRecorder, sync_recorder_branch};
pub(crate) use subscription::SessionView;

pub(crate) use interaction::{InteractionError, InteractionId, InteractionOutcome};
#[cfg(test)]
pub use lifecycle::prepare_new_session_package;
pub use lifecycle::resolve_session_prefix;
pub(crate) use list::{
    SessionListItem, SessionListSubscription, SessionListUpdate, SessionScope, SessionStatus,
};
pub(crate) use manager::SessionManager;
pub(crate) use output_rate::SessionOutputRate;
pub(crate) use query::{
    SessionMembers, SessionUserShell, SessionUserShellState, project_user_shells,
};
pub(crate) use queue::{SessionQueue, SessionQueueItem, SessionSetting};
#[cfg(test)]
pub(crate) use restore::install_prepared_routed_resume_for_agent;
pub use restore::{prepare_resume_package, project_runtime_restore_snapshot_with_children};
pub(crate) use runner::PermissionResponse;
pub(crate) use runner::{AgentRunner, SessionResumeSource, SessionTransportEvent};
pub(crate) use startup::{
    RestoredSession, SessionFactory, SessionLaunch, SessionStartup, StartedSession,
};
#[cfg(test)]
pub(crate) use startup::{
    configure_agent_runtime_snapshot_provider, install_expert_route_factory, session_engine_config,
};
