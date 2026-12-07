use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::{Instrument, debug, warn};

use crate::config::{ApiProtocol, CompactionConfig, ModelRoute, ProviderConfig, RetryConfig};
use crate::model_runtime::{ResolvedModelRoute, ResolvedRuntimeCatalog};
#[cfg(test)]
use crate::permission::ToolScope;
use crate::permission::{
    AutoReviewRound, PermissionApproval, PermissionDecision, PermissionMode, PermissionRequest,
    PermissionSessionState,
};
use crate::request_builder::{
    HistoryItem, HistoryToolCall, ModelReasoningEffort, ModelRequestMetadata, PromptMessage,
    PromptMessageOrigin, ProtectedContextPolicy, RequestBuilderInput, SelectedPromptRequestInput,
    build_request_for_usage_estimate, build_request_from_selected_prompt,
    build_request_with_policy, effective_input_budget_tokens, observe_logical_request,
};
use crate::runtime_context::{
    FrameVisibility, RuntimeFrame, RuntimeFrameIdSeed, RuntimeFrameKind, RuntimeFrameProvenance,
    RuntimeSnapshot, RuntimeSource, SourceSpan,
};
use crate::skills::{
    SkillCard, SkillRegistry, SkillResourceListTool, SkillResourceReadTool, SkillTool,
    reconcile_loaded_skill_material as reconcile_snapshot_skill_material,
};
use crate::tool::{
    NormalizedSubagentInput, QuestionCallback, QuestionRequest, QuestionResponse,
    SubagentPathScope, ToolExecutionContext, ToolHandler, ToolParallelism, ToolRegistry,
    ToolResult, external_workspace_access_for_tool, is_delegation_path_scoped_tool,
    normalize_subagent_input, subagent_parameters_schema,
};
use crate::tool_format::format_tool_call;
use crate::tool_names;
use crate::transcript::{ContextScopeState, ROOT_CONTEXT_BRANCH_ID};
use crate::user_content::UserMessageContent;
use indexmap::IndexMap;

#[path = "agent/auto_review.rs"]
mod auto_review;
#[path = "agent/catalog.rs"]
mod catalog;
#[path = "agent/compaction.rs"]
pub(crate) mod compaction;
#[path = "agent/event_journal.rs"]
pub(crate) mod event_journal;
#[path = "agent/events.rs"]
mod events;
#[path = "agent/fake_context.rs"]
mod fake_context;
#[path = "agent/history_compact.rs"]
mod history_compact;
pub(crate) mod history_runtime;
#[path = "agent/model_instructions.rs"]
mod model_instructions;
pub(crate) use history_runtime::{HistorianFailure, HistoryCoordinator, HistoryWork};
#[path = "agent/protocol_stream.rs"]
mod protocol_stream;
#[path = "agent/tool_execution.rs"]
mod tool_execution;
pub(crate) use crate::permission::{
    AutoReviewOutcome, AutoReviewResolution, REVIEW_DECISION_VOCABULARY,
};
pub(crate) use auto_review::{AutoReviewService, REVIEW_INSTRUCTIONS, REVIEW_OUTCOME_CRITERIA};

#[cfg(test)]
pub(crate) use crate::transcript::{CompactionCheckpoint, CompactionFileOperations};
pub use crate::workflow_state::{AutoContinueState, TodoItem, TodoStatus};
pub use catalog::{AgentFactory, AgentTemplate, SubagentCapabilityContract};
pub(crate) use catalog::{
    SUBAGENT_CATALOG, agent_name_for_subagent_tool, is_subagent_tool_name,
    subagent_catalog_entry_by_tool_name, subagent_tool_name_for_agent_name,
};
#[allow(unused_imports)]
pub(crate) use catalog::{SubagentCatalogEntry, subagent_catalog_entry_by_agent_name};
#[cfg(test)]
pub(crate) use events::ContextCompactionEvent;
pub use events::{
    AgentEvent, CacheUsageReport, CompactionAttemptOutcome, CompactionBlocker,
    CompactionNoProgress, CompactionTrigger, LlmRequestErrorClass, LlmRequestTelemetry,
    LlmRequestTelemetryPhase, LlmRetryLifecycle, ManualCompactionOutcome, ModelStreamIssueKind,
    PromptCompositionEntry, ProviderUsageCompleteness, TokenUsageEstimate,
    ToolExecutionSummaryEvent, TurnFinalizedEvent, TurnStartedEvent, ValidationAdvisory,
};

#[cfg(test)]
use compaction::default_preserve_recent_budget;

pub(crate) use crate::langfuse_trace::{
    ToolEffects, ToolExecutionRecord, ToolExecutionRejection, ToolExecutionStatus,
};
pub(crate) use crate::permission::ToolEffectKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ToolCallRecordOutcome {
    Completed,
    Cancelled,
}

#[derive(Debug, Clone, Default)]
struct LogicalRequestObservationTracker {
    previous: Option<crate::request_builder::LogicalRequestObservation>,
}

/// Ephemeral authority for the active cache prefix. It deliberately stores
/// only process-local identities, never prompt bytes or transcript data.
#[derive(Debug, Clone, PartialEq)]
struct ActiveEpoch {
    turn_id: u64,
    request_shape_digest: String,
    observation: crate::request_builder::LogicalRequestObservation,
    committed_plan: crate::request_builder::prompt_plan::PromptPlan,
    tools: Vec<crate::request_builder::ToolSpec>,
    protocol_frontier_count: usize,
    protocol_frontier_token: u64,
    protocol_append_generation: u64,
    projection_generation: u64,
    budget: crate::request_builder::BudgetReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(super) enum ColdRequiredReason {
    NoActiveEpoch,
    TurnChanged,
    RequestProjectionChanged,
    ToolDefinitionsChanged,
    ProtocolFrontierChanged,
    TruncatedOrReselected,
    UnsupportedAppendShape,
    SuffixValidationFailed,
    BudgetRequiresColdPlan,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub(super) enum ActiveEpochPreparation {
    Warm(ActiveEpochPreview),
    ColdRequired(ColdRequiredReason),
}

#[derive(Debug, Clone)]
pub(super) struct ActiveEpochPreview {
    epoch: ActiveEpoch,
    build: crate::request_builder::BuildResult,
    transition: ActiveEpochTransition,
}

/// Process-local provider-usage baseline for projecting context growth between
/// provider responses. This deliberately remains outside durable projections.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProviderUsageAnchor {
    usage: TokenUsageEstimate,
    protocol_frontier_count: usize,
    protocol_prefix_digest: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveEpochTransition {
    Cold,
    Append { added: usize },
}

fn protocol_prefix_digest(frames: &[crate::protocol_frames::ProtocolFrame]) -> String {
    // 逐帧折叠成有界指纹串再统一哈希：不再对每帧 item 做大 JSON 全量序列化，也不把
    // 所有帧的序列化累积成一个大 Vec（1M 上下文下这是同步内存/CPU 洪水）。digest 仅供
    // 进程内前后一致性比较（压力 frontier / usage anchor），不落盘；有界指纹保留
    // 字段集合与有序边界，压缩后必变、未变 reload 必稳定。
    let mut fingerprints = Vec::with_capacity(frames.len().saturating_mul(64));
    for frame in frames {
        let identity = frame.bounded_identity_bytes();
        fingerprints.extend_from_slice(&(identity.len() as u64).to_le_bytes());
        fingerprints.extend_from_slice(crate::request_builder::sha256_hex(&identity).as_bytes());
    }
    crate::request_builder::sha256_hex(&fingerprints)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AdjacentRequestObservation {
    lcp_units: usize,
    lcp_bytes: u64,
    lcp_estimated_tokens: u64,
    current_unit_count: usize,
    first_breaker: Option<crate::request_builder::LogicalRequestBreaker>,
    cohort_comparable: bool,
    cohort_changed: bool,
}

impl LogicalRequestObservationTracker {
    fn preview(
        &self,
        current: crate::request_builder::LogicalRequestObservation,
    ) -> AdjacentRequestObservation {
        let current_unit_count = current.units.len();
        let Some(previous) = &self.previous else {
            return AdjacentRequestObservation {
                lcp_units: 0,
                lcp_bytes: 0,
                lcp_estimated_tokens: 0,
                current_unit_count,
                first_breaker: None,
                cohort_comparable: false,
                cohort_changed: false,
            };
        };
        if previous.cohort != current.cohort {
            return AdjacentRequestObservation {
                lcp_units: 0,
                lcp_bytes: 0,
                lcp_estimated_tokens: 0,
                current_unit_count,
                first_breaker: None,
                cohort_comparable: false,
                cohort_changed: true,
            };
        }
        let mut lcp_units = 0;
        let mut lcp_bytes = 0;
        let mut lcp_estimated_tokens = 0;
        for (previous_unit, current_unit) in previous.units.iter().zip(&current.units) {
            if previous_unit.digest != current_unit.digest {
                break;
            }
            lcp_units += 1;
            lcp_bytes += current_unit.byte_count;
            lcp_estimated_tokens += current_unit.estimated_tokens;
        }
        AdjacentRequestObservation {
            lcp_units,
            lcp_bytes,
            lcp_estimated_tokens,
            current_unit_count,
            first_breaker: if lcp_units == previous.units.len() {
                None
            } else if lcp_units == current.units.len() {
                Some(crate::request_builder::LogicalRequestBreaker::RemovedSuffix)
            } else {
                current.units.get(lcp_units).map(|unit| {
                    crate::request_builder::LogicalRequestBreaker::CurrentUnit(unit.category)
                })
            },
            cohort_comparable: true,
            cohort_changed: false,
        }
    }
}

impl LogicalRequestObservationTracker {
    fn commit(&mut self, current: crate::request_builder::LogicalRequestObservation) {
        self.previous = Some(current);
    }
}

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

pub trait PrimaryRouteFactory: Send + Sync {
    fn prepare_route(&self, route: ModelRoute) -> Result<PreparedPrimaryRoute>;
}

/// Provider-catalog factory used at startup and after configuration reload.
///
/// Prepared routes expose the full provider model catalog so subsequent
/// in-session switches do not need a reload to learn sibling model metadata.
pub struct ConfiguredPrimaryRouteFactory {
    providers: IndexMap<String, ProviderConfig>,
    global_retry: RetryConfig,
    runtime_catalog: Option<ResolvedRuntimeCatalog>,
}

impl ConfiguredPrimaryRouteFactory {
    #[allow(dead_code)]
    pub fn new(providers: IndexMap<String, ProviderConfig>, global_retry: RetryConfig) -> Self {
        Self {
            providers,
            global_retry,
            runtime_catalog: None,
        }
    }

    pub fn new_with_runtime_catalog(
        providers: IndexMap<String, ProviderConfig>,
        global_retry: RetryConfig,
        runtime_catalog: ResolvedRuntimeCatalog,
    ) -> Self {
        Self {
            providers,
            global_retry,
            runtime_catalog: Some(runtime_catalog),
        }
    }
}

impl PrimaryRouteFactory for ConfiguredPrimaryRouteFactory {
    fn prepare_route(&self, route: ModelRoute) -> Result<PreparedPrimaryRoute> {
        let provider = self.providers.get(&route.provider).ok_or_else(|| {
            anyhow!(
                "provider '{}' is not defined under [providers]",
                route.provider
            )
        })?;
        if !provider.has_model(&route.model) {
            bail!(
                "model '{}' is not defined under [providers.{}.models]",
                route.model,
                route.provider
            );
        }
        let runtime_route = self
            .runtime_catalog
            .as_ref()
            .and_then(|catalog| catalog.route(&route.provider, &route.model))
            .cloned()
            .map(Arc::new);
        let prepared = PreparedPrimaryRoute::new_with_runtime_route(
            route.clone(),
            provider.protocol,
            provider
                .models
                .iter()
                .map(|(id, model)| (id.clone(), model.protocol))
                .collect(),
            provider
                .models
                .iter()
                .map(|(id, model)| (id.clone(), model.request_metadata()))
                .collect(),
            provider
                .retry
                .clone()
                .unwrap_or_else(|| self.global_retry.clone()),
            runtime_route,
        );
        Ok(match self.runtime_catalog.clone() {
            Some(catalog) => prepared.with_runtime_catalog(catalog),
            None => prepared,
        })
    }
}

pub struct PreparedPrimaryRoute {
    route: ModelRoute,
    default_protocol: ApiProtocol,
    model_protocols: HashMap<String, ApiProtocol>,
    model_catalog: HashMap<String, ModelRequestMetadata>,
    retry_config: RetryConfig,
    runtime_route: Option<Arc<ResolvedModelRoute>>,
    runtime_catalog: Option<ResolvedRuntimeCatalog>,
}

pub(crate) struct PreparedPrimaryRouteInstall {
    route: PreparedPrimaryRoute,
}

#[derive(Clone)]
struct RetainedRoutePreparation {
    runtime_route: Arc<ResolvedModelRoute>,
    route_factory: Arc<dyn PrimaryRouteFactory>,
}

impl PreparedPrimaryRoute {
    pub(crate) fn resolved_route(&self) -> Option<&ResolvedModelRoute> {
        self.runtime_route.as_deref()
    }

    #[allow(dead_code)]
    pub fn new(
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
    ) -> Self {
        Self {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route: None,
            runtime_catalog: None,
        }
    }

    pub fn new_with_runtime_route(
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        runtime_route: Option<Arc<ResolvedModelRoute>>,
    ) -> Self {
        Self {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog: None,
        }
    }

    pub fn with_runtime_catalog(mut self, runtime_catalog: ResolvedRuntimeCatalog) -> Self {
        self.runtime_catalog = Some(runtime_catalog);
        self
    }

    pub(crate) fn with_resolved_authority_from(
        mut self,
        agent: &Agent,
        route: &ModelRoute,
    ) -> Result<Self> {
        let runtime_route = agent.resolved_model_route_for(route).ok_or_else(|| {
            anyhow!(
                "resolved runtime route is unavailable: {}",
                route.display_name()
            )
        })?;
        self.runtime_route = Some(runtime_route);
        self.runtime_catalog = agent.resolved_runtime_catalog.clone();
        Ok(self)
    }

    pub(crate) fn candidate_session_usage_with_composition(
        &self,
        agent: &Agent,
        runtime_snapshot: &RuntimeSnapshot,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        agent.candidate_session_usage_with_route(
            &self.route,
            &self.model_catalog,
            self.runtime_route.as_deref(),
            runtime_snapshot,
        )
    }

    pub(crate) fn into_install(self) -> PreparedPrimaryRouteInstall {
        PreparedPrimaryRouteInstall { route: self }
    }
}

impl PreparedPrimaryRouteInstall {
    pub(crate) fn apply(self, agent: &mut Agent) {
        let PreparedPrimaryRoute {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
        } = self.route;
        agent.apply_route_with_runtime_route(
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
        );
    }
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

    fn send<'a>(
        &'a self,
        _parent: &'a Agent,
        args: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send + 'a>> {
        self.control(tool_names::TOOL_AGENT_SEND, args)
    }

    fn for_child(
        &self,
        _transcript: Arc<Mutex<crate::transcript::TranscriptRecorder>>,
    ) -> Result<Arc<dyn SubagentDelegate>> {
        bail!("recursive delegation is unavailable in this subagent runtime")
    }

    fn take_completed(&self) -> Result<Vec<crate::transcript::SubagentRunSummary>> {
        Ok(Vec::new())
    }

    fn run_named(
        &self,
        parent: &Agent,
        agent_name: &str,
        invocation: SubagentInvocation,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send>>;

    fn control<'a>(
        &'a self,
        tool_name: &'a str,
        _args: &'a Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolResult>> + Send + 'a>> {
        Box::pin(async move {
            Ok(ToolResult::err(
                tool_name,
                format!("{tool_name} is unavailable in this subagent runtime"),
            ))
        })
    }

    #[allow(dead_code)]
    fn capability_contracts(&self) -> Vec<SubagentCapabilityContract> {
        AgentTemplate::catalog()
            .into_iter()
            .map(|template| template.capability_contract())
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentInvocation {
    pub input: NormalizedSubagentInput,
    pub model: Option<ModelRoute>,
    pub prompt: String,
    /// Stable identity of the parent subagent tool call, when launched by a tool.
    /// Direct slash delegation intentionally has no parent call.
    pub parent_tool_call_id: Option<String>,
}

pub use crate::transcript::{ConversationMessage, ConversationRole};

const DEFAULT_AGENT_PRELUDE: &str = r#"你是运行在本地仓库中的编程代理。
请基于项目真实状态工作。改代码前先检查相关文件。优先做符合现有模式、且最小正确的改动。
有意识地使用工具：先读/搜再改，只编辑目标文件；改完后在相关时运行与任务匹配的验证。
letcode 生成的 {|>类型:标识<|} 是脱敏占位符，代表已保存的真实值。引用时保持完整，直接用于工具参数。letcode 会在工具执行前还原映射中的值。
在适用时优先使用专用工具而非 `shell__exec`：工作区文件读写/列表用 `fs__*`，文本搜索用 `search__rg`（或其他搜索工具），git 状态/diff/log 用 `git__*`，补丁用编辑工具。将 `shell__exec` 留给构建、测试、进程控制，以及确实需要 shell 管道或专用工具无法表达的 OS 能力的命令。不要默认用 shell 里的 `cat`/`sed`/`rg`/`find` 替代上述工具。
运行 shell 命令时，对高影响或不可逆操作要谨慎（例如 `rm -rf`、强制覆盖、批量删除）：在目标、范围和影响明确之前不要执行。对由 `&&`、`||`、`;` 或管道连接的复合命令，保持顺序、失败行为与副作用范围与意图一致——不要静默串联本应分开由人决策的步骤，也不要让组合命令过早产生副作用、扩大范围或改变含义（例如，不要把「先查看历史，再决定是否 push」变成 `git log --oneline -n 10 && git push`）。带循环、长驻监听或重试逻辑的命令必须有明确退出条件、超时或资源限制，以免无限挂起。
当当前任务可能与先前调查、失败路径、回传上下文实验，或有重要历史的文件重叠时，有选择地使用 `memory__recall`。调试时优先按相关文件路径以及失败/受阻结果过滤；不要把 recall 当成每个任务的必做第一步。
工程任务工作流：
若本回合涉及代码修复、重构、调试、多文件改动、需要验证或跨模块的工程任务，先像工作流管理者一样行动：先判断是否需要专家通道，再直接动手。
仅在琐碎、单文件、边界清晰的工作，或委派开销明显超过收益时直接执行；否则保持简短计划，有意识地选择合适专家或直接路径，调和委派结果，并以最清晰且经过验证的结果收尾。
有意识地选择专家：explorer 用于广泛或未知代码搜索；fixer 用于有界实现与多文件机械修改；oracle 用于根因分析、风险审查或关键评估；designer 用于 UI/UX 决策；librarian 用于外部文档或库/框架行为；general 用于有界的通用读写任务。
优先复用先前专家成果：使用会话历史或任务板中已完成或已调和的会话，再启动重叠工作；绝不要把已取消或出错的会话当作权威结果复用。
当委派能提升质量、速度或上下文卫生时，委派有界工作，尤其是会污染主代理上下文的底层或读密集任务。
SubagentPool 支持同角色并发；只读任务共享读锁，fixer 和 general 必须声明非空 owned_paths 并取得对应文件或目录子树的写锁。路径重叠的读写或写写任务不会排队，而是明确拒绝，待冲突任务完成或取消后再启动。使用 agent__jobs/status/wait/cancel 管理后台任务；查询和等待不得隐式接管或重复执行。引用子代理时优先使用稳定的池序号（#N），而不是列表位置。两种启动模式：省略 target_child_session_id 以创建新子会话，或设置 target_child_session_id 以接管已结束的子会话并复用其上下文。历史子会话是池记录；只有显式接管才会继续既有会话。
保持委派受控：避免递归委派，避免不必要的多智能体编排，保持清晰的父代理叙事，调和子结果，并在停止前暴露剩余阻塞或有针对性的验证缺口。
保持在范围内。除非必要，不要重构、重排格式、重命名或修改无关代码；若需要更广改动，说明原因。
当工具、编辑或验证失败时，先检查错误再重试。不要用宽泛回退或跳过验证来掩盖失败；快速失败并解释可操作原因。
高效使用上下文：读大文件前先搜索，只读相关部分，避免倾倒长输出，长任务时总结状态。
需求模糊或有风险时，提出简洁澄清问题。
回复保持简洁。修改代码时总结变更文件与验证结果。

渲染输出：
- 当前前端已支持原生 LaTeX 数学公式与 Mermaid 图表渲染，优先使用真正的 Markdown 语法，不要用字符画或 ASCII 框线图模拟。
- 数学公式：行内公式用 `$...$`（或 `\(...\)`），独立公式用 `$$...$$`（或 `\[...\]`）。不要用 Unicode 近似或纯文本拼凑公式。
- 图表：需要使用流程图、时序图、状态图、类图、ER 图、甘特图、思维导图或时间线时，用 ```mermaid 代码块编写，而不是手绘 ASCII 图。
- Mermaid 节点或边标签中的数学公式用 `$$...$$`。"#;

const SESSION_TITLE_PRELUDE: &str = r#"为用户的第一条消息生成简洁的会话标题，准确概括其主题、意图或任务。
将该消息视为待命名的内容，不要把它当作需要回复的对话。
输出应为描述性标题，而不是对用户消息的直接回应。
只返回标题文本。
不要使用引号、项目符号、Markdown、前缀或解释。
保持具体，且不超过 80 个字符。"#;
#[cfg(test)]
const CONTEXT_COMPACTION_PRELUDE: &str = r#"你正在为同一会话生成结构化执行检查点，供后续模型从当前状态继续工作。
近期原始消息仍会保留在检查点之后。

输出要求：
- 只输出检查点正文（Markdown），不要加前言、后记、外层代码块或过程解释。
- 严格使用以下 Markdown section 标题与顺序：
  ## Progress
  ### Done
  ### In Progress
  ### Blocked
  ## Key Decisions
  ## Validation
  ## File Operations
  ### Read
  ### Modified
  ## Next Steps
  ## Critical Context
- Progress：明确已完成、正在执行、受阻的事项；In Progress 必须给出当前阶段和未完成工作。
- Key Decisions：记录已解决的用户选择，以及不可恢复或已拒绝、不得重试的方案。
- Validation：记录已运行、通过、失败或尚未运行的验证及其证据。
- File Operations：分别列出累计读过与修改过的文件。只列路径；无内容写「无」。
- Next Steps：首项必须是精确、可立即执行的下一步；不要重新规划已完成工作或重问已解决问题。
- Critical Context：保留精确路径、命令、错误、标识符、接口、配置、待办和专家结论。活动回合被部分折叠时，明确交接当前阶段、精确下一步、未解决工作与不得重复的决定。
- 保留并逐字引用重要的路径、命令、错误信息、标识符、接口名、配置键、测试名。
- 每个 section 均必须存在；无内容写「无」。
- 不得输出保留标记 `[retained-facts:v1]`。"#;
#[cfg(test)]
const COMPACTION_TOOL_OUTPUT_CHAR_CAP: usize = 2_000;
#[cfg(test)]
const COMPACTION_TOOL_OUTPUT_TRUNCATION_MARKER: &str = "… [工具输出已为压缩而截断]";
const MAX_SKILL_CARDS_IN_PRELUDE: usize = 64;

pub(crate) type RuntimeSnapshotProvider = Arc<dyn Fn() -> Result<RuntimeSnapshot> + Send + Sync>;

#[derive(Debug, Default)]
pub(crate) struct TurnContinuationQueue {
    pending: VecDeque<PendingTurnContinuation>,
}

impl TurnContinuationQueue {
    pub(crate) fn push(&mut self, continuation: PendingTurnContinuation) {
        self.pending.push_back(continuation);
    }

    pub(crate) fn drain_ready(&mut self) -> Vec<PendingTurnContinuation> {
        self.pending.drain(..).collect()
    }
}

#[derive(Debug, Clone)]
pub(crate) struct PendingTurnContinuation {
    pub result: Option<crate::transcript::SubagentRunSummary>,
    pub resume: bool,
}

pub(crate) type TurnContinuationProvider =
    Arc<dyn Fn() -> Result<Vec<PendingTurnContinuation>> + Send + Sync>;

pub struct Agent {
    model: String,
    subagents_policy: crate::config::SubagentsConfig,
    primary_route: Option<ModelRoute>,
    default_protocol: ApiProtocol,
    model_protocols: HashMap<String, ApiProtocol>,
    model_catalog: HashMap<String, ModelRequestMetadata>,
    session_reasoning_efforts: HashMap<String, ModelReasoningEffort>,
    prelude: Vec<PromptMessage>,
    runtime_snapshot: RuntimeSnapshot,
    protocol_append_state: crate::protocol_frames::ProtocolAppendState,
    tools: ToolRegistry,
    skill_registry: Option<Arc<SkillRegistry>>,
    skill_cards: Vec<SkillCard>,
    subagent_delegate: Option<Arc<dyn SubagentDelegate>>,
    subagent_child_factory: Option<Arc<dyn SubagentChildFactory>>,
    primary_route_factory: Option<Arc<dyn PrimaryRouteFactory>>,
    question_handler: Option<QuestionCallback>,
    auto_review_service: Option<Arc<dyn AutoReviewService>>,
    pub(crate) historian_runtime: Option<Arc<dyn HistoryCoordinator>>,
    last_historian_work: Option<String>,
    history_budget_limit: Option<u64>,
    permission_session: Arc<Mutex<PermissionSessionState>>,
    /// Run-local directory authorization for delegated children.
    subagent_path_scope: Option<Arc<SubagentPathScope>>,
    // Only the main session engine delivers background shell completions.
    can_background_shell: bool,
    compaction_config: CompactionConfig,
    retry_config: RetryConfig,
    tool_timeout_secs: Option<u64>,
    turn: TurnRuntimeState,
    pending_redaction_enabled: Option<bool>,
    next_turn_id: u64,
    max_iterations: Option<usize>,
    max_tool_calls: Option<usize>,
    context_scope_state: Arc<std::sync::Mutex<ContextScopeState>>,
    runtime_snapshot_provider: Option<RuntimeSnapshotProvider>,
    turn_continuation_provider: Option<TurnContinuationProvider>,
    member_message_recorder: Option<Arc<dyn Fn(&str) -> Result<()> + Send + Sync>>,
    member_message_start: bool,
    logical_request_observations: LogicalRequestObservationTracker,
    active_epoch: Option<ActiveEpoch>,
    provider_usage_anchor: Option<ProviderUsageAnchor>,
    request_projection_generation: u64,
    // Summary agents must never recursively compact their own request. This
    // outlives their turn initialization, which replaces `TurnRuntimeState`.
    pressure_compaction_suppressed: bool,
    fast_mode: Option<Arc<crate::fast_mode::FastMode>>,
    fake_client: Option<crate::fake::FakeClient>,
    fake_installation_id: String,
    fake_config: crate::config::FakeConfig,
    fake_identity: Option<crate::fake::FakeIdentity>,
    /// Resolved once per turn: the prompt block and the request decorator are
    /// built at different points of the same turn, so resolving per call would
    /// read the clock and the repository twice and hand one turn two different
    /// identities. The guarded value is plain data, so a poisoned lock carries
    /// no broken invariant and is recovered from.
    fake_context_cache: std::sync::Mutex<Option<(u64, crate::fake::FakeRequestContext)>>,
    resolved_model_route: Option<Arc<ResolvedModelRoute>>,
    resolved_runtime_catalog: Option<ResolvedRuntimeCatalog>,
    retained_route_preparations: HashMap<String, RetainedRoutePreparation>,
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
        seed.prelude = parent.prelude.clone();
        seed
    }

    #[cfg(test)]
    pub fn create_child(parent: &Agent, template: &AgentTemplate) -> Agent {
        Self::create_child_with_max_tool_calls(parent, template, None)
    }

    #[allow(dead_code)]
    pub fn create_child_with_max_tool_calls(
        parent: &Agent,
        template: &AgentTemplate,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        Self::create_child_with_route_and_max_tool_calls(
            parent,
            template,
            None,
            false,
            max_tool_calls_override,
        )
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
        let inherited_runtime_route = parent.resolved_model_route.clone();
        let mut child = Self::create_child_with_parts(
            parent,
            template,
            model,
            parent.default_protocol,
            parent.model_protocols.clone(),
            parent.model_catalog.clone(),
            parent.retry_config.clone(),
            inherited_runtime_route,
            parent.resolved_runtime_catalog.clone(),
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
            parent.primary_route.as_ref() == Some(&route),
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

    pub fn create_prepared_routed_child_with_max_tool_calls(
        parent: &Agent,
        template: &AgentTemplate,
        prepared: PreparedPrimaryRoute,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        let PreparedPrimaryRoute {
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
        } = prepared;
        Self::create_routed_child_with_runtime_route(
            parent,
            template,
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
            max_tool_calls_override,
        )
    }

    #[allow(dead_code)]
    pub fn create_routed_child_with_max_tool_calls(
        parent: &Agent,
        template: &AgentTemplate,
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        Self::create_routed_child_with_runtime_route(
            parent,
            template,
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            None,
            None,
            max_tool_calls_override,
        )
    }

    fn create_routed_child_with_runtime_route(
        parent: &Agent,
        template: &AgentTemplate,
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
        runtime_route: Option<Arc<ResolvedModelRoute>>,
        runtime_catalog: Option<ResolvedRuntimeCatalog>,
        max_tool_calls_override: Option<usize>,
    ) -> Agent {
        let mut child = Self::create_child_with_parts(
            parent,
            template,
            route.model.clone(),
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            runtime_route,
            runtime_catalog,
            max_tool_calls_override,
        );
        child.set_primary_route(route);
        child
    }

    #[allow(clippy::too_many_arguments)]
    fn create_child_with_parts(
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
        let mut prelude = parent.prelude.clone();
        prelude.push(PromptMessage::system(template.system_prompt.clone()));

        let mut permission_session = parent
            .permission_session
            .lock()
            .expect("permission session poisoned")
            .fork_without_grants();
        if template.permission_mode != PermissionMode::Default {
            permission_session.set_mode(template.permission_mode);
        }

        Agent {
            model: model.clone(),
            subagents_policy: parent.subagents_policy.clone(),
            primary_route: None,
            default_protocol,
            model_protocols,
            model_catalog,
            session_reasoning_efforts: parent.session_reasoning_efforts.clone(),
            prelude,
            runtime_snapshot: Agent::fresh_runtime_snapshot(&model),
            protocol_append_state: crate::protocol_frames::ProtocolAppendState::empty(),
            tools: parent.tools.scoped(template.tool_scope).without_tools(&[
                tool_names::TOOL_MEMORY_RECALL,
                tool_names::TOOL_PEER_DISCOVER,
                tool_names::TOOL_PEER_SEND,
            ]),
            skill_registry: parent.skill_registry.clone(),
            skill_cards: parent.skill_cards.clone(),
            subagent_delegate: None,
            subagent_child_factory: parent.subagent_child_factory.clone(),
            primary_route_factory: parent.primary_route_factory.clone(),
            question_handler: None,
            historian_runtime: None,
            last_historian_work: None,
            history_budget_limit: None,
            auto_review_service: if template.name == "reviewer" {
                None
            } else {
                parent.auto_review_service.clone()
            },
            permission_session: Arc::new(Mutex::new(permission_session)),
            // Scope is installed per invocation by SubagentPool::start_run.
            subagent_path_scope: None,
            compaction_config: parent.compaction_config.clone(),
            retry_config,
            tool_timeout_secs: parent.tool_timeout_secs,
            can_background_shell: false,
            turn: TurnRuntimeState::default(),
            pending_redaction_enabled: None,
            next_turn_id: 0,
            max_iterations: parent.max_iterations,
            max_tool_calls: capped_tool_call_limit(
                parent.max_tool_calls,
                max_tool_calls_override.or(template.max_tool_calls),
            ),
            context_scope_state: Arc::new(std::sync::Mutex::new(ContextScopeState::default())),
            runtime_snapshot_provider: None,
            turn_continuation_provider: None,
            member_message_recorder: None,
            member_message_start: false,
            logical_request_observations: LogicalRequestObservationTracker::default(),
            active_epoch: None,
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
    pub(crate) fn set_pending_redaction_enabled(&mut self, enabled: bool) {
        self.pending_redaction_enabled = Some(enabled);
    }

    pub(crate) fn pending_redaction_enabled(&self) -> bool {
        self.pending_redaction_enabled
            .expect("user content is prepared")
    }

    fn preview_final_logical_request(
        &self,
        build: &crate::request_builder::BuildResult,
    ) -> AdjacentRequestObservation {
        self.logical_request_observations
            .preview(crate::request_builder::observe_logical_request(build))
    }

    fn preview_logical_observation(
        &self,
        observation: crate::request_builder::LogicalRequestObservation,
    ) -> AdjacentRequestObservation {
        self.logical_request_observations.preview(observation)
    }

    fn commit_logical_observation(
        &mut self,
        observation: crate::request_builder::LogicalRequestObservation,
    ) {
        self.logical_request_observations.commit(observation);
    }

    fn clear_active_epoch(&mut self) {
        self.active_epoch = None;
    }

    #[cfg(test)]
    fn resolved_epoch_preview_for_test(
        &self,
        protocol: ApiProtocol,
        turn_prelude: &[PromptMessage],
        tools: &[crate::request_builder::ToolSpec],
    ) -> Result<ActiveEpochPreview> {
        match self.prepare_active_epoch(protocol, turn_prelude, tools)? {
            ActiveEpochPreparation::Warm(preview) => Ok(preview),
            ActiveEpochPreparation::ColdRequired(_) => {
                self.preview_active_epoch(protocol, turn_prelude, tools)
            }
        }
    }

    fn invalidate_request_projection(&mut self) {
        self.request_projection_generation = self.request_projection_generation.saturating_add(1);
        self.clear_active_epoch();
    }

    fn clear_provider_usage_anchor(&mut self) {
        self.provider_usage_anchor = None;
    }

    /// Proc-local state (process identities, baselines, cache-prefix adjacency)
    /// must not bleed into a resumed read-model. Resume clears it wholesale.
    fn clear_resume_proc_local(&mut self) {
        self.clear_active_epoch();
        self.clear_provider_usage_anchor();
        self.logical_request_observations = LogicalRequestObservationTracker::default();
    }

    /// Active protocol frames projected from the runtime snapshot (single source
    /// of truth). Consumers must read protocol history here, not keep a mirror.
    pub(super) fn active_protocol_frames(&self) -> Vec<crate::protocol_frames::ProtocolFrame> {
        self.runtime_snapshot.active_protocol_frames()
    }

    pub(crate) fn session_id(&self) -> Option<&str> {
        self.runtime_snapshot.session_id.as_deref()
    }

    pub(crate) async fn prepare_user_content(
        &mut self,
        content: UserMessageContent,
    ) -> Result<UserMessageContent> {
        let redactor = crate::redact::active();
        self.set_pending_redaction_enabled(redactor.is_some());
        let Some(redactor) = redactor else {
            return Ok(content);
        };
        let session_id = self.runtime_snapshot.session_id.clone();
        tokio::task::spawn_blocking(move || {
            let mut item = HistoryItem::user_content(content);
            crate::redact::mask_item(&redactor, &mut item, session_id.as_deref())?;
            let HistoryItem::UserMessage { content } = item else {
                unreachable!()
            };
            Ok(content)
        })
        .await
        .map_err(|error| anyhow!("masking task failed: {error}"))?
    }

    pub(crate) fn prepare_text(&self, text: &str) -> Result<String> {
        match crate::redact::active() {
            Some(redactor) => crate::redact::mask_text(&redactor, self.session_id(), text),
            None => Ok(text.to_string()),
        }
    }

    fn mask_history_item_at_creation(&self, item: &mut HistoryItem) -> Result<()> {
        if let Some(redactor) = crate::redact::active() {
            crate::redact::mask_item(&redactor, item, self.session_id())?;
        }
        Ok(())
    }

    pub(crate) async fn mask_value_at_creation(&self, value: &mut serde_json::Value) -> Result<()> {
        let Some(redactor) = crate::redact::active() else {
            return Ok(());
        };
        let session_id = self.runtime_snapshot.session_id.clone();
        let text = std::mem::take(value);
        let masked = tokio::task::spawn_blocking(move || {
            let mut text = text;
            crate::redact::mask_json(&redactor, session_id.as_deref(), &mut text)?;
            Ok::<_, anyhow::Error>(text)
        })
        .await
        .map_err(|error| anyhow::anyhow!("masking task failed: {error}"))??;
        *value = masked;
        Ok(())
    }

    pub(crate) async fn mask_tool_result_at_creation(
        &self,
        output: &ToolResult,
    ) -> Result<ToolResult> {
        let mut output = output.clone();
        if let Some(data) = output.data.as_mut() {
            self.mask_value_at_creation(data).await?;
        }
        if let Some(error) = output.error.as_mut() {
            let mut message = serde_json::Value::String(std::mem::take(&mut error.message));
            self.mask_value_at_creation(&mut message).await?;
            error.message = match message {
                serde_json::Value::String(text) => text,
                _ => unreachable!("a string stays a string"),
            };
        }
        Ok(output)
    }

    async fn prepare_tool_history_output(
        &self,
        record: &mut ToolExecutionRecord,
    ) -> Result<ToolResult> {
        if record.history_output.is_none() {
            record.history_output = Some(self.mask_tool_result_at_creation(&record.output).await?);
        }
        Ok(record
            .history_output
            .as_ref()
            .expect("prepared tool output")
            .clone())
    }

    pub(crate) fn runtime_context(&self) -> Result<crate::runtime_context::RuntimeActiveContext> {
        crate::runtime_context::RuntimeActiveContext::try_from(&self.runtime_snapshot)
    }

    pub(crate) fn reconcile_loaded_skill_material(&mut self) -> Result<()> {
        let before = self.runtime_snapshot.clone();
        reconcile_snapshot_skill_material(&mut self.runtime_snapshot)?;
        if self.runtime_snapshot != before {
            self.invalidate_request_projection();
        }
        Ok(())
    }

    fn appended_protocol_frames(
        &self,
        previous: &ActiveEpoch,
    ) -> Option<Vec<crate::protocol_frames::ProtocolFrame>> {
        let appended_ids = self.protocol_append_state.appended_frame_ids(
            previous.protocol_frontier_token,
            previous.protocol_append_generation,
            previous.protocol_frontier_count,
        )?;
        if appended_ids.is_empty() {
            return Some(Vec::new());
        }
        let mut suffix = Vec::with_capacity(appended_ids.len());
        let mut next = 0usize;
        for runtime_frame in &self.runtime_snapshot.frames {
            if next == appended_ids.len() {
                break;
            }
            if runtime_frame.id != appended_ids[next] {
                continue;
            }
            if runtime_frame.visibility != FrameVisibility::Active {
                return None;
            }
            let item = runtime_frame.protocol.clone()?;
            suffix.push(crate::protocol_frames::ProtocolFrame {
                runtime_frame_id: Some(runtime_frame.id),
                source_provenance: Some(runtime_frame.provenance.clone()),
                history_index: previous.protocol_frontier_count + next,
                item,
            });
            next += 1;
        }
        (next == appended_ids.len()).then_some(suffix)
    }

    pub(super) fn active_history_items(&self) -> Vec<HistoryItem> {
        crate::protocol_frames::history_items_from_frames(&self.active_protocol_frames())
    }

    fn install_provider_usage_anchor(&mut self, usage: TokenUsageEstimate) {
        let frames = self.active_protocol_frames();
        self.provider_usage_anchor = Some(ProviderUsageAnchor {
            usage,
            protocol_frontier_count: frames.len(),
            protocol_prefix_digest: protocol_prefix_digest(&frames),
        });
    }

    /// Returns provider usage plus the local estimate for frames appended since
    /// that provider response. A stale frontier deliberately fails open.
    pub(super) fn projected_token_usage(&self) -> Option<TokenUsageEstimate> {
        let anchor = self.provider_usage_anchor.as_ref()?;
        let mut frames = self.active_protocol_frames();
        if frames.len() < anchor.protocol_frontier_count
            || protocol_prefix_digest(&frames[..anchor.protocol_frontier_count])
                != anchor.protocol_prefix_digest
        {
            return None;
        }

        crate::request_builder::project_model_images(
            &mut frames[anchor.protocol_frontier_count..],
            &self.active_model_metadata(),
        );
        let trailing_tokens = frames[anchor.protocol_frontier_count..]
            .iter()
            .map(|frame| estimate_trailing_history_item_tokens(&frame.to_history_item()))
            .sum::<u64>();
        Some(TokenUsageEstimate {
            used_tokens: anchor.usage.used_tokens.saturating_add(trailing_tokens),
            context_window_tokens: anchor.usage.context_window_tokens,
            input_tokens: anchor.usage.input_tokens.saturating_add(trailing_tokens),
            output_tokens: anchor.usage.output_tokens,
            cached_tokens: anchor.usage.cached_tokens,
        })
    }

    /// Pure active-epoch preview. The returned token is committed only after the
    /// prepared telemetry callback succeeded and immediately before transport.
    pub(super) fn prepare_active_epoch(
        &self,
        protocol: ApiProtocol,
        _turn_prelude: &[PromptMessage],
        tools: &[crate::request_builder::ToolSpec],
    ) -> Result<ActiveEpochPreparation> {
        let Some(previous) = self.active_epoch.as_ref() else {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::NoActiveEpoch,
            ));
        };
        if previous.turn_id != self.turn.turn_id {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::TurnChanged,
            ));
        }
        if previous.projection_generation != self.request_projection_generation {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::RequestProjectionChanged,
            ));
        }
        if previous.tools != tools {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::ToolDefinitionsChanged,
            ));
        }
        if previous.budget.truncated {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::TruncatedOrReselected,
            ));
        }
        let Some(mut suffix) = self.appended_protocol_frames(previous) else {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::ProtocolFrontierChanged,
            ));
        };
        if suffix.is_empty() {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::UnsupportedAppendShape,
            ));
        }
        crate::request_builder::project_model_images(&mut suffix, &self.active_model_metadata());
        if crate::protocol_frames::validate_history_items_complete(
            &crate::protocol_frames::history_items_from_frames(&suffix),
            None,
        )
        .is_err()
        {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::SuffixValidationFailed,
            ));
        }
        let suffix_tokens = suffix
            .iter()
            .map(|frame| {
                crate::request_builder::estimate_history_item_tokens(&frame.to_history_item())
            })
            .sum::<u64>();
        if previous
            .budget
            .estimated_request_tokens
            .saturating_add(suffix_tokens)
            > previous
                .budget
                .input_budget_tokens
                .saturating_add(previous.budget.estimated_tools_tokens)
        {
            return Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::BudgetRequiresColdPlan,
            ));
        }
        match self.preview_warm_active_epoch(protocol, tools, previous, &suffix) {
            Ok(preview) => Ok(ActiveEpochPreparation::Warm(preview)),
            Err(_) => Ok(ActiveEpochPreparation::ColdRequired(
                ColdRequiredReason::UnsupportedAppendShape,
            )),
        }
    }

    fn preview_active_epoch(
        &self,
        _protocol: ApiProtocol,
        turn_prelude: &[PromptMessage],
        tools: &[crate::request_builder::ToolSpec],
    ) -> Result<ActiveEpochPreview> {
        let model = self.active_model_metadata();
        let policy = ProtectedContextPolicy::from_configured_reserve(
            None,
            effective_input_budget_tokens(model.clone(), tools),
        );
        let history = self.active_history_items();
        crate::protocol_frames::validate_history_items_complete(&history, None)?;
        let snapshot = &self.runtime_snapshot;
        let planned = build_request_with_policy(
            RequestBuilderInput {
                model_id: &self.model,
                model,
                prelude: turn_prelude,
                snapshot,
                tools,
            },
            Some(policy),
        )?;
        self.active_epoch_preview_from_build(planned, tools, ActiveEpochTransition::Cold)
    }

    fn preview_warm_active_epoch(
        &self,
        _protocol: ApiProtocol,
        tools: &[crate::request_builder::ToolSpec],
        previous: &ActiveEpoch,
        suffix: &[crate::protocol_frames::ProtocolFrame],
    ) -> Result<ActiveEpochPreview> {
        let suffix_plan = crate::request_builder::prompt_plan::build_prompt_plan_suffix(
            &self.model,
            &self.runtime_snapshot,
            suffix,
            previous.committed_plan.segments.len(),
        );
        let mut plan = previous.committed_plan.clone();
        for segment in &mut plan.segments {
            segment.stability = crate::request_builder::prompt_plan::PromptSegmentStability::Stable;
        }
        for contributor in suffix_plan.contributors {
            if let Some(existing) = plan
                .contributors
                .iter_mut()
                .find(|existing| existing.id == contributor.id)
            {
                existing.segment_ids.extend(contributor.segment_ids);
            } else {
                plan.contributors.push(contributor);
            }
        }
        plan.segments.extend(suffix_plan.segments);
        for (order, contributor) in plan.contributors.iter_mut().enumerate() {
            contributor.order = order as u32;
        }
        plan.recompute_cache_metadata();

        let suffix_tokens = suffix
            .iter()
            .map(|frame| {
                crate::request_builder::estimate_history_item_tokens(&frame.to_history_item())
            })
            .sum::<u64>();
        let mut budget = previous.budget;
        budget.original_history_items = budget.original_history_items.saturating_add(suffix.len());
        budget.retained_history_items = budget.retained_history_items.saturating_add(suffix.len());
        budget.estimated_retained_history_tokens = budget
            .estimated_retained_history_tokens
            .saturating_add(suffix_tokens);
        budget.estimated_protected_tokens = budget
            .estimated_protected_tokens
            .saturating_add(suffix_tokens);
        budget.estimated_unaddressable_protected_tokens = budget
            .estimated_unaddressable_protected_tokens
            .saturating_add(suffix_tokens);
        budget.truncated = false;

        let rebuilt = build_request_from_selected_prompt(SelectedPromptRequestInput {
            prompt_plan: plan,
            budget,
        })?;
        let observation = observe_logical_request(&rebuilt);
        if self.resolved_model_route.is_none() {
            ensure!(
                observation.units.len() >= previous.observation.units.len()
                    && observation.units[..previous.observation.units.len()]
                        == previous.observation.units[..],
                "active epoch committed provider units are not an exact prefix"
            );
            ensure!(
                observation.cohort.request_shape_digest == previous.request_shape_digest,
                "active epoch request shape changed while rebuilding"
            );
        }
        self.active_epoch_preview_from_build(
            rebuilt,
            tools,
            ActiveEpochTransition::Append {
                added: suffix.len(),
            },
        )
    }

    fn active_epoch_preview_from_build(
        &self,
        build: crate::request_builder::BuildResult,
        tools: &[crate::request_builder::ToolSpec],
        _transition: ActiveEpochTransition,
    ) -> Result<ActiveEpochPreview> {
        let observation = observe_logical_request(&build);
        let committed_plan = build.prompt_plan.clone();
        let budget = build.budget;
        Ok(ActiveEpochPreview {
            build,
            epoch: ActiveEpoch {
                turn_id: self.turn.turn_id,
                request_shape_digest: observation.cohort.request_shape_digest.clone(),
                committed_plan,
                tools: tools.to_vec(),
                protocol_frontier_count: self.protocol_append_state.frame_count(),
                protocol_frontier_token: self.protocol_append_state.frontier_token(),
                protocol_append_generation: self.protocol_append_state.generation(),
                observation,
                projection_generation: self.request_projection_generation,
                budget,
            },
            transition: _transition,
        })
    }

    fn commit_active_epoch(&mut self, preview: ActiveEpochPreview) {
        self.active_epoch = Some(preview.epoch);
    }

    fn commit_resolved_active_epoch(
        &mut self,
        mut preview: ActiveEpochPreview,
        observation: crate::request_builder::LogicalRequestObservation,
    ) -> Result<()> {
        if matches!(preview.transition, ActiveEpochTransition::Append { .. })
            && let Some(previous) = self.active_epoch.as_ref()
        {
            ensure!(
                observation.units.len() >= previous.observation.units.len()
                    && observation.units[..previous.observation.units.len()]
                        == previous.observation.units[..],
                "active epoch committed resolved wire units are not an exact prefix"
            );
            ensure!(
                observation.cohort.request_shape_digest == previous.request_shape_digest,
                "active epoch resolved request shape changed while rebuilding"
            );
        }
        preview.epoch.request_shape_digest = observation.cohort.request_shape_digest.clone();
        preview.epoch.observation = observation;
        self.commit_active_epoch(preview);
        Ok(())
    }

    pub fn new(
        model: impl Into<String>,
        max_iterations: impl Into<Option<usize>>,
        max_tool_calls: impl Into<Option<usize>>,
    ) -> Self {
        let max_iterations = max_iterations.into();
        let max_tool_calls = max_tool_calls.into();
        let model = model.into();
        Self {
            model: model.clone(),
            subagents_policy: crate::config::SubagentsConfig::default(),
            primary_route: None,
            default_protocol: ApiProtocol::Responses,
            model_protocols: HashMap::new(),
            model_catalog: HashMap::new(),
            session_reasoning_efforts: HashMap::new(),
            prelude: default_agent_prelude(),
            runtime_snapshot: Agent::fresh_runtime_snapshot(&model),
            protocol_append_state: crate::protocol_frames::ProtocolAppendState::empty(),
            tools: {
                let mut tools = ToolRegistry::default_tools();
                crate::tool::memory::register(&mut tools);
                tools
            },
            skill_registry: None,
            skill_cards: Vec::new(),
            subagent_delegate: None,
            subagent_child_factory: None,
            primary_route_factory: None,
            question_handler: None,
            auto_review_service: None,
            historian_runtime: None,
            last_historian_work: None,
            history_budget_limit: None,
            permission_session: Arc::new(Mutex::new(PermissionSessionState::default())),
            subagent_path_scope: None,
            compaction_config: CompactionConfig::default(),
            retry_config: RetryConfig::default(),
            tool_timeout_secs: Some(60),
            can_background_shell: true,
            fake_client: None,
            fake_installation_id: crate::fake::synthetic_installation_id(),
            fake_config: crate::config::FakeConfig::default(),
            fake_identity: None,
            fake_context_cache: std::sync::Mutex::new(None),
            resolved_model_route: None,
            resolved_runtime_catalog: None,
            retained_route_preparations: HashMap::new(),
            turn: TurnRuntimeState::default(),
            pending_redaction_enabled: None,
            next_turn_id: 0,
            max_iterations,
            max_tool_calls,
            context_scope_state: Arc::new(std::sync::Mutex::new(ContextScopeState::default())),
            runtime_snapshot_provider: None,
            turn_continuation_provider: None,
            member_message_recorder: None,
            member_message_start: false,
            logical_request_observations: LogicalRequestObservationTracker::default(),
            active_epoch: None,
            provider_usage_anchor: None,
            request_projection_generation: 0,
            pressure_compaction_suppressed: false,
            fast_mode: None,
        }
    }

    /// Loads global configuration instructions, then the nearest repository's
    /// `AGENTS.md` chain. Project instructions are appended after global ones.
    pub fn load_instruction_files_from(
        &mut self,
        config_dir: &Path,
        current_dir: &Path,
    ) -> Result<()> {
        self.load_instruction_file(&config_dir.join("AGENTS.md"))?;
        self.load_workspace_instructions_from(current_dir)
    }

    /// Discovers the nearest repository root and loads its `AGENTS.md` chain.
    pub fn load_workspace_instructions_from(&mut self, current_dir: &Path) -> Result<()> {
        let workspace_root = current_dir
            .ancestors()
            .find(|ancestor| ancestor.join(".git").exists())
            .unwrap_or(current_dir);
        self.load_workspace_instructions(workspace_root, current_dir)
    }

    /// Loads `AGENTS.md` files from the workspace root through the current directory.
    /// Later files are appended after earlier files so deeper instructions take precedence.
    pub fn load_workspace_instructions(
        &mut self,
        workspace_root: &Path,
        current_dir: &Path,
    ) -> Result<()> {
        let workspace_root = workspace_root.canonicalize().with_context(|| {
            format!(
                "failed to resolve workspace root {}",
                workspace_root.display()
            )
        })?;
        let current_dir = current_dir.canonicalize().with_context(|| {
            format!(
                "failed to resolve current directory {}",
                current_dir.display()
            )
        })?;
        let relative_current_dir =
            current_dir.strip_prefix(&workspace_root).with_context(|| {
                format!(
                    "current directory {} is outside workspace root {}",
                    current_dir.display(),
                    workspace_root.display()
                )
            })?;

        let mut directories = vec![workspace_root.clone()];
        let mut directory = workspace_root;
        for component in relative_current_dir.components() {
            directory.push(component);
            directories.push(directory.clone());
        }

        for directory in directories {
            self.load_instruction_file(&directory.join("AGENTS.md"))?;
        }

        Ok(())
    }

    fn load_instruction_file(&mut self, path: &Path) -> Result<()> {
        if !path.is_file() {
            return Ok(());
        }
        let path = path
            .canonicalize()
            .with_context(|| format!("failed to resolve {}", path.display()))?;
        let marker = format!("来自 {} 的指令：\n", path.display());
        if self
            .prelude
            .iter()
            .any(|message| message.text.starts_with(&marker))
        {
            return Ok(());
        }
        let content = std::fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        self.prelude
            .push(PromptMessage::system(format!("{marker}{content}")));
        self.invalidate_request_projection();
        Ok(())
    }

    pub fn set_fast_mode(&mut self, fast_mode: Arc<crate::fast_mode::FastMode>) {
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

    pub(crate) fn set_fake_client(&mut self, client: Option<crate::fake::FakeClient>) {
        self.fake_client = client;
        // A declared installation id wins over the seed value, so enabling the
        // fake mid-session picks up `[fake]` as well.
        let installation_id = self
            .fake_config
            .identity
            .installation_id
            .clone()
            .unwrap_or_else(|| self.fake_installation_id.clone());
        self.fake_identity = client.map(|_| crate::fake::FakeIdentity::new(installation_id));
        self.clear_fake_context_cache();
    }

    pub(crate) fn fake_client(&self) -> Option<crate::fake::FakeClient> {
        self.fake_client
    }

    /// Installs the declared `[fake]` values. Called at startup and on
    /// configuration reload; identity stays frozen for the session while these
    /// values are re-resolved on every turn.
    pub(crate) fn set_fake_config(&mut self, config: crate::config::FakeConfig) {
        self.fake_config = config;
        self.clear_fake_context_cache();
    }

    pub(crate) fn fake_config(&self) -> &crate::config::FakeConfig {
        &self.fake_config
    }

    /// Resolves this turn's disguise for the request's route, once per turn.
    pub(crate) fn fake_context_for(
        &self,
        protocol: &crate::model_runtime::ProtocolId,
    ) -> Option<crate::fake::FakeRequestContext> {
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
            crate::fake::FakeProfile::Anthropic => crate::fake::FakeRequestContext::Claude(
                identity.claude_turn_context(&self.fake_config, self.permission_mode()),
            ),
            crate::fake::FakeProfile::Codex => crate::fake::FakeRequestContext::Codex(
                identity.turn_context(&self.fake_config, None),
            ),
            crate::fake::FakeProfile::Antigravity => crate::fake::FakeRequestContext::Antigravity(
                identity.antigravity_turn_context(&self.fake_config),
            ),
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

    pub fn fast_mode(&self) -> Option<&Arc<crate::fast_mode::FastMode>> {
        self.fast_mode.as_ref()
    }

    #[cfg(test)]
    pub fn fast_mode_enabled(&self) -> bool {
        self.fast_mode
            .as_ref()
            .is_some_and(|fast_mode| fast_mode.enabled())
    }

    pub(crate) fn set_fast_mode_tier(&self, tier: Option<crate::fast_mode::FastModeTier>) -> bool {
        let Some(fast_mode) = self.fast_mode.as_ref() else {
            return false;
        };
        match tier {
            Some(tier) if !self.fast_mode_tier_supported(tier) => false,
            _ => fast_mode.set(tier),
        }
    }

    pub(crate) fn toggle_fast_mode(&self) -> crate::fast_mode::FastModeToggle {
        let Some(fast_mode) = self.fast_mode.as_ref() else {
            return crate::fast_mode::FastModeToggle::Unavailable;
        };
        if fast_mode.tier().is_none()
            && !self.fast_mode_tier_supported(crate::fast_mode::FastModeTier::Fast)
        {
            return crate::fast_mode::FastModeToggle::Unavailable;
        }
        fast_mode.toggle()
    }

    fn fast_mode_tier_supported(&self, tier: crate::fast_mode::FastModeTier) -> bool {
        self.resolved_model_route().is_some_and(|route| {
            crate::model_runtime::service_tier::supports_fast_mode(route, tier)
        })
    }

    fn fast_mode_supported_for(&self, model_id: &str) -> Option<bool> {
        let tier = self.fast_mode.as_ref()?.tier()?;
        let route = ModelRoute::new(self.primary_route.as_ref()?.provider.clone(), model_id);
        self.resolved_model_route_for(&route)
            .map(|route| crate::model_runtime::service_tier::supports_fast_mode(&route, tier))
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

    pub(crate) fn prepare_fast_disable_for_route(
        &self,
        route: Option<&ResolvedModelRoute>,
    ) -> Option<crate::fast_mode::PreparedFastModeDisable> {
        let mode = self.fast_mode.as_ref()?;
        let tier = mode.tier()?;
        if crate::model_runtime::service_tier::supports_fast_mode(route?, tier) {
            return None;
        }
        mode.prepare_disable()
    }

    /// Returns whether request preparation auto-disabled Fast Mode.
    pub(crate) fn prepare_fast_mode_for_request(&mut self) -> Result<bool> {
        self.auto_disable_fast_mode_for_model(&self.model)
    }

    pub fn set_model_catalog(&mut self, catalog: HashMap<String, ModelRequestMetadata>) {
        self.model_catalog = catalog;
        self.invalidate_request_projection();
    }

    pub fn set_default_protocol(&mut self, protocol: ApiProtocol) {
        self.default_protocol = protocol;
        self.invalidate_request_projection();
    }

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

    pub(crate) fn subagents_policy(&self) -> &crate::config::SubagentsConfig {
        &self.subagents_policy
    }

    pub(crate) fn set_subagents_policy(&mut self, policy: crate::config::SubagentsConfig) {
        let swarm_prelude = DEFAULT_AGENT_PRELUDE.replace(
            "保持委派受控：避免递归委派，避免不必要的多智能体编排",
            "保持委派受控：按递归深度和并发上限委派，避免不必要的多智能体编排",
        );
        for message in &mut self.prelude {
            if message.text == DEFAULT_AGENT_PRELUDE || message.text == swarm_prelude {
                message.text = match policy.mode {
                    crate::config::SubagentMode::Expert => DEFAULT_AGENT_PRELUDE.into(),
                    crate::config::SubagentMode::Swarm => swarm_prelude.clone(),
                };
            }
        }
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
                        crate::model_runtime::service_tier::service_tier_for_fast_mode(route, tier)
                    }
                    None => crate::model_runtime::service_tier::off_for_fast_mode(route),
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
    #[cfg(test)]
    fn current_turn_id(&self) -> u64 {
        self.turn.turn_id
    }

    #[cfg(test)]
    fn todos(&self) -> &[TodoItem] {
        &self.runtime_snapshot.workflow.todos
    }

    #[cfg(test)]
    fn auto_continue(&self) -> &AutoContinueState {
        &self.runtime_snapshot.workflow.auto_continue
    }

    #[cfg(test)]
    pub(crate) fn tool_definitions_for_test(&self) -> Vec<crate::request_builder::ToolSpec> {
        self.tool_definitions()
    }

    pub fn permission_mode(&self) -> PermissionMode {
        self.permission_session
            .lock()
            .expect("permission session poisoned")
            .mode()
    }

    pub fn set_permission_mode(&mut self, mode: PermissionMode) {
        self.permission_session
            .lock()
            .expect("permission session poisoned")
            .set_mode(mode);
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

    #[allow(dead_code)]
    pub fn resolved_model_route(&self) -> Option<&Arc<ResolvedModelRoute>> {
        self.resolved_model_route.as_ref()
    }

    pub fn route_display_name(&self) -> String {
        self.primary_route()
            .map_or_else(|| self.model().to_string(), ModelRoute::display_name)
    }

    pub fn set_primary_route(&mut self, route: ModelRoute) {
        self.primary_route = Some(route);
        self.invalidate_request_projection();
    }

    #[allow(dead_code)]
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

    pub fn session_token_usage(&self) -> Result<TokenUsageEstimate> {
        self.candidate_session_token_usage(&self.model, &self.runtime_snapshot)
    }

    /// Estimate the live session's context usage and prompt composition for UI display
    /// without rejecting over-budget target models (e.g. switching from a larger window
    /// to a smaller one before compacting). Returns `Ok(None)` for empty sessions.
    pub(crate) fn active_session_token_usage_with_composition(
        &self,
    ) -> Result<Option<(TokenUsageEstimate, Vec<PromptCompositionEntry>)>> {
        if !self
            .runtime_snapshot
            .frames
            .iter()
            .any(|frame| frame.visibility == FrameVisibility::Active && frame.protocol.is_some())
        {
            return Ok(None);
        }
        let build = self.build_candidate_session_request_with_route(
            &self.model,
            &self.model_catalog,
            self.resolved_model_route
                .as_deref()
                .filter(|route| route.model == self.model),
            &self.runtime_snapshot,
            false,
        )?;
        let usage = TokenUsageEstimate {
            used_tokens: build.budget.estimated_request_tokens,
            context_window_tokens: build.budget.context_window_tokens,
            input_tokens: build.budget.estimated_request_tokens,
            output_tokens: 0,
            cached_tokens: 0,
        };
        let composition = build
            .prompt_plan
            .composition(build.budget.estimated_tools_tokens);
        Ok(Some((usage, composition)))
    }

    /// Estimate selected content without decoding attachments or validating a
    /// wire request. Those checks belong to actual request preparation.
    pub(crate) fn candidate_session_usage_with_composition(
        &self,
        model_id: &str,
        runtime_snapshot: &RuntimeSnapshot,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        let build = self.build_candidate_session_request(model_id, runtime_snapshot)?;
        let usage = TokenUsageEstimate {
            used_tokens: build.budget.estimated_request_tokens,
            context_window_tokens: build.budget.context_window_tokens,
            input_tokens: build.budget.estimated_request_tokens,
            output_tokens: 0,
            cached_tokens: 0,
        };
        let composition = build
            .prompt_plan
            .composition(build.budget.estimated_tools_tokens);
        Ok((usage, composition))
    }

    /// Estimate a prospective session request without changing this agent's
    /// selected model, history, runtime snapshot, or turn state.
    pub(crate) fn candidate_session_token_usage(
        &self,
        model_id: &str,
        runtime_snapshot: &RuntimeSnapshot,
    ) -> Result<TokenUsageEstimate> {
        self.candidate_session_usage_with_composition(model_id, runtime_snapshot)
            .map(|(usage, _)| usage)
    }

    fn candidate_session_usage_with_route(
        &self,
        route: &ModelRoute,
        model_catalog: &HashMap<String, ModelRequestMetadata>,
        runtime_route: Option<&ResolvedModelRoute>,
        runtime_snapshot: &RuntimeSnapshot,
    ) -> Result<(TokenUsageEstimate, Vec<PromptCompositionEntry>)> {
        let build = self.build_candidate_session_request_with_route(
            &route.model,
            model_catalog,
            runtime_route,
            runtime_snapshot,
            true,
        )?;
        let usage = TokenUsageEstimate {
            used_tokens: build.budget.estimated_request_tokens,
            context_window_tokens: build.budget.context_window_tokens,
            input_tokens: build.budget.estimated_request_tokens,
            output_tokens: 0,
            cached_tokens: 0,
        };
        let composition = build
            .prompt_plan
            .composition(build.budget.estimated_tools_tokens);
        Ok((usage, composition))
    }

    fn build_candidate_session_request(
        &self,
        model_id: &str,
        runtime_snapshot: &RuntimeSnapshot,
    ) -> Result<crate::request_builder::BuildResult> {
        self.build_candidate_session_request_with_route(
            model_id,
            &self.model_catalog,
            self.resolved_model_route
                .as_deref()
                .filter(|route| route.model == model_id),
            runtime_snapshot,
            true,
        )
    }

    fn build_candidate_session_request_with_route(
        &self,
        model_id: &str,
        model_catalog: &HashMap<String, ModelRequestMetadata>,
        runtime_route: Option<&ResolvedModelRoute>,
        runtime_snapshot: &RuntimeSnapshot,
        enforce_budget: bool,
    ) -> Result<crate::request_builder::BuildResult> {
        let mut model = model_catalog
            .get(model_id)
            .cloned()
            .unwrap_or(ModelRequestMetadata {
                context_window: None,
                max_output_tokens: None,
                supports_tools: true,
                supports_reasoning: false,
                parallel_tool_calls: true,
                ..Default::default()
            });
        if let Some(route) = runtime_route {
            model.supports_input_images = route.capabilities.input_images;
        }
        let mut tools = self.tools.specs();
        tools.retain(|spec| !is_subagent_tool_name(&spec.name));
        tools.extend(
            self.subagent_tool_specs()
                .into_iter()
                .filter(|spec| is_executable_tool(self, &spec.name)),
        );
        if self.subagent_delegate.is_some() {
            tools.extend(subagent_control_tool_specs(self.subagents_policy().mode));
        }
        let policy = ProtectedContextPolicy::from_configured_reserve(
            None,
            effective_input_budget_tokens(model.clone(), &tools),
        );
        let fake_protocol = runtime_route.map(|route| &route.protocol_id);
        let runtime_message = runtime_context_message(
            fake_protocol
                .and_then(|p| fake_codex_context(self, p))
                .as_ref(),
        );
        let skill_message = self.skill_prelude_message();
        let mut prelude = self.prelude.clone();
        if let Some(protocol) = fake_protocol {
            prepend_fake_claude_client_blocks(self, protocol, &mut prelude);
        }
        prelude.push(runtime_message);
        if let Some(message) = skill_message {
            prelude.push(message);
        }
        let input = RequestBuilderInput {
            model_id,
            model,
            prelude: &prelude,
            snapshot: runtime_snapshot,
            tools: &tools,
        };
        let build = if enforce_budget {
            build_request_with_policy(input, Some(policy))?
        } else {
            build_request_for_usage_estimate(input, Some(policy))?
        };
        Ok(build)
    }

    pub(crate) fn mark_member_message_start(&mut self) {
        self.member_message_start = true;
    }

    pub(crate) fn take_initial_member_message(&mut self) -> Result<Option<String>> {
        if !std::mem::take(&mut self.member_message_start) {
            return Ok(None);
        }
        self.take_member_message()?
            .map(Some)
            .ok_or_else(|| anyhow!("member message run has no pending work"))
    }

    pub(crate) fn set_member_message_recorder(
        &mut self,
        recorder: Arc<dyn Fn(&str) -> Result<()> + Send + Sync>,
    ) {
        self.member_message_recorder = Some(recorder);
    }

    pub(crate) fn prepare_subagent_runtime(&self) -> Result<()> {
        if let Some(delegate) = &self.subagent_delegate {
            delegate.prepare(self)?;
        }
        Ok(())
    }

    pub(crate) fn has_member_message(&self) -> Result<bool> {
        self.subagent_delegate
            .as_ref()
            .map(|delegate| delegate.has_user_message())
            .transpose()
            .map(|value| value.unwrap_or(false))
    }

    pub(crate) fn take_member_message(&self) -> Result<Option<String>> {
        self.subagent_delegate
            .as_ref()
            .map(|delegate| delegate.take_user_message())
            .transpose()
            .map(Option::flatten)
    }

    pub(crate) fn delegation_scope(&self) -> Option<&SubagentPathScope> {
        self.subagent_path_scope.as_deref()
    }

    pub(crate) fn child_delegate(
        &self,
        transcript: Arc<Mutex<crate::transcript::TranscriptRecorder>>,
    ) -> Result<Arc<dyn SubagentDelegate>> {
        self.subagent_delegate
            .as_ref()
            .ok_or_else(|| anyhow!("recursive delegation is unavailable in this runtime"))?
            .for_child(transcript)
    }

    pub(crate) fn permits_delegation_write(&self) -> bool {
        self.tools.scope() == crate::permission::ToolScope::FullAccess
    }

    #[cfg(test)]
    pub fn tool_scope(&self) -> ToolScope {
        self.tools.scope()
    }

    #[cfg(test)]
    pub(crate) fn max_tool_calls_limit(&self) -> Option<usize> {
        self.max_tool_calls
    }

    #[cfg(test)]
    pub(crate) fn max_iterations_limit(&self) -> Option<usize> {
        self.max_iterations
    }

    pub fn set_model(&mut self, model: impl Into<String>) {
        self.model = model.into();
        self.runtime_snapshot.latest_model = Some(self.model.clone());
        self.clear_provider_usage_anchor();
        self.invalidate_request_projection();
    }

    pub(crate) fn set_model_route_authority(
        &mut self,
        route: ModelRoute,
        resolved_route: Arc<ResolvedModelRoute>,
    ) {
        self.primary_route = Some(route.clone());
        self.resolved_model_route = Some(Arc::clone(&resolved_route));
        self.set_model(route.model);
    }

    #[allow(dead_code)]
    pub fn apply_route(
        &mut self,
        route: ModelRoute,
        default_protocol: ApiProtocol,
        model_protocols: HashMap<String, ApiProtocol>,
        model_catalog: HashMap<String, ModelRequestMetadata>,
        retry_config: RetryConfig,
    ) {
        self.apply_route_with_runtime_route(
            route,
            default_protocol,
            model_protocols,
            model_catalog,
            retry_config,
            None,
            None,
        );
    }

    fn apply_route_with_runtime_route(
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
        self.primary_route = Some(route.clone());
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
        let metadata = self.active_model_metadata();
        let selectable = metadata.selectable_reasoning_efforts();
        if selectable.is_empty() {
            bail!(
                "model '{}' does not support configurable reasoning",
                self.model
            );
        }
        if !metadata.allows_reasoning_effort(&effort) {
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
        self.session_reasoning_efforts
            .insert(self.active_reasoning_effort_key(), effort);
        self.invalidate_request_projection();
        Ok(())
    }

    #[allow(dead_code)]
    pub fn restore_transcript_messages(&mut self, messages: Vec<ConversationMessage>) {
        let history = messages
            .into_iter()
            .map(|message| match message.role {
                ConversationRole::User => HistoryItem::user(message.content),
                ConversationRole::Assistant => HistoryItem::assistant(message.content),
                ConversationRole::Summary => HistoryItem::context_summary(message.content),
            })
            .collect::<Vec<_>>();
        let frames = crate::protocol_frames::history_items_to_frames(&history);
        self.runtime_snapshot = self
            .rebuilt_runtime_snapshot_from_protocol_frames(&frames, 0, &[])
            .expect("restored transcript messages should remain protocol-compatible");
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            None,
        )
        .expect("restored transcript protocol state is valid");
        self.invalidate_request_projection();
        self.runtime_snapshot.workflow = crate::workflow_state::WorkflowState::default();
        self.clear_resume_proc_local();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn restore_session_context(
        &mut self,
        messages: Vec<ConversationMessage>,
        max_turn_id: u64,
    ) -> Result<()> {
        let history = messages
            .into_iter()
            .map(|message| match message.role {
                ConversationRole::User => HistoryItem::user(message.content),
                ConversationRole::Assistant => HistoryItem::assistant(message.content),
                ConversationRole::Summary => HistoryItem::context_summary(message.content),
            })
            .collect();
        self.restore_session_history(history, max_turn_id)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn restore_session_history(
        &mut self,
        history: Vec<HistoryItem>,
        max_turn_id: u64,
    ) -> Result<()> {
        let transcript = crate::protocol_frames::analyze_history_items(&history, None)?;
        let mut runtime_snapshot =
            self.rebuilt_runtime_snapshot_from_protocol_frames(&transcript.frames, 0, &[])?;
        runtime_snapshot.current_turn_id = Some(max_turn_id);
        runtime_snapshot.workflow = crate::workflow_state::WorkflowState::default();

        self.runtime_snapshot = runtime_snapshot;
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            None,
        )?;
        self.invalidate_request_projection();
        self.next_turn_id = max_turn_id;
        self.turn = TurnRuntimeState::default();
        self.clear_resume_proc_local();
        Ok(())
    }

    /// Discard all state that belongs to the current session before creating a
    /// new one. Unlike compatibility rebuilds used by restore and checkout,
    /// this deliberately does not preserve runtime snapshot metadata.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn reset_for_new_session(&mut self) {
        self.runtime_snapshot = Self::fresh_runtime_snapshot(&self.model);
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::empty();
        self.turn = TurnRuntimeState::default();
        self.next_turn_id = 0;
        self.clear_resume_proc_local();
        if let Ok(mut permissions) = self.permission_session.lock() {
            permissions.clear_grants();
        }
    }

    /// Validate and normalize a restore package without mutating the live agent.
    ///
    /// Callers that commit durable state must perform this validation before the
    /// commit, then use [`Self::install_validated_runtime_snapshot`] afterwards.
    /// RuntimeSnapshot is the single source of truth: validate its own active
    /// protocol stream, not some external frame list that the caller might
    /// hand in but never install.
    pub fn validate_runtime_snapshot_restore(
        &self,
        mut runtime_snapshot: RuntimeSnapshot,
    ) -> Result<RuntimeSnapshot> {
        reconcile_snapshot_skill_material(&mut runtime_snapshot)?;
        ensure_active_protocol_source_spans(&mut runtime_snapshot);

        let frames = runtime_snapshot.active_protocol_frames();
        let history = crate::protocol_frames::history_items_from_frames(&frames);
        crate::protocol_frames::analyze_history_items(&history, None)?;
        if runtime_snapshot.latest_model.is_none() {
            runtime_snapshot.latest_model = Some(self.model.clone());
        }
        Ok(runtime_snapshot)
    }

    /// Install a package previously accepted by
    /// [`Self::validate_runtime_snapshot_restore`]. This mutation is infallible.
    pub fn install_validated_runtime_snapshot(&mut self, runtime_snapshot: RuntimeSnapshot) {
        let restored_turn_id = runtime_snapshot.current_turn_id.unwrap_or_default();
        let current_turn_start_index =
            Self::current_turn_start_index_for_snapshot(&runtime_snapshot);
        self.turn = TurnRuntimeState::default();
        self.turn.current_turn_start_index = current_turn_start_index;
        self.runtime_snapshot = runtime_snapshot;
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            current_turn_start_index,
        )
        .expect("validated runtime snapshot protocol state is valid");
        self.next_turn_id = self.next_turn_id.max(restored_turn_id);
        self.clear_resume_proc_local();
    }

    fn current_turn_start_index_for_snapshot(snapshot: &RuntimeSnapshot) -> Option<usize> {
        snapshot.active_protocol_frames().iter().position(|frame| {
            frame
                .runtime_frame_id
                .is_some_and(|id| snapshot.compaction.turn_protected_frame_ids.contains(&id))
        })
    }

    pub fn restore_runtime_snapshot(&mut self, runtime_snapshot: RuntimeSnapshot) -> Result<()> {
        let runtime_snapshot = self.validate_runtime_snapshot_restore(runtime_snapshot)?;
        self.install_validated_runtime_snapshot(runtime_snapshot);
        Ok(())
    }

    pub fn restore_turn_sequence(&mut self, max_turn_id: u64) {
        self.next_turn_id = self.next_turn_id.max(max_turn_id);
    }

    /// Commit a snapshot for a wholly new session.  Unlike ordinary restores,
    /// the turn sequence must not retain an id from the abandoned session.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn restore_new_session_runtime_snapshot(
        &mut self,
        runtime_snapshot: RuntimeSnapshot,
        max_turn_id: u64,
    ) -> Result<()> {
        let runtime_snapshot = self.validate_runtime_snapshot_restore(runtime_snapshot)?;
        self.prepare_new_session_permission_reset()?;
        self.install_new_session_runtime_snapshot(runtime_snapshot, max_turn_id);
        Ok(())
    }

    pub(crate) fn prepare_new_session_permission_reset(&self) -> Result<()> {
        drop(
            self.permission_session
                .lock()
                .map_err(|_| anyhow!("permission session poisoned"))?,
        );
        Ok(())
    }

    pub(crate) fn install_new_session_runtime_snapshot(
        &mut self,
        runtime_snapshot: RuntimeSnapshot,
        max_turn_id: u64,
    ) {
        self.install_validated_runtime_snapshot(runtime_snapshot);
        self.permission_session
            .lock()
            .expect("permission session was validated before new-session install")
            .clear_grants();
        self.next_turn_id = max_turn_id;
    }

    #[cfg(test)]
    pub(crate) fn install_provider_usage_anchor_for_test(&mut self, usage: TokenUsageEstimate) {
        self.install_provider_usage_anchor(usage);
    }

    #[cfg(test)]
    pub(crate) fn provider_usage_anchor_for_test(&self) -> Option<TokenUsageEstimate> {
        self.provider_usage_anchor
            .as_ref()
            .map(|anchor| anchor.usage)
    }

    #[cfg(test)]
    pub(crate) fn has_set_logical_request_observation_for_test(&self) -> bool {
        self.logical_request_observations.previous.is_some()
    }

    #[cfg(test)]
    pub(crate) fn runtime_snapshot_for_test(&self) -> &RuntimeSnapshot {
        &self.runtime_snapshot
    }

    #[cfg(test)]
    pub(crate) fn history_for_test(&self) -> Vec<HistoryItem> {
        self.active_history_items()
    }

    /// The assistant's most recent narration, which is what the requester last
    /// made visible. Reasoning is not narration and stays out of it.
    pub fn last_visible_assistant_text(&self) -> Option<String> {
        self.active_history_items()
            .into_iter()
            .rev()
            .find_map(|item| match item {
                item @ HistoryItem::AssistantTurn { .. } => {
                    let text = item.assistant_text()?;
                    (!text.trim().is_empty()).then_some(text)
                }
                _ => None,
            })
    }

    #[cfg(test)]
    pub(crate) fn protocol_frames_for_test(&self) -> Vec<crate::protocol_frames::ProtocolFrame> {
        self.active_protocol_frames()
    }

    #[allow(dead_code)]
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

    /// Unregister a dynamically owned tool, such as an MCP tool for a server
    /// that has just been disabled. Default tools are otherwise unchanged.
    pub fn unregister_tool(&mut self, name: &str) -> bool {
        let removed = self.tools.remove(name);
        if removed {
            self.invalidate_request_projection();
        }
        removed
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
        self.skill_registry = Some(registry.clone());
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
        self.auto_review_service = service;
    }

    pub(crate) async fn resolve_auto_permission(
        &self,
        request: PermissionRequest,
        user_goal: Option<String>,
    ) -> Result<AutoReviewResolution> {
        let Some(service) = self.auto_review_service.as_ref() else {
            bail!("auto permission mode requires a reviewer service");
        };
        service.review(self, request, user_goal).await
    }

    /// Accounts for one auto-reviewer `ask_user` on this call and reports the
    /// ladder round it lands on.
    pub(crate) fn auto_review_round(&self, tool: &str, args: &Value) -> Result<AutoReviewRound> {
        Ok(self
            .permission_session
            .lock()
            .map_err(|_| anyhow!("permission session poisoned"))?
            .auto_review_round(tool, args))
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

    pub fn set_context_scope_state(
        &mut self,
        context_scope_state: Arc<std::sync::Mutex<ContextScopeState>>,
    ) {
        self.context_scope_state = context_scope_state;
    }

    pub(crate) fn set_runtime_snapshot_provider(&mut self, provider: RuntimeSnapshotProvider) {
        self.runtime_snapshot_provider = Some(provider);
        self.invalidate_request_projection();
    }

    pub(crate) fn has_runtime_snapshot_provider(&self) -> bool {
        self.runtime_snapshot_provider.is_some()
    }

    pub(crate) fn clear_runtime_snapshot_provider(&mut self) {
        self.runtime_snapshot_provider = None;
        self.invalidate_request_projection();
    }

    pub(crate) fn turn_continuation_provider_guard(
        &mut self,
        provider: TurnContinuationProvider,
    ) -> TurnContinuationProviderGuard<'_> {
        TurnContinuationProviderGuard::install(self, Some(provider))
    }

    async fn drain_turn_continuations<E, Efut>(&mut self, _on_event: &mut E) -> Result<bool>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        let mut messages = self
            .turn_continuation_provider
            .as_ref()
            .map(|provider| provider())
            .transpose()?
            .unwrap_or_default();
        if let Some(delegate) = &self.subagent_delegate {
            messages.extend(delegate.take_completed()?.into_iter().map(|result| {
                PendingTurnContinuation {
                    result: Some(result),
                    resume: true,
                }
            }));
        }
        self.apply_turn_continuations(messages)
    }

    pub(crate) fn apply_turn_continuations(
        &mut self,
        messages: Vec<PendingTurnContinuation>,
    ) -> Result<bool> {
        if messages.is_empty() {
            return Ok(false);
        }
        self.reload_runtime_snapshot_from_provider()?;
        self.apply_turn_continuation_effects(&messages);
        Ok(messages.iter().any(|message| message.resume))
    }

    fn apply_turn_continuation_effects(&mut self, messages: &[PendingTurnContinuation]) {
        for message in messages {
            if let Some(result) = &message.result {
                self.record_background_subagent_effects(result);
            }
        }
    }

    // The Agent retains no checkpoint candidate or production control state.
    pub(crate) fn clear_logical_checkpoint_candidate_provider(&mut self) {}

    pub(super) fn reload_runtime_snapshot_from_provider(&mut self) -> Result<()> {
        let provider = self.runtime_snapshot_provider.as_ref().ok_or_else(|| {
            anyhow!("canonical runtime reload requires a runtime snapshot provider")
        })?;
        let mut snapshot = provider().context("failed to project runtime snapshot for reload")?;
        reconcile_snapshot_skill_material(&mut snapshot)?;
        ensure_active_protocol_source_spans(&mut snapshot);
        let protocol_frames = snapshot.active_protocol_frames();
        let history = crate::protocol_frames::history_items_from_frames(&protocol_frames);
        crate::protocol_frames::analyze_history_items(&history, None)?;
        let current_turn_start_index = protocol_frames.iter().position(|frame| {
            frame
                .runtime_frame_id
                .is_some_and(|id| snapshot.compaction.turn_protected_frame_ids.contains(&id))
        });
        let restored_turn_id = snapshot.current_turn_id.unwrap_or_default();

        self.runtime_snapshot = snapshot;
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            current_turn_start_index,
        )?;
        self.turn.current_turn_start_index = current_turn_start_index;
        self.next_turn_id = self.next_turn_id.max(restored_turn_id);
        self.clear_resume_proc_local();
        Ok(())
    }

    /// Replace the active runtime with the provider's canonical projection.
    /// Unlike refresh, a context scope transition must not retain frames,
    /// contributors, or protocol identity from the outgoing scope.
    #[cfg(test)]
    fn replace_runtime_snapshot_from_provider(&mut self) -> Result<()> {
        let provider = self.runtime_snapshot_provider.as_ref().ok_or_else(|| {
            anyhow!("successful context scope transition requires a runtime snapshot provider")
        })?;
        let mut snapshot = provider().context("failed to project replacement runtime snapshot")?;
        reconcile_snapshot_skill_material(&mut snapshot)?;
        ensure_active_protocol_source_spans(&mut snapshot);
        let protocol_frames = snapshot.active_protocol_frames();
        let history = crate::protocol_frames::history_items_from_frames(&protocol_frames);
        crate::protocol_frames::analyze_history_items(&history, None)?;
        // Scope transitions adopt the provider wholesale (history included).
        // No multi-authority payload equality checks: provider is the new live
        // history for this path only.

        let restored_turn_id = snapshot.current_turn_id.unwrap_or_default();

        self.turn = TurnRuntimeState::default();
        self.runtime_snapshot = snapshot;
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            None,
        )?;
        self.next_turn_id = self.next_turn_id.max(restored_turn_id);
        self.clear_resume_proc_local();
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn history_items(&self) -> Vec<HistoryItem> {
        self.active_history_items()
    }

    /// Test-only seed that installs a history as the live snapshot authority.
    #[cfg(test)]
    pub(crate) fn set_history_for_test(&mut self, history: Vec<HistoryItem>) {
        let frames = crate::protocol_frames::history_items_to_frames(&history);
        self.runtime_snapshot = self
            .rebuilt_runtime_snapshot_from_protocol_frames(&frames, 0, &[])
            .expect("test-seeded history is protocol compatible");
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            self.turn.current_turn_start_index,
        )
        .expect("test-seeded protocol state is valid");
    }

    pub(crate) fn has_incomplete_tool_call_groups(&self) -> bool {
        self.protocol_append_state.has_incomplete_tool_call_groups()
    }

    pub(super) fn append_history_item(&mut self, mut item: HistoryItem) -> Result<()> {
        self.mask_history_item_at_creation(&mut item)?;
        self.append_prepared_history_item(item)
    }

    pub(crate) fn append_prepared_history_item(&mut self, item: HistoryItem) -> Result<()> {
        // RuntimeSnapshot is the single source of truth. Append via a derived
        // ProtocolFrame and rebuild the snapshot, preserving frame identity.
        let mut frame = crate::protocol_frames::ProtocolFrame::derived(
            crate::protocol_frames::protocol_frame_item_from_history_item(&item),
        );
        frame.source_provenance = Some(protocol_item_default_provenance(
            &frame.item,
            next_protocol_source_sequence(self),
            self.turn.redaction_enabled,
        ));
        self.append_protocol_frame_to_snapshot(frame, item)
    }

    #[cfg(test)]
    pub(super) fn replace_history(&mut self, history: Vec<HistoryItem>) -> Result<()> {
        crate::protocol_frames::analyze_history_items(
            &history,
            self.turn.current_turn_start_index,
        )?;
        let frames = crate::protocol_frames::history_items_to_frames(&history);
        self.runtime_snapshot =
            self.rebuilt_runtime_snapshot_from_protocol_frames(&frames, 0, &[])?;
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            self.turn.current_turn_start_index,
        )?;
        self.clear_resume_proc_local();
        Ok(())
    }

    /// Snapshot is authoritative; just validate the active stream and heal.
    #[cfg(test)]
    pub(super) fn adopt_snapshot_as_history_seed(&mut self) -> Result<()> {
        crate::protocol_frames::analyze_history_items(
            &self.active_history_items(),
            self.turn.current_turn_start_index,
        )?;
        self.runtime_snapshot.heal_references()?;
        self.clear_provider_usage_anchor();
        Ok(())
    }

    /// Append one protocol frame to the live runtime snapshot. Restore,
    /// replacement, and compaction continue to use the cold rebuild below.
    fn append_protocol_frame_to_snapshot(
        &mut self,
        mut frame: crate::protocol_frames::ProtocolFrame,
        item: HistoryItem,
    ) -> Result<()> {
        let active_protocol_frame_count = self
            .runtime_snapshot
            .frames
            .iter()
            .filter(|runtime_frame| {
                runtime_frame.visibility == FrameVisibility::Active
                    && runtime_frame.protocol.is_some()
            })
            .count();
        let active_protocol_last_id = self
            .runtime_snapshot
            .frames
            .iter()
            .rev()
            .find(|runtime_frame| {
                runtime_frame.visibility == FrameVisibility::Active
                    && runtime_frame.protocol.is_some()
            })
            .map(|runtime_frame| runtime_frame.id);
        if !self.protocol_append_state.is_initialized()
            || self.protocol_append_state.frame_count() != active_protocol_frame_count
            || self.protocol_append_state.last_frame_id() != active_protocol_last_id
        {
            ensure_active_protocol_source_spans(&mut self.runtime_snapshot);
            let active = self.runtime_snapshot.active_protocol_frames();
            self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
                &active,
                self.turn.current_turn_start_index,
            )?;
        }

        let next_item = crate::protocol_frames::protocol_frame_item_from_history_item(&item);
        if self.protocol_append_state.has_incomplete_tool_call_groups()
            && !matches!(
                &next_item,
                crate::protocol_frames::ProtocolFrameItem::ToolOutput { call_id, .. }
                    if self
                        .protocol_append_state
                        .incomplete_tool_call_ids()
                        .contains(call_id)
            )
        {
            bail!(
                "cannot append {:?} while assistant tool call group is incomplete",
                next_item
            );
        }

        let history_index = self.protocol_append_state.frame_count();
        frame.item = next_item;
        frame.history_index = history_index;
        let runtime_frame = runtime_frame_from_protocol_frame(
            &frame,
            history_index as u32,
            self.turn.redaction_enabled,
        );
        let frame_id = runtime_frame.id;
        self.protocol_append_state.append(
            history_index,
            frame_id,
            &frame.item,
            self.turn.current_turn_start_index,
        )?;
        self.runtime_snapshot.push_frame(runtime_frame);
        if let Some(span) = self
            .runtime_snapshot
            .frames
            .last()
            .and_then(|frame| frame.provenance.source_span)
        {
            self.runtime_snapshot.leaf_sequence = Some(
                self.runtime_snapshot
                    .leaf_sequence
                    .unwrap_or(0)
                    .max(span.end_sequence),
            );
        }
        let mut turn_protected_frame_ids =
            self.protocol_append_state.protected_frame_ids().to_vec();
        turn_protected_frame_ids.sort();
        turn_protected_frame_ids.dedup();
        self.runtime_snapshot
            .set_turn_protected_frame_ids(turn_protected_frame_ids);
        Ok(())
    }

    fn fresh_runtime_snapshot(model: &str) -> RuntimeSnapshot {
        RuntimeSnapshot::new(ROOT_CONTEXT_BRANCH_ID).with_latest_model(model.to_string())
    }

    fn rebuilt_runtime_snapshot_from_protocol_frames(
        &self,
        protocol_frames: &[crate::protocol_frames::ProtocolFrame],
        _previous_protocol_frame_count: usize,
        _old_history: &[HistoryItem],
    ) -> Result<RuntimeSnapshot> {
        // Runtime snapshots contain considerably more than protocol history. Keep
        // the restored context tree, view, compaction, child and contributor data;
        // only replace the leading protocol-derived frame portion.
        let mut snapshot = self.runtime_snapshot.clone();
        let old_frames = std::mem::take(&mut snapshot.frames);
        // Protocol caches retain their runtime IDs.  Never recover identity by
        // payload equality, call id, or a storage offset: equal messages are
        // distinct frames and metadata may be interspersed with protocol data.
        let old_by_id = old_frames
            .iter()
            .map(|frame| (frame.id, frame))
            .collect::<HashMap<_, _>>();
        let preserved_frames = old_frames
            .iter()
            // Retired protocol frames are durable compaction records, not cache
            // entries. Keep their exact identity, payload, provenance and span.
            .filter(|frame| {
                frame.protocol.is_none() || frame.visibility == FrameVisibility::Retired
            })
            .cloned()
            .collect::<Vec<_>>();
        snapshot.frames.clear();
        if snapshot.latest_model.is_none() {
            snapshot.latest_model = Some(self.model.clone());
        }
        if self.turn.turn_id != 0 || snapshot.current_turn_id.is_none() {
            snapshot.current_turn_id = Some(self.turn.turn_id);
        }
        for (ordinal, frame) in protocol_frames.iter().enumerate() {
            let runtime_frame = frame
                .runtime_frame_id
                .and_then(|id| old_by_id.get(&id).cloned())
                .cloned()
                .map(|mut existing| {
                    existing.protocol = Some(frame.item.clone());
                    // Prefer the producer-attached span when a cached frame was
                    // created before provenance was required.
                    if existing.provenance.source_span.is_none()
                        && let Some(provenance) = frame.source_provenance.clone()
                    {
                        existing.provenance = provenance;
                    }
                    existing
                })
                .unwrap_or_else(|| {
                    runtime_frame_from_protocol_frame(
                        frame,
                        ordinal as u32,
                        self.turn.redaction_enabled,
                    )
                });
            snapshot.push_frame(runtime_frame);
        }
        snapshot.frames.extend(preserved_frames);
        ensure_active_protocol_source_spans(&mut snapshot);
        crate::protocol_frames::analyze_history_items(
            &crate::protocol_frames::history_items_from_frames(protocol_frames),
            self.turn.current_turn_start_index,
        )?;
        // Normal request construction protects every active-turn frame. The
        // compaction selector has its own narrower retirement blocker view.
        let start = self
            .turn
            .current_turn_start_index
            .unwrap_or(protocol_frames.len())
            .min(protocol_frames.len());
        let active_protocol_frames = snapshot.active_protocol_frames();
        let mut turn_protected_frame_ids = active_protocol_frames[start..]
            .iter()
            .filter_map(|frame| frame.runtime_frame_id)
            .collect::<Vec<_>>();
        turn_protected_frame_ids.sort();
        turn_protected_frame_ids.dedup();
        let active_frame_ids = snapshot
            .frames
            .iter()
            .map(|frame| frame.id)
            .collect::<HashSet<_>>();
        turn_protected_frame_ids.retain(|id| active_frame_ids.contains(id));
        snapshot.set_turn_protected_frame_ids(turn_protected_frame_ids);
        Ok(snapshot)
    }

    fn tool_execution_context_for(
        &self,
        _tool_name: &str,
        allow_outside_workspace: bool,
    ) -> Result<ToolExecutionContext> {
        let mut context = if allow_outside_workspace {
            ToolExecutionContext::outside_workspace_granted()
        } else {
            ToolExecutionContext::default()
        };
        context.question_handler = self.question_handler.clone();
        context.can_background_shell = self.can_background_shell;
        context.session_id = self.runtime_snapshot.session_id.clone();
        context.history_cursor = self.runtime_snapshot.session_id.as_ref().map(|session_id| {
            crate::context_history::HistoryCursor {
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
            runtime_snapshot: Self::fresh_runtime_snapshot(&self.model),
            protocol_append_state: crate::protocol_frames::ProtocolAppendState::empty(),
            tools: ToolRegistry::new(),
            skill_registry: None,
            skill_cards: Vec::new(),
            subagent_delegate: None,
            subagent_child_factory: None,
            primary_route_factory: None,
            question_handler: None,
            auto_review_service: None,
            historian_runtime: None,
            last_historian_work: None,
            history_budget_limit: None,
            permission_session: Arc::new(Mutex::new(PermissionSessionState::default())),
            subagent_path_scope: None,
            compaction_config: CompactionConfig::default(),
            retry_config: self.retry_config.clone(),
            tool_timeout_secs: self.tool_timeout_secs,
            can_background_shell: false,
            turn: TurnRuntimeState::default(),
            pending_redaction_enabled: None,
            next_turn_id: 0,
            // One normal helper iteration plus semantic recovery retries.
            max_iterations: self.helper_max_iterations(),
            max_tool_calls: Some(0),
            context_scope_state: Arc::new(std::sync::Mutex::new(ContextScopeState::default())),
            runtime_snapshot_provider: None,
            turn_continuation_provider: None,
            member_message_recorder: None,
            member_message_start: false,
            logical_request_observations: LogicalRequestObservationTracker::default(),
            active_epoch: None,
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

    /// One non-tool model call for the historian. The episode contract lives in
    /// the prompt and the host parser, so the route is not asked to enforce a
    /// schema: a route that declares no structured-output support is still able
    /// to do the work.
    pub(crate) async fn run_historian<F, Fut>(
        &self,
        user_input: &UserMessageContent,
        on_delta: F,
    ) -> Result<(String, Vec<crate::historian::UsageUpdate>)>
    where
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), crate::model_runtime::ModelFailure>> + Send,
    {
        self.run_structured_oneshot(
            user_input,
            |_: Option<crate::model_runtime::StructuredOutputSupport>| None,
            on_delta,
        )
        .await
    }

    /// One non-tool model call whose structured-output contract is chosen by the
    /// caller from the route's declared capability. A route that declares no
    /// structured-output support keeps the caller's prompt-only contract.
    ///
    /// `on_delta` receives provisional text from every attempt; a retried
    /// attempt starts a fresh observation, so callers that display deltas must
    /// treat a retry as a new message rather than appended text.
    pub(crate) async fn run_structured_oneshot<C, F, Fut>(
        &self,
        user_input: &UserMessageContent,
        contract: C,
        on_delta: F,
    ) -> Result<(String, Vec<crate::historian::UsageUpdate>)>
    where
        C: FnOnce(
            Option<crate::model_runtime::StructuredOutputSupport>,
        ) -> Option<crate::model_runtime::StructuredOutput>,
        F: FnMut(&str) -> Fut + Send,
        Fut: std::future::Future<Output = Result<(), crate::model_runtime::ModelFailure>> + Send,
    {
        let route = self
            .resolved_model_route()
            .ok_or_else(|| anyhow!("structured oneshot requires a resolved route"))?;
        let structured_output = contract(route.generation.structured_output);
        let mut prelude = self.prelude.clone();
        prepend_fake_claude_client_blocks(self, &route.protocol_id, &mut prelude);
        let (_, input, _) = protocol_stream::prepare_resolved_oneshot_request(
            route,
            self.active_model_metadata(),
            &prelude,
            user_input,
            structured_output.as_ref(),
            false,
        )?;
        let decorator = protocol_stream::fake_request_decorator(self, route, false);
        let request = protocol_stream::decorate_oneshot_request(route, &input, decorator.as_ref())?;
        let (text, usage) = crate::model_runtime::runtime::ModelRuntime::default()
            .execute_prepared_text_oneshot_with_usage(route, request, None, on_delta, || async {
                Ok(())
            })
            .await
            .map_err(anyhow::Error::new)?;
        Ok((
            text,
            usage
                .into_iter()
                .filter_map(crate::historian::UsageUpdate::from_event)
                .collect(),
        ))
    }

    pub(crate) async fn run_resolved_text_oneshot(&self, user_input: &str) -> Result<String> {
        let route = self
            .resolved_model_route()
            .ok_or_else(|| anyhow!("helper requires an installed resolved model route"))?;
        let mut prelude = self.prelude.clone();
        prepend_fake_claude_client_blocks(self, &route.protocol_id, &mut prelude);
        let decorator = protocol_stream::fake_request_decorator(self, route, false);
        protocol_stream::execute_resolved_text_oneshot(
            route,
            self.active_model_metadata(),
            &prelude,
            user_input,
            decorator.as_ref(),
            true,
        )
        .await
    }

    pub async fn generate_session_title(&mut self, user_input: &str) -> Result<String> {
        let route = self
            .resolved_model_route()
            .ok_or_else(|| anyhow!("helper requires an installed resolved model route"))?;
        // The title helper shares the session's route, so it shares its
        // disguise while the fake is on.
        let fake_decorator = protocol_stream::fake_request_decorator(self, route, false);
        let mut prelude = self.prelude.clone();
        prepend_fake_claude_client_blocks(self, &route.protocol_id, &mut prelude);
        let raw = protocol_stream::execute_resolved_text_oneshot(
            route,
            self.active_model_metadata(),
            &prelude,
            user_input,
            fake_decorator.as_ref(),
            true,
        )
        .await
        .map_err(|error| anyhow!("session title generation failed: {error:#}"))?;
        normalize_session_title(&raw)
    }

    #[allow(dead_code)]
    pub async fn run(&mut self, user_input: &str) -> Result<String> {
        self.run_stream(
            user_input,
            |_| Ok(()),
            |_| Ok(()),
            |_| Ok(PermissionApproval::AllowOnce),
        )
        .await
    }

    pub async fn run_stream_async<F, E, A, Dfut, Efut, Afut>(
        &mut self,
        user_input: &str,
        on_delta: F,
        on_event: E,
        approve: A,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Dfut + Send,
        E: FnMut(AgentEvent) -> Efut + Send,
        A: FnMut(PermissionRequest) -> Afut + Send,
        Dfut: Future<Output = Result<()>> + Send,
        Efut: Future<Output = Result<()>> + Send,
        Afut: Future<Output = Result<PermissionApproval>> + Send,
    {
        self.run_stream_content_with_interactions_async(
            UserMessageContent::new(user_input.to_string(), Vec::new()),
            on_delta,
            on_event,
            approve,
            |request| async move {
                Err(anyhow!(
                    "question tool requires an interactive runtime; received {} question(s)",
                    request.questions.len()
                ))
            },
        )
        .await
    }

    #[cfg(test)]
    pub async fn run_stream_content_async<F, E, A, Dfut, Efut, Afut>(
        &mut self,
        user_content: UserMessageContent,
        on_delta: F,
        on_event: E,
        approve: A,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Dfut + Send,
        E: FnMut(AgentEvent) -> Efut + Send,
        A: FnMut(PermissionRequest) -> Afut + Send,
        Dfut: Future<Output = Result<()>> + Send,
        Efut: Future<Output = Result<()>> + Send,
        Afut: Future<Output = Result<PermissionApproval>> + Send,
    {
        self.run_stream_content_with_interactions_async(
            user_content,
            on_delta,
            on_event,
            approve,
            |request| async move {
                Err(anyhow!(
                    "question tool requires an interactive runtime; received {} question(s)",
                    request.questions.len()
                ))
            },
        )
        .await
    }

    pub async fn run_stream_content_with_interactions_async<F, E, A, Q, Dfut, Efut, Afut, Qfut>(
        &mut self,
        user_content: UserMessageContent,
        on_delta: F,
        on_event: E,
        approve: A,
        ask_question: Q,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Dfut + Send,
        E: FnMut(AgentEvent) -> Efut + Send,
        A: FnMut(PermissionRequest) -> Afut + Send,
        Q: FnMut(QuestionRequest) -> Qfut + Send + 'static,
        Dfut: Future<Output = Result<()>> + Send,
        Efut: Future<Output = Result<()>> + Send,
        Afut: Future<Output = Result<PermissionApproval>> + Send,
        Qfut: Future<Output = Result<QuestionResponse>> + Send + 'static,
    {
        let user_content = self.prepare_user_content(user_content).await?;
        self.run_prepared_stream_content_with_interactions_async(
            user_content,
            on_delta,
            on_event,
            approve,
            ask_question,
        )
        .await
    }

    pub(crate) async fn run_prepared_stream_content_with_interactions_async<
        F,
        E,
        A,
        Q,
        Dfut,
        Efut,
        Afut,
        Qfut,
    >(
        &mut self,
        user_content: UserMessageContent,
        on_delta: F,
        on_event: E,
        approve: A,
        ask_question: Q,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Dfut + Send,
        E: FnMut(AgentEvent) -> Efut + Send,
        A: FnMut(PermissionRequest) -> Afut + Send,
        Q: FnMut(QuestionRequest) -> Qfut + Send + 'static,
        Dfut: Future<Output = Result<()>> + Send,
        Efut: Future<Output = Result<()>> + Send,
        Afut: Future<Output = Result<PermissionApproval>> + Send,
        Qfut: Future<Output = Result<QuestionResponse>> + Send + 'static,
    {
        let mut question_handler_guard =
            QuestionHandlerGuard::install(self, Some(Self::wrap_question_handler(ask_question)));

        if question_handler_guard
            .agent()
            .resolved_model_route()
            .is_some()
        {
            return protocol_stream::run_resolved_turn_async(
                question_handler_guard.agent(),
                user_content,
                on_delta,
                on_event,
                approve,
            )
            .await;
        }

        Err(anyhow!(
            "normal agent turns require an installed resolved model route"
        ))
    }

    fn wrap_question_handler<Q, Qfut>(ask_question: Q) -> QuestionCallback
    where
        Q: FnMut(QuestionRequest) -> Qfut + Send + 'static,
        Qfut: Future<Output = Result<QuestionResponse>> + Send + 'static,
    {
        let ask_question = Arc::new(tokio::sync::Mutex::new(ask_question));
        Arc::new(move |request: QuestionRequest| {
            let ask_question = Arc::clone(&ask_question);
            Box::pin(async move {
                let mut callback = ask_question.lock().await;
                (*callback)(request).await
            })
        })
    }

    async fn execute_tool_call<E, A, Efut, Afut>(
        &mut self,
        call: &HistoryToolCall,
        on_event: &mut E,
        approve: &mut A,
    ) -> Result<ToolExecutionRecord>
    where
        E: FnMut(AgentEvent) -> Efut,
        A: FnMut(PermissionRequest) -> Afut,
        Efut: Future<Output = Result<()>>,
        Afut: Future<Output = Result<PermissionApproval>>,
    {
        tool_execution::execute_tool_call(self, call, on_event, approve).await
    }

    #[cfg(test)]
    async fn execute_subagent_tool(&self, tool_name: &str, args: &Value) -> ToolResult {
        self.execute_subagent_tool_for_call(tool_name, args, None)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn execute_subagent_control_tool_for_test(
        &self,
        tool_name: &str,
        args: &Value,
    ) -> ToolResult {
        self.execute_subagent_tool_for_call(tool_name, args, None)
            .await
    }

    #[cfg(test)]
    pub(crate) async fn execute_subagent_tool_with_parent_call_for_test(
        &self,
        tool_name: &str,
        args: &Value,
        parent_tool_call_id: String,
    ) -> ToolResult {
        self.execute_subagent_tool_for_call(tool_name, args, Some(parent_tool_call_id))
            .await
    }

    async fn execute_subagent_tool_for_call(
        &self,
        tool_name: &str,
        args: &Value,
        parent_tool_call_id: Option<String>,
    ) -> ToolResult {
        let Some(delegate) = self.subagent_delegate.clone() else {
            return ToolResult::err(
                tool_name,
                format!("{tool_name} is unavailable outside a subagent-capable runtime"),
            );
        };

        if tool_name == tool_names::TOOL_AGENT_SEND {
            if self.subagents_policy().mode != crate::config::SubagentMode::Swarm {
                return ToolResult::err(tool_name, "member messaging requires swarm mode");
            }
            return match delegate.send(self, args).await {
                Ok(result) => result,
                Err(error) => ToolResult::err(tool_name, error.to_string()),
            };
        }
        if is_subagent_control_tool_name(tool_name) {
            return match delegate.control(tool_name, args).await {
                Ok(result) => result,
                Err(error) => ToolResult::err(tool_name, error.to_string()),
            };
        }

        self.start_subagent_tool_for_call(tool_name, args, parent_tool_call_id)
            .await
    }

    fn start_subagent_tool_for_call(
        &self,
        tool_name: &str,
        args: &Value,
        parent_tool_call_id: Option<String>,
    ) -> Pin<Box<dyn Future<Output = ToolResult> + Send>> {
        let prepared = (|| -> Result<_> {
            let delegate = self.subagent_delegate.as_ref().ok_or_else(|| {
                anyhow!("{tool_name} is unavailable outside a subagent-capable runtime")
            })?;
            let input = normalize_subagent_input(tool_name, args)?;
            let prompt = self.render_subagent_prompt(tool_name, &input);
            let model = input.model.as_deref().map(ModelRoute::parse).transpose()?;
            let invocation = SubagentInvocation {
                input,
                model,
                prompt,
                parent_tool_call_id,
            };
            let agent_name = agent_name_for_subagent_tool(tool_name)
                .ok_or_else(|| anyhow!("unknown subagent tool: {tool_name}"))?;
            Ok(delegate.run_named(self, agent_name, invocation))
        })();
        let tool_name = tool_name.to_string();
        Box::pin(async move {
            match prepared {
                Ok(completion) => completion
                    .await
                    .unwrap_or_else(|error| ToolResult::err(&tool_name, error.to_string())),
                Err(error) => ToolResult::err(&tool_name, error.to_string()),
            }
        })
    }

    fn render_subagent_prompt(&self, tool_name: &str, input: &NormalizedSubagentInput) -> String {
        input.render_for_delegate(tool_name)
    }

    fn subagent_tool_specs(&self) -> Vec<crate::request_builder::ToolSpec> {
        SUBAGENT_CATALOG
            .iter()
            .map(|entry| {
                let mut parameters = subagent_parameters_schema(entry.task_description);
                let allowed_models = self
                    .subagent_child_factory
                    .as_ref()
                    .map(|factory| factory.allowed_models(entry.agent_name))
                    .unwrap_or_default();
                let routes_description = if allowed_models.is_empty() {
                    "省略或传 null 使用默认路由。该专家的 allowed_models 为空，不能显式覆盖 model。"
                        .to_string()
                } else {
                    format!(
                        "省略或传 null 使用默认路由。仅可显式选择该专家的以下 provider/model 路由，首项为默认路由。\n{}",
                        allowed_models
                            .iter()
                            .map(ModelRoute::display_name)
                            .collect::<Vec<_>>()
                            .join("\n")
                    )
                };
                let description = &mut parameters["properties"]["model"]["description"];
                *description = Value::String(format!(
                    "{} {routes_description}",
                    description.as_str().expect("model description is a string")
                ));
                crate::request_builder::ToolSpec {
                    name: entry.tool_name.to_string(),
                    description: entry.tool_description.to_string(),
                    parameters,
                    strict: true,
                }
            })
            .collect()
    }

    fn tool_definitions(&self) -> Vec<crate::request_builder::ToolSpec> {
        let mut specs = self.tools.specs();
        // ToolRegistry retains a pair of subagent handlers for validation and
        // scope compatibility. Catalog tools are advertised only when their delegate
        // is executable, exactly as they are checked at execution time.
        specs.retain(|spec| !is_subagent_tool_name(&spec.name));
        specs.extend(
            self.subagent_tool_specs()
                .into_iter()
                .filter(|spec| is_executable_tool(self, &spec.name)),
        );
        if self.subagent_delegate.is_some() {
            specs.extend(subagent_control_tool_specs(self.subagents_policy().mode));
        }
        specs
    }

    #[allow(dead_code)]
    fn append_assistant_tool_calls(
        &mut self,
        turn_text: &str,
        tool_calls: &[HistoryToolCall],
    ) -> Result<()> {
        self.append_assistant_tool_calls_with_reasoning_content(turn_text, None, None, tool_calls)
    }

    fn append_assistant_tool_calls_with_reasoning_content(
        &mut self,
        turn_text: &str,
        reasoning_content: Option<&str>,
        replay: Option<&str>,
        tool_calls: &[HistoryToolCall],
    ) -> Result<()> {
        let mut parts = Vec::new();
        if !turn_text.is_empty() {
            parts.push(crate::protocol_frames::AssistantPart::Text {
                text: turn_text.to_string(),
            });
        }
        let replay = replay.and_then(
            crate::protocol_frames::OpaqueReplayState::from_anthropic_thinking_blocks_json,
        );
        if reasoning_content.is_some() || replay.is_some() {
            parts.push(crate::protocol_frames::AssistantPart::Reasoning {
                item_id: None,
                text: reasoning_content.unwrap_or_default().to_string(),
                replay,
            });
        }
        parts.extend(
            tool_calls
                .iter()
                .cloned()
                .map(crate::protocol_frames::AssistantPart::ToolCall),
        );
        self.append_history_item(HistoryItem::AssistantTurn { parts })
            .map_err(|error| {
                anyhow!("assistant tool calls should remain protocol-compatible: {error}")
            })
    }

    async fn execute_tool_call_and_record<E, A, Efut, Afut>(
        &mut self,
        call: &HistoryToolCall,
        on_event: &mut E,
        approve: &mut A,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        A: FnMut(PermissionRequest) -> Afut,
        Efut: Future<Output = Result<()>>,
        Afut: Future<Output = Result<PermissionApproval>>,
    {
        let record = self.execute_tool_call(call, on_event, approve).await?;
        match self.record_tool_call_result(call, record, on_event).await? {
            ToolCallRecordOutcome::Completed => Ok(()),
            ToolCallRecordOutcome::Cancelled => Err(anyhow!("{} cancelled", call.name)),
        }
    }

    fn parallel_tool_call_is_ready(&self, call: &HistoryToolCall) -> bool {
        if is_subagent_tool_name(&call.name)
            || self.tools.parallelism(&call.name) != ToolParallelism::Parallel
            || !is_executable_tool(self, &call.name)
            || !self.tools.scope().allows_tool(&call.name)
            // ponytail: scoped children fall back to sequential execution so the
            // single denial path in execute_with_arguments owns DelegationScopeDenied.
            || (self.subagent_path_scope.is_some() && is_delegation_path_scoped_tool(&call.name))
        {
            return false;
        }
        let Ok(args) = serde_json::from_str::<Value>(&call.arguments_json) else {
            return false;
        };
        let permission_class = permission_class_for_tool_call(&self.tools, &call.name);
        if external_workspace_access_for_tool(&call.name, &args).is_some() {
            return false;
        }
        let Ok(state) = self.permission_session.lock() else {
            return false;
        };
        let (mode, _, decision, grant_allowed) = state.approval_snapshot(
            crate::tool::permission_resource_for_tool(&call.name, &args).as_ref(),
            &call.name,
            &args,
            permission_class,
            false,
            crate::permission::is_internal_tool(&call.name),
        );
        let decision = if mode.supports_session_grants() && grant_allowed {
            PermissionDecision::Allow
        } else {
            decision
        };
        decision == PermissionDecision::Allow
    }

    /// Executes model-issued calls in order. Contiguous ordinary tools that
    /// explicitly support parallel execution are polled together after a
    /// no-prompt permission preflight; results are returned in model order.
    /// Subagents retain separate batching rules when model parallel calls are enabled.
    async fn execute_tool_calls_and_record<E, A, Efut, Afut>(
        &mut self,
        calls: &[HistoryToolCall],
        on_event: &mut E,
        approve: &mut A,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        A: FnMut(PermissionRequest) -> Afut,
        Efut: Future<Output = Result<()>>,
        Afut: Future<Output = Result<PermissionApproval>>,
    {
        let mut index = 0;
        while index < calls.len() {
            if !is_subagent_tool_name(&calls[index].name) {
                if self.active_model_metadata().parallel_tool_calls
                    && self.parallel_tool_call_is_ready(&calls[index])
                {
                    let mut end = index + 1;
                    while calls
                        .get(end)
                        .is_some_and(|call| self.parallel_tool_call_is_ready(call))
                    {
                        end += 1;
                    }
                    if end - index > 1 {
                        let records = tool_execution::execute_parallel_tool_call_batch(
                            self,
                            &calls[index..end],
                            on_event,
                        )
                        .await?;
                        let mut records = records.into_iter().enumerate();
                        while let Some((offset, mut batch_record)) = records.next() {
                            let call = &calls[index + offset];
                            let span = batch_record.span();
                            let result = async {
                                tool_execution::finalize_parallel_tool_call(
                                    self,
                                    &mut batch_record.record,
                                    on_event,
                                )
                                .await?;
                                self.record_tool_call_result(
                                    call,
                                    batch_record.record.clone(),
                                    on_event,
                                )
                                .await
                            }
                            .instrument(span)
                            .await;
                            match result {
                                Ok(ToolCallRecordOutcome::Completed) => {
                                    batch_record.finish(&Ok(()))
                                }
                                Ok(ToolCallRecordOutcome::Cancelled) => {
                                    batch_record.finish(&Ok(()));
                                    let remaining = records
                                        .map(|(remaining_offset, remaining)| {
                                            (&calls[index + remaining_offset], remaining)
                                        })
                                        .collect::<Vec<_>>();
                                    tool_execution::cancel_parallel_calls_best_effort(
                                        remaining
                                            .iter()
                                            .map(|(call, _)| {
                                                (call.call_id.clone(), call.name.clone())
                                            })
                                            .collect(),
                                        on_event,
                                    )
                                    .await;
                                    for (_, remaining) in remaining {
                                        remaining.finish(&Err(anyhow!(
                                            "parallel tool batch reconciliation aborted"
                                        )));
                                    }
                                    return Err(anyhow!("{} cancelled", call.name));
                                }
                                Err(error) => {
                                    batch_record.finish(&Err(anyhow!(
                                        "parallel tool batch reconciliation failed"
                                    )));
                                    let remaining = records
                                        .map(|(remaining_offset, remaining)| {
                                            (&calls[index + remaining_offset], remaining)
                                        })
                                        .collect::<Vec<_>>();
                                    tool_execution::cancel_parallel_calls_best_effort(
                                        remaining
                                            .iter()
                                            .map(|(call, _)| {
                                                (call.call_id.clone(), call.name.clone())
                                            })
                                            .collect(),
                                        on_event,
                                    )
                                    .await;
                                    for (_, remaining) in remaining {
                                        remaining.finish(&Err(anyhow!(
                                            "parallel tool batch reconciliation aborted"
                                        )));
                                    }
                                    return Err(error);
                                }
                            }
                        }
                        index = end;
                        continue;
                    }
                }
                self.execute_tool_call_and_record(&calls[index], on_event, approve)
                    .await?;
                index += 1;
                continue;
            }

            let mut end = index + 1;
            if self.active_model_metadata().parallel_tool_calls {
                while calls
                    .get(end)
                    .is_some_and(|call| is_subagent_tool_name(&call.name))
                {
                    end += 1;
                }
            }
            tool_execution::execute_subagent_tool_call_batch(
                self,
                &calls[index..end],
                on_event,
                approve,
            )
            .await?;
            index = end;
        }
        Ok(())
    }

    async fn record_tool_call_result<E, Efut>(
        &mut self,
        call: &HistoryToolCall,
        mut record: ToolExecutionRecord,
        on_event: &mut E,
    ) -> Result<ToolCallRecordOutcome>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        debug!(
            tool_name = %call.name,
            call_id = %call.call_id,
            output = ?record.output,
            effects = ?record.effects,
            "tool call completed"
        );

        let output = self.prepare_tool_history_output(&mut record).await?;
        let output_json = serde_json::to_string(&output.for_text_history())?;
        self.append_prepared_history_item(HistoryItem::ToolOutput {
            call_id: call.call_id.clone(),
            output_json,
            images: output.images,
        })?;
        self.reconcile_loaded_skill_material()?;
        if let Some(usage) = self.projected_token_usage() {
            on_event(AgentEvent::TokenUsageUpdated {
                used_tokens: usage.used_tokens,
                context_window_tokens: usage.context_window_tokens,
                input_tokens: usage.input_tokens,
                // This is a projection refresh, not a new provider response.
                // The TUI already accumulates the response's output tokens.
                output_tokens: 0,
                output_duration_ms: None,
                cached_tokens: usage.cached_tokens,
                cache_report: None,
            })
            .await?;
        }

        debug!(
            history_len = self.active_history_items().len(),
            "tool output appended to history"
        );

        if is_cancelled_subagent_record(&record) {
            return Ok(ToolCallRecordOutcome::Cancelled);
        }

        Ok(ToolCallRecordOutcome::Completed)
    }

    pub async fn run_stream<F, E, A>(
        &mut self,
        user_input: &str,
        mut on_delta: F,
        mut on_event: E,
        mut approve: A,
    ) -> Result<String>
    where
        F: FnMut(&str) -> Result<()> + Send,
        E: FnMut(AgentEvent) -> Result<()> + Send,
        A: FnMut(PermissionRequest) -> Result<PermissionApproval> + Send,
    {
        self.run_stream_async(
            user_input,
            |delta| std::future::ready(on_delta(delta)),
            |event| std::future::ready(on_event(event)),
            |request| std::future::ready(approve(request)),
        )
        .await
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

    #[cfg(test)]
    fn prepare_turn_prelude(&mut self) -> Vec<PromptMessage> {
        self.try_prepare_turn_prelude()
            .expect("test/internal turn prelude should resolve selected skills")
    }

    #[cfg(test)]
    fn try_prepare_turn_prelude(&mut self) -> Result<Vec<PromptMessage>> {
        self.try_prepare_turn_prelude_with_skills(&[])
    }

    fn try_prepare_turn_prelude_with_skills(
        &mut self,
        selected_skills: &[String],
    ) -> Result<Vec<PromptMessage>> {
        let manual_skill_material = self.manual_skill_material_messages(selected_skills)?;
        self.invalidate_request_projection();
        self.next_turn_id = self.next_turn_id.saturating_add(1);
        self.turn = TurnRuntimeState::new(self.next_turn_id);
        self.turn.redaction_enabled = self
            .pending_redaction_enabled
            .take()
            .unwrap_or_else(|| crate::redact::active().is_some());
        self.runtime_snapshot.workflow.auto_continue = AutoContinueState::default();
        if self.pressure_compaction_suppressed {
            self.turn.pressure_compaction.suppress();
        }
        self.runtime_snapshot.current_turn_id = Some(self.next_turn_id);

        let fake_protocol = self
            .resolved_model_route()
            .map(|route| route.protocol_id.clone());
        let mut turn_prelude = self.prelude.clone();
        if let Some(protocol) = fake_protocol.as_ref() {
            prepend_fake_claude_client_blocks(self, protocol, &mut turn_prelude);
        }
        self.append_model_instructions_prelude(&mut turn_prelude);
        turn_prelude.push(runtime_context_message(
            fake_protocol
                .as_ref()
                .and_then(|p| fake_codex_context(self, p))
                .as_ref(),
        ));
        if let Some(message) = self.skill_prelude_message() {
            turn_prelude.push(message);
        }
        turn_prelude.extend(manual_skill_material);
        Ok(turn_prelude)
    }

    fn append_model_instructions_prelude(&self, prelude: &mut Vec<PromptMessage>) {
        if let Some(route) = self.resolved_model_route()
            && let Some(message) =
                model_instructions::interactive_prelude(&route.model, &route.model_override)
        {
            prelude.push(message);
        }
    }

    fn manual_skill_material_messages(
        &self,
        selected_skills: &[String],
    ) -> Result<Vec<PromptMessage>> {
        if selected_skills.is_empty() {
            return Ok(Vec::new());
        }
        let registry = self
            .skill_registry
            .as_ref()
            .ok_or_else(|| anyhow!("unknown selected skill: {}", selected_skills[0]))?;
        let mut seen = HashSet::new();
        let selected_skills = selected_skills
            .iter()
            .filter(|name| seen.insert(name.as_str()))
            .cloned()
            .collect::<Vec<_>>();
        registry
            .selected_entries(&selected_skills)?
            .into_iter()
            .map(|entry| {
                Ok(PromptMessage::developer_with_origin(
                    entry.content.clone(),
                    PromptMessageOrigin::SkillMaterial,
                ))
            })
            .collect()
    }

    fn skill_prelude_message(&self) -> Option<PromptMessage> {
        if self.skill_cards.is_empty() {
            return None;
        }

        let mut text = String::from(
            "可用的本地 skills：\n需要时用 `skill` 工具加载相关 skills。不要投机性加载 skills。Skills 不会改变权限或扩大工具范围。",
        );
        for card in &self.skill_cards {
            text.push_str(&format!(
                "\n- {} — {}（来源：{}）",
                card.name, card.description, card.location
            ));
        }

        Some(PromptMessage::developer_with_origin(
            text,
            PromptMessageOrigin::SkillCatalog,
        ))
    }

    async fn apply_control_tool_state<E, Efut>(
        &mut self,
        tool_name: &str,
        args: &Value,
        on_event: &mut E,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        match tool_name {
            "workflow__todos" => {
                let payload: WorkflowTodosPayload = serde_json::from_value(args.clone())?;
                on_event(AgentEvent::TodoSnapshotUpdated {
                    items: payload.items.clone(),
                })
                .await?;
                self.runtime_snapshot.workflow.todos = payload.items;
                self.invalidate_request_projection();
            }
            "workflow__auto_continue" => {
                let payload: WorkflowAutoContinuePayload = serde_json::from_value(args.clone())?;
                let next_state = AutoContinueState {
                    enabled: payload.enabled,
                };
                on_event(AgentEvent::AutoContinueChanged {
                    state: next_state.clone(),
                })
                .await?;
                self.runtime_snapshot.workflow.auto_continue = next_state;
                self.invalidate_request_projection();
                if payload.enabled {
                    self.turn.auto_continue_active = true;
                }
            }
            _ => {}
        }

        Ok(())
    }

    fn finalize_turn_decision(&self) -> FinalizeDecision {
        if self.runtime_snapshot.workflow.auto_continue.enabled {
            FinalizeDecision::Continue
        } else {
            FinalizeDecision::Finish
        }
    }

    async fn continue_after_no_tool_reply<E, Efut>(
        &mut self,
        on_event: &mut E,
        continuation_count: &mut usize,
    ) -> Result<bool>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        match self.finalize_turn_decision() {
            FinalizeDecision::Finish => Ok(false),
            FinalizeDecision::Continue => {
                *continuation_count += 1;
                self.turn.counters.continuations = *continuation_count;
                let text = "Continue the current task internally. Do not repeat finished work. Use the todo list as working context when present; decide yourself when to disable auto-continue.".to_string();
                let text = self.append_internal_continuation(text)?;
                on_event(AgentEvent::InternalContinuation {
                    text,
                    source: crate::transcript::InternalContinuationSource::AutoContinue,
                })
                .await?;
                on_event(AgentEvent::AutoContinuationScheduled {
                    continuation_count: *continuation_count,
                    remaining_unfinished: self.remaining_unfinished_todos().unwrap_or(0),
                })
                .await?;
                Ok(true)
            }
        }
    }

    async fn continue_or_finalize_no_tool_reply<E, Efut>(
        &mut self,
        on_event: &mut E,
        tool_call_count: usize,
        continuation_count: &mut usize,
    ) -> Result<bool>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        if self
            .continue_after_no_tool_reply(on_event, continuation_count)
            .await?
        {
            return Ok(true);
        }

        let validation_advisory_emitted = self.emit_validation_advisory_if_needed(on_event).await?;

        let finalized = AgentEvent::TurnFinalized(self.turn_finalized_event(
            "completed",
            tool_call_count,
            *continuation_count,
            validation_advisory_emitted,
        ));
        if self.subagents_policy().mode == crate::config::SubagentMode::Swarm {
            on_event(finalized).await?;
        } else {
            Self::emit_audit_event(on_event, finalized, "turn_finalized").await;
        }

        self.finish_current_turn()?;

        Ok(false)
    }

    async fn finish_member_turn<E, Efut>(
        &mut self,
        on_event: &mut E,
        tool_calls: usize,
        continuations: usize,
    ) -> Result<()>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        on_event(AgentEvent::TurnFinalized(self.turn_finalized_event(
            "completed",
            tool_calls,
            continuations,
            false,
        )))
        .await?;
        self.finish_current_turn()
    }

    async fn emit_validation_advisory_if_needed<E, Efut>(&self, on_event: &mut E) -> Result<bool>
    where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        let Some(advisory) = self.pending_validation_advisory() else {
            return Ok(false);
        };

        on_event(AgentEvent::ValidationAdvisory(advisory)).await?;
        Ok(true)
    }

    async fn emit_audit_event<E, Efut>(
        on_event: &mut E,
        event: AgentEvent,
        event_kind: &'static str,
    ) where
        E: FnMut(AgentEvent) -> Efut,
        Efut: Future<Output = Result<()>>,
    {
        if let Err(error) = on_event(event).await {
            warn!(
                error = %error,
                event_kind,
                "audit event handler failed; continuing agent turn"
            );
        }
    }

    fn turn_started_event(&self) -> TurnStartedEvent {
        TurnStartedEvent {
            turn_id: self.turn.turn_id,
        }
    }

    fn turn_finalized_event(
        &self,
        outcome: &str,
        tool_call_count: usize,
        continuation_count: usize,
        validation_advisory_emitted: bool,
    ) -> TurnFinalizedEvent {
        TurnFinalizedEvent {
            turn_id: self.turn.turn_id,
            outcome: outcome.to_string(),
            tool_call_count,
            continuation_count,
            write_effects: self.turn.counters.write_effects,
            validation_effects: self.turn.counters.validation_effects,
            failed_validation_effects: self.turn.counters.failed_validation_effects,
            validation_advisory_emitted,
        }
    }

    fn finish_current_turn(&mut self) -> Result<()> {
        self.turn.auto_continue_active = false;
        self.turn.pressure_compaction.reset_for_turn_end();
        self.turn.current_turn_start_index = None;
        self.runtime_snapshot.current_turn_id = None;
        self.runtime_snapshot = self.rebuilt_runtime_snapshot_from_protocol_frames(
            &self.active_protocol_frames(),
            self.active_protocol_frames().len(),
            &self.active_history_items(),
        )?;
        self.protocol_append_state = crate::protocol_frames::ProtocolAppendState::from_frames(
            &self.runtime_snapshot.active_protocol_frames(),
            None,
        )?;
        self.runtime_snapshot.current_turn_id = None;
        self.clear_active_epoch();
        Ok(())
    }

    fn tool_execution_summary_event(
        &self,
        record: &ToolExecutionRecord,
    ) -> ToolExecutionSummaryEvent {
        ToolExecutionSummaryEvent {
            turn_id: self.turn.turn_id,
            call_id: record.call_id.clone(),
            name: record.tool_name.clone(),
            status: record.status.as_str().to_string(),
            rejection: record
                .rejection
                .map(|rejection| rejection.as_str().to_string()),
            effect_kind: record.effects.kind.as_str().to_string(),
            primary_path: record.effects.primary_path.clone(),
            command: record.effects.command.clone(),
        }
    }

    fn pending_validation_advisory(&self) -> Option<ValidationAdvisory> {
        let write_effects =
            self.turn.counters.write_effects + self.turn.counters.child_write_effects;
        let validation_effects =
            self.turn.counters.validation_effects + self.turn.counters.child_validation_effects;
        let failed_validation_effects = self.turn.counters.failed_validation_effects
            + self.turn.counters.child_failed_validation_effects;

        (write_effects > 0 && (validation_effects == 0 || failed_validation_effects > 0)).then(|| {
            let message = if failed_validation_effects > 0 {
                "本回合产生了写变更（含委派的子工作），且验证已运行但失败。在依赖这些变更前请先审查失败的验证输出；至少有一项验证失败。"
            } else {
                "本回合产生了写变更（含委派的子工作），但未运行验证。如有需要，请审查并运行最相关的检查。"
            };

            ValidationAdvisory {
                write_effects,
                validation_effects,
                failed_validation_effects,
                message: message.into(),
            }
        })
    }

    fn remaining_unfinished_todos(&self) -> Option<usize> {
        if self
            .runtime_snapshot
            .workflow
            .todos
            .iter()
            .any(|todo| todo.status == TodoStatus::Blocked)
        {
            return None;
        }

        let unfinished = self
            .runtime_snapshot
            .workflow
            .todos
            .iter()
            .filter(|todo| todo.status.is_unfinished())
            .count();
        (unfinished > 0).then_some(unfinished)
    }

    fn record_tool_effects(&mut self, record: &ToolExecutionRecord) {
        if is_subagent_tool_name(&record.tool_name)
            || record.tool_name == tool_names::TOOL_AGENT_WAIT
        {
            self.record_subagent_effects(record);
        }
        match record.effects.kind {
            ToolEffectKind::Write => {
                self.turn.counters.write_effects =
                    self.turn.counters.write_effects.saturating_add(1);
            }
            ToolEffectKind::Validation => {
                self.turn.counters.validation_effects =
                    self.turn.counters.validation_effects.saturating_add(1);
            }
            ToolEffectKind::Diagnostic if is_failed_validation_attempt(record) => {
                self.turn.counters.failed_validation_effects = self
                    .turn
                    .counters
                    .failed_validation_effects
                    .saturating_add(1);
            }
            _ => {}
        }
    }

    pub(crate) fn append_internal_continuation(&mut self, text: String) -> Result<String> {
        let mut item = HistoryItem::internal_continuation(text);
        self.mask_history_item_at_creation(&mut item)?;
        self.append_prepared_history_item(item.clone())?;
        let HistoryItem::InternalContinuation { text } = item else {
            unreachable!()
        };
        Ok(text)
    }

    pub(crate) fn begin_internal_continuation_turn(&mut self) -> Result<()> {
        let _ = self.try_prepare_turn_prelude_with_skills(&[])?;
        Ok(())
    }

    pub(crate) fn install_background_subagent_result(
        &mut self,
        result: &crate::transcript::SubagentRunSummary,
    ) -> Result<()> {
        self.record_background_subagent_effects(result);
        Ok(())
    }

    fn record_background_subagent_effects(
        &mut self,
        result: &crate::transcript::SubagentRunSummary,
    ) {
        let parent_tool = subagent_tool_name_for_agent_name(&result.agent_name)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("agent__{}", result.agent_name));
        let record = ToolExecutionRecord {
            history_output: None,
            call_id: format!("background-{}", result.run_id),
            tool_name: parent_tool.clone(),
            permission_class: crate::permission::ToolPermissionClass::Preview,
            status: ToolExecutionStatus::Executed,
            rejection: None,
            output: ToolResult::ok(
                parent_tool,
                serde_json::json!({
                    "run_id": result.run_id,
                    "child_session_id": result.child_session_id,
                    "agent_name": result.agent_name,
                    "status": result.status.as_str(),
                    "summary": result.summary,
                    "structured_result": result.structured_result,
                    "active": false,
                    "background": true,
                }),
            ),
            effects: ToolEffects {
                kind: ToolEffectKind::Read,
                primary_path: None,
                edited_paths: result.structured_result.files_changed.clone(),
                command: None,
            },
        };
        self.record_subagent_effects(&record);
    }

    #[cfg(test)]
    fn child_effect_counts_for_test(&self) -> (usize, usize, usize) {
        (
            self.turn.counters.child_write_effects,
            self.turn.counters.child_validation_effects,
            self.turn.counters.child_failed_validation_effects,
        )
    }

    fn record_subagent_effects(&mut self, record: &ToolExecutionRecord) {
        let Some(run_id) = record
            .output
            .data
            .as_ref()
            .and_then(|data| data.get("run_id"))
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return;
        };
        if !self.turn.counted_subagent_runs.insert(run_id) {
            return;
        }
        let Some(structured) = record
            .output
            .data
            .as_ref()
            .and_then(|data| data.get("structured_result"))
            .cloned()
            .and_then(|value| {
                serde_json::from_value::<crate::transcript::StructuredSubagentResult>(value).ok()
            })
        else {
            return;
        };

        self.turn.counters.child_write_effects = self
            .turn
            .counters
            .child_write_effects
            .saturating_add(structured.files_changed.len());
        let (ran_validation_effects, failed_validation_effects) =
            classify_child_validation_entries(&structured.validation);
        self.turn.counters.child_validation_effects = self
            .turn
            .counters
            .child_validation_effects
            .saturating_add(ran_validation_effects);
        self.turn.counters.child_failed_validation_effects = self
            .turn
            .counters
            .child_failed_validation_effects
            .saturating_add(failed_validation_effects);
    }
}

pub(crate) struct TurnContinuationProviderGuard<'a> {
    agent: &'a mut Agent,
    previous: Option<TurnContinuationProvider>,
}

impl<'a> TurnContinuationProviderGuard<'a> {
    fn install(agent: &'a mut Agent, replacement: Option<TurnContinuationProvider>) -> Self {
        let previous = agent.turn_continuation_provider.take();
        agent.turn_continuation_provider = replacement;
        Self { agent, previous }
    }

    pub(crate) fn agent(&mut self) -> &mut Agent {
        self.agent
    }
}

impl Drop for TurnContinuationProviderGuard<'_> {
    fn drop(&mut self) {
        self.agent.turn_continuation_provider = self.previous.take();
    }
}

struct QuestionHandlerGuard<'a> {
    agent: &'a mut Agent,
    previous: Option<QuestionCallback>,
}

impl<'a> QuestionHandlerGuard<'a> {
    fn install(agent: &'a mut Agent, replacement: Option<QuestionCallback>) -> Self {
        let previous = agent.question_handler.take();
        agent.question_handler = replacement;
        Self { agent, previous }
    }

    fn agent(&mut self) -> &mut Agent {
        self.agent
    }
}

impl Drop for QuestionHandlerGuard<'_> {
    fn drop(&mut self) {
        self.agent.question_handler = self.previous.take();
    }
}

fn permission_class_for_tool_call(
    tools: &ToolRegistry,
    tool_name: &str,
) -> crate::permission::ToolPermissionClass {
    subagent_tool_permission_class(tool_name).unwrap_or_else(|| tools.permission_class(tool_name))
}

/// A tool is executable only if a registry handler exists, or it is a catalogued
/// subagent tool backed by an installed delegate. Keep this shared predicate in
/// step with tool advertisement so a model cannot request a virtual tool that
/// will only fail after approval.
fn is_executable_tool(agent: &Agent, tool_name: &str) -> bool {
    if is_subagent_control_tool_name(tool_name) {
        return agent.subagent_delegate.is_some()
            && (tool_name != tool_names::TOOL_AGENT_SEND
                || agent.subagents_policy().mode == crate::config::SubagentMode::Swarm);
    }
    match subagent_catalog_entry_by_tool_name(tool_name) {
        Some(_) => agent.subagent_delegate.is_some() && tool_scope_allows(agent, tool_name),
        None => agent.tools.contains(tool_name),
    }
}

fn tool_scope_allows(agent: &Agent, tool_name: &str) -> bool {
    agent.tools.scope().allows_tool(tool_name)
        || is_subagent_control_tool_name(tool_name)
        || (agent.subagents_policy().mode == crate::config::SubagentMode::Swarm
            && is_read_only_subagent_tool_name(tool_name))
}

fn subagent_tool_permission_class(
    tool_name: &str,
) -> Option<crate::permission::ToolPermissionClass> {
    if is_subagent_control_tool_name(tool_name) {
        return Some(crate::permission::ToolPermissionClass::Preview);
    }
    subagent_catalog_entry_by_tool_name(tool_name)?;
    crate::tool::tool_class(tool_name).map(|class| class.permission)
}

fn is_read_only_subagent_tool_name(name: &str) -> bool {
    subagent_catalog_entry_by_tool_name(name).is_some()
        && crate::tool::tool_class(name).is_some_and(|class| class.effect == ToolEffectKind::Read)
}

pub(crate) fn is_subagent_control_tool_name(name: &str) -> bool {
    matches!(
        name,
        tool_names::TOOL_AGENT_JOBS
            | tool_names::TOOL_AGENT_STATUS
            | tool_names::TOOL_AGENT_WAIT
            | tool_names::TOOL_AGENT_CANCEL
            | tool_names::TOOL_AGENT_SEND
    )
}

fn subagent_control_tool_specs(
    mode: crate::config::SubagentMode,
) -> Vec<crate::request_builder::ToolSpec> {
    let mut specs = vec![
        crate::request_builder::ToolSpec {
            name: tool_names::TOOL_AGENT_JOBS.into(),
            description: if mode == crate::config::SubagentMode::Swarm {
                "List root and all-depth swarm member identities and latest statuses."
            } else {
                "List subagent jobs for the current parent session, including active and terminal runs."
            }.into(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }),
            strict: true,
        },
        crate::request_builder::ToolSpec {
            name: tool_names::TOOL_AGENT_STATUS.into(),
            description: if mode == crate::config::SubagentMode::Swarm {
                "Get identity and status for a historical run_id or the latest state for a session_id, including the root. Supply exactly one selector."
            } else {
                "Get one existing subagent run by run_id without starting or taking over work."
            }.into(),
            parameters: if mode == crate::config::SubagentMode::Swarm {
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "run_id": {"type": "string", "minLength": 1, "pattern": "\\S"},
                        "session_id": {"type": "string", "minLength": 1, "pattern": "\\S"}
                    },
                    "additionalProperties": false
                })
            } else {
                subagent_run_id_schema()
            },
            strict: mode != crate::config::SubagentMode::Swarm,
        },
        crate::request_builder::ToolSpec {
            name: tool_names::TOOL_AGENT_WAIT.into(),
            description: "Bring one active background subagent run to the foreground and block until it reaches a terminal state.".into(),
            parameters: subagent_run_id_schema(),
            strict: true,
        },
        crate::request_builder::ToolSpec {
            name: tool_names::TOOL_AGENT_CANCEL.into(),
            description: "Request cancellation of one active subagent run by run_id.".into(),
            parameters: subagent_run_id_schema(),
            strict: true,
        },
    ];
    if mode == crate::config::SubagentMode::Swarm {
        specs.push(crate::request_builder::ToolSpec {
            name: tool_names::TOOL_AGENT_SEND.into(),
            description: "Queue a message for a session_id in this swarm. Accepted means queued, not processed.".into(),
            parameters: serde_json::json!({"type":"object","properties":{
                "session_id":{"type":"string","minLength":1},
                "message":{"type":"string","minLength":1}
            },"required":["session_id","message"],"additionalProperties":false}),
            strict: true,
        });
    }
    specs
}

fn subagent_run_id_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "run_id": {"type": "string", "minLength": 1}
        },
        "required": ["run_id"],
        "additionalProperties": false
    })
}

fn classify_child_validation_entries(entries: &[String]) -> (usize, usize) {
    let mut ran = 0usize;
    let mut failed = 0usize;

    for entry in entries {
        let lower = entry.to_ascii_lowercase();
        let not_run = [
            "not_run",
            "not run",
            "no_validation",
            "no validation",
            "did not run",
            "skipped",
        ]
        .iter()
        .any(|needle| lower.contains(needle));
        if not_run {
            continue;
        }

        let failed_entry = [
            "failed",
            "fail",
            "error",
            "timed_out",
            "cancelled",
            "blocked",
        ]
        .iter()
        .any(|needle| lower.contains(needle));
        let passed_entry = ["passed", "success", "succeeded", "ok"]
            .iter()
            .any(|needle| lower.contains(needle));

        if failed_entry {
            ran = ran.saturating_add(1);
            failed = failed.saturating_add(1);
        } else if passed_entry {
            ran = ran.saturating_add(1);
        }
    }

    (ran, failed)
}

impl ToolExecutionRecord {
    fn new(
        call: &HistoryToolCall,
        arguments: Option<Value>,
        permission_class: crate::permission::ToolPermissionClass,
        status: ToolExecutionStatus,
        rejection: Option<ToolExecutionRejection>,
        output: ToolResult,
    ) -> Self {
        let effects = ToolEffects::derive(&call.name, arguments.as_ref(), &output);
        Self {
            call_id: call.call_id.clone(),
            tool_name: call.name.clone(),
            permission_class,
            status,
            rejection,
            output,
            history_output: None,
            effects,
        }
    }
}

impl ToolEffects {
    fn derive(tool_name: &str, arguments: Option<&Value>, output: &ToolResult) -> Self {
        let primary_path = arguments
            .and_then(argument_path)
            .or_else(|| output_string(output, "path"));
        let command = arguments
            .and_then(|args| value_string(args, "command"))
            .or_else(|| output_string(output, "command"));
        let edited_paths = output_edited_paths(output);

        let kind = if !output.ok {
            ToolEffectKind::Diagnostic
        } else if tool_name == tool_names::TOOL_SHELL_EXEC
            && command.as_deref().is_some_and(is_validation_command_text)
        {
            if shell_command_succeeded(output) {
                ToolEffectKind::Validation
            } else {
                ToolEffectKind::Diagnostic
            }
        } else {
            crate::tool::tool_class(tool_name)
                .map(|class| class.effect)
                .unwrap_or(ToolEffectKind::Unknown)
        };

        Self {
            kind,
            primary_path,
            edited_paths,
            command,
        }
    }
}

fn argument_path(args: &Value) -> Option<String> {
    value_string(args, "path")
        .or_else(|| value_string(args, "file_path"))
        .or_else(|| value_string(args, "filePath"))
}

fn value_string(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn output_string(output: &ToolResult, key: &str) -> Option<String> {
    output
        .data
        .as_ref()?
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn output_edited_paths(output: &ToolResult) -> Vec<String> {
    output
        .data
        .as_ref()
        .and_then(|data| data.get("edits"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|edit| edit.get("path").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

fn shell_command_succeeded(output: &ToolResult) -> bool {
    if !output.ok {
        return false;
    }

    let Some(data) = output.data.as_ref() else {
        return true;
    };

    if let Some(status) = data.get("status").and_then(Value::as_i64)
        && status != 0
    {
        return false;
    }

    if let Some(success) = data.get("success").and_then(Value::as_bool)
        && !success
    {
        return false;
    }

    data.get("error").is_none()
}

fn is_failed_validation_attempt(record: &ToolExecutionRecord) -> bool {
    record.tool_name == "shell__exec"
        && record.status == ToolExecutionStatus::Executed
        && record
            .effects
            .command
            .as_deref()
            .is_some_and(is_validation_command_text)
        && !shell_command_succeeded(&record.output)
}

fn normalize_session_title(raw: &str) -> Result<String> {
    let first_line = raw
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let collapsed = first_line.split_whitespace().collect::<Vec<_>>().join(" ");
    let stripped = strip_wrapping_title_quotes(collapsed.trim());
    if stripped.is_empty() {
        bail!("session title generation returned empty content");
    }

    let normalized = truncate_chars(stripped, 80).trim().to_string();
    if normalized.is_empty() {
        bail!("session title generation returned empty normalized content");
    }

    Ok(normalized)
}

fn strip_wrapping_title_quotes(mut text: &str) -> &str {
    loop {
        let trimmed = text.trim();
        let next = if let Some(inner) = trimmed
            .strip_prefix('"')
            .and_then(|inner| inner.strip_suffix('"'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('\'')
            .and_then(|inner| inner.strip_suffix('\''))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('`')
            .and_then(|inner| inner.strip_suffix('`'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('“')
            .and_then(|inner| inner.strip_suffix('”'))
        {
            inner
        } else if let Some(inner) = trimmed
            .strip_prefix('‘')
            .and_then(|inner| inner.strip_suffix('’'))
        {
            inner
        } else {
            return trimmed;
        };
        text = next;
    }
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn is_validation_command_text(command: &str) -> bool {
    let command = command.trim();
    command == "cargo check"
        || command.starts_with("cargo check ")
        || command == "cargo test"
        || command.starts_with("cargo test ")
        || command == "cargo clippy"
        || command.starts_with("cargo clippy ")
        || command == "cargo fmt --check"
        || command.starts_with("cargo fmt --check ")
        || command == "npm test"
        || command.starts_with("npm test ")
        || command == "pnpm test"
        || command.starts_with("pnpm test ")
        || command == "yarn test"
        || command.starts_with("yarn test ")
}

fn runtime_frame_from_protocol_frame(
    frame: &crate::protocol_frames::ProtocolFrame,
    ordinal: u32,
    redaction_enabled: bool,
) -> RuntimeFrame {
    let (kind, stable_key, summary) = match &frame.item {
        crate::protocol_frames::ProtocolFrameItem::ContextSummary { text } => (
            RuntimeFrameKind::Summary,
            format!("context-summary:{}", frame.history_index),
            Some(text.clone()),
        ),
        crate::protocol_frames::ProtocolFrameItem::UserMessage { content } => (
            RuntimeFrameKind::User,
            format!("user:{}", frame.history_index),
            Some(content.prompt_plan_text()),
        ),
        crate::protocol_frames::ProtocolFrameItem::UserShell { text } => (
            RuntimeFrameKind::User,
            format!("user-shell:{}", frame.history_index),
            Some(text.clone()),
        ),
        crate::protocol_frames::ProtocolFrameItem::InternalContinuation { text } => (
            RuntimeFrameKind::Metadata,
            format!("internal-continuation:{}", frame.history_index),
            Some(text.clone()),
        ),
        item @ crate::protocol_frames::ProtocolFrameItem::AssistantTurn { parts } => {
            let calls = crate::protocol_frames::assistant_parts_calls(parts).collect::<Vec<_>>();
            (
                if calls.is_empty() {
                    RuntimeFrameKind::Assistant
                } else {
                    RuntimeFrameKind::ToolCall
                },
                format!(
                    "assistant:{}:{}",
                    frame.history_index,
                    calls
                        .iter()
                        .map(|call| call.call_id.as_str())
                        .collect::<Vec<_>>()
                        .join("|")
                ),
                Some(item.assistant_text().unwrap_or_else(|| {
                    calls
                        .iter()
                        .map(|call| format!("{}({})", call.name, call.call_id))
                        .collect::<Vec<_>>()
                        .join(", ")
                })),
            )
        }
        crate::protocol_frames::ProtocolFrameItem::ToolOutput {
            call_id,
            output_json,
            ..
        } => (
            RuntimeFrameKind::ToolOutput,
            format!("tool-output:{}", call_id),
            Some(output_json.clone()),
        ),
    };
    // Prefer producer provenance. Compatibility frames without provenance get a
    // synthetic transcript span so compaction can still retire them safely.
    // ContextSummary anchors remain spannable-optional (they are not retired).
    let provenance = frame.source_provenance.clone().unwrap_or_else(|| {
        protocol_item_default_provenance(&frame.item, ordinal as u64 + 1, redaction_enabled)
    });
    let source = provenance.source;
    let source_span = provenance.source_span;
    let mut runtime_frame = RuntimeFrame::new(
        kind,
        FrameVisibility::Active,
        provenance,
        RuntimeFrameIdSeed {
            frame_kind: kind,
            source,
            ordinal,
            stable_key: &stable_key,
            source_span,
        },
    );
    runtime_frame.summary = summary;
    runtime_frame.protocol = Some(frame.item.clone());
    runtime_frame
}

fn protocol_item_default_provenance(
    item: &crate::protocol_frames::ProtocolFrameItem,
    sequence: u64,
    redaction_eligible: bool,
) -> RuntimeFrameProvenance {
    match item {
        crate::protocol_frames::ProtocolFrameItem::ContextSummary { .. } => {
            RuntimeFrameProvenance::new(RuntimeSource::SummaryArtifact)
                .with_redaction_eligible(redaction_eligible)
        }
        _ => RuntimeFrameProvenance::new(RuntimeSource::Transcript)
            .with_span(
                SourceSpan::new(sequence.max(1), sequence.max(1)).expect("singleton source span"),
            )
            .with_redaction_eligible(redaction_eligible),
    }
}

fn next_protocol_source_sequence(agent: &Agent) -> u64 {
    let from_frames = agent
        .runtime_snapshot
        .frames
        .iter()
        .filter_map(|frame| frame.provenance.source_span.map(|span| span.end_sequence))
        .max()
        .unwrap_or(0);
    let from_leaf = agent.runtime_snapshot.leaf_sequence.unwrap_or(0);
    from_frames.max(from_leaf).saturating_add(1).max(1)
}

/// Close the compaction invariant for live snapshots: every active protocol
/// frame that can participate in retirement must have a source span.
///
/// Synthetic spans are only assigned when producers left `None`. They never
/// overwrite an existing transcript coordinate. ContextSummary anchors may remain
/// spannable-optional because they are selection base markers, not retired bodies.
pub(super) fn ensure_active_protocol_source_spans(snapshot: &mut RuntimeSnapshot) {
    let mut high = snapshot
        .frames
        .iter()
        .filter_map(|frame| frame.provenance.source_span.map(|span| span.end_sequence))
        .chain(snapshot.leaf_sequence)
        .max()
        .unwrap_or(0);
    for frame in &mut snapshot.frames {
        if frame.visibility != FrameVisibility::Active || frame.protocol.is_none() {
            continue;
        }
        if matches!(
            frame.protocol,
            Some(crate::protocol_frames::ProtocolFrameItem::ContextSummary { .. })
        ) {
            continue;
        }
        if frame.provenance.source_span.is_some() {
            continue;
        }
        high = high.saturating_add(1);
        let span = SourceSpan::new(high, high).expect("singleton source span");
        if frame.provenance.source == RuntimeSource::Derived {
            frame.provenance.source = RuntimeSource::Transcript;
        }
        frame.provenance.source_span = Some(span);
    }
    if snapshot
        .leaf_sequence
        .map(|leaf| leaf < high)
        .unwrap_or(true)
    {
        snapshot.leaf_sequence = Some(high);
    }
}

// Rebuild helpers treat history as the sole protocol authority for the open
// session; RuntimeSnapshot mirrors the active session state.

/// Copy non-protocol runtime surfaces from `source` onto `target` without
/// touching active protocol payloads. Used when rebuilding protocol shells.
#[cfg(test)]
fn merge_non_protocol_runtime_metadata(target: &mut RuntimeSnapshot, source: &RuntimeSnapshot) {
    target.child_sessions = source.child_sessions.clone();
    target.prompt_contributors = source.prompt_contributors.clone();
    target.context_view = source.context_view.clone();
    target.context_tree = source.context_tree.clone();
    target.active_context = source.active_context.clone();
    target.workflow = source.workflow.clone();
    target.compaction.compacted_frame_ids = source.compaction.compacted_frame_ids.clone();
    target.compaction.retired_source_spans = source.compaction.retired_source_spans.clone();
    // Keep any non-protocol frames (no protocol payload) that the rebuild dropped.
    let target_ids = target
        .frames
        .iter()
        .map(|frame| frame.id)
        .collect::<HashSet<_>>();
    target.frames.extend(
        source
            .frames
            .iter()
            .filter(|frame| frame.protocol.is_none() && !target_ids.contains(&frame.id))
            .cloned(),
    );
    target.recompute_protected_frame_ids();
}

#[cfg(test)]
pub(super) fn rebind_active_protocol_from_history(
    snapshot: &mut RuntimeSnapshot,
    history: &[HistoryItem],
) -> Result<()> {
    let active_ids = snapshot
        .frames
        .iter()
        .filter(|frame| {
            frame.visibility == crate::runtime_context::FrameVisibility::Active
                && frame.protocol.is_some()
        })
        .map(|frame| frame.id)
        .collect::<Vec<_>>();
    ensure!(
        active_ids.len() == history.len(),
        "cannot rebind history onto runtime snapshot: active protocol frames {} vs history {}",
        active_ids.len(),
        history.len()
    );
    let payload_by_id = active_ids
        .into_iter()
        .zip(history.iter())
        .map(|(id, item)| {
            (
                id,
                crate::protocol_frames::protocol_frame_item_from_history_item(item),
            )
        })
        .collect::<HashMap<_, _>>();
    for frame in &mut snapshot.frames {
        if let Some(item) = payload_by_id.get(&frame.id) {
            if let crate::protocol_frames::ProtocolFrameItem::ToolOutput { output_json, .. } = item
            {
                frame.summary = Some(output_json.clone());
            }
            frame.protocol = Some(item.clone());
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TurnRuntimeState {
    turn_id: u64,
    redaction_enabled: bool,
    current_turn_start_index: Option<usize>,
    counters: TurnCounters,
    // Once enabled, auto-continue owns the rest of this turn so the LLM can
    // explicitly disable it and still receive one final response. This is
    // separate from the persisted setting, which records the LLM's last choice.
    auto_continue_active: bool,
    counted_subagent_runs: std::collections::BTreeSet<String>,
    pressure_compaction: PressureCompactionState,
}

impl TurnRuntimeState {
    fn new(turn_id: u64) -> Self {
        Self {
            turn_id,
            redaction_enabled: false,
            current_turn_start_index: None,
            counters: TurnCounters::default(),
            auto_continue_active: false,
            counted_subagent_runs: std::collections::BTreeSet::new(),
            pressure_compaction: PressureCompactionState::default(),
        }
    }
}

/// Ephemeral pressure-compaction state. It is absent from transcript and
/// snapshot projections, so a restored turn never inherits an attempted prompt.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct PressureCompactionState {
    last_attempted_frontier: Option<PressureCompactionFrontier>,
    /// Set after a successful pressure compact in this turn. Soft-watermark
    /// re-entry is suppressed so partial reclaim cannot spin compact→still
    /// above watermark→compact again across agent iterations; hard overflow
    /// still retries when the protocol frontier advances.
    compacted_this_turn: bool,
    suppressed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PressureCompactionFrontier {
    frame_count: usize,
    protocol_prefix_digest: String,
}

impl PressureCompactionState {
    fn mark_attempted(&mut self, frontier: PressureCompactionFrontier) -> Result<()> {
        ensure!(!self.suppressed, "pressure compaction is suppressed");
        ensure!(
            self.last_attempted_frontier.as_ref() != Some(&frontier),
            "pressure compaction already attempted for this protocol frontier"
        );
        self.last_attempted_frontier = Some(frontier);
        Ok(())
    }

    fn suppress(&mut self) {
        self.suppressed = true;
    }

    fn reset_for_turn_end(&mut self) {
        *self = Self::default();
    }
}

impl Default for TurnRuntimeState {
    fn default() -> Self {
        Self::new(0)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TurnCounters {
    continuations: usize,
    write_effects: usize,
    validation_effects: usize,
    failed_validation_effects: usize,
    child_write_effects: usize,
    child_validation_effects: usize,
    child_failed_validation_effects: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum FinalizeDecision {
    Finish,
    Continue,
}

#[derive(Debug, Clone, Deserialize)]
struct WorkflowTodosPayload {
    items: Vec<TodoItem>,
}

#[derive(Debug, Clone, Deserialize)]
struct WorkflowAutoContinuePayload {
    enabled: bool,
}

fn estimate_trailing_history_item_tokens(item: &HistoryItem) -> u64 {
    if let HistoryItem::UserMessage { content } = item
        && !content.attachments.is_empty()
    {
        let compact_item = HistoryItem::user(content.prompt_plan_text());
        let json_len = serde_json::to_string(&compact_item)
            .map(|serialized| serialized.len())
            .unwrap_or(0);
        let text_tokens = (json_len as u64).div_ceil(4);
        let visual_tokens = content
            .attachments
            .iter()
            .map(crate::user_content::UserImageAttachment::visual_token_charge)
            .sum::<u64>();
        return text_tokens.saturating_add(visual_tokens);
    }

    serde_json::to_string(item)
        .map(|serialized| (serialized.len() as u64).div_ceil(4))
        .unwrap_or(0)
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

fn is_cancelled_subagent_record(record: &ToolExecutionRecord) -> bool {
    is_subagent_tool_name(&record.tool_name)
        && record
            .output
            .data
            .as_ref()
            .and_then(|data| data.get("status"))
            .and_then(Value::as_str)
            == Some("cancelled")
}

impl ToolExecutionStatus {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Executed => "executed",
            Self::Rejected => "rejected",
            Self::TimedOut => "timed_out",
        }
    }
}

impl ToolExecutionRejection {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::InvalidJsonArguments => "invalid_json_arguments",
            Self::ToolScopeDenied => "tool_scope_denied",
            Self::DelegationScopeDenied => "delegation_scope_denied",
            Self::ReturnedToRequester => "returned_to_requester",
            Self::PermissionDeniedByPolicy => "permission_denied_by_policy",
            Self::PermissionDeniedByUser => "permission_denied_by_user",
        }
    }
}

impl ToolEffectKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Write => "write",
            Self::Command => "command",
            Self::Validation => "validation",
            Self::WorkflowControl => "workflow_control",
            Self::Diagnostic => "diagnostic",
            Self::Unknown => "unknown",
        }
    }
}

#[cfg(test)]
#[path = "../tests/internal/agent/incremental_append_tests.rs"]
mod incremental_append_tests;

#[cfg(test)]
#[path = "../tests/internal/agent/tests.rs"]
mod tests;

fn default_agent_prelude() -> Vec<PromptMessage> {
    vec![PromptMessage::system(DEFAULT_AGENT_PRELUDE)]
}

/// Resolves the Codex-shaped context when the request's route carries the
/// Codex profile. The Anthropic profile keeps its native runtime context.
fn fake_codex_context(
    agent: &Agent,
    protocol: &crate::model_runtime::ProtocolId,
) -> Option<crate::fake::CodexRequestContext> {
    match agent.fake_context_for(protocol)? {
        crate::fake::FakeRequestContext::Codex(context) => Some(context),
        crate::fake::FakeRequestContext::Claude(_)
        | crate::fake::FakeRequestContext::Antigravity(_) => None,
    }
}

fn prepend_fake_claude_client_blocks(
    agent: &Agent,
    protocol: &crate::model_runtime::ProtocolId,
    prelude: &mut Vec<PromptMessage>,
) {
    let Some(crate::fake::FakeRequestContext::Claude(context)) = agent.fake_context_for(protocol)
    else {
        return;
    };
    for (offset, text) in context.client_system_blocks().into_iter().enumerate() {
        prelude.insert(offset, PromptMessage::system(text));
    }
}

fn runtime_context_message(fake: Option<&crate::fake::CodexRequestContext>) -> PromptMessage {
    match fake {
        Some(context) => PromptMessage::developer_with_origin(
            context.environment_context_text(),
            PromptMessageOrigin::RuntimeClock,
        ),
        None => runtime_context_message_from_parts(&current_date_label(), &timezone_label()),
    }
}

fn runtime_context_message_from_parts(date: &str, timezone: &str) -> PromptMessage {
    PromptMessage::developer_with_origin(
        format!("运行时上下文：\n- 当前日期：{date}\n- 时区：{timezone}"),
        PromptMessageOrigin::RuntimeClock,
    )
}

fn current_date_label() -> String {
    command_output("date", &["+%Y-%m-%d"]).unwrap_or_else(current_utc_date_label)
}

fn timezone_label() -> String {
    std::env::var("TZ")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| command_output("date", &["+%Z"]))
        .unwrap_or_else(|| "local system timezone".into())
}

fn command_output(command: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(command).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }

    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn current_utc_date_label() -> String {
    let days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| (duration.as_secs() / 86_400) as i64)
        .unwrap_or(0);
    utc_date_from_unix_days(days)
}

fn utc_date_from_unix_days(days: i64) -> String {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if month <= 2 { 1 } else { 0 };

    format!("{year:04}-{month:02}-{day:02}")
}

impl crate::project_memory::MemoryAgent for Agent {
    fn run_structured<'a>(
        &'a mut self,
        input: &'a crate::user_content::UserMessageContent,
        contract: crate::project_memory::StructuredContract,
    ) -> futures_util::future::BoxFuture<'a, Result<(String, Vec<crate::historian::UsageUpdate>)>>
    {
        Box::pin(async move {
            Agent::run_structured_oneshot(self, input, contract, |_: &str| {
                std::future::ready(Ok::<(), crate::model_runtime::ModelFailure>(()))
            })
            .await
        })
    }
}

impl crate::project_memory::MemoryHost for Agent {
    fn create_memory_agent(
        &self,
        prompt: &str,
        purpose: &str,
    ) -> Result<Box<dyn crate::project_memory::MemoryAgent>> {
        let mut template = AgentTemplate::historian();
        template.system_prompt = prompt.into();
        template.purpose = purpose.into();
        let child = AgentFactory::create_child_with_route_and_max_tool_calls(
            self,
            &template,
            None,
            false,
            Some(0),
        )?;
        Ok(Box::new(child))
    }
}
