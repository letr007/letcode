use crate::agent::catalog::{AgentFactory, AgentTemplate};
use crate::agent::runtime::Agent;
use crate::configuration::ModelRoute;
use crate::tool::{SubagentInvocation, ToolResult, ToolSubagentControl, names};
use anyhow::{Result, anyhow, bail};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

pub trait SubagentChildFactory: Send + Sync {
    fn allowed_models(&self, agent_name: &str) -> &[ModelRoute];

    fn resolve_route(
        &self,
        parent: &Agent,
        template: &AgentTemplate,
        requested_route: Option<&ModelRoute>,
        takeover: bool,
    ) -> Result<ModelRoute>;

    fn create_child(
        &self,
        parent: &Agent,
        template: &AgentTemplate,
        route: &ModelRoute,
        max_tool_calls_override: Option<usize>,
    ) -> Result<Agent>;
}

pub trait SubagentDelegate: Send + Sync {
    fn prepare(&self, _agent: &Agent) -> Result<()> {
        Ok(())
    }

    fn has_user_message(&self) -> Result<bool> {
        Ok(false)
    }

    fn take_user_message(&self) -> Result<Option<String>> {
        Ok(None)
    }

    fn send(&self, _parent: &Agent, _session_id: &str, _message: &str) -> Result<ToolResult> {
        Ok(ToolResult::err(
            names::TOOL_AGENT_SEND,
            "agent__send is unavailable in this subagent runtime",
        ))
    }

    fn for_child(
        &self,
        _transcript: Arc<Mutex<crate::session::TranscriptRecorder>>,
    ) -> Result<Arc<dyn SubagentDelegate>> {
        bail!("recursive delegation is unavailable in this subagent runtime")
    }

    fn take_member_result(&self) -> Result<Option<crate::event_store::SubagentRunSummary>> {
        Ok(None)
    }

    fn take_completed(
        &self,
        _redactor: Option<Arc<crate::session::redact::Redactor>>,
    ) -> Result<Vec<crate::event_store::SubagentRunSummary>> {
        Ok(Vec::new())
    }

    fn run_named(
        &self,
        parent: &Agent,
        agent_name: &str,
        invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>>;

    fn control(
        &self,
        command: ToolSubagentControl,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>> {
        let name = command.name();
        Box::pin(async move {
            Ok(ToolResult::err(
                name,
                format!("{name} is unavailable in this subagent runtime"),
            ))
        })
    }
}

impl AgentFactory {
    #[cfg(test)]
    pub fn create_child(parent: &Agent, template: &AgentTemplate) -> Agent {
        Self::create_child_with_route_and_max_tool_calls(parent, template, None, false, None)
            .expect("default child route should be constructible")
    }

    pub fn create_child_with_route_and_max_tool_calls(
        parent: &Agent,
        template: &AgentTemplate,
        requested_route: Option<ModelRoute>,
        takeover: bool,
        max_tool_calls_override: Option<usize>,
    ) -> Result<Agent> {
        if let Some(factory) = &parent.subagent_child_factory {
            let route =
                factory.resolve_route(parent, template, requested_route.as_ref(), takeover)?;
            return factory.create_child(parent, template, &route, max_tool_calls_override);
        }
        if requested_route.is_some() || takeover {
            bail!("subagent model route selection is not configured");
        }

        let model = parent.model().to_string();
        let inherited_runtime_route = parent.resolved_model_route().cloned();
        let mut child = Self::create_child_with_parts(
            parent,
            template,
            model,
            parent.default_protocol(),
            parent.model_protocols().clone(),
            parent.model_catalog().clone(),
            parent.retry_config().clone(),
            inherited_runtime_route,
            parent.resolved_runtime_catalog().cloned(),
            max_tool_calls_override,
        );
        if let Some(route) = parent.primary_route().cloned() {
            child.set_primary_route(route);
        }
        Ok(child)
    }

    pub(crate) fn create_resumed_child(
        parent: &Agent,
        template: &AgentTemplate,
        route: ModelRoute,
        max_tool_calls: Option<usize>,
    ) -> Result<Agent> {
        if parent.subagent_child_factory.is_some() {
            return Self::create_child_with_route_and_max_tool_calls(
                parent,
                template,
                Some(route),
                true,
                max_tool_calls,
            );
        }
        anyhow::ensure!(
            parent.primary_route() == Some(&route),
            "recorded member route is unavailable in this runtime"
        );
        Self::create_child_with_route_and_max_tool_calls(
            parent,
            template,
            None,
            false,
            max_tool_calls,
        )
    }

    pub fn resolve_subagent_route(
        parent: &Agent,
        template: &AgentTemplate,
        requested_route: Option<&ModelRoute>,
        takeover: bool,
    ) -> Result<ModelRoute> {
        if let Some(factory) = &parent.subagent_child_factory {
            return factory.resolve_route(parent, template, requested_route, takeover);
        }
        if requested_route.is_some() || takeover {
            bail!("subagent model route selection is not configured");
        }
        parent.primary_route().cloned().ok_or_else(|| {
            anyhow!(
                "parent model route is unavailable for expert '{}'",
                template.name
            )
        })
    }
}

impl Agent {
    pub(crate) fn prepare_subagent_runtime(&self) -> Result<()> {
        if let Some(delegate) = &self.subagent_delegate {
            delegate.prepare(self)?;
        }
        Ok(())
    }

    pub(crate) fn subagent_delegate(&self) -> Option<Arc<dyn SubagentDelegate>> {
        self.subagent_delegate.clone()
    }

    pub(crate) fn take_member_message(&self) -> Result<Option<String>> {
        self.subagent_delegate
            .as_ref()
            .map(|delegate| delegate.take_user_message())
            .transpose()
            .map(Option::flatten)
    }

    pub(crate) fn take_member_result(
        &self,
    ) -> Result<Option<crate::event_store::SubagentRunSummary>> {
        self.subagent_delegate
            .as_ref()
            .map(|delegate| delegate.take_member_result())
            .transpose()
            .map(Option::flatten)
    }

    pub(crate) fn child_delegate(
        &self,
        transcript: Arc<Mutex<crate::session::TranscriptRecorder>>,
    ) -> Result<Arc<dyn SubagentDelegate>> {
        self.subagent_delegate
            .as_ref()
            .ok_or_else(|| anyhow!("recursive delegation is unavailable in this runtime"))?
            .for_child(transcript)
    }
}
