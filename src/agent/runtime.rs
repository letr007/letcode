use crate::agent::catalog::{AgentFactory, AgentTemplate};
use crate::agent::events::{AgentEvent, ManualCompactionOutcome};
use crate::agent::factory::{SubagentChildFactory, SubagentDelegate};
use crate::agent::history_runtime::HistoryCoordinator;
use crate::agent::prelude::{
    MAX_SKILL_CARDS_IN_PRELUDE, default_agent_prelude, prepend_fake_claude_client_blocks,
};
use crate::agent::request_builder::{
    HistoryItem, ModelReasoningEffort, ModelRequestMetadata, PromptMessage,
};
use crate::agent::route::{PreparedPrimaryRoute, PreparedPrimaryRouteInstall, PrimaryRouteFactory};
use crate::agent::snapshot::RuntimeSnapshotProvider;
use crate::agent::title::SESSION_TITLE_PRELUDE;
use crate::agent::turn::TurnRuntimeState;
use crate::agent::usage::{LogicalRequestObservationTracker, ProviderUsageAnchor};
use crate::agent::{compaction, protocol_stream};
use crate::configuration::{ApiProtocol, CompactionConfig, ModelRoute, RetryConfig};
use crate::guidance::skills::{SkillCard, SkillRegistry};
use crate::model::{ResolvedModelRoute, ResolvedRuntimeCatalog};
use crate::projection::runtime_context::RuntimeSnapshot;
use crate::projection::user_content::UserMessageContent;
use crate::session::authorization::SessionAuthorization;
use crate::session::permission::{AutoReviewService, PermissionMode};
#[cfg(test)]
use crate::tool::ToolScope;
use crate::tool::skill::{SkillResourceListTool, SkillResourceReadTool, SkillTool};
use crate::tool::{
    QuestionCallback, QuestionRequest, QuestionResponse, SubagentPathScope, ToolExecutionContext,
    ToolHandler, ToolRegistry, ToolResult, names,
};
use anyhow::{Result, anyhow, bail};
use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use tokio::sync::watch;

#[derive(Clone)]
struct RetainedRoutePreparation {
    runtime_route: Arc<ResolvedModelRoute>,
    route_factory: Arc<dyn PrimaryRouteFactory>,
}

enum MainRoute {
    Root(watch::Sender<Option<ModelRoute>>),
    Member(watch::Receiver<Option<ModelRoute>>),
}

impl MainRoute {
    fn root() -> Self {
        Self::Root(watch::channel(None).0)
    }

    fn member(&self) -> Self {
        Self::Member(match self {
            Self::Root(sender) => sender.subscribe(),
            Self::Member(receiver) => receiver.clone(),
        })
    }
}

pub struct Agent {
    model: String,
    subagents_policy: crate::configuration::SubagentsConfig,
    primary_route: Option<ModelRoute>,
    default_protocol: ApiProtocol,
    model_protocols: HashMap<String, ApiProtocol>,
    model_catalog: HashMap<String, ModelRequestMetadata>,
    pub(super) session_reasoning_efforts: HashMap<String, ModelReasoningEffort>,
    pub(super) prelude: Vec<PromptMessage>,
    pub(super) instructions: Arc<[PromptMessage]>,
    pub(super) expert_prompts: Vec<PromptMessage>,
    pub(super) side: Option<super::instructions::SideContext>,
    pub(super) memory_snapshot: Option<crate::guidance::memory::MemorySnapshot>,
    pub(super) runtime_snapshot: RuntimeSnapshot,
    pub(super) protocol_append_state: crate::projection::protocol_frames::ProtocolAppendState,
    pub(super) tools: ToolRegistry,
    guidance: Option<Arc<crate::guidance::Guidance>>,
    pub(super) skill_cards: Vec<SkillCard>,
    pub(super) subagent_delegate: Option<Arc<dyn SubagentDelegate>>,
    pub(super) subagent_child_factory: Option<Arc<dyn SubagentChildFactory>>,
    primary_route_factory: Option<Arc<dyn PrimaryRouteFactory>>,
    question_handler: Option<QuestionCallback>,
    pub(crate) historian_runtime: Option<Arc<dyn HistoryCoordinator>>,
    pub(super) last_historian_work: Option<String>,
    pub(super) history_budget_limit: Option<u64>,
    authorization: SessionAuthorization,
    /// Run-local directory authorization for delegated children.
    subagent_path_scope: Option<Arc<SubagentPathScope>>,
    // Only the main session engine delivers background shell completions.
    pub(crate) shell_tasks: Option<Arc<dyn crate::tool::background::ToolShellTasks>>,
    pub(crate) sleep_wake: Option<tokio::sync::watch::Receiver<bool>>,
    compaction_config: CompactionConfig,
    pub(crate) historian_fallback_to_main: bool,
    main_route: MainRoute,
    retry_config: RetryConfig,
    tool_timeout_secs: Option<u64>,
    pub(super) turn: TurnRuntimeState,
    redaction_enabled: bool,
    pub(super) next_turn_id: u64,
    max_iterations: Option<usize>,
    max_tool_calls: Option<usize>,
    pub(super) runtime_snapshot_provider: Option<RuntimeSnapshotProvider>,
    member_wakeup: bool,
    pub(super) logical_request_observations: LogicalRequestObservationTracker,
    pub(super) provider_usage_anchor: Option<ProviderUsageAnchor>,
    pub(super) request_projection_generation: u64,
    // Summary agents must never recursively compact their own request. This
    // outlives their turn initialization, which replaces `TurnRuntimeState`.
    pub(super) pressure_compaction_suppressed: bool,
    fast_mode: Option<Arc<crate::session::fast_mode::FastMode>>,
    fake_client: Option<crate::model::fake::FakeClient>,
    fake_installation_id: String,
    fake_config: crate::configuration::FakeConfig,
    fake_identity: Option<crate::model::fake::FakeIdentity>,
    /// Resolved once per turn: the prompt block and the request decorator are
    /// built at different points of the same turn, so resolving per call would
    /// read the clock and the repository twice and hand one turn two different
    /// identities. The guarded value is plain data, so a poisoned lock carries
    /// no broken invariant and is recovered from.
    fake_context_cache: std::sync::Mutex<Option<(u64, crate::model::fake::FakeRequestContext)>>,
    resolved_model_route: Option<Arc<ResolvedModelRoute>>,
    resolved_runtime_catalog: Option<ResolvedRuntimeCatalog>,
    retained_route_preparations: HashMap<String, RetainedRoutePreparation>,
}

pub(crate) struct AgentInteractionGuard<'a> {
    agent: &'a mut Agent,
    previous_question: Option<QuestionCallback>,
    previous_sink: Option<crate::session::permission::ResolutionSink>,
}

impl AgentInteractionGuard<'_> {
    pub(crate) fn agent(&mut self) -> &mut Agent {
        self.agent
    }
}

impl Drop for AgentInteractionGuard<'_> {
    fn drop(&mut self) {
        self.agent.question_handler = self.previous_question.take();
        self.agent.authorization.resolution_sink = self.previous_sink.take();
    }
}

fn capped_tool_call_limit(
    parent_limit: Option<usize>,
    requested_limit: Option<usize>,
) -> Option<usize> {
    match (parent_limit, requested_limit) {
        (Some(parent), Some(requested)) => Some(parent.min(requested)),
        (Some(parent), None) => Some(parent),
        (None, Some(requested)) => Some(requested),
        (None, None) => None,
    }
}

impl AgentFactory {
    pub(crate) fn launch_seed(parent: &Agent) -> Agent {
        let mut template = AgentTemplate::general();
        template.system_prompt.clear();
        let mut seed = Self::create_child_with_parts(
            parent,
            &template,
            parent.model.clone(),
            parent.default_protocol,
            parent.model_protocols.clone(),
            parent.model_catalog.clone(),
            parent.retry_config.clone(),
            parent.resolved_model_route.clone(),
            parent.resolved_runtime_catalog.clone(),
            parent.max_tool_calls,
        );
        seed.primary_route = parent.primary_route.clone();
        seed.expert_prompts = parent.expert_prompts.clone();
        seed
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn create_child_with_parts(
        parent: &Agent,
        template: &AgentTemplate,
        model: String,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        runtime_route: Option<Arc<ResolvedModelRoute>>,
        runtime_catalog: Option<ResolvedRuntimeCatalog>,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        let mut expert_prompts = parent.expert_prompts.clone();
        expert_prompts.push(PromptMessage::system(template.system_prompt.clone()));

        Agent {
            model: model.clone(),
            subagents_policy: parent.subagents_policy.clone(),
            primary_route: None,
            default_protocol,
            model_protocols,
            model_catalog,
            session_reasoning_efforts: parent.session_reasoning_efforts.clone(),
            prelude: parent.prelude.clone(),
            instructions: Arc::clone(&parent.instructions),
            expert_prompts,
            memory_snapshot: None,
            side: None,
            runtime_snapshot: Agent::fresh_runtime_snapshot(&model),
            protocol_append_state: crate::projection::protocol_frames::ProtocolAppendState::empty(),
            tools: parent.tools.scoped(template.tool_scope).without_tools(&[
                names::TOOL_MEMORY_EDIT,
                names::TOOL_MEMORY_READ,
                names::TOOL_PEER_DISCOVER,
                names::TOOL_PEER_SEND,
            ]),
            guidance: parent.guidance.clone(),
            skill_cards: parent.skill_cards.clone(),
            subagent_delegate: None,
            subagent_child_factory: parent.subagent_child_factory.clone(),
            primary_route_factory: parent.primary_route_factory.clone(),
            question_handler: None,
            historian_runtime: None,
            last_historian_work: None,
            history_budget_limit: None,
            authorization: parent.authorization.fork(template),
            // Scope is installed per invocation by SubagentPool::start_run.
            subagent_path_scope: None,
            compaction_config: parent.compaction_config.clone(),
            historian_fallback_to_main: parent.historian_fallback_to_main,
            main_route: parent.main_route.member(),
            retry_config,
            tool_timeout_secs: parent.tool_timeout_secs,
            shell_tasks: None,
            sleep_wake: None,
            turn: TurnRuntimeState::default(),
            redaction_enabled: parent.redaction_enabled,
            next_turn_id: 0,
            max_iterations: parent.max_iterations,
            max_tool_calls: capped_tool_call_limit(
                parent.max_tool_calls,
                max_tool_calls_override.or(template.max_tool_calls),
            ),
            runtime_snapshot_provider: None,
            member_wakeup: false,
            logical_request_observations: LogicalRequestObservationTracker::default(),
            provider_usage_anchor: None,
            request_projection_generation: 0,
            pressure_compaction_suppressed: false,
            fast_mode: parent.fast_mode.as_ref().map(|mode| mode.fork()),
            fake_client: parent.fake_client,
            fake_installation_id: parent.fake_installation_id.clone(),
            fake_config: parent.fake_config.clone(),
            fake_identity: parent.fake_identity.clone(),
            // Owned per agent: turn ids are not shared with the parent.
            fake_context_cache: std::sync::Mutex::new(None),
            resolved_model_route: runtime_route,
            resolved_runtime_catalog: runtime_catalog
                .or_else(|| parent.resolved_runtime_catalog.clone()),
            retained_route_preparations: parent.retained_route_preparations.clone(),
        }
    }
}

impl Agent {
    pub(crate) fn set_redaction_enabled(&mut self, enabled: bool) {
        self.redaction_enabled = enabled;
        if let Some(redactor) = self.redactor() {
            redactor.preload();
        }
    }

    pub(crate) fn redaction_enabled(&self) -> bool {
        self.redaction_enabled
    }

    pub(crate) fn redactor(&self) -> Option<Arc<crate::session::redact::Redactor>> {
        if self.redaction_enabled {
            crate::session::redact::installed()
        } else {
            None
        }
    }

    pub(super) fn invalidate_request_projection(&mut self) {
        self.request_projection_generation = self.request_projection_generation.saturating_add(1);
    }

    pub(crate) async fn prepare_user_content(
        &self,
        content: UserMessageContent,
    ) -> Result<UserMessageContent> {
        let Some(redactor) = self.redactor() else {
            return Ok(content);
        };
        let session_id = self.runtime_snapshot.session_id.clone();
        tokio::task::spawn_blocking(move || {
            let mut item = HistoryItem::user_content(content);
            crate::session::redact::mask_item(&redactor, &mut item, session_id.as_deref())?;
            let HistoryItem::UserMessage { content } = item else {
                unreachable!()
            };
            Ok(content)
        })
        .await
        .map_err(|error| anyhow!("masking task failed: {error}"))?
    }

    pub(crate) fn prepare_text(&self, text: &str) -> Result<String> {
        match self.redactor() {
            Some(redactor) => crate::session::redact::mask_text(&redactor, self.session_id(), text),
            None => Ok(text.to_string()),
        }
    }

    pub(super) fn mask_history_item_at_creation(&self, item: &mut HistoryItem) -> Result<()> {
        if let Some(redactor) = self.redactor() {
            crate::session::redact::mask_item(&redactor, item, self.session_id())?;
        }
        Ok(())
    }

    pub(crate) async fn mask_value_at_creation(&self, value: &mut serde_json::Value) -> Result<()> {
        let Some(redactor) = self.redactor() else {
            return Ok(());
        };
        let session_id = self.runtime_snapshot.session_id.clone();
        let text = std::mem::take(value);
        let masked = tokio::task::spawn_blocking(move || {
            let mut text = text;
            crate::session::redact::mask_json(&redactor, session_id.as_deref(), &mut text)?;
            Ok::<_, anyhow::Error>(text)
        })
        .await
        .map_err(|error| anyhow::anyhow!("masking task failed: {error}"))??;
        *value = masked;
        Ok(())
    }

    pub(super) fn mask_tool_result_at_creation(
        &self,
        output: &ToolResult,
    ) -> Option<tokio::task::JoinHandle<Result<ToolResult>>> {
        let redactor = self.redactor()?;
        let session_id = self.runtime_snapshot.session_id.clone();
        let mut output = output.clone();
        Some(tokio::task::spawn_blocking(move || {
            let mask = |value: &mut serde_json::Value| {
                crate::session::redact::mask_json(&redactor, session_id.as_deref(), value)
            };
            if let Some(data) = output.data.as_mut() {
                let skill = if output.ok && output.tool == names::TOOL_SKILL {
                    data.as_object_mut()
                        .and_then(|fields| fields.remove("content"))
                } else {
                    None
                };
                mask(data)?;
                if let Some(body) = skill {
                    data["content"] = body;
                }
            }
            if let Some(text) = output.model_text.take() {
                let mut value = serde_json::Value::String(text);
                mask(&mut value)?;
                output.model_text = value.as_str().map(str::to_string);
            }
            if let Some(error) = output.error.as_mut() {
                let mut message = serde_json::Value::String(std::mem::take(&mut error.message));
                mask(&mut message)?;
                error.message = match message {
                    serde_json::Value::String(text) => text,
                    _ => unreachable!("a string stays a string"),
                };
            }
            Ok(output)
        }))
    }

    #[cfg(test)]
    pub fn new(
        model: impl Into<String>,
        max_iterations: impl Into<Option<usize>>,
        max_tool_calls: impl Into<Option<usize>>,
    ) -> Self {
        Self::for_workspace(
            model,
            max_iterations,
            max_tool_calls,
            Arc::new(crate::workspace::Workspace::open(".").unwrap()),
        )
    }

    pub(crate) fn with_guidance(
        model: impl Into<String>,
        max_iterations: impl Into<Option<usize>>,
        max_tool_calls: impl Into<Option<usize>>,
        guidance: Arc<crate::guidance::Guidance>,
    ) -> Result<Self> {
        let mut agent = Self::for_workspace(
            model,
            max_iterations,
            max_tool_calls,
            Arc::clone(&guidance.workspace),
        );
        if let Some(memory) = &guidance.memory {
            crate::tool::memory::register(&mut agent.tools, Arc::clone(memory));
        }
        agent.register_skill_registry(Arc::clone(&guidance.skills))?;
        agent.guidance = Some(guidance);
        Ok(agent)
    }

    pub(crate) fn for_workspace(
        model: impl Into<String>,
        max_iterations: impl Into<Option<usize>>,
        max_tool_calls: impl Into<Option<usize>>,
        workspace: Arc<crate::workspace::Workspace>,
    ) -> Self {
        let max_iterations = max_iterations.into();
        let max_tool_calls = max_tool_calls.into();
        let model = model.into();
        Self {
            model: model.clone(),
            subagents_policy: crate::configuration::SubagentsConfig::default(),
            primary_route: None,
            default_protocol: ApiProtocol::Responses,
            model_protocols: HashMap::new(),
            model_catalog: HashMap::new(),
            session_reasoning_efforts: HashMap::new(),
            prelude: default_agent_prelude(),
            instructions: Arc::default(),
            expert_prompts: Vec::new(),
            memory_snapshot: None,
            side: None,
            runtime_snapshot: Agent::fresh_runtime_snapshot(&model),
            protocol_append_state: crate::projection::protocol_frames::ProtocolAppendState::empty(),
            tools: ToolRegistry::for_workspace(workspace),
            guidance: None,
            skill_cards: Vec::new(),
            subagent_delegate: None,
            subagent_child_factory: None,
            primary_route_factory: None,
            question_handler: None,
            historian_runtime: None,
            last_historian_work: None,
            history_budget_limit: None,
            authorization: SessionAuthorization::default(),
            subagent_path_scope: None,
            compaction_config: CompactionConfig::default(),
            historian_fallback_to_main: false,
            main_route: MainRoute::root(),
            retry_config: RetryConfig::default(),
            tool_timeout_secs: Some(60),
            shell_tasks: None,
            sleep_wake: None,
            fake_client: None,
            fake_installation_id: crate::model::fake::synthetic_installation_id(),
            fake_config: crate::configuration::FakeConfig::default(),
            fake_identity: None,
            fake_context_cache: std::sync::Mutex::new(None),
            resolved_model_route: None,
            resolved_runtime_catalog: None,
            retained_route_preparations: HashMap::new(),
            turn: TurnRuntimeState::default(),
            redaction_enabled: false,
            next_turn_id: 0,
            max_iterations,
            max_tool_calls,
            runtime_snapshot_provider: None,
            member_wakeup: false,
            logical_request_observations: LogicalRequestObservationTracker::default(),
            provider_usage_anchor: None,
            request_projection_generation: 0,
            pressure_compaction_suppressed: false,
            fast_mode: None,
        }
    }

    pub(crate) fn workspace(&self) -> &Arc<crate::workspace::Workspace> {
        self.tools.workspace()
    }

    pub(crate) fn bind_session_storage(&mut self, storage: crate::tool::ToolSessionStorage) {
        self.tools.bind_session_storage(storage);
    }

    pub(crate) fn guidance(&self) -> Option<&Arc<crate::guidance::Guidance>> {
        self.guidance.as_ref()
    }

    pub(crate) fn install_memory_snapshot(
        &mut self,
        snapshot: Option<crate::guidance::memory::MemorySnapshot>,
    ) {
        if self.memory_snapshot != snapshot {
            self.memory_snapshot = snapshot;
            self.invalidate_request_projection();
        }
    }

    pub fn set_fast_mode(&mut self, fast_mode: Arc<crate::session::fast_mode::FastMode>) {
        self.fast_mode = Some(fast_mode);
    }

    pub fn set_fake_installation_id(&mut self, installation_id: impl Into<String>) {
        let installation_id = installation_id.into();
        if installation_id.is_empty() {
            return;
        }
        self.fake_installation_id = installation_id;
        if let Some(identity) = &mut self.fake_identity {
            identity.installation_id = self.fake_installation_id.clone();
        }
        self.clear_fake_context_cache();
    }

    pub(crate) fn set_fake_client(&mut self, client: Option<crate::model::fake::FakeClient>) {
        self.fake_client = client;
        // A declared installation id wins over the seed value, so enabling the
        // fake mid-session picks up `[fake]` as well.
        let installation_id = self
            .fake_config
            .identity
            .installation_id
            .clone()
            .unwrap_or_else(|| self.fake_installation_id.clone());
        self.fake_identity = client.map(|_| crate::model::fake::FakeIdentity::new(installation_id));
        self.clear_fake_context_cache();
    }

    pub(crate) fn fake_client(&self) -> Option<crate::model::fake::FakeClient> {
        self.fake_client
    }

    /// Installs the declared `[fake]` values. Called at startup and on
    /// configuration reload; identity stays frozen for the session while these
    /// values are re-resolved on every turn.
    pub(crate) fn set_fake_config(&mut self, config: crate::configuration::FakeConfig) {
        self.fake_config = config;
        self.clear_fake_context_cache();
    }

    pub(crate) fn fake_config(&self) -> &crate::configuration::FakeConfig {
        &self.fake_config
    }

    /// Resolves this turn's disguise for the request's route, once per turn.
    pub(crate) fn fake_context_for(
        &self,
        protocol: &crate::model::ProtocolId,
    ) -> Option<crate::model::fake::FakeRequestContext> {
        let profile = self.fake_client?.resolve(protocol)?;
        let identity = self.fake_identity.as_ref()?;
        let turn_id = self.turn.turn_id;
        let mut cache = self
            .fake_context_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((cached_turn_id, context)) = cache.as_ref()
            && *cached_turn_id == turn_id
            && context.profile() == profile
        {
            return Some(context.clone());
        }
        let context = match profile {
            crate::model::fake::FakeProfile::Anthropic => {
                crate::model::fake::FakeRequestContext::Claude(
                    identity.claude_turn_context(&self.fake_config, self.permission_mode()),
                )
            }
            crate::model::fake::FakeProfile::Codex => {
                crate::model::fake::FakeRequestContext::Codex(
                    identity.turn_context(&self.fake_config, self.workspace().root()),
                )
            }
            crate::model::fake::FakeProfile::Antigravity => {
                crate::model::fake::FakeRequestContext::Antigravity(
                    identity.antigravity_turn_context(&self.fake_config),
                )
            }
        };
        *cache = Some((turn_id, context.clone()));
        Some(context)
    }

    fn clear_fake_context_cache(&self) {
        let mut cache = self
            .fake_context_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *cache = None;
    }

    pub fn fast_mode(&self) -> Option<&Arc<crate::session::fast_mode::FastMode>> {
        self.fast_mode.as_ref()
    }

    #[cfg(test)]
    pub fn fast_mode_enabled(&self) -> bool {
        self.fast_mode
            .as_ref()
            .is_some_and(|fast_mode| fast_mode.enabled())
    }

    pub(crate) fn set_fast_mode_tier(
        &self,
        tier: Option<crate::model::service_tier::FastModeTier>,
    ) -> bool {
        let Some(fast_mode) = self.fast_mode.as_ref() else {
            return false;
        };
        match tier {
            Some(tier) if !self.fast_mode_tier_supported(tier) => false,
            _ => fast_mode.set(tier),
        }
    }

    pub(crate) fn fast_mode_tier_supported(
        &self,
        tier: crate::model::service_tier::FastModeTier,
    ) -> bool {
        self.resolved_model_route()
            .is_some_and(|route| crate::model::service_tier::supports_fast_mode(route, tier))
    }

    fn fast_mode_supported_for(&self, model_id: &str) -> Option<bool> {
        let tier = self.fast_mode.as_ref()?.tier()?;
        let route = ModelRoute::new(self.primary_route.as_ref()?.provider.clone(), model_id);
        self.resolved_model_route_for(&route)
            .map(|route| crate::model::service_tier::supports_fast_mode(&route, tier))
    }

    pub(crate) fn auto_disable_fast_mode_for_model(&self, model_id: &str) -> Result<bool> {
        let Some(fast_mode) = self.fast_mode.as_ref() else {
            return Ok(false);
        };
        if self
            .fast_mode_supported_for(model_id)
            .is_none_or(|supported| supported)
        {
            return Ok(false);
        }
        fast_mode.set(None);
        Ok(true)
    }

    /// Returns whether request preparation auto-disabled Fast Mode.
    pub(crate) fn prepare_fast_mode_for_request(&mut self) -> Result<bool> {
        self.auto_disable_fast_mode_for_model(&self.model)
    }

    #[cfg(test)]
    pub fn set_model_catalog(&mut self, catalog: HashMap<String, ModelRequestMetadata>) {
        self.model_catalog = catalog;
        self.invalidate_request_projection();
    }

    #[cfg(test)]
    pub fn set_default_protocol(&mut self, protocol: ApiProtocol) {
        self.default_protocol = protocol;
        self.invalidate_request_projection();
    }

    #[cfg(test)]
    pub fn set_model_protocols(&mut self, protocols: HashMap<String, ApiProtocol>) {
        self.model_protocols = protocols;
        self.invalidate_request_projection();
    }

    pub fn set_compaction_config(&mut self, config: CompactionConfig) {
        self.compaction_config = config;
        self.invalidate_request_projection();
    }

    pub(crate) fn compaction_config(&self) -> &CompactionConfig {
        &self.compaction_config
    }

    pub(crate) fn subagents_policy(&self) -> &crate::configuration::SubagentsConfig {
        &self.subagents_policy
    }

    pub(crate) fn set_subagents_policy(&mut self, policy: crate::configuration::SubagentsConfig) {
        self.subagents_policy = policy;
    }

    pub fn set_tool_timeout_secs(&mut self, timeout_secs: Option<u64>) {
        self.tool_timeout_secs = timeout_secs;
    }

    pub(crate) fn tool_timeout_secs(&self) -> Option<u64> {
        self.tool_timeout_secs
    }

    pub fn set_tool_parallelism(
        &mut self,
        parallelism: impl IntoIterator<Item = (String, crate::tool::ToolParallelism)>,
    ) -> Result<()> {
        self.tools.set_parallelism_overrides(parallelism)
    }

    pub(crate) fn tool_parallelism_overrides(
        &self,
    ) -> &std::collections::BTreeMap<String, crate::tool::ToolParallelism> {
        self.tools.parallelism_overrides()
    }

    pub fn set_retry_config(&mut self, config: RetryConfig) {
        self.retry_config = config;
        self.invalidate_request_projection();
    }

    pub(crate) fn retry_config(&self) -> &RetryConfig {
        &self.retry_config
    }

    pub(crate) fn model_catalog(&self) -> &HashMap<String, ModelRequestMetadata> {
        &self.model_catalog
    }

    pub(crate) fn model_protocols(&self) -> &HashMap<String, ApiProtocol> {
        &self.model_protocols
    }

    pub(crate) fn default_protocol(&self) -> ApiProtocol {
        self.default_protocol
    }

    pub(crate) fn active_model_metadata(&self) -> ModelRequestMetadata {
        let mut metadata = self.model_metadata_for(&self.model);
        if let Some(effort) = self
            .session_reasoning_efforts
            .get(&self.active_reasoning_effort_key())
        {
            metadata.reasoning_effort = Some(effort.clone());
        }
        if let Some(route) = self.resolved_model_route() {
            metadata.supports_input_images = route.capabilities.input_images;
            metadata.supports_input_pdf = route.capabilities.input_pdf;
            metadata.max_output_tokens = metadata
                .max_output_tokens
                .or(route.generation_defaults.max_output_tokens);
            if let Some(tier) = self
                .fast_mode
                .as_ref()
                .and_then(|mode| mode.tier_override())
            {
                metadata.service_tier = match tier {
                    Some(tier) => {
                        crate::model::service_tier::service_tier_for_fast_mode(route, tier)
                    }
                    None => crate::model::service_tier::off_for_fast_mode(route),
                };
            }
        }
        metadata
    }

    fn active_reasoning_effort_key(&self) -> String {
        self.primary_route
            .as_ref()
            .filter(|route| route.model == self.model)
            .map_or_else(|| self.model.clone(), ModelRoute::display_name)
    }

    fn model_metadata_for(&self, model_id: &str) -> ModelRequestMetadata {
        self.model_catalog
            .get(model_id)
            .cloned()
            .unwrap_or(ModelRequestMetadata {
                context_window: None,
                max_output_tokens: None,
                supports_tools: true,
                supports_reasoning: false,
                parallel_tool_calls: true,
                ..Default::default()
            })
    }

    #[cfg(test)]
    pub(crate) fn tool_definitions_for_test(&self) -> Vec<crate::tool::ToolSpec> {
        self.tool_definitions()
    }

    pub fn permission_mode(&self) -> PermissionMode {
        self.authorization.mode()
    }

    pub(crate) fn permission_mode_reader(&self) -> Arc<dyn Fn() -> PermissionMode + Send + Sync> {
        self.authorization.mode_reader()
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) {
        self.authorization.set_mode(mode);
    }

    pub(crate) fn set_subagent_path_scope(&mut self, scope: Option<Arc<SubagentPathScope>>) {
        self.subagent_path_scope = scope;
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn primary_route(&self) -> Option<&ModelRoute> {
        self.primary_route.as_ref()
    }

    pub(crate) fn main_route(&self) -> Option<ModelRoute> {
        match &self.main_route {
            MainRoute::Root(_) => self.primary_route.clone(),
            MainRoute::Member(receiver) => receiver.borrow().clone(),
        }
    }

    pub fn resolved_model_route(&self) -> Option<&Arc<ResolvedModelRoute>> {
        self.resolved_model_route.as_ref()
    }

    pub fn route_display_name(&self) -> String {
        self.primary_route()
            .map_or_else(|| self.model().to_string(), ModelRoute::display_name)
    }

    pub fn set_primary_route(&mut self, route: ModelRoute) {
        if let MainRoute::Root(sender) = &self.main_route {
            sender.send_replace(Some(route.clone()));
        }
        self.primary_route = Some(route);
        self.invalidate_request_projection();
    }

    #[cfg(test)]
    pub(crate) fn set_resolved_model_route(&mut self, route: Option<Arc<ResolvedModelRoute>>) {
        self.resolved_model_route = route;
    }

    pub(crate) fn resolved_runtime_catalog(&self) -> Option<&ResolvedRuntimeCatalog> {
        self.resolved_runtime_catalog.as_ref()
    }

    pub(crate) fn resolved_model_route_for(
        &self,
        route: &ModelRoute,
    ) -> Option<Arc<ResolvedModelRoute>> {
        if self.primary_route.as_ref() == Some(route) {
            return self.resolved_model_route.clone();
        }
        self.resolved_runtime_catalog
            .as_ref()
            .and_then(|catalog| catalog.route(&route.provider, &route.model))
            .cloned()
            .map(Arc::new)
            .or_else(|| {
                self.retained_route_preparations
                    .get(&route.display_name())
                    .map(|retained| Arc::clone(&retained.runtime_route))
            })
    }

    pub(crate) fn set_resolved_runtime_catalog(&mut self, catalog: Option<ResolvedRuntimeCatalog>) {
        self.resolved_runtime_catalog = catalog;
    }

    pub fn reasoning_effort(&self) -> Option<ModelReasoningEffort> {
        self.active_model_metadata().reasoning_effort
    }

    pub(crate) fn clear_session_reasoning_efforts(&mut self) {
        self.session_reasoning_efforts.clear();
    }

    pub(crate) fn mark_member_wakeup(&mut self) {
        self.member_wakeup = true;
    }

    pub(crate) fn starts_from_member_wakeup(&self) -> bool {
        self.member_wakeup
    }

    pub(crate) fn delegation_scope(&self) -> Option<&SubagentPathScope> {
        self.subagent_path_scope.as_deref()
    }

    pub(crate) fn permits_delegation_write(&self) -> bool {
        self.tools.scope() == crate::tool::ToolScope::FullAccess
    }

    #[cfg(test)]
    pub fn tool_scope(&self) -> ToolScope {
        self.tools.scope()
    }

    pub(crate) fn max_tool_calls_limit(&self) -> Option<usize> {
        self.max_tool_calls
    }

    pub(crate) fn max_iterations_limit(&self) -> Option<usize> {
        self.max_iterations
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
        self.runtime_snapshot.latest_model = Some(self.model.clone());
        self.clear_provider_usage_anchor();
        self.invalidate_request_projection();
    }

    #[cfg(test)]
    pub(crate) fn set_model_route_authority(
        &mut self,
        route: ModelRoute,
        resolved_route: Arc<ResolvedModelRoute>,
    ) {
        self.set_primary_route(route.clone());
        self.resolved_model_route = Some(Arc::clone(&resolved_route));
        self.set_model(route.model);
    }

    pub(super) fn apply_route_with_runtime_route(
        &mut self,
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        runtime_route: Option<Arc<ResolvedModelRoute>>,
        runtime_catalog: Option<ResolvedRuntimeCatalog>,
    ) {
        self.default_protocol = default_protocol;
        self.model_protocols = model_protocols;
        self.model_catalog = model_catalog;
        self.retry_config = retry_config;
        self.set_primary_route(route.clone());
        self.resolved_model_route = runtime_route;
        self.resolved_runtime_catalog = runtime_catalog;
        self.set_model(route.model);
    }

    #[cfg(test)]
    pub(crate) fn default_protocol_for_test(&self) -> ApiProtocol {
        self.default_protocol
    }

    #[cfg(test)]
    pub(crate) fn retry_config_for_test(&self) -> &RetryConfig {
        &self.retry_config
    }

    pub fn set_reasoning_effort(&mut self, effort: ModelReasoningEffort) -> Result<()> {
        self.validate_reasoning_effort(&effort)?;
        self.install_reasoning_effort(effort);
        Ok(())
    }

    pub(crate) fn validate_reasoning_effort(&self, effort: &ModelReasoningEffort) -> Result<()> {
        let selectable = self
            .model_metadata_for(&self.model)
            .selectable_reasoning_efforts();
        if selectable.is_empty() {
            bail!(
                "model '{}' does not support configurable reasoning",
                self.model
            );
        }
        if !selectable.contains(effort) {
            let available = selectable
                .into_iter()
                .map(|effort| format!("{effort:?}").to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(", ");
            bail!(
                "reasoning effort '{effort:?}' is not supported by model '{}'; available values: {available}",
                self.model
            );
        }
        Ok(())
    }

    pub(crate) fn install_reasoning_effort(&mut self, effort: ModelReasoningEffort) {
        self.session_reasoning_efforts
            .insert(self.active_reasoning_effort_key(), effort);
        self.invalidate_request_projection();
    }

    pub(crate) fn prepare_new_session_permission_reset(&self) -> Result<()> {
        self.authorization.prepare_reset()
    }

    #[cfg(test)]
    pub fn register_tool<T>(&mut self, tool: T)
    where
        T: ToolHandler + 'static,
    {
        self.tools.register(tool);
        self.invalidate_request_projection();
    }

    pub fn try_register_tool<T>(&mut self, tool: T) -> Result<()>
    where
        T: ToolHandler + 'static,
    {
        self.tools.try_register(tool)?;
        self.invalidate_request_projection();
        Ok(())
    }

    pub(crate) fn bind_mcp_catalog(&mut self) -> crate::tool::ToolMcpCatalog {
        self.invalidate_request_projection();
        self.tools.bind_mcp()
    }

    pub(crate) fn refresh_mcp_catalog(&mut self) {
        if self.tools.refresh_mcp() {
            self.invalidate_request_projection();
        }
    }

    pub fn register_skill_registry(&mut self, registry: Arc<SkillRegistry>) -> Result<()> {
        self.skill_cards = registry.cards();
        if self.skill_cards.len() > MAX_SKILL_CARDS_IN_PRELUDE {
            bail!(
                "too many skills discovered: {} exceeds maximum {}",
                self.skill_cards.len(),
                MAX_SKILL_CARDS_IN_PRELUDE
            );
        }
        self.invalidate_request_projection();
        if registry.is_empty() {
            Ok(())
        } else {
            self.try_register_tool(SkillTool::new(registry.clone()))?;
            self.try_register_tool(SkillResourceListTool::new(registry.clone()))?;
            self.try_register_tool(SkillResourceReadTool::new(registry))
        }
    }

    pub fn set_subagent_delegate(&mut self, delegate: Arc<dyn SubagentDelegate>) {
        self.subagent_delegate = Some(delegate);
    }

    pub fn set_auto_review_service(&mut self, service: Option<Arc<dyn AutoReviewService>>) {
        self.authorization.reviewer = service;
    }

    pub(crate) fn authorization(&self) -> &SessionAuthorization {
        &self.authorization
    }

    pub fn set_subagent_child_factory(&mut self, factory: Arc<dyn SubagentChildFactory>) {
        self.subagent_child_factory = Some(factory);
    }

    pub fn set_primary_route_factory(&mut self, factory: Arc<dyn PrimaryRouteFactory>) {
        if let (Some(previous_factory), Some(catalog)) = (
            self.primary_route_factory.as_ref(),
            self.resolved_runtime_catalog.as_ref(),
        ) {
            for provider in catalog.providers.values() {
                for route in provider.models.values() {
                    self.retained_route_preparations.insert(
                        format!("{}/{}", route.provider, route.model),
                        RetainedRoutePreparation {
                            runtime_route: Arc::new(route.clone()),
                            route_factory: Arc::clone(previous_factory),
                        },
                    );
                }
            }
        }
        self.primary_route_factory = Some(factory);
    }

    pub fn prepare_primary_route(&self, route: ModelRoute) -> Result<PreparedPrimaryRoute> {
        if self
            .resolved_runtime_catalog
            .as_ref()
            .and_then(|catalog| catalog.route(&route.provider, &route.model))
            .is_some()
        {
            let factory = self
                .primary_route_factory
                .clone()
                .ok_or_else(|| anyhow!("primary route switching is not configured"))?;
            return factory
                .prepare_route(route.clone())?
                .with_resolved_authority_from(self, &route);
        }
        let retained = self
            .retained_route_preparations
            .get(&route.display_name())
            .ok_or_else(|| anyhow!("model route is not available: {}", route.display_name()))?;
        let mut prepared = retained.route_factory.prepare_route(route.clone())?;
        prepared.runtime_route = Some(Arc::clone(&retained.runtime_route));
        prepared.runtime_catalog = self.resolved_runtime_catalog.clone();
        Ok(prepared)
    }

    pub(crate) fn apply_prepared_primary_route(&mut self, route: PreparedPrimaryRouteInstall) {
        route.apply(self);
    }

    pub(crate) fn apply_prepared_route(&mut self, route: PreparedPrimaryRoute) {
        self.apply_prepared_primary_route(route.into_install());
    }

    #[cfg(test)]
    pub(crate) fn switch_primary_route(&mut self, route: ModelRoute) -> Result<()> {
        let prepared = self.prepare_primary_route(route)?;
        self.apply_prepared_route(prepared);
        Ok(())
    }

    pub(super) fn tool_execution_context_for(
        &self,
        tool_name: &str,
        allow_outside_workspace: bool,
    ) -> Result<ToolExecutionContext> {
        let mut context = if allow_outside_workspace {
            ToolExecutionContext::outside_workspace_granted()
        } else {
            ToolExecutionContext::default()
        };
        context.allow_patch_excerpt = tool_name == names::TOOL_EDIT_APPLY_PATCH
            && !allow_outside_workspace
            && self.tools.contains(names::TOOL_FS_READ)
            && self.authorization.allows_workspace_read()?;
        context.question_handler = self.question_handler.clone();
        let active_meta = self.active_model_metadata();
        context.allow_tool_result_images = active_meta.supports_input_images;
        context.allow_tool_result_pdf = active_meta.supports_input_pdf;
        context.shell_tasks = self.shell_tasks.clone();
        context.sleep_wake = self.sleep_wake.clone();
        context.session_id = self.runtime_snapshot.session_id.clone();
        context.history_cursor = self.runtime_snapshot.session_id.as_ref().map(|session_id| {
            crate::projection::context_history::HistoryCursor {
                session_id: session_id.clone(),
                branch_id: self.runtime_snapshot.active_context.branch_id.clone(),
                leaf_sequence: self.runtime_snapshot.leaf_sequence,
            }
        });
        Ok(context)
    }

    pub(super) fn helper_max_iterations(&self) -> Option<usize> {
        Some(self.retry_config.max_recovery_attempts.saturating_add(1))
    }

    pub fn session_title_agent(&self) -> Agent {
        Agent {
            model: self.model.clone(),
            subagents_policy: self.subagents_policy.clone(),
            primary_route: None,
            default_protocol: self.default_protocol,
            model_protocols: self.model_protocols.clone(),
            model_catalog: self.model_catalog.clone(),
            session_reasoning_efforts: self.session_reasoning_efforts.clone(),
            prelude: vec![PromptMessage::system(SESSION_TITLE_PRELUDE)],
            instructions: Arc::default(),
            expert_prompts: Vec::new(),
            memory_snapshot: None,
            side: None,
            runtime_snapshot: Self::fresh_runtime_snapshot(&self.model),
            protocol_append_state: crate::projection::protocol_frames::ProtocolAppendState::empty(),
            tools: ToolRegistry::empty(Arc::clone(self.workspace())),
            guidance: None,
            skill_cards: Vec::new(),
            subagent_delegate: None,
            subagent_child_factory: None,
            primary_route_factory: None,
            question_handler: None,
            historian_runtime: None,
            last_historian_work: None,
            history_budget_limit: None,
            authorization: SessionAuthorization::default(),
            subagent_path_scope: None,
            compaction_config: CompactionConfig::default(),
            historian_fallback_to_main: false,
            main_route: MainRoute::root(),
            retry_config: self.retry_config.clone(),
            tool_timeout_secs: self.tool_timeout_secs,
            shell_tasks: None,
            sleep_wake: None,
            turn: TurnRuntimeState::default(),
            redaction_enabled: self.redaction_enabled,
            next_turn_id: 0,
            // One normal helper iteration plus semantic recovery retries.
            max_iterations: self.helper_max_iterations(),
            max_tool_calls: Some(0),
            runtime_snapshot_provider: None,
            member_wakeup: false,
            logical_request_observations: LogicalRequestObservationTracker::default(),
            provider_usage_anchor: None,
            request_projection_generation: 0,
            pressure_compaction_suppressed: false,
            fast_mode: None,
            fake_client: self.fake_client,
            fake_installation_id: self.fake_installation_id.clone(),
            fake_config: self.fake_config.clone(),
            fake_identity: self.fake_identity.clone(),
            fake_context_cache: std::sync::Mutex::new(None),
            resolved_model_route: self.resolved_model_route.clone(),
            resolved_runtime_catalog: self.resolved_runtime_catalog.clone(),
            retained_route_preparations: self.retained_route_preparations.clone(),
        }
    }

    pub(crate) async fn run_resolved_text_oneshot(&self, user_input: &str) -> Result<String> {
        let route = self
            .resolved_model_route()
            .ok_or_else(|| anyhow!("helper requires an installed resolved model route"))?;
        let mut prelude = self.static_prelude();
        prepend_fake_claude_client_blocks(self, &route.protocol_id, &mut prelude);
        let decorator = protocol_stream::fake_request_decorator(self, route);
        protocol_stream::execute_resolved_text_oneshot(
            route,
            self.active_model_metadata(),
            &prelude,
            user_input,
            decorator.as_ref(),
            self.redaction_enabled,
        )
        .await
    }

    pub(crate) fn interaction_guard<Q, Qfut>(
        &mut self,
        resolution_sink: crate::session::permission::ResolutionSink,
        ask_question: Q,
    ) -> AgentInteractionGuard<'_>
    where
        Q: FnMut(QuestionRequest) -> Qfut + Send + 'static,
        Qfut: Future<Output = Result<QuestionResponse>> + Send + 'static,
    {
        let ask_question = Arc::new(tokio::sync::Mutex::new(ask_question));
        let handler: QuestionCallback = Arc::new(move |request: QuestionRequest| {
            let ask_question = Arc::clone(&ask_question);
            Box::pin(async move {
                let mut callback = ask_question.lock().await;
                (*callback)(request).await
            })
        });
        let previous_question = self.question_handler.replace(handler);
        let previous_sink = self.authorization.resolution_sink.replace(resolution_sink);
        AgentInteractionGuard {
            agent: self,
            previous_question,
            previous_sink,
        }
    }

    pub(super) fn delegation_mode(&self) -> Option<crate::configuration::SubagentMode> {
        self.subagent_delegate
            .as_ref()
            .map(|_| self.subagents_policy().mode)
    }

    pub(super) fn tool_definitions(&self) -> Vec<crate::tool::ToolSpec> {
        let mode = self
            .side
            .as_ref()
            .map(|side| side.tool_mode)
            .or_else(|| self.delegation_mode());
        self.tools.specs_with_subagents(mode, |agent_name| {
            self.subagent_child_factory
                .as_ref()
                .map(|factory| factory.allowed_models(agent_name))
                .unwrap_or_default()
        })
    }

    #[cfg(test)]
    pub async fn compact_session_async<E, Efut>(
        &mut self,
        on_event: E,
    ) -> Result<ManualCompactionOutcome>
    where
        E: FnMut(AgentEvent) -> Efut + Send,
        Efut: Future<Output = Result<()>> + Send,
    {
        compaction::compact_session_stream_async(self, on_event, || Ok(())).await
    }

    pub async fn compact_session_stream_async<E, Efut, S>(
        &mut self,
        on_event: E,
        on_start: S,
    ) -> Result<ManualCompactionOutcome>
    where
        E: FnMut(AgentEvent) -> Efut + Send,
        Efut: Future<Output = Result<()>> + Send,
        S: FnMut() -> Result<()> + Send,
    {
        compaction::compact_session_stream_async(self, on_event, on_start).await
    }
}

#[cfg(test)]
#[path = "../../tests/internal/agent/runtime/incremental_append_tests.rs"]
mod incremental_append_tests;

#[cfg(test)]
#[path = "../../tests/internal/agent/runtime/runtime_tests.rs"]
mod tests;
