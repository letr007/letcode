use std::collections::BTreeSet;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};

use anyhow::{Result, anyhow};
use serde_json::Value;

use crate::session::permission::{
    AutoReviewResolution, PermissionApproval, PermissionMode, PermissionRequest,
};
use crate::tool::ToolPermissionClass;
use crate::tool::format::format_tool_call;
use crate::tool::names;
use crate::tool::{ExternalWorkspaceAccess, PermissionResource};

#[derive(Clone, Default)]
pub(crate) struct SessionAuthorization {
    state: Arc<Mutex<PermissionSessionState>>,
    pub(crate) reviewer: Option<Arc<dyn crate::session::permission::AutoReviewService>>,
    pub(crate) resolution_sink: Option<crate::session::permission::ResolutionSink>,
}

pub(crate) struct SessionAuthorizationRequest<'a> {
    pub call_id: &'a str,
    pub tool: &'a str,
    pub args: &'a Value,
    pub class: ToolPermissionClass,
    pub resource: Option<PermissionResource>,
    pub external: Option<&'a ExternalWorkspaceAccess>,
    pub trusted_artifacts: bool,
    pub delegated: bool,
}

pub(crate) enum SessionAuthorizationDenial {
    Policy,
    User,
    Reviewer(String),
    ReturnedToRequester(String),
}

impl SessionAuthorization {
    fn state(&self) -> Result<MutexGuard<'_, PermissionSessionState>> {
        self.state
            .lock()
            .map_err(|_| anyhow!("permission session poisoned"))
    }

    pub(crate) fn mode(&self) -> PermissionMode {
        self.state
            .lock()
            .expect("permission session poisoned")
            .mode()
    }

    pub(crate) fn mode_reader(&self) -> Arc<dyn Fn() -> PermissionMode + Send + Sync> {
        let state = Arc::clone(&self.state);
        Arc::new(move || state.lock().expect("permission session poisoned").mode())
    }

    pub(crate) fn set_mode(&self, mode: PermissionMode) {
        self.state
            .lock()
            .expect("permission session poisoned")
            .set_mode(mode);
    }

    pub(crate) fn fork(&self, template: &crate::agent::AgentTemplate) -> Self {
        let mode = template.permission_mode;
        let mut state = self
            .state
            .lock()
            .expect("permission session poisoned")
            .fork_without_grants();
        if mode != PermissionMode::Default {
            state.set_mode(mode);
        }
        Self {
            state: Arc::new(Mutex::new(state)),
            reviewer: if template.name == "reviewer" {
                None
            } else {
                self.reviewer.clone()
            },
            resolution_sink: None,
        }
    }

    pub(crate) fn prepare_reset(&self) -> Result<()> {
        drop(self.state()?);
        Ok(())
    }

    pub(crate) fn reset(&self) {
        self.state
            .lock()
            .expect("permission session poisoned")
            .clear_grants();
    }

    pub(crate) fn allows_workspace_read(&self) -> Result<bool> {
        let decision =
            self.state()?
                .decision(names::TOOL_FS_READ, &Value::Null, ToolPermissionClass::Read);
        Ok(decision == PermissionDecision::Allow)
    }

    pub(crate) fn direct_generation(
        &self,
        call: &SessionAuthorizationRequest<'_>,
    ) -> Result<Option<u64>> {
        Ok(self.state()?.direct_generation(call))
    }

    pub(crate) fn first_revoked<'a>(
        &self,
        generation: u64,
        mut calls: impl Iterator<Item = SessionAuthorizationRequest<'a>>,
    ) -> Result<Option<&'a str>> {
        let state = self.state()?;
        Ok(calls
            .find(|call| state.direct_generation(call) != Some(generation))
            .map(|call| call.tool))
    }

    pub(crate) async fn authorize_call<A>(
        &self,
        agent: &crate::agent::Agent,
        call: SessionAuthorizationRequest<'_>,
        approve: impl FnOnce(PermissionRequest) -> A,
    ) -> Result<Option<SessionAuthorizationDenial>>
    where
        A: Future<Output = Result<PermissionApproval>>,
    {
        self.authorize(
            call,
            |request| async move {
                let reviewer = self
                    .reviewer
                    .as_ref()
                    .ok_or_else(|| anyhow!("auto permission mode requires a reviewer service"))?;
                reviewer.review(agent, request, None).await
            },
            approve,
        )
        .await
    }

    async fn authorize<R, A>(
        &self,
        call: SessionAuthorizationRequest<'_>,
        review: impl FnOnce(PermissionRequest) -> R,
        approve: impl FnOnce(PermissionRequest) -> A,
    ) -> Result<Option<SessionAuthorizationDenial>>
    where
        R: Future<Output = Result<AutoReviewResolution>>,
        A: Future<Output = Result<PermissionApproval>>,
    {
        let (mode, generation, decision) = self.state()?.assess(&call);
        match decision {
            PermissionDecision::Allow => return Ok(None),
            PermissionDecision::Deny => return Ok(Some(SessionAuthorizationDenial::Policy)),
            PermissionDecision::Ask => {}
        }
        let grant_summary = call
            .resource
            .as_ref()
            .filter(|_| mode.supports_session_grants())
            .map(PermissionResource::summary);
        let request = PermissionRequest {
            call_id: Some(call.call_id.to_owned()),
            tool: call.tool.to_owned(),
            args: call.args.clone(),
            class: call.class,
            summary: format_tool_call(call.tool, call.args),
            preview: call.external.map(ExternalWorkspaceAccess::preview),
            external: call.external.cloned(),
            can_allow_always: grant_summary.is_some(),
            grant_summary,
        };
        let response = if mode == PermissionMode::Auto {
            let resolution = review(request.clone()).await?;
            let approval = resolution.outcome.approval();
            if approval.is_some()
                && let Some(sink) = &self.resolution_sink
            {
                sink(&request, &resolution)?;
            }
            match approval {
                Some(PermissionApproval::Deny) => {
                    return Ok(Some(SessionAuthorizationDenial::Reviewer(
                        resolution.reason,
                    )));
                }
                Some(response) => response,
                None => {
                    let round = self.state()?.auto_review_round(call.tool, call.args);
                    match round {
                        AutoReviewRound::Requester => {
                            return Ok(Some(SessionAuthorizationDenial::ReturnedToRequester(
                                resolution.reason,
                            )));
                        }
                        AutoReviewRound::User => approve(request).await?,
                    }
                }
            }
        } else {
            approve(request).await?
        };
        if response == PermissionApproval::AllowAlways
            && let Some(resource) = call.resource
        {
            self.state()?.grant_if_current_session(generation, resource);
        }
        Ok((response == PermissionApproval::Deny).then_some(SessionAuthorizationDenial::User))
    }

    #[cfg(test)]
    pub(crate) fn grant(&self, resource: PermissionResource) {
        self.state().unwrap().grant(resource);
    }

    #[cfg(test)]
    pub(crate) fn allows_grant(&self, resource: &PermissionResource) -> bool {
        self.state().unwrap().allows_grant(resource)
    }
}

impl PermissionMode {
    fn supports_session_grants(self) -> bool {
        matches!(self, Self::Default)
    }
}

impl PermissionResource {
    fn matches(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Exact { tool: a, value: av }, Self::Exact { tool: b, value: bv }) => {
                a == b && av == bv
            }
            (Self::ExactPath { tool: a, path: ap }, Self::ExactPath { tool: b, path: bp }) => {
                a == b && ap == bp
            }
            (Self::Directory { tool: a, path: ap }, Self::Directory { tool: b, path: bp }) => {
                a == b && bp.starts_with(ap)
            }
            (Self::Directory { tool: a, path: ap }, Self::ExactPath { tool: b, path: bp }) => {
                a == b && bp.starts_with(ap)
            }
            (
                Self::PatchTargets { tool: a, paths: ap },
                Self::PatchTargets { tool: b, paths: bp },
            ) => a == b && ap == bp,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermissionDecision {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Default)]
struct PermissionGrantSet {
    grants: Vec<PermissionResource>,
}

impl PermissionGrantSet {
    fn allows(&self, resource: &PermissionResource) -> bool {
        self.grants.iter().any(|grant| grant.matches(resource))
    }
    fn insert(&mut self, resource: PermissionResource) {
        if !self.grants.contains(&resource) {
            self.grants.push(resource);
        }
    }
    fn clear(&mut self) {
        self.grants.clear();
    }
}

/// Which round of the auto-review ladder a call lands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AutoReviewRound {
    /// The requester's round: the call goes back to it for an explanation.
    Requester,
    /// The user's round: the requester has explained the call and it is still
    /// unsettled, so only the user can settle it.
    User,
}

#[derive(Debug, Clone, Default)]
struct PermissionSessionState {
    policy: PermissionPolicy,
    grants: PermissionGrantSet,
    /// Call signatures an auto-reviewer has already handed back to the requester.
    auto_review_returns: BTreeSet<(String, String)>,
    generation: u64,
}

impl PermissionSessionState {
    fn assess(
        &self,
        call: &SessionAuthorizationRequest<'_>,
    ) -> (PermissionMode, u64, PermissionDecision) {
        let outside =
            call.external.is_some_and(|access| !access.paths.is_empty()) && !call.trusted_artifacts;
        let (mode, generation, decision, grant_allowed) = self.approval_snapshot(
            call.resource.as_ref(),
            call.tool,
            call.args,
            call.class,
            outside,
            is_internal_tool(call.tool),
        );
        let decision = match decision {
            PermissionDecision::Ask if call.delegated || grant_allowed => PermissionDecision::Allow,
            other => other,
        };
        (mode, generation, decision)
    }

    fn direct_generation(&self, call: &SessionAuthorizationRequest<'_>) -> Option<u64> {
        let (_, generation, decision) = self.assess(call);
        (decision == PermissionDecision::Allow).then_some(generation)
    }

    fn mode(&self) -> PermissionMode {
        self.policy.mode()
    }
    fn set_mode(&mut self, mode: PermissionMode) {
        if self.policy.mode() != mode {
            self.policy.set_mode(mode);
            self.grants.clear();
            self.auto_review_returns.clear();
            self.generation = self.generation.wrapping_add(1);
        }
    }
    fn decision(&self, tool: &str, args: &Value, class: ToolPermissionClass) -> PermissionDecision {
        self.policy.check_class(tool, args, class)
    }
    fn allows_grant(&self, resource: &PermissionResource) -> bool {
        self.grants.allows(resource)
    }
    fn grant(&mut self, resource: PermissionResource) {
        self.grants.insert(resource);
    }
    fn approval_snapshot(
        &self,
        resource: Option<&PermissionResource>,
        tool: &str,
        args: &Value,
        class: ToolPermissionClass,
        external_workspace_access: bool,
        internal_tool: bool,
    ) -> (PermissionMode, u64, PermissionDecision, bool) {
        let base_decision = self.decision(tool, args, class);
        let decision = if base_decision == PermissionDecision::Deny {
            PermissionDecision::Deny
        } else if internal_tool {
            PermissionDecision::Allow
        } else if matches!(self.mode(), PermissionMode::Default | PermissionMode::Auto)
            && base_decision == PermissionDecision::Allow
            && external_workspace_access
        {
            PermissionDecision::Ask
        } else {
            base_decision
        };
        let grant_allowed = self.mode().supports_session_grants()
            && decision == PermissionDecision::Ask
            && resource.is_some_and(|resource| self.allows_grant(resource));
        (self.mode(), self.generation, decision, grant_allowed)
    }
    /// Inserts an approval grant only when it still belongs to the permission
    /// generation and mode that produced the request.
    fn grant_if_current_session(&mut self, generation: u64, resource: PermissionResource) -> bool {
        if self.mode().supports_session_grants() && self.generation == generation {
            self.grant(resource);
            true
        } else {
            false
        }
    }

    #[cfg(test)]
    fn grant_if_current_default(&mut self, generation: u64, resource: PermissionResource) -> bool {
        self.grant_if_current_session(generation, resource)
    }
    fn clear_grants(&mut self) {
        self.grants.clear();
        self.auto_review_returns.clear();
        self.generation = self.generation.wrapping_add(1);
    }

    /// Accounts for one auto-reviewer `ask_user` on this call and reports the
    /// ladder round it lands on.
    ///
    /// A call signature gets one round of explanation per session: the first ask
    /// returns the call to the requester, whose narration the next review reads;
    /// an ask on the second round goes to the user. Different arguments are a
    /// different signature, and the counters reset with the mode.
    fn auto_review_round(&mut self, tool: &str, args: &Value) -> AutoReviewRound {
        let signature = (tool.to_string(), args.to_string());
        if self.auto_review_returns.insert(signature) {
            AutoReviewRound::Requester
        } else {
            AutoReviewRound::User
        }
    }

    fn fork_without_grants(&self) -> Self {
        Self {
            policy: self.policy.clone(),
            grants: PermissionGrantSet::default(),
            auto_review_returns: BTreeSet::default(),
            generation: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
struct PermissionPolicy {
    mode: PermissionMode,
}

impl PermissionPolicy {
    fn mode(&self) -> PermissionMode {
        self.mode
    }

    fn set_mode(&mut self, mode: PermissionMode) {
        self.mode = mode;
    }

    #[cfg(test)]
    fn check(&self, tool: &str, args: &Value) -> PermissionDecision {
        let class = crate::tool::classify_tool(tool);
        self.check_class(tool, args, class)
    }

    fn check_class(
        &self,
        tool: &str,
        _args: &Value,
        class: ToolPermissionClass,
    ) -> PermissionDecision {
        match self.mode {
            PermissionMode::Safe => PermissionDecision::Ask,
            PermissionMode::Default | PermissionMode::Auto if tool == names::TOOL_WEB_FETCH => {
                PermissionDecision::Ask
            }
            PermissionMode::Default | PermissionMode::Auto => match class {
                ToolPermissionClass::Read | ToolPermissionClass::Preview => {
                    PermissionDecision::Allow
                }
                ToolPermissionClass::Write
                | ToolPermissionClass::Command
                | ToolPermissionClass::Unknown => PermissionDecision::Ask,
            },
            PermissionMode::Yolo => PermissionDecision::Allow,
        }
    }
}

fn is_internal_tool(tool: &str) -> bool {
    matches!(
        tool,
        names::TOOL_UTIL_ECHO
            | names::TOOL_QUESTION
            | names::TOOL_SKILL
            | names::TOOL_SKILL_RESOURCE_LIST
            | names::TOOL_SKILL_RESOURCE_READ
            | names::TOOL_MEMORY_READ
            | names::TOOL_CLOCK_CURR_TIME
            | names::TOOL_WORKFLOW_SLEEP
            | names::TOOL_WORKFLOW_TODOS
            | names::TOOL_AGENT_JOBS
            | names::TOOL_AGENT_STATUS
            | names::TOOL_AGENT_WAIT
            | names::TOOL_AGENT_CANCEL
            | names::TOOL_AGENT_SEND
            | names::TOOL_PEER_DISCOVER
            | names::TOOL_PEER_SEND
    )
}

#[cfg(test)]
#[path = "../../tests/internal/session/authorization/authorization_tests.rs"]
mod tests;
