import type { TriState } from "./providerModelConfig";

export type BoolChoice = "" | "true" | "false";

export interface ModelAdvancedDraft {
  inputLimit: string;
  outputLimit: string;
  effectiveInputLimit: string;
  metadataModel: string;
  capabilitiesParallelToolCalls: TriState;
  capabilitiesServiceTier: TriState;
  capabilitiesStructuredOutput: string;
  temperature: string;
  topP: string;
  reasoningSummary: string;
  textVerbosity: string;
  serviceTier: string;
  cacheEnabled: BoolChoice;
  cacheRetention: string;
  cacheNamespace: string;
  transportWebsocket: BoolChoice;
  variant: string;
  anthropicThinkingMode: string;
  anthropicThinkingBudget: string;
  anthropicVersion: string;
  anthropicBetas: string;
  responsesStore: BoolChoice;
  responsesInclude: string;
  responsesAsyncTools: string;
  completionsIncludeUsage: BoolChoice;
  completionsMaxTokensField: string;
  completionsDeveloperRole: string;
  qwenThinkingBudget: string;
  qwenPreserveThinking: BoolChoice;
  glmClearThinking: BoolChoice;
  googleThinkingBudget: string;
  googleIncludeThoughts: BoolChoice;
  googleCachedContent: string;
}

export interface ProviderAdvancedDraft {
  authType: string;
  authName: string;
  connectTimeoutSecs: string;
  noProxyLoopback: BoolChoice;
  retryEnabled: BoolChoice;
  retryMaxAttempts: string;
  retryMaxRecoveryAttempts: string;
  retryInitialDelaySecs: string;
  retryExponentialBackoff: BoolChoice;
  retryBackoffMultiplier: string;
  retryJitterSecs: string;
  cacheEnabled: BoolChoice;
  cacheRetention: string;
  cacheNamespace: string;
  variant: string;
  endpointResponsesPath: string;
  endpointCompletionsPath: string;
  endpointAnthropicPath: string;
  endpointGooglePath: string;
  endpointJevPath: string;
  headers: string;
  query: string;
}

function strVal(raw: Record<string, unknown> | undefined, key: string): string {
  const v = raw?.[key];
  return typeof v === "string" ? v : typeof v === "number" ? String(v) : "";
}

function boolChoiceVal(raw: Record<string, unknown> | undefined, key: string): BoolChoice {
  const v = raw?.[key];
  if (v === true) return "true";
  if (v === false) return "false";
  return "";
}

function triStateVal(raw: Record<string, unknown> | undefined, key: string): TriState {
  const v = raw?.[key];
  if (v === true) return "true";
  if (v === false) return "false";
  return "auto";
}

function arrayVal(raw: Record<string, unknown> | undefined, key: string): string {
  const v = raw?.[key];
  if (!Array.isArray(v)) return "";
  return v.filter((item): item is string => typeof item === "string").join(", ");
}

export function formatKvMap(raw: unknown): string {
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) return "";
  return Object.entries(raw as Record<string, unknown>)
    .filter(([, value]) => typeof value === "string")
    .map(([key, value]) => `${key}: ${value}`)
    .join("\n");
}

export function parseKvMap(
  text: string,
): { ok: true; value: Record<string, string> | null } | { ok: false } {
  const lines = text
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter(Boolean);
  if (lines.length === 0) return { ok: true, value: null };
  const result: Record<string, string> = {};
  for (const line of lines) {
    const colon = line.indexOf(":");
    const equals = line.indexOf("=");
    const sep =
      colon >= 0 && (equals < 0 || colon < equals)
        ? colon
        : equals;
    if (sep <= 0) return { ok: false };
    const key = line.slice(0, sep).trim();
    const value = line.slice(sep + 1).trim();
    if (!key) return { ok: false };
    result[key] = value;
  }
  return { ok: true, value: result };
}

function parseOptionalInt(
  raw: string,
  min: number,
  max = Number.MAX_SAFE_INTEGER,
): { ok: true; value: number | null } | { ok: false } {
  const text = raw.trim();
  if (!text) return { ok: true, value: null };
  if (!/^-?\d+$/.test(text)) return { ok: false };
  const n = Number(text);
  if (!Number.isSafeInteger(n) || n < min || n > max) return { ok: false };
  return { ok: true, value: n };
}

function parseOptionalFloat(
  raw: string,
  min: number,
  max = Number.POSITIVE_INFINITY,
): { ok: true; value: number | null } | { ok: false } {
  const text = raw.trim();
  if (!text) return { ok: true, value: null };
  const n = Number(text);
  if (!Number.isFinite(n) || n < min || n > max) return { ok: false };
  return { ok: true, value: n };
}

function parseCommaList(raw: string): string[] | null {
  const items = raw
    .split(",")
    .map((item) => item.trim())
    .filter(Boolean);
  return items.length > 0 ? items : null;
}

function parseBoolChoice(value: BoolChoice): boolean | null {
  if (value === "true") return true;
  if (value === "false") return false;
  return null;
}

function parseTriState(value: TriState): boolean | null {
  if (value === "true") return true;
  if (value === "false") return false;
  return null;
}

function canonicalEquals(a: unknown, b: unknown): boolean {
  return JSON.stringify(a ?? null) === JSON.stringify(b ?? null);
}

export function createModelAdvancedDraft(
  raw?: Record<string, unknown>,
): ModelAdvancedDraft {
  return {
    inputLimit: strVal(raw, "input_limit"),
    outputLimit: strVal(raw, "output_limit"),
    effectiveInputLimit: strVal(raw, "effective_input_limit_tokens"),
    metadataModel: strVal(raw, "metadata_model"),
    capabilitiesParallelToolCalls: triStateVal(raw, "capabilities_parallel_tool_calls"),
    capabilitiesServiceTier: triStateVal(raw, "capabilities_service_tier"),
    capabilitiesStructuredOutput: strVal(raw, "capabilities_structured_output"),
    temperature: strVal(raw, "temperature"),
    topP: strVal(raw, "top_p"),
    reasoningSummary: strVal(raw, "reasoning_summary"),
    textVerbosity: strVal(raw, "text_verbosity"),
    serviceTier: strVal(raw, "service_tier"),
    cacheEnabled: boolChoiceVal(raw, "cache_enabled"),
    cacheRetention: strVal(raw, "cache_retention"),
    cacheNamespace: strVal(raw, "cache_namespace"),
    transportWebsocket: boolChoiceVal(raw, "transport_websocket"),
    variant: strVal(raw, "variant"),
    anthropicThinkingMode: strVal(raw, "anthropic_thinking_mode"),
    anthropicThinkingBudget: strVal(raw, "anthropic_thinking_budget"),
    anthropicVersion: strVal(raw, "anthropic_version"),
    anthropicBetas: arrayVal(raw, "anthropic_betas"),
    responsesStore: boolChoiceVal(raw, "responses_store"),
    responsesInclude: arrayVal(raw, "responses_include"),
    responsesAsyncTools: arrayVal(raw, "responses_async_tools"),
    completionsIncludeUsage: boolChoiceVal(raw, "completions_include_usage"),
    completionsMaxTokensField: strVal(raw, "completions_max_tokens_field"),
    completionsDeveloperRole: strVal(raw, "completions_developer_role"),
    qwenThinkingBudget: strVal(raw, "qwen_thinking_budget"),
    qwenPreserveThinking: boolChoiceVal(raw, "qwen_preserve_thinking"),
    glmClearThinking: boolChoiceVal(raw, "glm_clear_thinking"),
    googleThinkingBudget: strVal(raw, "google_thinking_budget"),
    googleIncludeThoughts: boolChoiceVal(raw, "google_include_thoughts"),
    googleCachedContent: strVal(raw, "google_cached_content"),
  };
}

export function buildModelAdvancedPatch(
  draft: ModelAdvancedDraft,
  original: Record<string, unknown> | undefined,
  isCreate: boolean,
):
  | { ok: true; patch: Record<string, unknown>; changed: boolean }
  | { ok: false; field: string } {
  const inputLimit = parseOptionalInt(draft.inputLimit, 1);
  if (!inputLimit.ok) return { ok: false, field: "input_limit" };
  const outputLimit = parseOptionalInt(draft.outputLimit, 1);
  if (!outputLimit.ok) return { ok: false, field: "output_limit" };
  const effectiveInputLimit = parseOptionalInt(draft.effectiveInputLimit, 1);
  if (!effectiveInputLimit.ok) return { ok: false, field: "effective_input_limit_tokens" };
  const temperature = parseOptionalFloat(draft.temperature, 0, 2);
  if (!temperature.ok) return { ok: false, field: "temperature" };
  const topP = parseOptionalFloat(draft.topP, 0, 1);
  if (!topP.ok) return { ok: false, field: "top_p" };
  const anthropicBudget = parseOptionalInt(draft.anthropicThinkingBudget, 1024);
  if (!anthropicBudget.ok) return { ok: false, field: "anthropic_thinking_budget" };
  const qwenBudget = parseOptionalInt(draft.qwenThinkingBudget, 0);
  if (!qwenBudget.ok) return { ok: false, field: "qwen_thinking_budget" };
  const googleBudget = parseOptionalInt(draft.googleThinkingBudget, -1);
  if (!googleBudget.ok) return { ok: false, field: "google_thinking_budget" };

  const next: Record<string, unknown> = {
    input_limit: inputLimit.value,
    output_limit: outputLimit.value,
    effective_input_limit_tokens: effectiveInputLimit.value,
    metadata_model: draft.metadataModel.trim() || null,
    capabilities_parallel_tool_calls: parseTriState(draft.capabilitiesParallelToolCalls),
    capabilities_service_tier: parseTriState(draft.capabilitiesServiceTier),
    capabilities_structured_output: draft.capabilitiesStructuredOutput.trim() || null,
    temperature: temperature.value,
    top_p: topP.value,
    reasoning_summary: draft.reasoningSummary.trim() || null,
    text_verbosity: draft.textVerbosity.trim() || null,
    service_tier: draft.serviceTier.trim() || null,
    cache_enabled: parseBoolChoice(draft.cacheEnabled),
    cache_retention: draft.cacheRetention.trim() || null,
    cache_namespace: draft.cacheNamespace.trim() || null,
    transport_websocket: parseBoolChoice(draft.transportWebsocket),
    variant: draft.variant.trim() || null,
    anthropic_thinking_mode: draft.anthropicThinkingMode.trim() || null,
    anthropic_thinking_budget: anthropicBudget.value,
    anthropic_version: draft.anthropicVersion.trim() || null,
    anthropic_betas: parseCommaList(draft.anthropicBetas),
    responses_store: parseBoolChoice(draft.responsesStore),
    responses_include: parseCommaList(draft.responsesInclude),
    responses_async_tools: parseCommaList(draft.responsesAsyncTools),
    completions_include_usage: parseBoolChoice(draft.completionsIncludeUsage),
    completions_max_tokens_field: draft.completionsMaxTokensField.trim() || null,
    completions_developer_role: draft.completionsDeveloperRole.trim() || null,
    qwen_thinking_budget: qwenBudget.value,
    qwen_preserve_thinking: parseBoolChoice(draft.qwenPreserveThinking),
    glm_clear_thinking: parseBoolChoice(draft.glmClearThinking),
    google_thinking_budget: googleBudget.value,
    google_include_thoughts: parseBoolChoice(draft.googleIncludeThoughts),
    google_cached_content: draft.googleCachedContent.trim() || null,
  };

  const patch: Record<string, unknown> = {};
  let changed = false;
  for (const [key, value] of Object.entries(next)) {
    if (isCreate) {
      if (value !== null) {
        patch[key] = value;
        changed = true;
      }
      continue;
    }
    const prev =
      key === "capabilities_parallel_tool_calls" || key === "capabilities_service_tier"
        ? parseTriState(triStateVal(original, key))
        : (original?.[key] ?? null);
    if (!canonicalEquals(value, prev)) {
      patch[key] = value;
      changed = true;
    }
  }
  return { ok: true, patch, changed };
}

export function createProviderAdvancedDraft(
  raw?: Record<string, unknown>,
): ProviderAdvancedDraft {
  return {
    authType: strVal(raw, "auth_type"),
    authName: strVal(raw, "auth_name"),
    connectTimeoutSecs: strVal(raw, "connect_timeout_secs"),
    noProxyLoopback: boolChoiceVal(raw, "no_proxy_loopback"),
    retryEnabled: boolChoiceVal(raw, "retry_enabled"),
    retryMaxAttempts: strVal(raw, "retry_max_attempts"),
    retryMaxRecoveryAttempts: strVal(raw, "retry_max_recovery_attempts"),
    retryInitialDelaySecs: strVal(raw, "retry_initial_delay_secs"),
    retryExponentialBackoff: boolChoiceVal(raw, "retry_exponential_backoff"),
    retryBackoffMultiplier: strVal(raw, "retry_backoff_multiplier"),
    retryJitterSecs: strVal(raw, "retry_jitter_secs"),
    cacheEnabled: boolChoiceVal(raw, "cache_enabled"),
    cacheRetention: strVal(raw, "cache_retention"),
    cacheNamespace: strVal(raw, "cache_namespace"),
    variant: strVal(raw, "variant"),
    endpointResponsesPath: strVal(raw, "endpoint_responses_path"),
    endpointCompletionsPath: strVal(raw, "endpoint_completions_path"),
    endpointAnthropicPath: strVal(raw, "endpoint_anthropic_path"),
    endpointGooglePath: strVal(raw, "endpoint_google_path"),
    endpointJevPath: strVal(raw, "endpoint_jev_path"),
    headers: formatKvMap(raw?.headers),
    query: formatKvMap(raw?.query),
  };
}

export function buildProviderAdvancedPatch(
  draft: ProviderAdvancedDraft,
  original: Record<string, unknown> | undefined,
  isCreate: boolean,
):
  | { ok: true; patch: Record<string, unknown>; changed: boolean }
  | { ok: false; field: string } {
  const connectTimeout = parseOptionalInt(draft.connectTimeoutSecs, 1);
  if (!connectTimeout.ok) return { ok: false, field: "connect_timeout_secs" };
  const maxAttempts = parseOptionalInt(draft.retryMaxAttempts, 1, 9000);
  if (!maxAttempts.ok) return { ok: false, field: "retry_max_attempts" };
  const maxRecovery = parseOptionalInt(draft.retryMaxRecoveryAttempts, 0, 10);
  if (!maxRecovery.ok) return { ok: false, field: "retry_max_recovery_attempts" };
  const initialDelay = parseOptionalInt(draft.retryInitialDelaySecs, 0);
  if (!initialDelay.ok) return { ok: false, field: "retry_initial_delay_secs" };
  const multiplier = parseOptionalFloat(draft.retryBackoffMultiplier, 0.01);
  if (!multiplier.ok) return { ok: false, field: "retry_backoff_multiplier" };
  const jitter = parseOptionalInt(draft.retryJitterSecs, 0);
  if (!jitter.ok) return { ok: false, field: "retry_jitter_secs" };
  const headers = parseKvMap(draft.headers);
  if (!headers.ok) return { ok: false, field: "headers" };
  const query = parseKvMap(draft.query);
  if (!query.ok) return { ok: false, field: "query" };

  const next: Record<string, unknown> = {
    auth_type: draft.authType.trim() || null,
    auth_name: draft.authName.trim() || null,
    connect_timeout_secs: connectTimeout.value,
    no_proxy_loopback: parseBoolChoice(draft.noProxyLoopback),
    retry_enabled: parseBoolChoice(draft.retryEnabled),
    retry_max_attempts: maxAttempts.value,
    retry_max_recovery_attempts: maxRecovery.value,
    retry_initial_delay_secs: initialDelay.value,
    retry_exponential_backoff: parseBoolChoice(draft.retryExponentialBackoff),
    retry_backoff_multiplier: multiplier.value,
    retry_jitter_secs: jitter.value,
    cache_enabled: parseBoolChoice(draft.cacheEnabled),
    cache_retention: draft.cacheRetention.trim() || null,
    cache_namespace: draft.cacheNamespace.trim() || null,
    variant: draft.variant.trim() || null,
    endpoint_responses_path: draft.endpointResponsesPath.trim() || null,
    endpoint_completions_path: draft.endpointCompletionsPath.trim() || null,
    endpoint_anthropic_path: draft.endpointAnthropicPath.trim() || null,
    endpoint_google_path: draft.endpointGooglePath.trim() || null,
    endpoint_jev_path: draft.endpointJevPath.trim() || null,
    headers: headers.value,
    query: query.value,
  };

  const patch: Record<string, unknown> = {};
  let changed = false;
  for (const [key, value] of Object.entries(next)) {
    if (isCreate) {
      if (value !== null) {
        patch[key] = value;
        changed = true;
      }
      continue;
    }
    const prev = original?.[key] ?? null;
    if (!canonicalEquals(value, prev)) {
      patch[key] = value;
      changed = true;
    }
  }
  return { ok: true, patch, changed };
}
