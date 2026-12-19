import { Show, createMemo, createSignal, createUniqueId, type JSX } from "solid-js";
import { t, type I18nKey } from "../i18n";
import { buildModelAdvancedPatch, type BoolChoice, type ModelAdvancedDraft } from "./advancedConfigFields";
import type { TriState } from "./providerModelConfig";
import { SegmentedControl, SelectMenu, type SelectOption } from "./SelectMenu";

export type { TriState } from "./providerModelConfig";

export interface ModelConfigDraft {
  modelId: string;
  displayName: string;
  modelOverride: string;
  contextWindow: string;
  maxOutputTokens: string;
  supportsTools: TriState;
  supportsReasoning: TriState;
  supportsInputImages: TriState;
  supportsInputPdf: TriState;
  protocol: string;
  reasoningEffort: string;
  reasoningEfforts: string;
  parallelToolCalls: TriState;
  thinkingDisplay: string;
  advanced: ModelAdvancedDraft;
}

export interface ModelConfigEditorProps {
  mode: "create" | "edit";
  initial: ModelConfigDraft;
  providerProtocol: string | null;
  busy: boolean;
  error: string | null;
  onSubmit: (draft: ModelConfigDraft) => void;
  onCancel: () => void;
}

const PROTOCOL_OPTIONS = ["responses", "completions", "anthropic", "google"] as const;

const THINKING_DISPLAY_OPTIONS = ["summarized", "omitted", "updates"] as const;
const THINKING_MODE_OPTIONS = ["adaptive", "budget", "disabled"] as const;
const REASONING_SUMMARY_OPTIONS = ["auto", "concise", "detailed"] as const;
const TEXT_VERBOSITY_OPTIONS = ["low", "medium", "high"] as const;
const SERVICE_TIER_OPTIONS = ["default", "auto", "priority", "flex", "fast", "ultrafast", "standby"] as const;
const CACHE_RETENTION_OPTIONS = ["in_memory", "24h"] as const;
const VARIANT_OPTIONS = ["standard", "deepseek", "qwen", "kimi", "glm", "doubao", "minimax"] as const;
const MAX_TOKENS_FIELD_OPTIONS = ["max_tokens", "max_completion_tokens"] as const;
const DEVELOPER_ROLE_OPTIONS = ["developer", "system"] as const;

function thinkingDisplayHint(value: string): string {
  switch (value) {
    case "summarized":
      return t("settings.providers.thinkingDisplayDesc.summarized");
    case "omitted":
      return t("settings.providers.thinkingDisplayDesc.omitted");
    case "updates":
      return t("settings.providers.thinkingDisplayDesc.updates");
    default:
      return t("settings.providers.thinkingDisplayDesc.inherit");
  }
}

const TRI_STATE_KEYS = [
  { value: "auto", labelKey: "settings.providers.capabilityAuto" },
  { value: "true", labelKey: "settings.providers.capabilityOn" },
  { value: "false", labelKey: "settings.providers.capabilityOff" },
] as const;

const inputClass =
  "w-full min-w-0 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 text-[12.5px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none disabled:opacity-50";
const readOnlyInputClass =
  "w-full min-w-0 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2.5 py-1.5 font-mono text-[12.5px] text-[var(--text-secondary)] focus:outline-none";
const labelClass = "mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]";
const hintClass = "mt-1 text-[11px] text-[var(--text-muted)]";
const errorClass = "mt-1 text-[11px] text-[var(--danger)]";
const clearButtonClass =
  "press-scale absolute inset-y-px end-px rounded-md px-2 text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] focus-visible:outline-auto";

type OptionalTextKey =
  | "displayName"
  | "modelOverride"
  | "contextWindow"
  | "maxOutputTokens"
  | "protocol"
  | "reasoningEffort"
  | "reasoningEfforts";

export function validatePositiveInt(raw: string): { ok: boolean; value: number | null } {
  const text = raw.trim();
  if (!text) return { ok: true, value: null };
  if (!/^\d+$/.test(text)) return { ok: false, value: null };
  const value = Number(text);
  if (!Number.isSafeInteger(value) || value <= 0) return { ok: false, value: null };
  return { ok: true, value };
}

export type MaxOutputTokensValue = number | "auto" | "omit" | null;

export function validateMaxOutputTokens(raw: string): {
  ok: boolean;
  value: MaxOutputTokensValue;
} {
  const text = raw.trim();
  if (text === "auto" || text === "omit") return { ok: true, value: text };
  return validatePositiveInt(text);
}

function positiveIntError(raw: string): string | null {
  return validatePositiveInt(raw).ok ? null : t("settings.providers.invalidPositiveInt");
}

function Field(props: {
  id: string;
  label: string;
  hint?: string;
  error?: string | null;
  children: JSX.Element;
}) {
  return (
    <div class="min-w-0">
      <label for={props.id} class={labelClass}>
        {props.label}
      </label>
      {props.children}
      <Show when={props.hint}>{(hint) => <p class={hintClass}>{hint()}</p>}</Show>
      <Show when={props.error}>
        {(message) => (
          <p id={`${props.id}-error`} class={errorClass}>
            {message()}
          </p>
        )}
      </Show>
    </div>
  );
}

function ClearButton(props: { label: string; onClick: () => void }) {
  return (
    <button
      type="button"
      aria-label={`${t("settings.providers.optionalClear")}: ${props.label}`}
      onClick={props.onClick}
      class={clearButtonClass}
    >
      {t("settings.providers.optionalClear")}
    </button>
  );
}

function TextField(props: {
  id: string;
  label: string;
  value: string;
  placeholder?: string;
  mono?: boolean;
  inputmode?: "numeric" | "text";
  disabled?: boolean;
  hint?: string;
  error?: string | null;
  onInput: (value: string) => void;
  onClear?: () => void;
}) {
  return (
    <Field id={props.id} label={props.label} hint={props.hint} error={props.error}>
      <div class="relative">
        <input
          id={props.id}
          type="text"
          inputmode={props.inputmode}
          value={props.value}
          disabled={props.disabled}
          placeholder={props.placeholder}
          onInput={(event) => props.onInput(event.currentTarget.value)}
          aria-invalid={props.error ? true : undefined}
          aria-describedby={props.error ? `${props.id}-error` : undefined}
          class={`${inputClass} ${props.mono ? "font-mono" : ""} ${props.onClear ? "pe-14" : ""}`}
        />
        <Show when={props.onClear && props.value !== ""}>
          <ClearButton
            label={props.label}
            onClick={() => {
              props.onClear?.();
              document.getElementById(props.id)?.focus({ preventScroll: true });
            }}
          />
        </Show>
      </div>
    </Field>
  );
}

function TriStateField(props: {
  id: string;
  label: string;
  description: string;
  value: TriState;
  disabled?: boolean;
  onChange: (value: TriState) => void;
}) {
  const options = createMemo(() =>
    TRI_STATE_KEYS.map((option) => ({
      value: option.value as TriState,
      label: t(option.labelKey),
    })),
  );
  return (
    <div class="min-w-0">
      <div id={`${props.id}-label`} class={labelClass}>
        {props.label}
      </div>
      <SegmentedControl
        id={props.id}
        ariaLabelledBy={`${props.id}-label`}
        ariaDescribedBy={`${props.id}-desc`}
        value={props.value}
        options={options()}
        disabled={props.disabled}
        onChange={props.onChange}
      />
      <p id={`${props.id}-desc`} class="mt-1.5 text-[11px] leading-relaxed text-[var(--text-muted)]">
        {props.description}
      </p>
    </div>
  );
}

const MODEL_ADVANCED_FIELD_META: Record<string, { id: string; label: I18nKey }> = {
  input_limit: { id: "input-limit", label: "settings.providers.inputLimit" },
  output_limit: { id: "output-limit", label: "settings.providers.outputLimit" },
  effective_input_limit_tokens: { id: "effective-input-limit", label: "settings.providers.effectiveInputLimit" },
  temperature: { id: "temperature", label: "settings.providers.temperature" },
  top_p: { id: "top-p", label: "settings.providers.topP" },
  anthropic_thinking_budget: { id: "thinking-budget", label: "settings.providers.thinkingBudget" },
  qwen_thinking_budget: { id: "qwen-thinking-budget", label: "settings.providers.qwenThinkingBudget" },
  google_thinking_budget: { id: "google-thinking-budget", label: "settings.providers.googleThinkingBudget" },
};

export function modelAdvancedFieldLabel(field: string): string {
  const meta = MODEL_ADVANCED_FIELD_META[field];
  return meta ? t(meta.label) : field;
}

export function ModelConfigEditor(props: ModelConfigEditorProps) {
  const seed = `model-config-${createUniqueId()}`;
  const fieldId = (name: string) => `${seed}-${name}`;

  const [draft, setDraft] = createSignal<ModelConfigDraft>({
    ...props.initial,
    advanced: { ...props.initial.advanced },
  });
  const [attempted, setAttempted] = createSignal(false);
  const [advancedOpen, setAdvancedOpen] = createSignal(false);
  const [invalidAdvField, setInvalidAdvField] = createSignal<string | null>(null);

  const patch = (change: Partial<ModelConfigDraft>) =>
    setDraft((current) => ({ ...current, ...change }));
  const patchAdv = (change: Partial<ModelAdvancedDraft>) => {
    setInvalidAdvField(null);
    setDraft((current) => ({
      ...current,
      advanced: { ...current.advanced, ...change },
    }));
  };

  const advFieldError = (key: string) => {
    if (invalidAdvField() !== key) return null;
    return t("settings.providers.invalidAdvancedField", {
      field: modelAdvancedFieldLabel(key),
    });
  };

  const adv = () => draft().advanced;
  const effectiveProtocol = () => draft().protocol || props.providerProtocol || "completions";
  const anthropicProtocol = () => effectiveProtocol() === "anthropic";
  const responsesProtocol = () => effectiveProtocol() === "responses";
  const completionsProtocol = () => effectiveProtocol() === "completions";
  const googleProtocol = () => effectiveProtocol() === "google";
  const modelHint = () => (draft().modelOverride || draft().modelId).toLowerCase();
  const showQwen = () =>
    completionsProtocol() &&
    (adv().variant === "qwen" ||
      modelHint().includes("qwen") ||
      adv().qwenThinkingBudget !== "" ||
      adv().qwenPreserveThinking !== "");
  const showGlm = () =>
    completionsProtocol() &&
    (adv().variant === "glm" ||
      modelHint().includes("glm") ||
      adv().glmClearThinking !== "");
  const showVariant = () =>
    completionsProtocol() || responsesProtocol() || Boolean(adv().variant);
  const showAnthropicAdv = () =>
    anthropicProtocol() ||
    Boolean(
      adv().anthropicThinkingMode ||
        adv().anthropicThinkingBudget ||
        adv().anthropicVersion ||
        adv().anthropicBetas,
    );
  const showResponsesAdv = () =>
    responsesProtocol() ||
    Boolean(
      adv().transportWebsocket ||
        adv().responsesStore ||
        adv().responsesInclude ||
        adv().responsesAsyncTools,
    );
  const showCompletionsAdv = () =>
    completionsProtocol() ||
    Boolean(
      adv().completionsIncludeUsage ||
        adv().completionsMaxTokensField ||
        adv().completionsDeveloperRole,
    );
  const showGoogleAdv = () =>
    googleProtocol() ||
    Boolean(
      adv().googleThinkingBudget ||
        adv().googleIncludeThoughts ||
        adv().googleCachedContent,
    );
  const hasProtocolAdvanced = () =>
    showVariant() ||
    showAnthropicAdv() ||
    showResponsesAdv() ||
    showCompletionsAdv() ||
    showQwen() ||
    showGlm() ||
    showGoogleAdv();

  const protocolOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    ...PROTOCOL_OPTIONS.map((proto) => ({ value: proto, label: proto })),
  ]);
  const thinkingDisplayOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    ...THINKING_DISPLAY_OPTIONS.map((value) => ({ value, label: value })),
  ]);
  const makeSelectOptions = (values: readonly string[]) =>
    createMemo<SelectOption[]>(() => [
      { value: "", label: t("settings.providers.inherit") },
      ...values.map((value) => ({ value, label: value })),
    ]);
  const boolOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    { value: "true", label: t("settings.providers.capabilityOn") },
    { value: "false", label: t("settings.providers.capabilityOff") },
  ]);
  const thinkingModeOptions = makeSelectOptions(THINKING_MODE_OPTIONS);
  const reasoningSummaryOptions = makeSelectOptions(REASONING_SUMMARY_OPTIONS);
  const textVerbosityOptions = makeSelectOptions(TEXT_VERBOSITY_OPTIONS);
  const serviceTierOptions = makeSelectOptions(SERVICE_TIER_OPTIONS);
  const cacheRetentionOptions = makeSelectOptions(CACHE_RETENTION_OPTIONS);
  const variantOptions = makeSelectOptions(VARIANT_OPTIONS);
  const maxTokensFieldOptions = makeSelectOptions(MAX_TOKENS_FIELD_OPTIONS);
  const developerRoleOptions = makeSelectOptions(DEVELOPER_ROLE_OPTIONS);

  const idError = () =>
    props.mode === "create" && !draft().modelId.trim()
      ? t("settings.providers.modelIdRequired")
      : null;
  const contextError = () => positiveIntError(draft().contextWindow);
  const maxOutputError = () =>
    validateMaxOutputTokens(draft().maxOutputTokens).ok
      ? null
      : t("settings.providers.invalidMaxOutputTokens");
  const reasoningAvailable = () => draft().supportsReasoning !== "false";
  const reasoningWillClear = () =>
    draft().supportsReasoning === "false" &&
    (draft().reasoningEffort.trim() !== "" || draft().reasoningEfforts.trim() !== "");

  function clearField(field: OptionalTextKey) {
    patch({ [field]: "" });
  }

  function submit(event: Event) {
    event.preventDefault();
    setAttempted(true);
    if (contextError() || maxOutputError()) {
      document
        .getElementById(fieldId(contextError() ? "context-window" : "max-output-tokens"))
        ?.focus();
      return;
    }
    if (idError()) return;
    const advCheck = buildModelAdvancedPatch(draft().advanced, undefined, true);
    if (!advCheck.ok) {
      setInvalidAdvField(advCheck.field);
      setAdvancedOpen(true);
      const meta = MODEL_ADVANCED_FIELD_META[advCheck.field];
      if (meta) {
        requestAnimationFrame(() => {
          const el = document.getElementById(fieldId(meta.id));
          el?.scrollIntoView({ block: "center", behavior: "smooth" });
          el?.focus();
        });
      }
      return;
    }
    setInvalidAdvField(null);
    props.onSubmit({ ...draft(), modelId: draft().modelId.trim() });
  }

  return (
    <form
      onSubmit={submit}
      class="@container min-w-0 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 text-xs sm:p-5"
    >
      <fieldset disabled={props.busy} class="m-0 min-w-0 border-0 p-0">
        <div class="mb-4 grid gap-1">
          <span
            data-editor-title
            class="inline-block w-fit max-w-full text-base font-semibold text-[var(--text-primary)]"
          >
            {props.mode === "create"
              ? t("settings.providers.newModel")
              : t("settings.providers.editOverrides")}
          </span>
          <span class="text-xs text-[var(--text-muted)]">
            {t("settings.providers.inheritHint")}
          </span>
        </div>

        <div class="space-y-4">
          <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
            <Field
              id={fieldId("model-id")}
              label={t("settings.providers.modelId")}
              error={attempted() ? idError() : null}
            >
              <Show
                when={props.mode === "edit"}
                fallback={
                  <input
                    id={fieldId("model-id")}
                    type="text"
                    required
                    value={draft().modelId}
                    onInput={(event) => patch({ modelId: event.currentTarget.value })}
                    placeholder="gpt-5"
                    class={`${inputClass} font-mono`}
                  />
                }
              >
                <input
                  id={fieldId("model-id")}
                  type="text"
                  readOnly
                  value={draft().modelId}
                  class={readOnlyInputClass}
                />
              </Show>
            </Field>

            <TextField
              id={fieldId("display-name")}
              label={t("settings.providers.displayName")}
              value={draft().displayName}
              onInput={(value) => patch({ displayName: value })}
              onClear={() => clearField("displayName")}
            />

            <Field id={fieldId("protocol")} label={t("settings.providers.protocolOverride")}>
              <SelectMenu
                id={fieldId("protocol")}
                value={draft().protocol}
                options={protocolOptions()}
                disabled={props.busy}
                mono={Boolean(draft().protocol)}
                onChange={(value) => patch({ protocol: value })}
              />
            </Field>

            <TextField
              id={fieldId("model-override")}
              label={t("settings.providers.modelOverride")}
              value={draft().modelOverride}
              mono
              onInput={(value) => patch({ modelOverride: value })}
              onClear={() => clearField("modelOverride")}
              placeholder="openai/gpt-5"
            />
          </div>

          <div class="grid grid-cols-1 gap-3.5 border-t border-[var(--border-subtle)] pt-3.5 @min-[24rem]:grid-cols-2">
            <TextField
              id={fieldId("context-window")}
              label={t("settings.providers.contextWindow")}
              value={draft().contextWindow}
              inputmode="numeric"
              onInput={(value) => patch({ contextWindow: value })}
              onClear={() => clearField("contextWindow")}
              placeholder="128000"
              error={contextError()}
            />

            <TextField
              id={fieldId("max-output-tokens")}
              label={t("settings.providers.maxOutputTokens")}
              value={draft().maxOutputTokens}
              onInput={(value) => patch({ maxOutputTokens: value })}
              onClear={() => clearField("maxOutputTokens")}
              placeholder="auto | omit | 32000"
              error={maxOutputError()}
            />
          </div>

          <div
            role="group"
            aria-labelledby={fieldId("capabilities")}
            class="border-t border-[var(--border-subtle)] pt-3.5"
          >
            <div
              id={fieldId("capabilities")}
              class="mb-2.5 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]"
            >
              {t("settings.providers.capabilities")}
            </div>
            <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
              <TriStateField
                id={fieldId("supports-tools")}
                label={t("settings.providers.supportsTools")}
                description={t(`settings.providers.supportsToolsDesc.${draft().supportsTools}`)}
                value={draft().supportsTools}
                disabled={props.busy}
                onChange={(value) => patch({ supportsTools: value })}
              />
              <TriStateField
                id={fieldId("supports-reasoning")}
                label={t("settings.providers.supportsReasoning")}
                description={t(`settings.providers.supportsReasoningDesc.${draft().supportsReasoning}`)}
                value={draft().supportsReasoning}
                disabled={props.busy}
                onChange={(value) =>
                  patch({
                    supportsReasoning: value,
                    ...(draft().supportsReasoning === "false" &&
                    value !== "false" &&
                    draft().reasoningEffort === "omit"
                      ? { reasoningEffort: "" }
                      : {}),
                  })
                }
              />
              <TriStateField
                id={fieldId("supports-input-images")}
                label={t("settings.providers.supportsInputImages")}
                description={t(`settings.providers.supportsInputImagesDesc.${draft().supportsInputImages}`)}
                value={draft().supportsInputImages}
                disabled={props.busy}
                onChange={(value) => patch({ supportsInputImages: value })}
              />
              <TriStateField
                id={fieldId("supports-input-pdf")}
                label={t("settings.providers.supportsInputPdf")}
                description={t(`settings.providers.supportsInputPdfDesc.${draft().supportsInputPdf}`)}
                value={draft().supportsInputPdf}
                disabled={props.busy}
                onChange={(value) => patch({ supportsInputPdf: value })}
              />
              <TriStateField
                id={fieldId("parallel-tool-calls")}
                label={t("settings.providers.parallelToolCalls")}
                description={t(`settings.providers.parallelToolCallsDesc.${draft().parallelToolCalls}`)}
                value={draft().parallelToolCalls}
                disabled={props.busy}
                onChange={(value) => patch({ parallelToolCalls: value })}
              />
            </div>
          </div>

          <div class="border-t border-[var(--border-subtle)] pt-3.5">
            <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
              <TextField
                id={fieldId("reasoning-effort")}
                label={t("settings.providers.reasoningEffort")}
                value={draft().reasoningEffort}
                disabled={!reasoningAvailable()}
                placeholder="low, medium, high, auto, omit"
                onInput={(value) => patch({ reasoningEffort: value })}
                onClear={reasoningAvailable() ? () => clearField("reasoningEffort") : undefined}
              />

              <TextField
                id={fieldId("reasoning-efforts")}
                label={t("settings.providers.reasoningEfforts")}
                value={draft().reasoningEfforts}
                disabled={!reasoningAvailable()}
                placeholder="low, high, max"
                onInput={(value) => patch({ reasoningEfforts: value })}
                onClear={reasoningAvailable() ? () => clearField("reasoningEfforts") : undefined}
              />

              <Show when={anthropicProtocol() || draft().thinkingDisplay}>
                <Field
                  id={fieldId("thinking-display")}
                  label={t("settings.providers.thinkingDisplay")}
                  hint={thinkingDisplayHint(draft().thinkingDisplay)}
                >
                  <SelectMenu
                    id={fieldId("thinking-display")}
                    value={draft().thinkingDisplay}
                    options={thinkingDisplayOptions()}
                    disabled={props.busy}
                    mono={Boolean(draft().thinkingDisplay)}
                    onChange={(value) => patch({ thinkingDisplay: value })}
                  />
                </Field>
              </Show>
            </div>

            <Show when={reasoningWillClear()}>
              <p class="anim-inline-in mt-3 rounded-lg bg-[var(--danger-soft)] px-2.5 py-1.5 text-xs text-[var(--danger)]">
                {t("settings.providers.reasoningDisabledNote")}
              </p>
            </Show>
          </div>
        </div>

        <div class="mt-4 overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/35">
          <button
            type="button"
            aria-expanded={advancedOpen()}
            onClick={() => setAdvancedOpen((v) => !v)}
            class="flex min-h-10 w-full items-center justify-between gap-2 px-3.5 py-2 text-left text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)]/50 hover:text-[var(--text-primary)]"
          >
            <span>{t("settings.providers.advancedOptions")}</span>
            <svg
              viewBox="0 0 16 16"
              fill="currentColor"
              aria-hidden="true"
              class={`h-3 w-3 text-[var(--text-muted)] transition-transform duration-200 motion-reduce:transition-none ${
                advancedOpen() ? "rotate-90" : ""
              }`}
            >
              <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
            </svg>
          </button>

          <div
            class="accordion-grid"
            data-open={advancedOpen() ? "true" : "false"}
            inert={!advancedOpen() ? true : undefined}
          >
            <div class="accordion-inner">
              <div class="space-y-4 border-t border-[var(--border-subtle)] p-3.5">
                <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
                  <TextField
                    id={fieldId("metadata-model")}
                    label={t("settings.providers.metadataModel")}
                    value={adv().metadataModel}
                    mono
                    onInput={(value) => patchAdv({ metadataModel: value })}
                    onClear={() => patchAdv({ metadataModel: "" })}
                    placeholder="claude-opus-4-6"
                  />

                  <TextField
                    id={fieldId("input-limit")}
                    label={t("settings.providers.inputLimit")}
                    value={adv().inputLimit}
                    inputmode="numeric"
                    error={advFieldError("input_limit")}
                    onInput={(value) => patchAdv({ inputLimit: value })}
                    onClear={() => patchAdv({ inputLimit: "" })}
                    placeholder="200000"
                  />

                  <TextField
                    id={fieldId("output-limit")}
                    label={t("settings.providers.outputLimit")}
                    value={adv().outputLimit}
                    inputmode="numeric"
                    error={advFieldError("output_limit")}
                    onInput={(value) => patchAdv({ outputLimit: value })}
                    onClear={() => patchAdv({ outputLimit: "" })}
                    placeholder="32000"
                  />

                  <TextField
                    id={fieldId("effective-input-limit")}
                    label={t("settings.providers.effectiveInputLimit")}
                    value={adv().effectiveInputLimit}
                    inputmode="numeric"
                    error={advFieldError("effective_input_limit_tokens")}
                    onInput={(value) => patchAdv({ effectiveInputLimit: value })}
                    onClear={() => patchAdv({ effectiveInputLimit: "" })}
                    placeholder="180000"
                  />
                </div>

                <div class="grid grid-cols-1 gap-3.5 border-t border-[var(--border-subtle)] pt-3.5 @min-[24rem]:grid-cols-2">
                  <TriStateField
                    id={fieldId("cap-service-tier")}
                    label={t("settings.providers.supportsServiceTier")}
                    description={t("settings.providers.supportsServiceTierDesc")}
                    value={adv().capabilitiesServiceTier}
                    disabled={props.busy}
                    onChange={(value) => patchAdv({ capabilitiesServiceTier: value })}
                  />
                </div>

                <div class="border-t border-[var(--border-subtle)] pt-3.5">
                  <div class="mb-2.5 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                    {t("settings.providers.generationGroup")}
                  </div>
                  <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
                    <TextField
                      id={fieldId("temperature")}
                      label={t("settings.providers.temperature")}
                      value={adv().temperature}
                      placeholder="0.0 - 2.0"
                      error={advFieldError("temperature")}
                      onInput={(value) => patchAdv({ temperature: value })}
                      onClear={() => patchAdv({ temperature: "" })}
                    />

                    <TextField
                      id={fieldId("top-p")}
                      label={t("settings.providers.topP")}
                      value={adv().topP}
                      placeholder="0.0 - 1.0"
                      error={advFieldError("top_p")}
                      onInput={(value) => patchAdv({ topP: value })}
                      onClear={() => patchAdv({ topP: "" })}
                    />

                    <Field
                      id={fieldId("service-tier")}
                      label={t("settings.providers.serviceTier")}
                    >
                      <SelectMenu
                        id={fieldId("service-tier")}
                        value={adv().serviceTier}
                        options={serviceTierOptions()}
                        disabled={props.busy}
                        mono={Boolean(adv().serviceTier)}
                        onChange={(value) => patchAdv({ serviceTier: value })}
                      />
                    </Field>

                    <Show when={responsesProtocol() || adv().reasoningSummary}>
                      <Field
                        id={fieldId("reasoning-summary")}
                        label={t("settings.providers.reasoningSummary")}
                      >
                        <SelectMenu
                          id={fieldId("reasoning-summary")}
                          value={adv().reasoningSummary}
                          options={reasoningSummaryOptions()}
                          disabled={props.busy}
                          mono={Boolean(adv().reasoningSummary)}
                          onChange={(value) => patchAdv({ reasoningSummary: value })}
                        />
                      </Field>
                    </Show>

                    <Show when={responsesProtocol() || completionsProtocol() || adv().textVerbosity}>
                      <Field
                        id={fieldId("text-verbosity")}
                        label={t("settings.providers.textVerbosity")}
                      >
                        <SelectMenu
                          id={fieldId("text-verbosity")}
                          value={adv().textVerbosity}
                          options={textVerbosityOptions()}
                          disabled={props.busy}
                          mono={Boolean(adv().textVerbosity)}
                          onChange={(value) => patchAdv({ textVerbosity: value })}
                        />
                      </Field>
                    </Show>
                  </div>
                </div>

                <div class="border-t border-[var(--border-subtle)] pt-3.5">
                  <div class="mb-2.5 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                    {t("settings.providers.cacheGroup")}
                  </div>
                  <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
                    <Field
                      id={fieldId("cache-enabled")}
                      label={t("settings.providers.cacheEnabled")}
                    >
                      <SelectMenu
                        id={fieldId("cache-enabled")}
                        value={adv().cacheEnabled}
                        options={boolOptions()}
                        disabled={props.busy}
                        onChange={(value) => patchAdv({ cacheEnabled: value as BoolChoice })}
                      />
                    </Field>

                    <Field
                      id={fieldId("cache-retention")}
                      label={t("settings.providers.cacheRetention")}
                    >
                      <SelectMenu
                        id={fieldId("cache-retention")}
                        value={adv().cacheRetention}
                        options={cacheRetentionOptions()}
                        disabled={props.busy}
                        mono={Boolean(adv().cacheRetention)}
                        onChange={(value) => patchAdv({ cacheRetention: value })}
                      />
                    </Field>

                    <TextField
                      id={fieldId("cache-namespace")}
                      label={t("settings.providers.cacheNamespace")}
                      value={adv().cacheNamespace}
                      mono
                      onInput={(value) => patchAdv({ cacheNamespace: value })}
                      onClear={() => patchAdv({ cacheNamespace: "" })}
                    />
                  </div>
                </div>

                <Show when={hasProtocolAdvanced()}>
                  <div class="border-t border-[var(--border-subtle)] pt-3.5">
                    <div class="mb-2.5 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                      {t("settings.providers.protocolGroup")}
                    </div>
                    <div class="grid grid-cols-1 gap-3.5 @min-[24rem]:grid-cols-2">
                      <Show when={showVariant()}>
                        <Field
                          id={fieldId("variant")}
                          label={t("settings.providers.variant")}
                        >
                          <SelectMenu
                            id={fieldId("variant")}
                            value={adv().variant}
                            options={variantOptions()}
                            disabled={props.busy}
                            mono={Boolean(adv().variant)}
                            onChange={(value) => patchAdv({ variant: value })}
                          />
                        </Field>
                      </Show>

                      <Show when={showAnthropicAdv()}>
                        <Field
                          id={fieldId("thinking-mode")}
                          label={t("settings.providers.thinkingMode")}
                        >
                          <SelectMenu
                            id={fieldId("thinking-mode")}
                            value={adv().anthropicThinkingMode}
                            options={thinkingModeOptions()}
                            disabled={props.busy}
                            mono={Boolean(adv().anthropicThinkingMode)}
                            onChange={(value) => patchAdv({ anthropicThinkingMode: value })}
                          />
                        </Field>

                        <Show when={adv().anthropicThinkingMode === "budget" || adv().anthropicThinkingBudget}>
                          <TextField
                            id={fieldId("thinking-budget")}
                            label={t("settings.providers.thinkingBudget")}
                            value={adv().anthropicThinkingBudget}
                            inputmode="numeric"
                            placeholder=">= 1024"
                            error={advFieldError("anthropic_thinking_budget")}
                            onInput={(value) => patchAdv({ anthropicThinkingBudget: value })}
                            onClear={() => patchAdv({ anthropicThinkingBudget: "" })}
                          />
                        </Show>

                        <TextField
                          id={fieldId("anthropic-version")}
                          label={t("settings.providers.anthropicVersion")}
                          value={adv().anthropicVersion}
                          mono
                          placeholder="2023-06-01"
                          onInput={(value) => patchAdv({ anthropicVersion: value })}
                          onClear={() => patchAdv({ anthropicVersion: "" })}
                        />

                        <TextField
                          id={fieldId("anthropic-betas")}
                          label={t("settings.providers.anthropicBetas")}
                          value={adv().anthropicBetas}
                          mono
                          onInput={(value) => patchAdv({ anthropicBetas: value })}
                          onClear={() => patchAdv({ anthropicBetas: "" })}
                        />
                      </Show>

                      <Show when={showResponsesAdv()}>
                        <Field
                          id={fieldId("transport-websocket")}
                          label={t("settings.providers.transportWebsocket")}
                        >
                          <SelectMenu
                            id={fieldId("transport-websocket")}
                            value={adv().transportWebsocket}
                            options={boolOptions()}
                            disabled={props.busy}
                            onChange={(value) => patchAdv({ transportWebsocket: value as BoolChoice })}
                          />
                        </Field>

                        <Field
                          id={fieldId("responses-store")}
                          label={t("settings.providers.responsesStore")}
                        >
                          <SelectMenu
                            id={fieldId("responses-store")}
                            value={adv().responsesStore}
                            options={boolOptions()}
                            disabled={props.busy}
                            onChange={(value) => patchAdv({ responsesStore: value as BoolChoice })}
                          />
                        </Field>

                        <TextField
                          id={fieldId("responses-include")}
                          label={t("settings.providers.responsesInclude")}
                          value={adv().responsesInclude}
                          mono
                          onInput={(value) => patchAdv({ responsesInclude: value })}
                          onClear={() => patchAdv({ responsesInclude: "" })}
                        />

                        <TextField
                          id={fieldId("responses-async-tools")}
                          label={t("settings.providers.responsesAsyncTools")}
                          value={adv().responsesAsyncTools}
                          mono
                          onInput={(value) => patchAdv({ responsesAsyncTools: value })}
                          onClear={() => patchAdv({ responsesAsyncTools: "" })}
                        />
                      </Show>

                      <Show when={showCompletionsAdv()}>
                        <Field
                          id={fieldId("completions-include-usage")}
                          label={t("settings.providers.completionsIncludeUsage")}
                        >
                          <SelectMenu
                            id={fieldId("completions-include-usage")}
                            value={adv().completionsIncludeUsage}
                            options={boolOptions()}
                            disabled={props.busy}
                            onChange={(value) => patchAdv({ completionsIncludeUsage: value as BoolChoice })}
                          />
                        </Field>

                        <Field
                          id={fieldId("completions-max-tokens-field")}
                          label={t("settings.providers.completionsMaxTokensField")}
                        >
                          <SelectMenu
                            id={fieldId("completions-max-tokens-field")}
                            value={adv().completionsMaxTokensField}
                            options={maxTokensFieldOptions()}
                            disabled={props.busy}
                            mono={Boolean(adv().completionsMaxTokensField)}
                            onChange={(value) => patchAdv({ completionsMaxTokensField: value })}
                          />
                        </Field>

                        <Field
                          id={fieldId("completions-developer-role")}
                          label={t("settings.providers.completionsDeveloperRole")}
                        >
                          <SelectMenu
                            id={fieldId("completions-developer-role")}
                            value={adv().completionsDeveloperRole}
                            options={developerRoleOptions()}
                            disabled={props.busy}
                            mono={Boolean(adv().completionsDeveloperRole)}
                            onChange={(value) => patchAdv({ completionsDeveloperRole: value })}
                          />
                        </Field>
                      </Show>

                      <Show when={showQwen()}>
                        <TextField
                          id={fieldId("qwen-thinking-budget")}
                          label={t("settings.providers.qwenThinkingBudget")}
                          value={adv().qwenThinkingBudget}
                          inputmode="numeric"
                          placeholder=">= 0"
                          error={advFieldError("qwen_thinking_budget")}
                          onInput={(value) => patchAdv({ qwenThinkingBudget: value })}
                          onClear={() => patchAdv({ qwenThinkingBudget: "" })}
                        />

                        <Field
                          id={fieldId("qwen-preserve-thinking")}
                          label={t("settings.providers.qwenPreserveThinking")}
                        >
                          <SelectMenu
                            id={fieldId("qwen-preserve-thinking")}
                            value={adv().qwenPreserveThinking}
                            options={boolOptions()}
                            disabled={props.busy}
                            onChange={(value) => patchAdv({ qwenPreserveThinking: value as BoolChoice })}
                          />
                        </Field>
                      </Show>

                      <Show when={showGlm()}>
                        <Field
                          id={fieldId("glm-clear-thinking")}
                          label={t("settings.providers.glmClearThinking")}
                        >
                          <SelectMenu
                            id={fieldId("glm-clear-thinking")}
                            value={adv().glmClearThinking}
                            options={boolOptions()}
                            disabled={props.busy}
                            onChange={(value) => patchAdv({ glmClearThinking: value as BoolChoice })}
                          />
                        </Field>
                      </Show>

                      <Show when={showGoogleAdv()}>
                        <TextField
                          id={fieldId("google-thinking-budget")}
                          label={t("settings.providers.googleThinkingBudget")}
                          value={adv().googleThinkingBudget}
                          inputmode="numeric"
                          placeholder=">= -1"
                          error={advFieldError("google_thinking_budget")}
                          onInput={(value) => patchAdv({ googleThinkingBudget: value })}
                          onClear={() => patchAdv({ googleThinkingBudget: "" })}
                        />

                        <Field
                          id={fieldId("google-include-thoughts")}
                          label={t("settings.providers.googleIncludeThoughts")}
                        >
                          <SelectMenu
                            id={fieldId("google-include-thoughts")}
                            value={adv().googleIncludeThoughts}
                            options={boolOptions()}
                            disabled={props.busy}
                            onChange={(value) => patchAdv({ googleIncludeThoughts: value as BoolChoice })}
                          />
                        </Field>

                        <TextField
                          id={fieldId("google-cached-content")}
                          label={t("settings.providers.googleCachedContent")}
                          value={adv().googleCachedContent}
                          mono
                          onInput={(value) => patchAdv({ googleCachedContent: value })}
                          onClear={() => patchAdv({ googleCachedContent: "" })}
                        />
                      </Show>
                    </div>
                  </div>
                </Show>
              </div>
            </div>
          </div>
        </div>

        <Show when={props.error}>
          {(message) => (
            <div class="anim-inline-in mt-3 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-xs text-[var(--danger)]">
              {message()}
            </div>
          )}
        </Show>

        <div class="mt-4 flex flex-wrap justify-end gap-2">
          <button
            type="button"
            disabled={props.busy}
            onClick={props.onCancel}
            class="press-scale rounded-lg px-3 py-1.5 text-xs text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
          >
            {t("sidebar.cancel")}
          </button>
          <button
            type="submit"
            disabled={props.busy}
            class="press-scale inline-flex items-center gap-1.5 rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-1.5 text-xs font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-40"
          >
            <Show when={props.busy}>
              <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
            </Show>
            <span>
              {props.mode === "create"
                ? t("settings.providers.create")
                : t("settings.providers.save")}
            </span>
          </button>
        </div>
      </fieldset>
    </form>
  );
}
