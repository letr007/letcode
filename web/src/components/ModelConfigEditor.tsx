import { Show, createMemo, createSignal, createUniqueId, type JSX } from "solid-js";
import { t } from "../i18n";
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
  protocol: string;
  reasoningEffort: string;
  reasoningEfforts: string;
  parallelToolCalls: TriState;
  thinkingDisplay: string;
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

export function ModelConfigEditor(props: ModelConfigEditorProps) {
  const seed = `model-config-${createUniqueId()}`;
  const fieldId = (name: string) => `${seed}-${name}`;

  const [draft, setDraft] = createSignal<ModelConfigDraft>({ ...props.initial });
  const [attempted, setAttempted] = createSignal(false);
  const [advancedOpen, setAdvancedOpen] = createSignal(false);

  const patch = (change: Partial<ModelConfigDraft>) =>
    setDraft((current) => ({ ...current, ...change }));

  const protocolOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    ...PROTOCOL_OPTIONS.map((proto) => ({ value: proto, label: proto })),
  ]);
  const thinkingDisplayOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    ...THINKING_DISPLAY_OPTIONS.map((value) => ({ value, label: value })),
  ]);
  const anthropicProtocol = () =>
    (draft().protocol || props.providerProtocol || "completions") === "anthropic";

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
      setAdvancedOpen(true);
      queueMicrotask(() =>
        document
          .getElementById(fieldId(contextError() ? "context-window" : "max-output-tokens"))
          ?.focus(),
      );
      return;
    }
    if (idError()) return;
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
                      id={fieldId("parallel-tool-calls")}
                      label={t("settings.providers.parallelToolCalls")}
                      description={t(`settings.providers.parallelToolCallsDesc.${draft().parallelToolCalls}`)}
                      value={draft().parallelToolCalls}
                      disabled={props.busy}
                      onChange={(value) => patch({ parallelToolCalls: value })}
                    />
                  </div>
                </div>

                <div class="grid grid-cols-1 gap-3.5 border-t border-[var(--border-subtle)] pt-3.5 @min-[24rem]:grid-cols-2">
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
                </div>

                <Show when={anthropicProtocol() || draft().thinkingDisplay}>
                  <div class="grid grid-cols-1 gap-3.5 border-t border-[var(--border-subtle)] pt-3.5 @min-[24rem]:grid-cols-2">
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
                  </div>
                </Show>

                <Show when={reasoningWillClear()}>
                  <p class="anim-inline-in rounded-lg bg-[var(--danger-soft)] px-2.5 py-1.5 text-xs text-[var(--danger)]">
                    {t("settings.providers.reasoningDisabledNote")}
                  </p>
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
