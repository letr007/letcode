import { For, Show, createSignal } from "solid-js";
import { t } from "../i18n";
import type { TriState } from "./providerModelConfig";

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
}

export interface ModelConfigEditorProps {
  mode: "create" | "edit";
  initial: ModelConfigDraft;
  busy: boolean;
  error: string | null;
  onSubmit: (draft: ModelConfigDraft) => void;
  onCancel: () => void;
}

const PROTOCOL_OPTIONS = ["responses", "completions", "anthropic", "google"] as const;

const TRI_STATE_OPTIONS = [
  { value: "auto", labelKey: "settings.providers.capabilityAuto" },
  { value: "true", labelKey: "settings.providers.capabilityOn" },
  { value: "false", labelKey: "settings.providers.capabilityOff" },
] as const;

const inputClass =
  "w-full rounded border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2 py-1 font-mono text-[11.5px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none disabled:opacity-50";
const labelClass = "mb-1 block text-[11px] text-[var(--text-muted)]";
const selectClass =
  "rounded border border-[var(--border-subtle)] bg-[var(--bg-input)] px-1.5 py-1 font-mono text-[11px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none disabled:opacity-50";
const clearButtonClass =
  "press-scale shrink-0 rounded px-1.5 py-1 text-[10.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]";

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

function TriStateSelect(props: {
  value: TriState;
  disabled?: boolean;
  onChange: (value: TriState) => void;
}) {
  return (
    <select
      value={props.value}
      disabled={props.disabled}
      onChange={(event) => props.onChange(event.currentTarget.value as TriState)}
      class={selectClass}
    >
      <For each={TRI_STATE_OPTIONS}>
        {(option) => <option value={option.value}>{t(option.labelKey)}</option>}
      </For>
    </select>
  );
}

export function ModelConfigEditor(props: ModelConfigEditorProps) {
  const [draft, setDraft] = createSignal<ModelConfigDraft>({ ...props.initial });
  const [advancedOpen, setAdvancedOpen] = createSignal(false);
  const [attempted, setAttempted] = createSignal(false);

  const patch = (change: Partial<ModelConfigDraft>) =>
    setDraft((current) => ({ ...current, ...change }));

  const idError = () =>
    props.mode === "create" && !draft().modelId.trim()
      ? t("settings.providers.modelIdRequired")
      : null;
  const contextError = () => positiveIntError(draft().contextWindow);
  const maxOutputError = () =>
    validateMaxOutputTokens(draft().maxOutputTokens).ok
      ? null
      : t("settings.providers.invalidMaxOutputTokens");
  const reasoningWillClear = () =>
    draft().supportsReasoning === "false" &&
    (draft().reasoningEffort.trim() !== "" || draft().reasoningEfforts.trim() !== "");

  function clearField(field: OptionalTextKey) {
    patch({ [field]: "" });
  }

  function submit(event: Event) {
    event.preventDefault();
    setAttempted(true);
    if (idError() || contextError() || maxOutputError()) return;
    props.onSubmit({ ...draft(), modelId: draft().modelId.trim() });
  }

  return (
    <form
      onSubmit={submit}
      class="anim-fade-up mb-2.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-3 text-xs"
    >
      <fieldset disabled={props.busy} class="m-0 min-w-0 space-y-2.5 border-0 p-0">
        <div class="flex items-center justify-between gap-2">
          <span class="text-[11.5px] font-semibold text-[var(--text-primary)]">
            {props.mode === "create"
              ? t("settings.providers.newModel")
              : t("settings.providers.editModelTitle")}
          </span>
          <button
            type="button"
            aria-expanded={advancedOpen()}
            onClick={() => setAdvancedOpen((value) => !value)}
            class="press-scale inline-flex items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
          >
            <span>{t("settings.providers.advancedOptions")}</span>
            <svg
              viewBox="0 0 16 16"
              fill="currentColor"
              class={`h-3 w-3 transition-transform duration-200 ${advancedOpen() ? "rotate-90" : ""}`}
            >
              <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
            </svg>
          </button>
        </div>

        <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
          <div>
            <label class={labelClass}>{t("settings.providers.modelId")}</label>
            <Show
              when={props.mode === "edit"}
              fallback={
                <input
                  type="text"
                  required
                  value={draft().modelId}
                  onInput={(event) => patch({ modelId: event.currentTarget.value })}
                  placeholder="gpt-5"
                  class={inputClass}
                />
              }
            >
              <span class="block truncate rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 py-1 font-mono text-[11.5px] text-[var(--text-secondary)]">
                {draft().modelId}
              </span>
            </Show>
            <Show when={attempted() && idError()}>
              <p class="mt-1 text-[10.5px] text-[var(--danger)]">{idError()}</p>
            </Show>
          </div>

          <div>
            <label class={labelClass}>{t("settings.providers.displayName")}</label>
            <div class="flex items-center gap-1">
              <input
                type="text"
                value={draft().displayName}
                onInput={(event) => patch({ displayName: event.currentTarget.value })}
                class={inputClass}
              />
              <Show when={draft().displayName !== ""}>
                <button
                  type="button"
                  onClick={() => clearField("displayName")}
                  class={clearButtonClass}
                >
                  {t("settings.providers.optionalClear")}
                </button>
              </Show>
            </div>
            <p class="mt-1 text-[10.5px] text-[var(--text-muted)]">
              {t("settings.providers.inheritHint")}
            </p>
          </div>

          <div>
            <label class={labelClass}>{t("settings.providers.contextWindow")}</label>
            <div class="flex items-center gap-1">
              <input
                type="text"
                inputmode="numeric"
                value={draft().contextWindow}
                onInput={(event) => patch({ contextWindow: event.currentTarget.value })}
                placeholder="128000"
                class={inputClass}
              />
              <Show when={draft().contextWindow !== ""}>
                <button
                  type="button"
                  onClick={() => clearField("contextWindow")}
                  class={clearButtonClass}
                >
                  {t("settings.providers.optionalClear")}
                </button>
              </Show>
            </div>
            <Show when={contextError()}>
              {(message) => (
                <p class="mt-1 text-[10.5px] text-[var(--danger)]">{message()}</p>
              )}
            </Show>
          </div>

          <div>
            <label class={labelClass}>{t("settings.providers.maxOutputTokens")}</label>
            <div class="flex items-center gap-1">
              <input
                type="text"
                inputmode="text"
                value={draft().maxOutputTokens}
                onInput={(event) => patch({ maxOutputTokens: event.currentTarget.value })}
                placeholder="auto | omit | 32000"
                class={inputClass}
              />
              <Show when={draft().maxOutputTokens !== ""}>
                <button
                  type="button"
                  onClick={() => clearField("maxOutputTokens")}
                  class={clearButtonClass}
                >
                  {t("settings.providers.optionalClear")}
                </button>
              </Show>
            </div>
            <Show when={maxOutputError()}>
              {(message) => (
                <p class="mt-1 text-[10.5px] text-[var(--danger)]">{message()}</p>
              )}
            </Show>
          </div>
        </div>

        <fieldset class="rounded border border-[var(--border-subtle)] p-2">
          <legend class="px-1 text-[10.5px] text-[var(--text-muted)]">
            {t("settings.providers.capabilities")}
          </legend>
          <div class="flex flex-wrap gap-4">
            <label class="flex items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)]">
              {t("settings.providers.supportsTools")}
              <TriStateSelect
                value={draft().supportsTools}
                onChange={(value) => patch({ supportsTools: value })}
              />
            </label>
            <label class="flex items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)]">
              {t("settings.providers.supportsReasoning")}
              <TriStateSelect
                value={draft().supportsReasoning}
                onChange={(value) => patch({
                  supportsReasoning: value,
                  ...(draft().supportsReasoning === "false" && value !== "false" && draft().reasoningEffort === "omit"
                    ? { reasoningEffort: "" }
                    : {}),
                })}
              />
            </label>
            <label class="flex items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)]">
              {t("settings.providers.supportsInputImages")}
              <TriStateSelect
                value={draft().supportsInputImages}
                onChange={(value) => patch({ supportsInputImages: value })}
              />
            </label>
          </div>
        </fieldset>

        <div
          class="accordion-grid"
          data-open={advancedOpen() ? "true" : "false"}
          inert={!advancedOpen() ? true : undefined}
        >
          <div class="accordion-inner">
            <div class="grid grid-cols-1 gap-2 rounded border border-[var(--border-subtle)] p-2 sm:grid-cols-2">
              <div>
                <label class={labelClass}>{t("settings.providers.protocolOverride")}</label>
                <select
                  value={draft().protocol}
                  onChange={(event) => patch({ protocol: event.currentTarget.value })}
                  class={inputClass}
                >
                  <option value="">{t("settings.providers.inherit")}</option>
                  <For each={PROTOCOL_OPTIONS}>
                    {(proto) => <option value={proto}>{proto}</option>}
                  </For>
                </select>
              </div>

              <div>
                <label class={labelClass}>{t("settings.providers.modelOverride")}</label>
                <div class="flex items-center gap-1">
                  <input
                    type="text"
                    value={draft().modelOverride}
                    onInput={(event) => patch({ modelOverride: event.currentTarget.value })}
                    placeholder="openai/gpt-5"
                    class={inputClass}
                  />
                  <Show when={draft().modelOverride !== ""}>
                    <button
                      type="button"
                      onClick={() => clearField("modelOverride")}
                      class={clearButtonClass}
                    >
                      {t("settings.providers.optionalClear")}
                    </button>
                  </Show>
                </div>
              </div>

              <div>
                <label class={labelClass}>{t("settings.providers.reasoningEffort")}</label>
                <div class="flex items-center gap-1">
                  <input
                    type="text"
                    disabled={draft().supportsReasoning === "false"}
                    value={draft().reasoningEffort}
                    onInput={(event) => patch({ reasoningEffort: event.currentTarget.value })}
                    placeholder="low, medium, high, auto, omit"
                    class={inputClass}
                  />
                  <Show when={draft().supportsReasoning !== "false" && draft().reasoningEffort !== ""}>
                    <button
                      type="button"
                      onClick={() => clearField("reasoningEffort")}
                      class={clearButtonClass}
                    >
                      {t("settings.providers.optionalClear")}
                    </button>
                  </Show>
                </div>
              </div>

              <div class="sm:col-span-2">
                <label class={labelClass}>{t("settings.providers.reasoningEfforts")}</label>
                <div class="flex items-center gap-1">
                  <input
                    type="text"
                    disabled={draft().supportsReasoning === "false"}
                    value={draft().reasoningEfforts}
                    onInput={(event) => patch({ reasoningEfforts: event.currentTarget.value })}
                    placeholder="low, medium, high, auto, omit"
                    class={inputClass}
                  />
                  <Show when={draft().supportsReasoning !== "false" && draft().reasoningEfforts !== ""}>
                    <button
                      type="button"
                      onClick={() => clearField("reasoningEfforts")}
                      class={clearButtonClass}
                    >
                      {t("settings.providers.optionalClear")}
                    </button>
                  </Show>
                </div>
              </div>

              <label class="flex items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)] sm:col-span-2">
                {t("settings.providers.parallelToolCalls")}
                <TriStateSelect
                  value={draft().parallelToolCalls}
                  onChange={(value) => patch({ parallelToolCalls: value })}
                />
              </label>
            </div>
          </div>
        </div>

        <Show when={reasoningWillClear()}>
          <p class="anim-inline-in rounded bg-[var(--danger-soft)] px-2 py-1 text-[10.5px] text-[var(--danger)]">
            {t("settings.providers.reasoningDisabledNote")}
          </p>
        </Show>

        <Show when={props.error}>
          {(message) => (
            <div class="anim-inline-in rounded border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2 py-1 text-[11px] text-[var(--danger)]">
              {message()}
            </div>
          )}
        </Show>

        <div class="flex justify-end gap-2">
          <button
            type="button"
            disabled={props.busy}
            onClick={props.onCancel}
            class="press-scale rounded px-2.5 py-1 text-[11px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
          >
            {t("sidebar.cancel")}
          </button>
          <button
            type="submit"
            disabled={props.busy}
            class="press-scale inline-flex items-center gap-1.5 rounded bg-[var(--btn-primary-bg)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-40"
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
