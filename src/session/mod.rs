//! Session backend boundary for all frontends (TUI, line CLI, future GUI).
//!
//! ## Split intent
//!
//! - **Backend (`session`)**: turn execution, tools, permissions, subagents,
//!   transcript/session lifecycle. Frontends submit commands and observe
//!   results/events; they do not own agent internals.
//! - **Frontend (`tui`, CLI, GUI)**: presentation, input, layout, and local
//!   view-model state. Frontends may full-redraw; they should not re-implement
//!   session policy.
//!
//! ## Current surface
//!
//! The session boundary exposes frontend-neutral inbound commands
//! ([`SessionCommand`]) and outbound events ([`SessionEvent`]). Its engine egress
//! additionally carries [`SessionTransportEvent`] for session-local interaction
//! handles and raw restore projections that do not belong in `SessionEvent`.
//!
//! Turn execution is shared: every frontend goes through
//! [`SessionEngine`] → [`AgentRunner`]. Frontends only submit [`SessionCommand`]
//! and present [`SessionTransportEvent`]s.
//!
//! ```text
//!   TUI ──┐
//!         ├──SessionCommand──► SessionEngine ──► AgentRunner ─► agent/tools/transcript
//!   CLI ──┘
//! ```

pub(crate) mod archive;
pub(crate) mod authorization;
pub mod auto_review;
mod child;
pub mod child_view;
pub mod command;
pub mod context_scope;
pub mod coordinator;
pub mod engine;
pub mod event;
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
pub mod ports;
mod query;
mod queue;
mod recorder;
pub mod restore;
pub mod runner;
pub(crate) mod scheduler;
pub mod settings;
mod startup;
mod subscription;
pub(crate) mod tasks;

#[cfg(test)]
#[path = "../../tests/internal/session/service_tier_fixture.rs"]
mod service_tier_fixture;

#[cfg(test)]
pub(crate) use child::register_test_child;
pub(crate) use child::{ChildLease, ChildOwner, ChildSubscription};
#[cfg(test)]
pub(crate) use child_view::project_parent_session_view;
pub(crate) use command::ActiveTurnCommandDisposition;
pub use command::SessionCommand;
pub use context_scope::sync_agent_context_scope_from_recorder;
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
pub(crate) use handle::SessionInstanceId;
#[cfg(test)]
pub(crate) use recorder::ActiveContextExperiment;
pub(crate) use recorder::{ContextScopeState, TranscriptRecorder, sync_recorder_branch};
pub(crate) use subscription::SessionView;

pub(crate) use interaction::{InteractionError, InteractionId, InteractionOutcome};
#[cfg(test)]
pub use lifecycle::prepare_new_session_package;
pub use lifecycle::resolve_session_prefix;
pub(crate) use list::{
    SessionListItem, SessionListSubscription, SessionListUpdate, SessionScope, SessionStatus,
};
pub(crate) use manager::SessionManager;
pub use ports::SessionCommandHandler;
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
