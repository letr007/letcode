export type SessionRunStatus = "idle" | "running" | "compacting";

export type ConnectionStatus =
  | "disconnected"
  | "connecting"
  | "connected"
  | "reconnecting";

export interface SessionMetaView {
  id: string;
  title?: string | null;
  status: SessionRunStatus;
}

export interface SessionTransition {
  kind: "create" | "switch" | "close";
  sessionId?: string;
  pendingUserTurn?: { id: string; end: TurnEndView; timing?: TurnTiming; empty: boolean };
}

export interface RetryState {
  phase: "scheduled" | "started";
  reason?: string;
  attempt: number;
  maxAttempts: number;
  deadline: number;
}

export interface ModelFailureSummary {
  reason: string;
  status?: number;
  retry_exhausted_attempts?: number;
}

export interface ModelOptionView {
  id: string;
  label: string;
  context_window_tokens?: number | null;
  supports_input_images?: boolean;
  supports_input_pdf?: boolean;
  default_reasoning_effort?: string | null;
  reasoning_efforts: string[];
}

export interface McpToolView {
  name: string;
  description: string;
}

export interface McpServerView {
  name: string;
  enabled: boolean;
  status: "online" | "offline" | "disabled" | string;
  tool_count: number;
  error?: string | null;
  updating: boolean;
  tools?: McpToolView[];
}

export interface SkillCardView {
  name: string;
  description: string;
  location: string;
}

export interface SettingsSnapshotView {
  model_id: string;
  model_label: string;
  reasoning_effort?: string | null;
  permission_mode: string;
  fast_mode?: string | null;
  fake_client?: string | null;
  redact_enabled?: boolean;
  redact_status?: string | null;
  mcp_servers?: McpServerView[];
  skills?: SkillCardView[];
  models: ModelOptionView[];
}

export interface ActiveToolView {
  call_id: string;
  started_at_ms?: number;
  finished_at_ms?: number;
  duration_ms?: number;
  name: string;
  summary: string;
  arguments?: string | null;
  status: string;
  output: string;
  live?: boolean;
}

export interface ActiveTurnStepView {
  last_message?: string | null;
  event_seq?: number;
  message_id?: string | null;
  stream_key?: string | null;
  reasoning_item_id?: string | null;
  reasoning: string;
  reasoning_done: boolean;
  assistant_text: string;
  tools: ActiveToolView[];
}

export interface TurnTiming {
  started_at_ms: number;
  finished_at_ms?: number | null;
  waiting_ms: number;
  waiting_since_ms?: number | null;
  outcome?: "completed" | "failed" | "interrupted" | "aborted" | null;
}

export interface ActiveTurnView {
  steps: ActiveTurnStepView[];
  timing?: TurnTiming;
  user_message_id?: string;
  subagent_run_ids?: string[];
}

export type ShellStatus = "running" | "finished" | "cancelled" | "error";

export interface ShellView {
  sequence?: number;
  event_seq?: number;
  id: string;
  session_id: string;
  command: string;
  status: ShellStatus;
  stdout: string;
  stderr: string;
  stdout_truncated: boolean;
  stderr_truncated: boolean;
  exit_code?: number | null;
  cancelled: boolean;
  error?: string | null;
}

export interface ShellListResponse {
  session_id: string;
  shells: ShellView[];
}

export interface QueuedPromptView {
  submission_id: string;
  text: string;
  selected_skills?: string[];
  history_skills?: HistorySkills;
  attachment_count: number;
}

export interface RunningTaskView {
  id: string;
  started_at_ms?: number;
  kind: "subagent" | "shell";
  status: "running" | "stopping";
  stop_id?: string;
  name: string;
  title: string;
  detail: string;
  child_session_id?: string | null;
}

export interface ChildSessionView {
  child_session_id: string;
  agent_name: string;
  status: string;
  summary: string;
  timestamp_ms: number;
  pool_ordinal: number;
}

export interface ChildSessionsResponse {
  session_id: string;
  children: ChildSessionView[];
}

export type ChildOutput =
  | { kind: "snapshot"; active_turn: ActiveTurnView; messages?: HistoryMessageView[]; refresh?: boolean }
  | { kind: "assistant_delta"; message_id?: string | null; delta: string }
  | { kind: "reasoning_delta"; item_id: string; delta: string }
  | { kind: "tool_output_delta"; call_id: string; chunk: string }
  | { kind: "closed" };

export interface ChildFrame extends SessionTarget {
  child_session_id: string;
  child_instance_id: string | null;
  output: ChildOutput;
}

export interface ChildSessionMessagesResponse {
  parent_session_id: string;
  child_session_id: string;
  messages: HistoryMessageView[];
  active_turn?: ActiveTurnView | null;
}

export interface TodoItemView {
  id: string;
  content: string;
  status: string;
}

export interface PromptCompositionEntryView {
  category: string;
  estimated_tokens: number;
  segments: number;
}

export interface TokenUsageView {
  used_tokens: number;
  context_window_tokens: number;
  input_tokens: number;
  output_tokens: number;
  cached_tokens: number;
  prompt_composition?: PromptCompositionEntryView[];
}

export interface PendingPermissionView {
  request_id: string;
  call_id: string;
  tool_name: string;
  summary: string;
  arguments?: string | null;
  rationale?: string | null;
  origin_label?: string | null;
  can_allow_always: boolean;
  grant_summary?: string | null;
  child_session_id?: string | null;
  agent_name?: string | null;
}

export interface QuestionOption {
  label: string;
  description: string;
}

export interface QuestionSpec {
  question: string;
  header: string;
  options: QuestionOption[];
  multiple: boolean;
}

export interface PendingQuestionView {
  request_id: string;
  questions: QuestionSpec[];
  child_session_id?: string | null;
}

export interface SessionTarget {
  session_id: string;
  instance_id: string;
}

export type QueuedSettingView =
  | { model_id: string }
  | { permission_mode: "safe" | "default" | "auto" | "yolo" }
  | { reasoning_effort: string }
  | { fast_mode: string | null }
  | { fake_client: string | null }
  | { toggle_fast_mode: null }
  | { toggle_mcp_server: string }
  | { expert_allowed_models: { agent_name: string; model_ids: string[]; fallback_to_main?: boolean; follow_main?: boolean } };

export type QueueItemView =
  | { kind: "prompt"; submission_id: string }
  | { kind: "setting"; setting: QueuedSettingView }
  | { kind: "configuration" }
  | { kind: "peer"; from_session_id: string };

export interface ServerSnapshot {
  instance_id: string;
  protocol_version: number;
  latest_seq: number;
  oldest_seq: number;
  workspace_dir: string;
  workspace_name: string;
  git_branch?: string | null;
  context_branch?: string | null;
  session: SessionMetaView;
  settings: SettingsSnapshotView;
  active_turn?: ActiveTurnView | null;
  pending_queue: QueueItemView[];
  queued_prompts: QueuedPromptView[];
  shells: ShellView[];
  todos: TodoItemView[];
  tasks: RunningTaskView[];
  token_usage?: TokenUsageView | null;
  output_token_rate?: number | null;
  pending_permissions: PendingPermissionView[];
  pending_questions: PendingQuestionView[];
}

export interface ServerEventEnvelope<T = unknown> extends SessionTarget {
  seq: number;
  ts_ms: number;
  type: string;
  payload: T;
}

export interface SessionSummaryView {
  id: string;
  is_empty_draft: boolean;
  title?: string | null;
  model?: string | null;
  workspace_root?: string | null;
  updated_at_ms?: number | null;
  archived: boolean;
  status?: SessionRunStatus;
  pending_permissions_count?: number;
  pending_questions_count?: number;
  active?: boolean;
}

export interface SessionActivatedResponse extends SessionTarget {
  snapshot: ServerSnapshot;
}

export interface SessionStatusChange {
  session_id: string;
  session?: SessionSummaryView;
  active: boolean;
  status: SessionRunStatus;
  title?: string | null;
  pending_permissions_count: number;
  pending_questions_count: number;
  deleted: boolean;
}

export interface SessionListResponse {
  sessions: SessionSummaryView[];
}

export interface TokenUsage {
  requests: number;
  unreported_requests: number;
  input_tokens: number;
  cached_input_tokens: number;
  unknown_cache_input_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
}

export interface DailyUsage {
  /** Local days since 1970-01-01. */
  day: number;
  usage: TokenUsage;
  turns: number;
}

export interface UsageStats {
  total: TokenUsage;
  turns: number;
  sessions: number;
  active_days: number;
  current_streak_days: number;
  longest_streak_days: number;
  days: DailyUsage[];
  models: { model: string; usage: TokenUsage }[];
  workspaces: { workspace: string | null; usage: TokenUsage }[];
  tools: { name: string; calls: number; failed: number }[];
}

export interface UsageReport {
  all: UsageStats;
  workspace: UsageStats | null;
  today: number;
}

export type HistoryEntryDetail =
  | { kind: "reasoning"; content: string; duration_ms?: number | null }
  | {
      kind: "tool";
      call_id: string;
      name: string;
      arguments: string;
      status: "pending" | "completed" | "failed" | "cancelled";
      output?: string | null;
    }
  | { kind: "compaction"; content: string }
  | { kind: "shell"; output: string };

export interface HistorySkills {
  entry_id: string;
  names: string[];
}

export interface HistoryDraft {
  entry_id: string;
  text: string;
  selected_skills: string[];
  attachments: AttachmentUploadResponse[];
}

export interface HistorySelectionResponse {
  session_id: string;
  draft: Omit<HistoryDraft, "entry_id"> | null;
}

export interface HistoryEntryView {
  id: string;
  parent_id: string | null;
  sequence: number;
  branch_id: string;
  kind: "user" | "assistant" | "other";
  label: string;
  navigable: boolean;
  details: HistoryEntryDetail[];
}

export interface SessionHistoryResponse {
  session_id: string;
  entries: HistoryEntryView[];
  current_entry_id: string | null;
}

export interface HistoryAttachmentView {
  id: string;
  label: string;
  mime: string;
}

export interface HistoryToolView {
  call_id: string;
  started_at_ms?: number;
  finished_at_ms?: number;
  duration_ms?: number;
  name: string;
  summary: string;
  arguments?: string | null;
  status: string;
  output?: string | null;
}

export interface SubagentResultView {
  run_id: string;
  child_session_id: string;
  agent_name: string;
  status: string;
  summary: string;
  structured_result?: Record<string, unknown> | null;
}

export interface TurnEndView {
  id: string;
  outcome: NonNullable<TurnTiming["outcome"]>;
  recovered: boolean;
}

export interface HistoryMessageView {
  turn_end?: TurnEndView;
  turn_timing?: TurnTiming;
  turn_row?: { kind: "process" } | { kind: "answer"; text?: string };
  sequence?: number;
  event_seq?: number;
  id: string;
  role: string;
  text: string;
  selected_skills?: string[];
  stream_key?: string | null;
  reasoning?: string | null;
  attachments: HistoryAttachmentView[];
  tools: HistoryToolView[];
  subagent_result?: SubagentResultView | null;
}

export interface SessionMessagesResponse {
  session_id: string;
  messages: HistoryMessageView[];
  next_before?: number | null;
  total: number;
}

export interface AttachmentUploadResponse {
  attachment_id: string;
  label: string;
  mime: string;
  size_bytes: number;
}

export interface VapidPublicKeyResponse {
  enabled: boolean;
  public_key?: string | null;
}

export type PermissionDecisionKind = "allow_once" | "allow_always" | "deny";

export interface SessionInitialSettings {
  model_id?: string;
  reasoning_effort?: string;
  permission_mode?: string;
  fast_mode?: string | null;
  fake_client?: string | null;
}

export interface UpdateSettingsRequest extends SessionInitialSettings {
  session_id?: string;
  redact_enabled?: boolean;
  toggle_mcp_server?: string;
}

export interface BannerState {
  message: string;
  code?: string;
}

export interface ExpertAgentView {
  agent_name: string;
  route_id: string;
  allowed_models: string[];
  follow_main: boolean;
  reasoning_effort?: string;
  reasoning_efforts: string[];
  backend?: "chat" | "jev";
  fallback_to_main?: boolean;
}

export interface AgentsCatalogResponse {
  revision: string;
  experts: ExpertAgentView[];
}

export type ModelCapabilitySetting = boolean | "auto" | null;

export type MaxOutputTokensSetting = number | "auto" | "omit" | null;

export interface ResolvedModelConfigView {
  fast_modes?: string[];
  context_window?: number | null;
  input_limit?: number | null;
  output_limit?: number | null;
  max_output_tokens?: MaxOutputTokensSetting;
  reasoning_effort?: string | null;
  reasoning_efforts?: string[];
  supports_tools?: boolean;
  supports_reasoning?: boolean;
  supports_input_images?: boolean;
  supports_input_pdf?: boolean;
  parallel_tool_calls?: boolean;
  service_tier?: string | null;
  metadata_model?: string | null;
  metadata_sources?: Record<string, string>;
}

export interface ProviderModelConfigView {
  id: string;
  label: string;
  display_name?: string | null;
  model_override?: string | null;
  protocol?: string | null;
  context_window?: number | null;
  max_output_tokens?: MaxOutputTokensSetting;
  reasoning_effort?: string | null;
  reasoning_efforts: string[];
  supports_tools?: ModelCapabilitySetting;
  supports_reasoning?: ModelCapabilitySetting;
  supports_input_images?: ModelCapabilitySetting;
  supports_input_pdf?: ModelCapabilitySetting;
  parallel_tool_calls?: boolean | null;
  thinking_display?: string | null;
  advanced?: Record<string, unknown>;
  resolved: ResolvedModelConfigView;
}

export interface ProviderConfigView {
  chatgpt_account?: string;
  name: string;
  protocol: string | null;
  base_url: string;
  has_credential: boolean;
  credential_env?: string | null;
  has_stored_credential: boolean;
  credential_source: "environment" | "inline" | "none" | "chatgpt";
  default_credential_env: string;
  default_model: string;
  advanced?: Record<string, unknown>;
  models: ProviderModelConfigView[];
}

export interface ConfigEntryUpdate {
  path: string[];
  kind: string;
  value?: string;
  delete?: boolean;
}

export interface ConfigEntryView {
  path: string[];
  section: string;
  label: string;
  display: string;
  edit_value?: string | null;
  kind: string;
  sensitive: boolean;
  is_default?: boolean;
}

export interface ConfigSnapshotResponse {
  revision: string;
  config_path: string;
  active_provider: string;
  subagents_mode: string;
  submit_while_running: string;
  providers: ProviderConfigView[];
  entries: ConfigEntryView[];
}

export interface UpdateConfigRequest {
  add_chatgpt?: { account: string; model: string };
  revision: string;
  active_provider?: string;
  subagents_mode?: string;
  submit_while_running?: string;
  set_entry?: ConfigEntryUpdate;
  set_entries?: ConfigEntryUpdate[];
  upsert_provider?: {
    name: string;
    protocol?: string | null;
    base_url: string;
    api_key?: string | null;
    credential_env?: string | null;
    default_model: string;
    advanced?: Record<string, unknown>;
    import_models?: string[];
  };
  delete_provider?: string;
  upsert_model?: {
    provider: string;
    model_id: string;
    display_name?: string | null;
    model_override?: string | null;
    protocol?: string | null;
    context_window?: number | null;
    max_output_tokens?: MaxOutputTokensSetting;
    reasoning_effort?: string | null;
    reasoning_efforts?: string[] | null;
    supports_tools?: ModelCapabilitySetting;
    supports_reasoning?: ModelCapabilitySetting;
    supports_input_images?: ModelCapabilitySetting;
  supports_input_pdf?: ModelCapabilitySetting;
    parallel_tool_calls?: boolean | null;
    thinking_display?: string | null;
    advanced?: Record<string, unknown>;
    set_default?: boolean;
  };
  delete_model?: {
    provider: string;
    model_id: string;
  };
}

export type WorkspaceStatus = "stopped" | "starting" | "running" | "stopping" | "failed";

export interface WorkspaceView {
  id: string;
  name: string;
  path: string;
  status: WorkspaceStatus;
  error?: string | null;
  remote_url?: string | null;
  remote_workspace_id?: string | null;
  remote_client_name?: string | null;
}

export interface RemoteWorkspaceSummary {
  id: string;
  name: string;
  path: string;
  status: string;
  error?: string | null;
}

export interface RemoteServerProbe {
  url: string;
  version: string;
  protocol_version: number;
  default_workspace_id: string | null;
  workspaces: RemoteWorkspaceSummary[];
}

export interface ConnectRemoteWorkspaceRequest {
  url: string;
  token: string;
  workspace_id?: string;
  path?: string;
  name?: string;
}

export interface RemoteClientView {
  id: string;
  url: string;
  name: string | null;
}

export type SetupRequest =
  | { base_url: string; api_key: string; model: string }
  | { chatgpt_account: string; model: string };

export interface WorkspacesResponse {
  setup_required?: boolean;
  remote_clients?: RemoteClientView[];
  default_workspace_id: string;
  workspaces: WorkspaceView[];
}

export interface WorkspaceDirectoryView {
  name: string;
  path: string;
}

export interface WorkspaceDirectoriesResponse {
  path: string;
  parent: string | null;
  directories: WorkspaceDirectoryView[];
}
