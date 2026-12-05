import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import * as api from "../api";
import { ModelConfigEditor, validatePositiveInt } from "./ModelConfigEditor";
import type { ModelConfigDraft } from "./ModelConfigEditor";
import { useLeavingList } from "./useLeavingList";
import { t } from "../i18n";
import { showNotice } from "../store";
import type {
  ConfigEntryView,
  ConfigSnapshotResponse,
  ProviderConfigView,
  ProviderModelConfigView,
  UpdateConfigRequest,
} from "../types";

const PROTOCOLS = ["responses", "completions", "anthropic", "google"] as const;

type CredentialMode = "keep" | "inline" | "env";

const CREDENTIAL_MODE_LABELS = {
  keep: "settings.providers.credentialMode.keep",
  inline: "settings.providers.credentialMode.inline",
  env: "settings.providers.credentialMode.env",
} as const;

interface ModelEditorTarget {
  provider: string;
  mode: "create" | "edit";
  initial: ModelConfigDraft;
  original: ProviderModelConfigView | null;
}

type ModelRequestResult =
  | { status: "invalid" }
  | { status: "unchanged" }
  | { status: "update"; request: NonNullable<UpdateConfigRequest["upsert_model"]> };

function parseEfforts(raw: string): string[] {
  return raw
    .split(",")
    .map((item) => item.trim())
    .filter((item) => item !== "");
}

function sameList(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((item, index) => item === b[index]);
}

interface ProvidersConfigSectionProps {
  config: ConfigSnapshotResponse | null;
  loading: boolean;
  onUpdated: (next: ConfigSnapshotResponse) => void;
  editTarget?: { provider: string; model: string } | null;
  onEditTargetConsumed?: () => void;
}

export function ProvidersConfigSection(props: ProvidersConfigSectionProps) {
  const [editingProvider, setEditingProvider] = createSignal<string | null>(null);
  const [creating, setCreating] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [confirmDeleteProvider, setConfirmDeleteProvider] = createSignal<string | null>(null);
  const [confirmDeleteModel, setConfirmDeleteModel] = createSignal<string | null>(null);

  const [formName, setFormName] = createSignal("");
  const [formProtocol, setFormProtocol] = createSignal("responses");
  const [formBaseUrl, setFormBaseUrl] = createSignal("");
  const [formDefaultModel, setFormDefaultModel] = createSignal("");
  const [formApiKey, setFormApiKey] = createSignal("");

  const [credMode, setCredMode] = createSignal<CredentialMode>("keep");
  const [formCredentialEnv, setFormCredentialEnv] = createSignal("");
  const [clearStoredKey, setClearStoredKey] = createSignal(false);
  const [modelEditor, setModelEditor] = createSignal<ModelEditorTarget | null>(null);
  const [modelError, setModelError] = createSignal<string | null>(null);
  const [modelQuery, setModelQuery] = createSignal("");

  const editingProv = createMemo(
    () => props.config?.providers.find((prov) => prov.name === editingProvider()) ?? null,
  );
  const renderedProviders = useLeavingList(
    () => props.config?.providers ?? [],
    (prov) => prov.name,
  );
  const credentialModes = createMemo<CredentialMode[]>(() =>
    creating() ? ["inline", "env"] : ["keep", "inline", "env"],
  );

  function openCreate() {
    if (busy()) return;
    setEditingProvider(null);
    setCreating(true);
    setFormName("");
    setFormProtocol("responses");
    setCredMode("inline");
    setFormCredentialEnv("");
    setClearStoredKey(false);
    setModelEditor(null);
    setModelError(null);
    setFormBaseUrl("https://api.openai.com/v1");
    setFormDefaultModel("");
    setFormApiKey("");
    setError(null);
  }

  function openEdit(prov: ProviderConfigView) {
    if (busy()) return;
    setCreating(false);
    setEditingProvider(prov.name);
    setFormName(prov.name);
    setFormProtocol(prov.protocol ?? "");
    setFormBaseUrl(prov.base_url);
    setFormDefaultModel(prov.default_model);
    setFormApiKey("");
    setCredMode("keep");
    setFormCredentialEnv(prov.credential_env ?? "");
    setClearStoredKey(false);
    setModelEditor(null);
    setModelError(null);
    setError(null);
  }

  function closeForm(force = false) {
    if (busy() && !force) return;
    setCreating(false);
    setEditingProvider(null);
    setError(null);
  }

  async function submitProvider(e: Event) {
    e.preventDefault();
    if (busy()) return;
    const envName = formCredentialEnv().trim();
    if (!editingProv() && credMode() === "env" && !envName) {
      setError(t("settings.providers.credentialEnvRequired"));
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const request: UpdateConfigRequest = {
        upsert_provider: {
          name: formName().trim(),
          protocol: creating() || formProtocol() !== (editingProv()?.protocol ?? "")
            ? formProtocol() || null
            : undefined,
          base_url: formBaseUrl().trim(),
          default_model: formDefaultModel().trim(),
          api_key: formApiKey().trim() || undefined,
        },
      };
      const upsert = request.upsert_provider!;
      const original = editingProv();
      if (credMode() === "inline") {
        if (original?.credential_env) {
          upsert.credential_env = null;
        }
      } else if (credMode() === "env") {
        if (original) {
          if (envName !== (original.credential_env ?? "")) {
            upsert.credential_env = envName || null;
          }
        } else {
          upsert.credential_env = envName || undefined;
        }
      }
      if (credMode() !== "inline" && clearStoredKey()) {
        upsert.api_key = null;
      }
      const next = await api.updateConfig(request);
      props.onUpdated(next);
      closeForm(true);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
    }
  }

  async function setActiveProvider(name: string) {
    if (busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({ active_provider: name });
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
    }
  }

  async function deleteProvider(name: string) {
    if (busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({ delete_provider: name });
      if (editingProvider() === name) {
        closeForm(true);
      }
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
      setConfirmDeleteProvider(null);
    }
  }

  function modelDraft(model: ProviderModelConfigView | null): ModelConfigDraft {
    return {
      modelId: model?.id ?? "",
      displayName: model?.display_name ?? "",
      modelOverride: model?.model_override ?? "",
      contextWindow: model?.context_window != null ? String(model.context_window) : "",
      maxOutputTokens: model?.max_output_tokens != null ? String(model.max_output_tokens) : "",
      supportsTools: model?.supports_tools ?? true,
      supportsReasoning: model?.supports_reasoning ?? false,
      supportsInputImages: model?.supports_input_images ?? false,
      protocol: model?.protocol ?? "",
      reasoningEffort: model?.reasoning_effort ?? "",
      reasoningEfforts: (model?.reasoning_efforts ?? []).join(", "),
      parallelToolCalls: model?.parallel_tool_calls ?? false,
    };
  }

  function openModelEditor(provider: string, model: ProviderModelConfigView | null) {
    if (busy()) return;
    setCreating(false);
    setEditingProvider(null);
    setError(null);
    setModelError(null);
    setModelEditor({
      provider,
      mode: model ? "edit" : "create",
      initial: modelDraft(model),
      original: model,
    });
  }

  function closeModelEditor(force = false) {
    if (busy() && !force) return;
    setModelEditor(null);
    setModelError(null);
  }

  function buildModelRequest(
    target: ModelEditorTarget,
    draft: ModelConfigDraft,
  ): ModelRequestResult {
    const context = validatePositiveInt(draft.contextWindow);
    const maxOutput = validatePositiveInt(draft.maxOutputTokens);
    if (!context.ok || !maxOutput.ok) return { status: "invalid" };
    const request: NonNullable<UpdateConfigRequest["upsert_model"]> = {
      provider: target.provider,
      model_id: draft.modelId.trim(),
    };
    const displayName = draft.displayName.trim();
    const modelOverride = draft.modelOverride.trim();
    const protocol = draft.protocol.trim();
    const efforts = draft.supportsReasoning ? parseEfforts(draft.reasoningEfforts) : [];
    const effort = draft.supportsReasoning ? draft.reasoningEffort.trim() : "";

    if (target.mode === "create") {
      request.display_name = displayName || null;
      request.model_override = modelOverride || null;
      request.protocol = protocol || null;
      request.context_window = context.value;
      request.max_output_tokens = maxOutput.value;
      request.supports_tools = draft.supportsTools;
      request.supports_reasoning = draft.supportsReasoning;
      request.supports_input_images = draft.supportsInputImages;
      request.parallel_tool_calls = draft.parallelToolCalls;
      request.reasoning_effort = effort || null;
      request.reasoning_efforts = efforts;
      return { status: "update", request };
    }

    const original = target.original;
    if (!original) return { status: "unchanged" };
    let changed = false;

    if (displayName !== (original.display_name ?? "")) {
      request.display_name = displayName || null;
      changed = true;
    }
    if (modelOverride !== (original.model_override ?? "")) {
      request.model_override = modelOverride || null;
      changed = true;
    }
    if (protocol !== (original.protocol ?? "")) {
      request.protocol = protocol || null;
      changed = true;
    }
    const originalContext =
      original.context_window != null ? String(original.context_window) : "";
    if (draft.contextWindow.trim() !== originalContext) {
      request.context_window = context.value;
      changed = true;
    }
    const originalMaxOutput =
      original.max_output_tokens != null ? String(original.max_output_tokens) : "";
    if (draft.maxOutputTokens.trim() !== originalMaxOutput) {
      request.max_output_tokens = maxOutput.value;
      changed = true;
    }
    if (draft.supportsTools !== original.supports_tools) {
      request.supports_tools = draft.supportsTools;
      changed = true;
    }
    if (draft.supportsReasoning !== original.supports_reasoning) {
      request.supports_reasoning = draft.supportsReasoning;
      changed = true;
    }
    if (draft.supportsInputImages !== original.supports_input_images) {
      request.supports_input_images = draft.supportsInputImages;
      changed = true;
    }
    if (draft.parallelToolCalls !== original.parallel_tool_calls) {
      request.parallel_tool_calls = draft.parallelToolCalls;
      changed = true;
    }

    const originalEffort = original.reasoning_effort ?? "";
    const originalEfforts = original.reasoning_efforts ?? [];
    if (!draft.supportsReasoning) {
      if (originalEffort !== "" || originalEfforts.length > 0) {
        request.reasoning_effort = null;
        request.reasoning_efforts = [];
        changed = true;
      }
    } else {
      if (effort !== originalEffort) {
        request.reasoning_effort = effort || null;
        changed = true;
      }
      if (!sameList(efforts, originalEfforts)) {
        request.reasoning_efforts = efforts;
        changed = true;
      }
    }

    return changed ? { status: "update", request } : { status: "unchanged" };
  }

  async function submitModel(target: ModelEditorTarget, draft: ModelConfigDraft) {
    if (busy()) return;
    const result = buildModelRequest(target, draft);
    if (result.status === "invalid") {
      setModelError(t("settings.providers.invalidPositiveInt"));
      return;
    }
    if (result.status === "unchanged") {
      closeModelEditor(true);
      return;
    }
    setBusy(true);
    setModelError(null);
    try {
      const next = await api.updateConfig({ upsert_model: result.request });
      props.onUpdated(next);
      closeModelEditor(true);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setModelError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
    }
  }

  async function setModelDefault(providerName: string, id: string) {
    if (busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        upsert_model: { provider: providerName, model_id: id, set_default: true },
      });
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
    }
  }

  function selectCredMode(mode: CredentialMode) {
    setCredMode(mode);
    if (mode !== "inline") {
      setFormApiKey("");
    }
  }

  function defaultModelOptions(prov: ProviderConfigView): string[] {
    const ids = prov.models.map((model) => model.id);
    const current = formDefaultModel().trim();
    if (current && !ids.includes(current)) {
      ids.unshift(current);
    }
    return ids;
  }

  function visibleModels(prov: ProviderConfigView): ProviderModelConfigView[] {
    const query = modelQuery().trim().toLowerCase();
    if (!query) return prov.models;
    return prov.models.filter(
      (model) =>
        model.id.toLowerCase().includes(query) ||
        (model.label ?? "").toLowerCase().includes(query),
    );
  }

  function capabilityLabels(model: ProviderModelConfigView): string[] {
    const labels: string[] = [];
    if (model.supports_tools) labels.push(t("settings.providers.capTools"));
    if (model.supports_reasoning) labels.push(t("settings.providers.capReasoning"));
    if (model.supports_input_images) labels.push(t("settings.providers.capImages"));
    return labels;
  }

  function credentialSourceLabel(prov: ProviderConfigView): string {
    if (prov.credential_source === "environment") {
      const envName = prov.credential_env ?? prov.default_credential_env;
      return `${t("settings.providers.credentialSource.environment")} · ${envName}`;
    }
    if (prov.credential_source === "inline") {
      return t("settings.providers.credentialSource.inline");
    }
    return t("settings.providers.credentialSource.none");
  }

  createEffect(() => {
    const target = props.editTarget;
    const config = props.config;
    if (!target || !config) return;
    const provider = config.providers.find((item) => item.name === target.provider);
    const model = provider?.models.find((item) => item.id === target.model) ?? null;
    if (!model) {
      setError(t("settings.providers.editTargetMissing", { model: target.model }));
      props.onEditTargetConsumed?.();
      return;
    }
    setCreating(false);
    setEditingProvider(null);
    setError(null);
    setModelError(null);
    setModelEditor({
      provider: target.provider,
      mode: "edit",
      initial: modelDraft(model),
      original: model,
    });
    props.onEditTargetConsumed?.();
  });

  async function removeModel(providerName: string, id: string) {
    if (busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        delete_model: { provider: providerName, model_id: id },
      });
      if (modelEditor()?.provider === providerName && modelEditor()?.original?.id === id) {
        closeModelEditor(true);
      }
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
      setConfirmDeleteModel(null);
    }
  }

  return (
    <div class="space-y-4">
      <div class="flex items-center justify-between gap-2">
        <span class="font-mono text-[11px] text-[var(--text-muted)]">
          {props.config?.config_path ?? ""}
        </span>
        <div class="flex items-center gap-2">
          <input
            type="text"
            value={modelQuery()}
            onInput={(e) => setModelQuery(e.currentTarget.value)}
            placeholder={t("settings.providers.modelSearch")}
            class="w-36 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2 py-1 text-[11px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
          />
          <button
            type="button"
            onClick={openCreate}
            class="press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
          >
            + {t("settings.providers.add")}
          </button>
        </div>
      </div>

      <Show when={error()}>
        {(err) => (
          <div class="anim-inline-in rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
            {err()}
          </div>
        )}
      </Show>

      <Show when={creating() || editingProvider() !== null}>
        <form
          onSubmit={(e) => void submitProvider(e)}
          class="anim-fade-up rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-4 text-xs"
        >
          <fieldset disabled={busy()} class="m-0 min-w-0 space-y-3 border-0 p-0">
            <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <div>
                <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                  {t("settings.providers.name")}
                </label>
                <input
                  type="text"
                  required
                  disabled={editingProvider() !== null}
                  value={formName()}
                  onInput={(e) => setFormName(e.currentTarget.value)}
                  placeholder="openai"
                  class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none disabled:opacity-60"
                />
              </div>
              <div>
                <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                  {t("settings.providers.protocol")}
                </label>
                <select
                  value={formProtocol()}
                  onChange={(e) => setFormProtocol(e.currentTarget.value)}
                  class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                >
                  <option value="">{t("settings.providers.autoProtocol")}</option>
                  <For each={PROTOCOLS}>
                    {(proto) => <option value={proto}>{proto}</option>}
                  </For>
                </select>
              </div>
            </div>

            <div>
              <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                {t("settings.providers.baseUrl")}
              </label>
              <input
                type="text"
                required
                value={formBaseUrl()}
                onInput={(e) => setFormBaseUrl(e.currentTarget.value)}
                placeholder="https://api.openai.com/v1"
                class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
              />
            </div>

            <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <div>
                <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                  {t("settings.providers.defaultModel")}
                </label>
                <Show
                  when={editingProv()}
                  fallback={
                    <input
                      type="text"
                      required
                      value={formDefaultModel()}
                      onInput={(e) => setFormDefaultModel(e.currentTarget.value)}
                      placeholder="gpt-5"
                      class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                    />
                  }
                >
                  {(prov) => (
                    <select
                      value={formDefaultModel()}
                      onChange={(e) => setFormDefaultModel(e.currentTarget.value)}
                      class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                    >
                      <For each={defaultModelOptions(prov())}>
                        {(id) => <option value={id}>{id}</option>}
                      </For>
                    </select>
                  )}
                </Show>
                <p class="mt-1 text-[10.5px] text-[var(--text-muted)]">
                  {t("settings.providers.defaultScopeHint")}
                </p>
              </div>
              <Show when={credMode() === "inline"}>
                <div class="anim-inline-in">
                  <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                    {t("settings.providers.apiKey")}
                  </label>
                  <input
                    type="password"
                    value={formApiKey()}
                    onInput={(e) => {
                      setClearStoredKey(false);
                      setFormApiKey(e.currentTarget.value);
                    }}
                    placeholder={
                      editingProvider()
                        ? t("settings.providers.apiKeyKeep")
                        : "sk-..."
                    }
                    class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                  />
                </div>
              </Show>
            </div>

            <div class="space-y-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/40 p-2.5">
              <div class="flex flex-wrap items-center gap-2">
                <span class="text-[11px] text-[var(--text-muted)]">
                  {t("settings.providers.credentialTitle")}
                </span>
                <Show when={editingProv()}>
                  {(prov) => (
                    <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
                      {credentialSourceLabel(prov())}
                    </span>
                  )}
                </Show>
              </div>

              <div class="flex flex-wrap gap-3">
                <For each={credentialModes()}>
                  {(mode) => (
                    <label class="flex cursor-pointer items-center gap-1.5 text-[11.5px] text-[var(--text-secondary)] transition hover:text-[var(--text-primary)]">
                      <input
                        type="radio"
                        name="credential-mode"
                        checked={credMode() === mode}
                        onChange={() => selectCredMode(mode)}
                      />
                      {t(CREDENTIAL_MODE_LABELS[mode])}
                    </label>
                  )}
                </For>
              </div>

              <Show when={credMode() === "env"}>
                <div class="anim-inline-in">
                  <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                    {t("settings.providers.credentialEnv")}
                  </label>
                  <input
                    type="text"
                    value={formCredentialEnv()}
                    onInput={(e) => setFormCredentialEnv(e.currentTarget.value)}
                    placeholder={t("settings.providers.credentialEnvPlaceholder", {
                      name: editingProv()?.default_credential_env ?? "",
                    })}
                    class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                  />
                  <p class="mt-1 text-[10.5px] text-[var(--text-muted)]">
                    {t("settings.providers.credentialEnvHint")}
                  </p>
                </div>
              </Show>

              <Show when={editingProv()?.has_stored_credential && credMode() !== "inline"}>
                <Show
                  when={clearStoredKey()}
                  fallback={
                    <button
                      type="button"
                      onClick={() => setClearStoredKey(true)}
                      class="press-scale rounded border border-[var(--border-subtle)] px-2 py-1 text-[11px] text-[var(--text-secondary)] transition hover:border-[var(--danger-border)] hover:text-[var(--danger)]"
                    >
                      {t("settings.providers.clearStoredKey")}
                    </button>
                  }
                >
                  <div class="anim-inline-in space-y-1">
                    <div class="flex flex-wrap items-center gap-2">
                      <span class="text-[10.5px] text-[var(--danger)]">
                        {t("settings.providers.clearStoredKeyPending")}
                      </span>
                      <button
                        type="button"
                        onClick={() => setClearStoredKey(false)}
                        class="press-scale rounded px-1.5 py-0.5 text-[10.5px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                      >
                        {t("sidebar.cancel")}
                      </button>
                    </div>
                    <p class="text-[10.5px] text-[var(--text-muted)]">
                      {t("settings.providers.clearStoredKeyHint")}
                    </p>
                  </div>
                </Show>
              </Show>

              <p class="text-[10.5px] text-[var(--text-muted)]">
                {t("settings.providers.credentialPriorityHint")}
              </p>
            </div>

            <div class="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={() => closeForm()}
                class="press-scale rounded-lg px-3 py-1.5 text-[11.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                {t("sidebar.cancel")}
              </button>
              <button
                type="submit"
                disabled={busy()}
                class="press-scale inline-flex items-center gap-1.5 rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-1.5 text-[11.5px] font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-40"
              >
                <Show when={busy()}>
                  <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
                </Show>
                <span>{t("settings.providers.save")}</span>
              </button>
            </div>
          </fieldset>
        </form>
      </Show>

      <Show
        when={!props.loading || props.config}
        fallback={
          <div class="py-8 text-center text-xs text-[var(--text-muted)]">
            {t("messages.loading")}
          </div>
        }
      >
        <div class="space-y-3">
          <For each={renderedProviders()}>
            {(prov) => {
              const isActive = () => props.config?.active_provider === prov.name;
              return (
                <div
                  class={`overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs ${
                    renderedProviders.isLeaving(prov) ? "list-item-leaving" : ""
                  }`}
                >
                  <div class="flex flex-wrap items-start justify-between gap-3 px-4 py-3">
                    <div class="min-w-0">
                      <div class="flex flex-wrap items-center gap-2">
                        <span class="font-mono text-[13px] font-semibold text-[var(--text-primary)]">
                          {prov.name}
                        </span>
                        <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                          {prov.protocol ?? t("settings.providers.autoProtocol")}
                        </span>
                        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
                          {credentialSourceLabel(prov)}
                        </span>
                        <Show when={isActive()}>
                          <span class="anim-inline-in rounded border border-[var(--border-strong)] bg-[var(--bg-surface-hover)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-primary)]">
                            {t("settings.providers.active")}
                          </span>
                        </Show>
                      </div>
                      <div class="mt-1 truncate font-mono text-[11px] text-[var(--text-muted)]">
                        {prov.base_url}
                      </div>
                    </div>

                    <div class="flex shrink-0 items-center gap-1.5">
                      <Show when={!isActive()}>
                        <button
                          type="button"
                          disabled={busy()}
                          onClick={() => void setActiveProvider(prov.name)}
                          class="press-scale rounded-md border border-[var(--border-subtle)] px-2 py-1 text-[11px] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:opacity-40"
                        >
                          {t("settings.providers.setActive")}
                        </button>
                      </Show>
                      <button
                        type="button"
                        onClick={() => openEdit(prov)}
                        class="press-scale rounded-md border border-[var(--border-subtle)] px-2 py-1 text-[11px] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                      >
                        {t("settings.providers.edit")}
                      </button>
                      <Show when={(props.config?.providers.length ?? 0) > 1 && !isActive()}>
                        <Show
                          when={confirmDeleteProvider() === prov.name}
                          fallback={
                            <button
                              type="button"
                              disabled={busy()}
                              onClick={() => setConfirmDeleteProvider(prov.name)}
                              class="press-scale rounded-md px-2 py-1 text-[11px] text-[var(--text-muted)] transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                            >
                              {t("settings.providers.delete")}
                            </button>
                          }
                        >
                          <div class="anim-inline-in flex items-center gap-1.5">
                            <button
                              type="button"
                              disabled={busy()}
                              onClick={() => void deleteProvider(prov.name)}
                              class="press-scale rounded-md bg-[var(--danger-soft)] px-2 py-1 text-[11px] font-medium text-[var(--danger)]"
                            >
                              {t("sidebar.deleteConfirm")}
                            </button>
                            <button
                              type="button"
                              disabled={busy()}
                              onClick={() => setConfirmDeleteProvider(null)}
                              class="press-scale rounded-md px-2 py-1 text-[11px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                            >
                              {t("sidebar.cancel")}
                            </button>
                          </div>
                        </Show>
                      </Show>
                    </div>
                  </div>

                  <div class="border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)]/45 px-4 py-2.5">
                    <div class="mb-2 flex items-center justify-between gap-2">
                      <span class="font-mono text-[10.5px] uppercase tracking-wider text-[var(--text-muted)]">
                        {t("settings.providers.models", { count: visibleModels(prov).length })}
                      </span>
                      <span class="text-[10px] text-[var(--text-muted)]">
                        {t("settings.providers.defaultScopeHint")}
                      </span>
                      <button
                        type="button"
                        disabled={busy()}
                        onClick={() => openModelEditor(prov.name, null)}
                        class="press-scale rounded px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
                      >
                        + {t("settings.providers.addModel")}
                      </button>
                    </div>

                    <Show
                      keyed
                      when={modelEditor()?.provider === prov.name ? modelEditor() : null}
                    >
                      {(target) => (
                        <ModelConfigEditor
                          mode={target.mode}
                          initial={target.initial}
                          busy={busy()}
                          error={modelError()}
                          onSubmit={(draft) => void submitModel(target, draft)}
                          onCancel={closeModelEditor}
                        />
                      )}
                    </Show>

                    <div class="space-y-1">
                      <Show
                        when={visibleModels(prov).length > 0}
                        fallback={
                          <div class="rounded-md border border-dashed border-[var(--border-subtle)] px-2 py-3 text-center text-[11px] text-[var(--text-muted)]">
                            {prov.models.length === 0
                              ? t("settings.providers.emptyModels")
                              : t("settings.modelNoMatches")}
                          </div>
                        }
                      >
                        <For each={visibleModels(prov)}>
                          {(model) => (
                            <div class="flex flex-wrap items-center justify-between gap-2 rounded-md px-2 py-1 transition-colors hover:bg-[var(--bg-surface-hover)]/60">
                              <div class="flex min-w-0 flex-wrap items-center gap-2">
                                <span class="truncate font-mono text-[11.5px] text-[var(--text-primary)]">
                                  {model.id}
                                </span>
                                <Show when={model.label !== model.id}>
                                  <span class="truncate text-[11px] text-[var(--text-muted)]">
                                    {model.label}
                                  </span>
                                </Show>
                                <span class="font-mono text-[10px] text-[var(--text-muted)]">
                                  {model.context_window != null
                                    ? t("settings.providers.contextSummary", {
                                        tokens: model.context_window.toLocaleString(),
                                      })
                                    : t("settings.providers.contextUnset")}
                                </span>
                                <For each={capabilityLabels(model)}>
                                  {(label) => (
                                    <span class="rounded border border-[var(--border-subtle)] px-1 py-px text-[10px] text-[var(--text-muted)]">
                                      {label}
                                    </span>
                                  )}
                                </For>
                                <Show when={prov.default_model === model.id}>
                                  <span class="anim-inline-in font-mono text-[10px] text-[var(--text-muted)]">
                                    {t("settings.providers.defaultBadge")}
                                  </span>
                                </Show>
                              </div>
                              <div class="flex shrink-0 items-center gap-1">
                                <Show when={prov.default_model !== model.id}>
                                  <button
                                    type="button"
                                    disabled={busy()}
                                    onClick={() => void setModelDefault(prov.name, model.id)}
                                    class="press-scale rounded px-1.5 py-0.5 text-[10.5px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
                                  >
                                    {t("settings.providers.setDefaultModel")}
                                  </button>
                                </Show>
                                <button
                                  type="button"
                                  disabled={busy()}
                                  onClick={() => openModelEditor(prov.name, model)}
                                  class="press-scale rounded px-1.5 py-0.5 text-[10.5px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
                                >
                                  {t("settings.providers.edit")}
                                </button>
                                <Show
                                  when={prov.models.length > 1 && prov.default_model !== model.id}
                                >
                                  <Show
                                    when={confirmDeleteModel() === `${prov.name}\0${model.id}`}
                                    fallback={
                                      <button
                                        type="button"
                                        disabled={busy()}
                                        onClick={() =>
                                          setConfirmDeleteModel(`${prov.name}\0${model.id}`)
                                        }
                                        class="press-scale rounded px-1 py-0.5 text-[11px] text-[var(--text-muted)] transition hover:text-[var(--danger)]"
                                      >
                                        ×
                                      </button>
                                    }
                                  >
                                    <div class="anim-inline-in flex items-center gap-1">
                                      <button
                                        type="button"
                                        disabled={busy()}
                                        onClick={() => void removeModel(prov.name, model.id)}
                                        class="press-scale rounded px-1 py-0.5 text-[10.5px] font-medium text-[var(--danger)]"
                                      >
                                        {t("sidebar.deleteConfirm")}
                                      </button>
                                      <button
                                        type="button"
                                        disabled={busy()}
                                        onClick={() => setConfirmDeleteModel(null)}
                                        class="press-scale rounded px-1 py-0.5 text-[10.5px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                                      >
                                        {t("sidebar.cancel")}
                                      </button>
                                    </div>
                                  </Show>
                                </Show>
                              </div>
                            </div>
                          )}
                        </For>
                      </Show>
                    </div>
                  </div>
                </div>
              );
            }}
          </For>
        </div>
      </Show>
    </div>
  );
}

export function AdvancedConfigSection(props: {
  entries: ConfigEntryView[];
  onUpdated: (next: ConfigSnapshotResponse) => void;
}) {
  const [open, setOpen] = createSignal(false);
  const [editingKey, setEditingKey] = createSignal<string | null>(null);
  const [draftValue, setDraftValue] = createSignal("");
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  async function saveEntry(entry: ConfigEntryView) {
    if (saving()) return;
    setSaving(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        set_entry: {
          path: entry.path,
          kind: entry.kind,
          value: draftValue(),
        },
      });
      props.onUpdated(next);
      setEditingKey(null);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setSaving(false);
    }
  }

  return (
    <section class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
      <button
        type="button"
        aria-expanded={open()}
        onClick={() => setOpen((v) => !v)}
        class="flex w-full items-center justify-between gap-2 px-4 py-2.5 text-left transition hover:bg-[var(--bg-surface-hover)]/50"
      >
        <span class="text-[11.5px] font-semibold text-[var(--text-primary)]">
          {t("settings.advanced.title")}
        </span>
        <span class="inline-flex items-center gap-1.5 font-mono text-[10.5px] text-[var(--text-muted)]">
          <span>{props.entries.length}</span>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3 w-3 transition-transform duration-200 ${open() ? "rotate-90" : ""}`}
          >
            <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
          </svg>
        </span>
      </button>

      <div
        class="accordion-grid"
        data-open={open() ? "true" : "false"}
        inert={!open() ? true : undefined}
      >
        <div class="accordion-inner">
          <div class="border-t border-[var(--border-subtle)]">
            <Show when={error()}>
              {(err) => (
                <div class="anim-inline-in border-b border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-2 text-[11.5px] text-[var(--danger)]">
                  {err()}
                </div>
              )}
            </Show>
            <Show
              when={props.entries.length > 0}
              fallback={
                <div class="px-4 py-4 text-center text-[11.5px] text-[var(--text-muted)]">
                  {t("settings.advanced.empty")}
                </div>
              }
            >
              <div class="max-h-64 divide-y divide-[var(--border-subtle)]/70 overflow-y-auto">
                <For each={props.entries}>
                  {(entry) => {
                    const fullKey = entry.path.join(".");
                    const isEditing = () => editingKey() === fullKey;
                    const editable = entry.kind !== "readonly";
                    return (
                      <div class="flex items-center justify-between gap-3 px-4 py-2">
                        <span class="min-w-0 truncate font-mono text-[11px] text-[var(--text-secondary)]">
                          {fullKey}
                        </span>
                        <Show
                          when={isEditing()}
                          fallback={
                            <button
                              type="button"
                              disabled={!editable}
                              onClick={() => {
                                setEditingKey(fullKey);
                                setDraftValue(
                                  entry.sensitive ? "" : (entry.edit_value ?? entry.display),
                                );
                                setError(null);
                              }}
                              class="press-scale max-w-[50%] truncate rounded px-1.5 py-0.5 font-mono text-[11px] text-[var(--text-primary)] transition hover:bg-[var(--bg-surface-hover)] disabled:cursor-default disabled:opacity-60"
                            >
                              {entry.display}
                            </button>
                          }
                        >
                          <div class="anim-inline-in flex items-center gap-1.5">
                            <input
                              type={entry.sensitive ? "password" : "text"}
                              value={draftValue()}
                              onInput={(e) => setDraftValue(e.currentTarget.value)}
                              onKeyDown={(e) => {
                                if (e.key === "Enter") {
                                  void saveEntry(entry);
                                } else if (e.key === "Escape") {
                                  setEditingKey(null);
                                }
                              }}
                              class="w-36 rounded border border-[var(--border-strong)] bg-[var(--bg-input)] px-2 py-0.5 font-mono text-[11px] text-[var(--text-primary)] focus:outline-none"
                            />
                            <button
                              type="button"
                              disabled={saving()}
                              onClick={() => void saveEntry(entry)}
                              class="press-scale rounded bg-[var(--btn-primary-bg)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--btn-primary-fg)]"
                            >
                              {t("settings.providers.save")}
                            </button>
                          </div>
                        </Show>
                      </div>
                    );
                  }}
                </For>
              </div>
            </Show>
          </div>
        </div>
      </div>
    </section>
  );
}
