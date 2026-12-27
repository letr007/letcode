import { For, Show, createEffect, createMemo, createSignal, createUniqueId, onCleanup } from "solid-js";
import * as api from "../api";
import {
  ModelConfigEditor,
  modelAdvancedFieldLabel,
  validateMaxOutputTokens,
  validatePositiveInt,
} from "./ModelConfigEditor";
import type { ModelConfigDraft } from "./ModelConfigEditor";
import { ModelConfigDetails } from "./ModelConfigDetails";
import {
  autoChoice,
  createReasoningFields,
  editReasoningFields,
  hasConfiguredModel,
  type TriState,
} from "./providerModelConfig";
import { ProviderModelDirectory } from "./ProviderModelDirectory";
import { animateParentHeight } from "./heightMotion";
import { createProviderMotion } from "./providerMotion";
import { SegmentedControl, SelectMenu, type SelectOption } from "./SelectMenu";
import "./ProviderMotion.css";
import { lookup, t, type I18nKey } from "../i18n";
import { formatConfigError } from "./configError";
import {
  buildModelAdvancedPatch,
  buildProviderAdvancedPatch,
  createModelAdvancedDraft,
  createProviderAdvancedDraft,
  type BoolChoice,
  type ProviderAdvancedDraft,
} from "./advancedConfigFields";
import { showNotice } from "../store";
import type {
  ConfigSnapshotResponse,
  ProviderConfigView,
  ProviderModelConfigView,
  UpdateConfigRequest,
} from "../types";

const PROTOCOLS = ["completions", "responses", "anthropic", "google"] as const;

function booleanChoice(value: TriState): boolean | null {
  return value === "auto" ? null : value === "true";
}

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

const PROVIDER_ADVANCED_FIELD_LABELS: Record<string, I18nKey> = {
  connect_timeout_secs: "settings.providers.connectTimeout",
  retry_max_attempts: "settings.providers.retryMaxAttempts",
  retry_max_recovery_attempts: "settings.providers.retryMaxRecovery",
  retry_initial_delay_secs: "settings.providers.retryInitialDelay",
  retry_backoff_multiplier: "settings.providers.retryBackoffMultiplier",
  retry_jitter_secs: "settings.providers.retryJitter",
  headers: "settings.providers.extraHeaders",
  query: "settings.providers.extraQuery",
};

function providerAdvancedFieldLabel(field: string): string {
  const key = PROVIDER_ADVANCED_FIELD_LABELS[field];
  return key ? t(key) : field;
}

type ProviderUpsert = NonNullable<UpdateConfigRequest["upsert_provider"]>;

type ModelRequestResult =
  | { status: "invalid"; field?: string }
  | { status: "unchanged" }
  | { status: "update"; request: NonNullable<UpdateConfigRequest["upsert_model"]> };

interface ProvidersConfigSectionProps {
  config: ConfigSnapshotResponse | null;
  loading: boolean;
  onUpdated: (next: ConfigSnapshotResponse) => void;
  editTarget?: { provider: string; model: string } | null;
  onEditTargetConsumed?: () => void;
  onDirtyChange?: (dirty: boolean) => void;
  onRegisterEscape?: (handler: (() => boolean) | null) => void;
}

export function ProvidersConfigSection(props: ProvidersConfigSectionProps) {
  const formSeed = `provider-form-${createUniqueId()}`;
  const pFieldId = (name: string) => `${formSeed}-${name}`;
  const [editingProvider, setEditingProvider] = createSignal<string | null>(null);
  const [creating, setCreating] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [confirmDeleteInspect, setConfirmDeleteInspect] = createSignal(false);
  const [inspected, setInspected] = createSignal<{ provider: string; model: string } | null>(null);

  const [formName, setFormName] = createSignal("");
  const [formProtocol, setFormProtocol] = createSignal("");
  const [formBaseUrl, setFormBaseUrl] = createSignal("");
  const [formDefaultModel, setFormDefaultModel] = createSignal("");
  const [formApiKey, setFormApiKey] = createSignal("");

  const [credMode, setCredMode] = createSignal<CredentialMode>("keep");
  const [formCredentialEnv, setFormCredentialEnv] = createSignal("");
  const [clearStoredKey, setClearStoredKey] = createSignal(false);
  const [providerAdvancedOpen, setProviderAdvancedOpen] = createSignal(false);
  const [formAdvanced, setFormAdvanced] = createSignal<ProviderAdvancedDraft>(
    createProviderAdvancedDraft(),
  );
  const patchProvAdv = (change: Partial<ProviderAdvancedDraft>) =>
    setFormAdvanced((current) => ({ ...current, ...change }));
  const [modelEditor, setModelEditor] = createSignal<ModelEditorTarget | null>(null);
  const [modelError, setModelError] = createSignal<string | null>(null);
  const [remoteModels, setRemoteModels] = createSignal<api.RemoteModel[] | null>(null);
  const [remoteLoading, setRemoteLoading] = createSignal(false);
  const [remoteError, setRemoteError] = createSignal<string | null>(null);
  const [remoteQuery, setRemoteQuery] = createSignal("");
  const [importIds, setImportIds] = createSignal<string[]>([]);

  const authTypeOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    { value: "bearer", label: "bearer" },
    { value: "header", label: "header" },
    { value: "query", label: "query" },
    { value: "none", label: "none" },
  ]);
  const boolOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    { value: "true", label: t("settings.providers.capabilityOn") },
    { value: "false", label: t("settings.providers.capabilityOff") },
  ]);
  const cacheRetentionOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    { value: "in_memory", label: "in_memory" },
    { value: "24h", label: "24h" },
  ]);
  const variantOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.inherit") },
    ...["standard", "deepseek", "qwen", "kimi", "glm", "doubao", "minimax"].map((v) => ({
      value: v,
      label: v,
    })),
  ]);

  const editingProv = createMemo(
    () => props.config?.providers.find((prov) => prov.name === editingProvider()) ?? null,
  );
  const chatgptAccount = () => editingProv()?.chatgpt_account;
  const configuredIds = createMemo(
    () => new Set(editingProv()?.models.flatMap((model) =>
      model.model_override ? [model.id, model.model_override] : [model.id],
    ) ?? []),
  );
  const visibleRemoteModels = createMemo(() => {
    const query = remoteQuery().trim().toLowerCase();
    const models = remoteModels() ?? [];
    if (!query) return models;
    return models.filter((model) =>
      [model.id, model.display_name ?? ""].some((value) => value.toLowerCase().includes(query)),
    );
  });
  const canFetchModels = () =>
    !busy() && !remoteLoading() && Boolean(formName().trim() && formBaseUrl().trim());

  let fetchVersion = 0;
  function resetRemoteModels() {
    fetchVersion++;
    setRemoteModels(null);
    setRemoteLoading(false);
    setRemoteError(null);
    setRemoteQuery("");
    setImportIds([]);
  }
  const inspectedProvider = createMemo(
    () => props.config?.providers.find((prov) => prov.name === inspected()?.provider) ?? null,
  );
  const inspection = createMemo(() => {
    const provider = inspectedProvider();
    const model = provider?.models.find((item) => item.id === inspected()?.model);
    return provider && model ? { provider, model } : null;
  });
  let directoryEl: HTMLDivElement | undefined;
  let sectionEl: HTMLDivElement | undefined;
  let errorEl: HTMLDivElement | undefined;
  let editorEl: HTMLDivElement | undefined;
  let formEl: HTMLFormElement | undefined;
  let detailsBackEl: HTMLButtonElement | undefined;
  let detailsEditEl: HTMLButtonElement | undefined;
  let detailsDeleteEl: HTMLButtonElement | undefined;
  let detailTitle: HTMLHeadingElement | undefined;
  const editLabel = () => detailsEditEl?.querySelector<HTMLElement>("span");
  const editorLabel = () => editorEl?.querySelector<HTMLElement>("[data-editor-title]");
  const connectionLabel = () => directoryEl?.querySelector<HTMLElement>("[data-connection-label]");
  const createProviderLabel = () =>
    directoryEl?.querySelector<HTMLElement>("[data-create-provider-label]");
  const createModelLabel = () =>
    directoryEl?.querySelector<HTMLElement>("[data-create-model-label]");
  const formLabel = () => formEl?.querySelector<HTMLElement>("legend > span");
  const motion = createProviderMotion(settingsScroller);
  let directoryScroll = 0;
  let detailScroll = 0;
  let directoryFocus: HTMLElement | null = null;
  const credentialModes = createMemo<CredentialMode[]>(() =>
    creating() ? ["inline", "env"] : ["keep", "inline", "env"],
  );
  const credentialModeOptions = createMemo(() =>
    credentialModes().map((mode) => ({
      value: mode,
      label: t(CREDENTIAL_MODE_LABELS[mode]),
    })),
  );
  const protocolOptions = createMemo<SelectOption[]>(() => [
    { value: "", label: t("settings.providers.autoProtocol") },
    ...PROTOCOLS.map((proto) => ({ value: proto, label: proto })),
  ]);

  function settingsScroller(): HTMLElement | null {
    return sectionEl?.closest<HTMLElement>("[data-settings-scroll]") ?? null;
  }

  function scrollerTop(): number {
    return settingsScroller()?.scrollTop ?? 0;
  }

  function scrollTo(top: number) {
    const scroller = settingsScroller();
    if (scroller) scroller.scrollTop = top;
  }

  function focusLater(target: () => HTMLElement | undefined) {
    queueMicrotask(() => target()?.focus({ preventScroll: true }));
  }

  function focusFormField() {
    focusLater(
      () =>
        formEl?.querySelector<HTMLElement>(
          "input:not([disabled]), [data-select-trigger]:not([disabled])",
        ) ?? undefined,
    );
  }

  function focusEditorField() {
    focusLater(
      () =>
        editorEl?.querySelector<HTMLElement>(
          "input:not([disabled], [readonly]), [data-select-trigger]:not([disabled])",
        ) ?? undefined,
    );
  }

  function focusDetails(which: "back" | "edit") {
    focusLater(() => (which === "edit" ? detailsEditEl : detailsBackEl));
  }

  function directoryRow(target: { provider: string; model: string } | null) {
    if (!target) return undefined;
    return Array.from(directoryEl?.querySelectorAll<HTMLElement>("button[data-model-id]") ?? []).find(
      item => item.dataset.providerName === target.provider && item.dataset.modelId === target.model,
    );
  }

  function focusDirectoryView(target: { provider: string; model: string } | null) {
    queueMicrotask(() => {
      if (directoryFocus && directoryEl?.contains(directoryFocus)) {
        directoryFocus.focus({ preventScroll: true });
        return;
      }
      const match = directoryRow(target);
      (match ?? directoryEl?.querySelector<HTMLElement>('[type="search"], [data-select-trigger]'))?.focus({
        preventScroll: true,
      });
    });
  }

  function rememberDirectoryPosition() {
    directoryScroll = scrollerTop();
    directoryFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }

  function openCreate() {
    if (busy()) return;
    rememberDirectoryPosition();
    setEditingProvider(null);
    setCreating(true);
    setFormName("");
    setFormProtocol("");
    setCredMode("inline");
    setFormCredentialEnv("");
    setClearStoredKey(false);
    setModelEditor(null);
    setModelError(null);
    setFormBaseUrl("https://api.openai.com/v1");
    setFormDefaultModel("");
    setFormApiKey("");
    setProviderAdvancedOpen(false);
    setFormAdvanced(createProviderAdvancedDraft());
    resetRemoteModels();
    setError(null);
    scrollTo(0);
    focusFormField();
  }

  function openEdit(prov: ProviderConfigView) {
    if (busy()) return;
    rememberDirectoryPosition();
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
    setProviderAdvancedOpen(false);
    setFormAdvanced(createProviderAdvancedDraft(prov.advanced));
    setModelEditor(null);
    setModelError(null);
    resetRemoteModels();
    setError(null);
    scrollTo(0);
    if (prov.chatgpt_account) void fetchRemoteModels();
    else focusFormField();
  }

  function closeForm(force = false, keyboard = false) {
    if (busy() && !force) return;
    if (editingProvider() !== null) {
      motion.move(formLabel(), finishCloseForm, connectionLabel, keyboard);
    } else if (creating()) {
      motion.move(formLabel(), finishCloseForm, createProviderLabel, keyboard);
    } else {
      finishCloseForm();
    }
  }

  function finishCloseForm() {
    const wasOpen = creating() || editingProvider() !== null;
    resetRemoteModels();
    setCreating(false);
    setEditingProvider(null);
    setError(null);
    if (!wasOpen) return;
    scrollTo(directoryScroll);
    focusDirectoryView(inspected());
  }

  function buildProviderUpsert(): ProviderUpsert | null {
    const provider = editingProv();
    if (provider?.chatgpt_account) {
      return { name: provider.name, base_url: provider.base_url, default_model: provider.default_model };
    }
    const envName = formCredentialEnv().trim();
    if (!editingProv() && credMode() === "env" && !envName) {
      setError(t("settings.providers.credentialEnvRequired"));
      return null;
    }
    const advResult = buildProviderAdvancedPatch(
      formAdvanced(),
      editingProv()?.advanced,
      creating(),
    );
    if (!advResult.ok) {
      setProviderAdvancedOpen(true);
      setError(
        t("settings.providers.invalidAdvancedField", {
          field: providerAdvancedFieldLabel(advResult.field),
        }),
      );
      return null;
    }
    const upsert: ProviderUpsert = {
      name: formName().trim(),
      protocol: creating() || formProtocol() !== (editingProv()?.protocol ?? "")
        ? formProtocol() || null
        : undefined,
      base_url: formBaseUrl().trim(),
      default_model: formDefaultModel().trim(),
      api_key: formApiKey().trim() || undefined,
      advanced: advResult.changed ? advResult.patch : undefined,
    };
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
    return upsert;
  }

  async function fetchRemoteModels() {
    if (busy() || remoteLoading()) return;
    const draft = buildProviderUpsert();
    if (!draft) return;
    setError(null);
    setRemoteLoading(true);
    setRemoteError(null);
    const version = ++fetchVersion;
    const account = chatgptAccount();
    try {
      const models = account ? await api.chatgpt.models(account) : await api.listProviderModels(draft);
      if (version !== fetchVersion) return;
      setRemoteModels(account ? models : [...models].sort((a, b) => a.id.localeCompare(b.id)));
      const available = new Set(models.map((model) => model.id));
      setImportIds((ids) => ids.filter((id) => available.has(id)));
    } catch (err) {
      if (version !== fetchVersion) return;
      const message = account && err instanceof Error ? lookup(err.message) : undefined;
      setRemoteError(message ?? formatConfigError(err));
    } finally {
      if (version === fetchVersion) setRemoteLoading(false);
    }
  }

  function toggleImport(id: string) {
    if (configuredIds().has(id)) return;
    if (importIds().includes(id)) {
      setImportIds((ids) => ids.filter((item) => item !== id));
      return;
    }
    setImportIds((ids) => [...ids, id]);
    if (!formDefaultModel().trim()) setFormDefaultModel(id);
  }

  function makeDefault(id: string) {
    setFormDefaultModel(id);
    if (!configuredIds().has(id) && !importIds().includes(id)) {
      setImportIds((ids) => [...ids, id]);
    }
  }

  function toggleShownImports() {
    const shown = visibleRemoteModels()
      .map((model) => model.id)
      .filter((id) => !configuredIds().has(id));
    const selected = new Set(importIds());
    if (shown.every((id) => selected.has(id))) {
      setImportIds((ids) => ids.filter((id) => !shown.includes(id)));
      return;
    }
    setImportIds((ids) => [...ids, ...shown.filter((id) => !selected.has(id))]);
    if (!formDefaultModel().trim() && shown.length > 0) setFormDefaultModel(shown[0]);
  }

  const importPending = () => Boolean(chatgptAccount() && (remoteLoading() || !importIds().length));

  async function submitProvider(e: Event) {
    e.preventDefault();
    if (!props.config || busy() || importPending()) return;
    const upsert = buildProviderUpsert();
    if (!upsert) return;
    if (importIds().length > 0) upsert.import_models = importIds();
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({ revision: props.config.revision, upsert_provider: upsert });
      props.onUpdated(next);
      closeForm(true);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setBusy(false);
    }
  }

  async function setActiveProvider(name: string) {
    if (!props.config || busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({ revision: props.config.revision, active_provider: name });
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setBusy(false);
    }
  }

  async function deleteProvider(name: string) {
    if (!props.config || busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({ revision: props.config.revision, delete_provider: name });
      if (editingProvider() === name) {
        closeForm(true);
      }
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setBusy(false);
    }
  }

  function modelDraft(model: ProviderModelConfigView | null): ModelConfigDraft {
    return {
      modelId: model?.id ?? "",
      displayName: model?.display_name ?? "",
      modelOverride: model?.model_override ?? "",
      contextWindow: model?.context_window != null ? String(model.context_window) : "",
      maxOutputTokens: model?.max_output_tokens != null ? String(model.max_output_tokens) : "",
      supportsTools: autoChoice(model?.supports_tools),
      supportsReasoning: autoChoice(model?.supports_reasoning),
      supportsInputImages: autoChoice(model?.supports_input_images),
      supportsInputPdf: autoChoice(model?.supports_input_pdf),
      protocol: model?.protocol ?? "",
      reasoningEffort: model?.reasoning_effort ?? "",
      reasoningEfforts: (model?.reasoning_efforts ?? []).join(", "),
      parallelToolCalls: autoChoice(model?.parallel_tool_calls),
      thinkingDisplay: model?.thinking_display ?? "",
      advanced: createModelAdvancedDraft(model?.advanced),
    };
  }

  function openModelEditor(provider: string, model: ProviderModelConfigView | null) {
    if (busy()) return;
    if (inspection()) {
      detailScroll = scrollerTop();
    } else {
      rememberDirectoryPosition();
    }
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
    scrollTo(0);
    focusEditorField();
  }

  function closeModelEditor(force = false, keyboard = false) {
    if (busy() && !force) return;
    if (inspection() && modelEditor()?.mode === "edit") {
      motion.move(editorLabel(), finishCloseModelEditor, editLabel, keyboard);
    } else if (!inspection() && modelEditor()?.mode === "create") {
      motion.move(editorLabel(), finishCloseModelEditor, createModelLabel, keyboard);
    } else {
      finishCloseModelEditor();
    }
  }

  function finishCloseModelEditor() {
    const mode = modelEditor()?.mode;
    setModelEditor(null);
    setModelError(null);
    if (inspection()) {
      if (mode === "create") {
        scrollTo(0);
        focusDetails("back");
      } else {
        scrollTo(detailScroll);
        focusDetails("edit");
      }
      return;
    }
    scrollTo(directoryScroll);
    focusDirectoryView(inspected());
  }

  function inspectModel(provider: string, model: string, event: MouseEvent) {
    if (busy()) return;
    rememberDirectoryPosition();
    const target = { provider, model };
    motion.move(directoryRow(target)?.querySelector("[data-model-title]"), () => {
      setError(null);
      setConfirmDeleteInspect(false);
      setInspected(target);
      scrollTo(0);
      focusDetails("back");
    }, () => detailTitle, event.detail === 0);
  }

  function backToDirectory(event?: MouseEvent, keyboard = false) {
    const target = inspected();
    motion.move(detailTitle, () => {
      setInspected(null);
      setConfirmDeleteInspect(false);
      scrollTo(directoryScroll);
      focusDirectoryView(target);
    }, () => directoryRow(target)?.querySelector("[data-model-title]"), keyboard || event?.detail === 0);
  }

  createEffect(() => {
    props.onDirtyChange?.(
      creating() || editingProvider() !== null || modelEditor() !== null,
    );
  });

  createEffect(() => {
    props.onRegisterEscape?.(() => {
      if (modelEditor()) {
        closeModelEditor(false, true);
        return true;
      }
      if (creating() || editingProvider() !== null) {
        closeForm(false, true);
        return true;
      }
      if (inspected()) {
        backToDirectory(undefined, true);
        return true;
      }
      return false;
    });
  });

  createEffect(() => {
    if (!error()) return;
    requestAnimationFrame(() => {
      errorEl?.scrollIntoView({ block: "nearest", behavior: "smooth" });
    });
  });

  onCleanup(() => {
    fetchVersion++;
    props.onDirtyChange?.(false);
    props.onRegisterEscape?.(null);
  });

  function buildModelRequest(
    target: ModelEditorTarget,
    draft: ModelConfigDraft,
  ): ModelRequestResult {
    const context = validatePositiveInt(draft.contextWindow);
    const maxOutput = validateMaxOutputTokens(draft.maxOutputTokens);
    if (!context.ok || !maxOutput.ok) return { status: "invalid" };
    const request: NonNullable<UpdateConfigRequest["upsert_model"]> = {
      provider: target.provider,
      model_id: draft.modelId.trim(),
    };
    const displayName = draft.displayName.trim();
    const modelOverride = draft.modelOverride.trim();
    const protocol = draft.protocol.trim();

    const advResult = buildModelAdvancedPatch(
      draft.advanced,
      target.original?.advanced,
      target.mode === "create",
    );
    if (!advResult.ok) return { status: "invalid", field: advResult.field };

    if (target.mode === "create") {
      request.display_name = displayName || null;
      request.model_override = modelOverride || null;
      request.protocol = protocol || null;
      request.context_window = context.value;
      request.max_output_tokens = maxOutput.value;
      request.supports_tools = booleanChoice(draft.supportsTools);
      request.supports_reasoning = booleanChoice(draft.supportsReasoning);
      request.supports_input_images = booleanChoice(draft.supportsInputImages);
      request.supports_input_pdf = booleanChoice(draft.supportsInputPdf);
      request.parallel_tool_calls = booleanChoice(draft.parallelToolCalls);
      if (draft.thinkingDisplay) request.thinking_display = draft.thinkingDisplay;
      if (advResult.changed) request.advanced = advResult.patch;
      const reasoning = createReasoningFields(draft);
      request.reasoning_effort = reasoning.reasoning_effort;
      request.reasoning_efforts = reasoning.reasoning_efforts;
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
    if (draft.supportsTools !== autoChoice(original.supports_tools)) {
      request.supports_tools = booleanChoice(draft.supportsTools);
      changed = true;
    }
    if (draft.supportsReasoning !== autoChoice(original.supports_reasoning)) {
      request.supports_reasoning = booleanChoice(draft.supportsReasoning);
      changed = true;
    }
    if (draft.supportsInputImages !== autoChoice(original.supports_input_images)) {
      request.supports_input_images = booleanChoice(draft.supportsInputImages);
      changed = true;
    }
    if (draft.supportsInputPdf !== autoChoice(original.supports_input_pdf)) {
      request.supports_input_pdf = booleanChoice(draft.supportsInputPdf);
      changed = true;
    }
    if (draft.parallelToolCalls !== autoChoice(original.parallel_tool_calls)) {
      request.parallel_tool_calls = booleanChoice(draft.parallelToolCalls);
      changed = true;
    }
    if (draft.thinkingDisplay !== (original.thinking_display ?? "")) {
      request.thinking_display = draft.thinkingDisplay || null;
      changed = true;
    }

    const reasoning = editReasoningFields(original, draft);
    if (reasoning.changed) {
      request.reasoning_effort = reasoning.reasoning_effort;
      request.reasoning_efforts = reasoning.reasoning_efforts;
      changed = true;
    }

    if (advResult.changed) {
      request.advanced = advResult.patch;
      changed = true;
    }

    return changed ? { status: "update", request } : { status: "unchanged" };
  }

  async function submitModel(target: ModelEditorTarget, draft: ModelConfigDraft) {
    if (!props.config || busy()) return;
    if (
      target.mode === "create" &&
      hasConfiguredModel(props.config, target.provider, draft.modelId.trim())
    ) {
      setModelError(
        t("settings.providers.modelExists", { model: draft.modelId.trim() }),
      );
      return;
    }
    const result = buildModelRequest(target, draft);
    if (result.status === "invalid") {
      setModelError(
        result.field
          ? t("settings.providers.invalidAdvancedField", {
              field: modelAdvancedFieldLabel(result.field),
            })
          : t("settings.providers.invalidPositiveInt"),
      );
      return;
    }
    if (result.status === "unchanged") {
      closeModelEditor(true);
      return;
    }
    setBusy(true);
    setModelError(null);
    try {
      const next = await api.updateConfig({ revision: props.config.revision, upsert_model: result.request });
      props.onUpdated(next);
      if (target.mode === "create") {
        setInspected({ provider: target.provider, model: result.request.model_id });
      }
      closeModelEditor(true);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setModelError(formatConfigError(err));
    } finally {
      setBusy(false);
    }
  }

  async function setModelDefault(providerName: string, id: string) {
    if (!props.config || busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        revision: props.config.revision,
        upsert_model: { provider: providerName, model_id: id, set_default: true },
      });
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(formatConfigError(err));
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
    ids.push(...importIds().filter((id) => !ids.includes(id)));
    const current = formDefaultModel().trim();
    if (current && !ids.includes(current)) {
      ids.unshift(current);
    }
    return ids;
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
    setInspected({ provider: target.provider, model: model.id });
    props.onEditTargetConsumed?.();
    queueMicrotask(() => {
      scrollTo(0);
      focusEditorField();
    });
  });

  createEffect(() => {
    if (!props.config || !inspected() || inspection()) return;
    setInspected(null);
    setConfirmDeleteInspect(false);
    queueMicrotask(() => {
      scrollTo(directoryScroll);
      focusDirectoryView(null);
    });
  });

  async function removeModel(providerName: string, id: string) {
    if (!props.config || busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        revision: props.config.revision,
        delete_model: { provider: providerName, model_id: id },
      });
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setBusy(false);
      setConfirmDeleteInspect(false);
    }
  }

  return (
    <div ref={(el) => (sectionEl = el)} class="provider-settings space-y-4">
      <Show when={error()}>
        {(err) => (
          <div
            ref={(el) => (errorEl = el)}
            role="alert"
            class="anim-inline-in rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]"
          >
            {err()}
          </div>
        )}
      </Show>

      <Show when={creating() || editingProvider() !== null}>
        <form
          ref={(el) => (formEl = el)}
          onSubmit={(e) => void submitProvider(e)}
          class="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4 text-xs"
        >
          <fieldset disabled={busy()} class="m-0 min-w-0 space-y-3 border-0 p-0">
            <legend class="mb-3 text-base font-semibold">
              <span class="inline-block">
                {chatgptAccount() ? t("settings.providers.fetchModels") : creating() ? t("settings.providers.add") : t("settings.providers.connection")}
              </span>
            </legend>
            <Show when={!chatgptAccount()}>
            <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
              <div>
                <label for={pFieldId("name")} class="mb-1 block text-[11px] text-[var(--text-muted)]">
                  {t("settings.providers.name")}
                </label>
                <input
                  id={pFieldId("name")}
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
                <label for={pFieldId("protocol")} class="mb-1 block text-[11px] text-[var(--text-muted)]">
                  {t("settings.providers.protocol")}
                </label>
                <SelectMenu
                  id={pFieldId("protocol")}
                  value={formProtocol()}
                  options={protocolOptions()}
                  disabled={busy()}
                  mono={Boolean(formProtocol())}
                  onChange={(value) => setFormProtocol(value)}
                />
              </div>
            </div>

            <div>
              <label for={pFieldId("base-url")} class="mb-1 block text-[11px] text-[var(--text-muted)]">
                {t("settings.providers.baseUrl")}
              </label>
              <input
                id={pFieldId("base-url")}
                type="text"
                required
                value={formBaseUrl()}
                onInput={(e) => setFormBaseUrl(e.currentTarget.value)}
                placeholder="https://api.openai.com/v1"
                class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
              />
            </div>

            <div>
              <label for={pFieldId("default-model")} class="mb-1 block text-[11px] text-[var(--text-muted)]">
                {t("settings.providers.defaultModel")}
              </label>
              <Show
                when={editingProv()}
                fallback={
                  <input
                    id={pFieldId("default-model")}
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
                  <SelectMenu
                    id={pFieldId("default-model")}
                    value={formDefaultModel()}
                    options={defaultModelOptions(prov()).map((id) => ({ value: id, label: id }))}
                    disabled={busy()}
                    mono
                    onChange={(value) => setFormDefaultModel(value)}
                  />
                )}
              </Show>
              <p class="mt-1 text-[10.5px] text-[var(--text-muted)]">
                {t("settings.providers.defaultScopeHint")}
              </p>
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

              <SegmentedControl
                value={credMode()}
                options={credentialModeOptions()}
                disabled={busy()}
                ariaLabel={t("settings.providers.credentialTitle")}
                onChange={(mode) => selectCredMode(mode)}
              />

              <Show when={credMode() === "inline"}>
                <div class="anim-inline-in">
                  <label for={pFieldId("api-key")} class="mb-1 block text-[11px] text-[var(--text-muted)]">
                    {t("settings.providers.apiKey")}
                  </label>
                  <input
                    id={pFieldId("api-key")}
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

              <Show when={credMode() === "env"}>
                <div class="anim-inline-in">
                  <label for={pFieldId("credential-env")} class="mb-1 block text-[11px] text-[var(--text-muted)]">
                    {t("settings.providers.credentialEnv")}
                  </label>
                  <input
                    id={pFieldId("credential-env")}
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

            </Show>
            <div class="overflow-hidden">
            <div ref={animateParentHeight} class="space-y-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/40 p-2.5">
              <div class="flex flex-wrap items-center justify-between gap-2">
                <p class="min-w-0 flex-1 text-[10.5px] text-[var(--text-muted)]">
                  {chatgptAccount() ? t("chatgpt.import_hint") : t("settings.providers.fetchModelsHint")}
                </p>
                <button
                  type="button"
                  disabled={!canFetchModels()}
                  onClick={() => void fetchRemoteModels()}
                  class="press-scale inline-flex min-h-7 shrink-0 items-center gap-1.5 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
                >
                  <Show when={remoteLoading()}>
                    <span class="h-3 w-3 animate-spin motion-reduce:animate-none rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                  </Show>
                  <span>
                    {remoteLoading()
                      ? t("settings.providers.fetchingModels")
                      : remoteModels()
                        ? t("settings.providers.refetchModels")
                        : t("settings.providers.fetchModels")}
                  </span>
                </button>
              </div>

              <Show when={remoteError()}>
                {(message) => (
                  <div
                    role="alert"
                    class="anim-inline-in break-words rounded-md border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11px] text-[var(--danger)]"
                  >
                    {message()}
                  </div>
                )}
              </Show>

              <Show when={remoteModels()}>
                {(models) => (
                  <div class="anim-inline-in space-y-2">
                    <Show
                      when={models().length > 0}
                      fallback={
                        <p class="text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.remoteEmpty")}
                        </p>
                      }
                    >
                      <div class="flex flex-wrap items-center gap-2">
                        <input
                          type="search"
                          value={remoteQuery()}
                          onInput={(e) => setRemoteQuery(e.currentTarget.value)}
                          placeholder={t("settings.providers.remoteSearch")}
                          aria-label={t("settings.providers.remoteSearch")}
                          class="min-w-0 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--text-muted)] focus:outline-none"
                        />
                        <span class="shrink-0 font-mono text-[10.5px] text-[var(--text-muted)]">
                          {t("settings.providers.remoteSelected", { count: importIds().length })}
                        </span>
                        <button
                          type="button"
                          disabled={visibleRemoteModels().every((model) => configuredIds().has(model.id))}
                          onClick={toggleShownImports}
                          class="press-scale shrink-0 rounded-md px-2 py-1 text-[11px] font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-50"
                        >
                          {visibleRemoteModels()
                            .filter((model) => !configuredIds().has(model.id))
                            .every((model) => importIds().includes(model.id))
                            ? t("settings.providers.remoteClearShown")
                            : t("settings.providers.remoteSelectShown")}
                        </button>
                      </div>

                      <div class="max-h-64 overflow-y-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
                        <For
                          each={visibleRemoteModels()}
                          fallback={
                            <p class="px-3 py-4 text-center text-[11px] text-[var(--text-muted)]">
                              {t("settings.providers.remoteNoMatches")}
                            </p>
                          }
                        >
                          {(model) => {
                            const configured = () => configuredIds().has(model.id);
                            const checked = () => configured() || importIds().includes(model.id);
                            const isDefault = () => formDefaultModel().trim() === model.id;
                            return (
                              <div class="group flex items-center gap-2 border-b border-[var(--border-subtle)] px-2.5 py-1.5 last:border-b-0 hover:bg-[var(--bg-surface-hover)]">
                                <label class="flex min-w-0 flex-1 cursor-pointer items-center gap-2">
                                  <input
                                    type="checkbox"
                                    checked={checked()}
                                    disabled={configured()}
                                    onChange={() => toggleImport(model.id)}
                                    class="h-3.5 w-3.5 shrink-0 accent-[var(--text-primary)]"
                                  />
                                  <span class="min-w-0 flex-1">
                                    <span class="block truncate font-mono text-[12px] text-[var(--text-primary)]">
                                      {model.id}
                                    </span>
                                    <Show when={model.display_name && model.display_name !== model.id}>
                                      <span class="block truncate text-[10.5px] text-[var(--text-muted)]">
                                        {model.display_name}
                                      </span>
                                    </Show>
                                  </span>
                                </label>
                                <Show when={configured()}>
                                  <span class="shrink-0 text-[10.5px] text-[var(--text-muted)]">
                                    {t("settings.providers.remoteAdded")}
                                  </span>
                                </Show>
                                <Show
                                  when={isDefault()}
                                  fallback={!chatgptAccount() && (
                                    <button
                                      type="button"
                                      onClick={() => makeDefault(model.id)}
                                      class="shrink-0 rounded px-2 py-1 text-[11px] text-[var(--text-secondary)] transition hover:bg-[var(--bg-canvas)] hover:text-[var(--text-primary)]"
                                    >
                                      {t("settings.providers.remoteMakeDefault")}
                                    </button>
                                  )}
                                >
                                  <span class="shrink-0 rounded bg-[var(--bg-canvas)] px-1.5 py-0.5 text-[10.5px] font-medium text-[var(--text-secondary)]">
                                    {t("settings.providers.remoteDefault")}
                                  </span>
                                </Show>
                              </div>
                            );
                          }}
                        </For>
                      </div>
                    </Show>
                  </div>
                )}
              </Show>
            </div>
            </div>

            <Show when={!chatgptAccount()}>
            <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-canvas)]/35">
              <button
                type="button"
                aria-expanded={providerAdvancedOpen()}
                onClick={() => setProviderAdvancedOpen((v) => !v)}
                class="flex min-h-10 w-full items-center justify-between gap-2 px-3 py-2 text-left text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)]/50 hover:text-[var(--text-primary)]"
              >
                <span>{t("settings.providers.advancedOptions")}</span>
                <svg
                  viewBox="0 0 16 16"
                  fill="currentColor"
                  aria-hidden="true"
                  class={`h-3 w-3 text-[var(--text-muted)] transition-transform duration-200 motion-reduce:transition-none ${
                    providerAdvancedOpen() ? "rotate-90" : ""
                  }`}
                >
                  <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                </svg>
              </button>

              <div
                class="accordion-grid"
                data-open={providerAdvancedOpen() ? "true" : "false"}
                inert={!providerAdvancedOpen() ? true : undefined}
              >
                <div class="accordion-inner">
                  <div class="space-y-3.5 border-t border-[var(--border-subtle)] p-3">
                    <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                      <div>
                        <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.authType")}
                        </label>
                        <SelectMenu
                          value={formAdvanced().authType}
                          options={authTypeOptions()}
                          disabled={busy()}
                          mono={Boolean(formAdvanced().authType)}
                          onChange={(value) => patchProvAdv({ authType: value })}
                        />
                      </div>
                      <Show
                        when={
                          formAdvanced().authType === "header" ||
                          formAdvanced().authType === "query" ||
                          formAdvanced().authName
                        }
                      >
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.authName")}
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().authName}
                            onInput={(e) => patchProvAdv({ authName: e.currentTarget.value })}
                            placeholder="x-api-key"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                      </Show>
                      <div>
                        <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.variant")}
                        </label>
                        <SelectMenu
                          value={formAdvanced().variant}
                          options={variantOptions()}
                          disabled={busy()}
                          mono={Boolean(formAdvanced().variant)}
                          onChange={(value) => patchProvAdv({ variant: value })}
                        />
                      </div>
                      <div>
                        <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.connectTimeout")}
                        </label>
                        <input
                          type="text"
                          inputmode="numeric"
                          value={formAdvanced().connectTimeoutSecs}
                          onInput={(e) => patchProvAdv({ connectTimeoutSecs: e.currentTarget.value })}
                          placeholder="10"
                          class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                        />
                      </div>
                      <div>
                        <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.noProxyLoopback")}
                        </label>
                        <SelectMenu
                          value={formAdvanced().noProxyLoopback}
                          options={boolOptions()}
                          disabled={busy()}
                          onChange={(value) => patchProvAdv({ noProxyLoopback: value as BoolChoice })}
                        />
                      </div>
                    </div>

                    <div class="border-t border-[var(--border-subtle)] pt-3">
                      <div class="mb-2 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                        {t("settings.providers.cacheGroup")}
                      </div>
                      <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-3">
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.cacheEnabled")}
                          </label>
                          <SelectMenu
                            value={formAdvanced().cacheEnabled}
                            options={boolOptions()}
                            disabled={busy()}
                            onChange={(value) => patchProvAdv({ cacheEnabled: value as BoolChoice })}
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.cacheRetention")}
                          </label>
                          <SelectMenu
                            value={formAdvanced().cacheRetention}
                            options={cacheRetentionOptions()}
                            disabled={busy()}
                            mono={Boolean(formAdvanced().cacheRetention)}
                            onChange={(value) => patchProvAdv({ cacheRetention: value })}
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.cacheNamespace")}
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().cacheNamespace}
                            onInput={(e) => patchProvAdv({ cacheNamespace: e.currentTarget.value })}
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                      </div>
                    </div>

                    <div class="border-t border-[var(--border-subtle)] pt-3">
                      <div class="mb-2 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                        {t("settings.providers.retryGroup")}
                      </div>
                      <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryEnabled")}
                          </label>
                          <SelectMenu
                            value={formAdvanced().retryEnabled}
                            options={boolOptions()}
                            disabled={busy()}
                            onChange={(value) => patchProvAdv({ retryEnabled: value as BoolChoice })}
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryMaxAttempts")}
                          </label>
                          <input
                            type="text"
                            inputmode="numeric"
                            value={formAdvanced().retryMaxAttempts}
                            onInput={(e) => patchProvAdv({ retryMaxAttempts: e.currentTarget.value })}
                            placeholder="50"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryMaxRecovery")}
                          </label>
                          <input
                            type="text"
                            inputmode="numeric"
                            value={formAdvanced().retryMaxRecoveryAttempts}
                            onInput={(e) =>
                              patchProvAdv({ retryMaxRecoveryAttempts: e.currentTarget.value })
                            }
                            placeholder="3"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryInitialDelay")}
                          </label>
                          <input
                            type="text"
                            inputmode="numeric"
                            value={formAdvanced().retryInitialDelaySecs}
                            onInput={(e) =>
                              patchProvAdv({ retryInitialDelaySecs: e.currentTarget.value })
                            }
                            placeholder="1"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryExpBackoff")}
                          </label>
                          <SelectMenu
                            value={formAdvanced().retryExponentialBackoff}
                            options={boolOptions()}
                            disabled={busy()}
                            onChange={(value) =>
                              patchProvAdv({ retryExponentialBackoff: value as BoolChoice })
                            }
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryBackoffMultiplier")}
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().retryBackoffMultiplier}
                            onInput={(e) =>
                              patchProvAdv({ retryBackoffMultiplier: e.currentTarget.value })
                            }
                            placeholder="2.0"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            {t("settings.providers.retryJitter")}
                          </label>
                          <input
                            type="text"
                            inputmode="numeric"
                            value={formAdvanced().retryJitterSecs}
                            onInput={(e) => patchProvAdv({ retryJitterSecs: e.currentTarget.value })}
                            placeholder="1"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                      </div>
                    </div>

                    <div class="border-t border-[var(--border-subtle)] pt-3">
                      <div class="mb-2 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                        {t("settings.providers.endpointsGroup")}
                      </div>
                      <div class="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            responses path
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().endpointResponsesPath}
                            onInput={(e) =>
                              patchProvAdv({ endpointResponsesPath: e.currentTarget.value })
                            }
                            placeholder="/responses"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            completions path
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().endpointCompletionsPath}
                            onInput={(e) =>
                              patchProvAdv({ endpointCompletionsPath: e.currentTarget.value })
                            }
                            placeholder="/chat/completions"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            anthropic path
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().endpointAnthropicPath}
                            onInput={(e) =>
                              patchProvAdv({ endpointAnthropicPath: e.currentTarget.value })
                            }
                            placeholder="/messages"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            google path
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().endpointGooglePath}
                            onInput={(e) =>
                              patchProvAdv({ endpointGooglePath: e.currentTarget.value })
                            }
                            placeholder="/models/{model}:streamGenerateContent"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                        <div>
                          <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                            jev path
                          </label>
                          <input
                            type="text"
                            value={formAdvanced().endpointJevPath}
                            onInput={(e) =>
                              patchProvAdv({ endpointJevPath: e.currentTarget.value })
                            }
                            placeholder="/v1/systemone"
                            class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                          />
                        </div>
                      </div>
                    </div>

                    <div class="grid grid-cols-1 gap-2.5 border-t border-[var(--border-subtle)] pt-3 sm:grid-cols-2">
                      <div>
                        <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.extraHeaders")}
                        </label>
                        <textarea
                          rows={3}
                          value={formAdvanced().headers}
                          onInput={(e) => patchProvAdv({ headers: e.currentTarget.value })}
                          placeholder="X-Custom: value"
                          class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[11.5px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                        />
                      </div>
                      <div>
                        <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                          {t("settings.providers.extraQuery")}
                        </label>
                        <textarea
                          rows={3}
                          value={formAdvanced().query}
                          onInput={(e) => patchProvAdv({ query: e.currentTarget.value })}
                          placeholder="api-version: 2025-01-01"
                          class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[11.5px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
                        />
                      </div>
                    </div>
                  </div>
                </div>
              </div>
            </div>
            </Show>

            <div class="flex justify-end gap-2 pt-1">
              <button
                type="button"
                onClick={(e) => closeForm(false, e.detail === 0)}
                class="press-scale rounded-lg px-3 py-1.5 text-[11.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                {t("sidebar.cancel")}
              </button>
              <button
                type="submit"
                disabled={busy() || importPending()}
                class="press-scale inline-flex items-center gap-1.5 rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-1.5 text-[11.5px] font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-40"
              >
                <Show when={busy()}>
                  <span class="h-3 w-3 animate-spin motion-reduce:animate-none rounded-full border-[1.5px] border-current border-t-transparent" />
                </Show>
                <span>{chatgptAccount() ? t("chatgpt.import_selected", { count: importIds().length }) : t("settings.providers.save")}</span>
              </button>
            </div>
          </fieldset>
        </form>
      </Show>

      <div ref={(el) => (directoryEl = el)} hidden={Boolean(inspection() || modelEditor() || creating() || editingProvider())}>
        <Show
          when={props.config}
          fallback={
            <Show when={props.loading}>
              <div class="py-8 text-center text-xs text-[var(--text-muted)]">
                {t("messages.loading")}
              </div>
            </Show>
          }
        >
          {(config) => (
            <ProviderModelDirectory
              onChatGptConnect={async (account, model) => {
                const next = await api.updateConfig({
                  revision: config().revision,
                  add_chatgpt: { account, model },
                });
                props.onUpdated(next);
                showNotice(t("settings.providers.saved"));
                return next;
              }}
              config={config()}
              busy={busy()}
              onInspect={(provider, model, event) => inspectModel(provider, model.id, event)}
              onCreateModel={(provider, event) =>
                motion.move(
                  createModelLabel(),
                  () => openModelEditor(provider, null),
                  editorLabel,
                  event.detail === 0,
                )
              }
              onCreateProvider={(event) =>
                motion.move(createProviderLabel(), openCreate, formLabel, event.detail === 0)
              }
              onEditProvider={(p, event) => motion.move(connectionLabel(), () => openEdit(p), formLabel, event.detail === 0)}
              onActivate={(name) => void setActiveProvider(name)}
              onDelete={deleteProvider}
            />
          )}
        </Show>
      </div>

      <Show keyed when={modelEditor()}>
        {(target) => (
          <div ref={(el) => (editorEl = el)}>
            <ModelConfigEditor
              mode={target.mode}
              initial={target.initial}
              providerProtocol={
                props.config?.providers.find((prov) => prov.name === target.provider)?.protocol ??
                null
              }
              busy={busy()}
              error={modelError()}
              onSubmit={(draft) => void submitModel(target, draft)}
              onCancel={() => closeModelEditor()}
            />
          </div>
        )}
      </Show>

      <Show when={modelEditor() ? null : inspection()}>
        {(current) => {
          const isDefault = () => current().model.id === current().provider.default_model;
          const canDelete = () => current().provider.models.length > 1 && !isDefault();
          return (
            <div class="@container space-y-4">
              <div class="flex flex-col gap-3 @min-[30rem]:flex-row @min-[30rem]:items-start @min-[30rem]:justify-between">
                <div class="min-w-0 space-y-1">
                  <button
                    ref={(el) => (detailsBackEl = el)}
                    type="button"
                    onClick={backToDirectory}
                    class="press-scale -ms-1.5 rounded-md px-1.5 py-0.5 text-xs text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] focus:outline-none focus-visible:ring-1 focus-visible:ring-[var(--border-strong)]"
                  >
                    ← {t("settings.providers.backToModels")}
                  </button>
                  <div class="flex flex-wrap items-baseline gap-x-2 gap-y-1">
                    <h3 ref={el => (detailTitle = el)} class="w-fit min-w-0 max-w-full break-words text-base font-semibold leading-tight [overflow-wrap:anywhere]">
                      {current().model.label || current().model.id}
                    </h3>
                    <Show when={isDefault()}>
                      <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                        {t("settings.providers.providerDefault")}
                      </span>
                    </Show>
                  </div>
                  <p class="break-all font-mono text-[11px] text-[var(--text-muted)]">
                    {current().provider.name}/{current().model.id}
                  </p>
                </div>
                <div class="flex w-full flex-wrap items-center gap-1.5 @min-[30rem]:w-auto @min-[30rem]:shrink-0 @min-[30rem]:justify-end">
                  <Show when={!isDefault()}>
                    <button
                      type="button"
                      disabled={busy()}
                      onClick={() =>
                        void setModelDefault(current().provider.name, current().model.id)
                      }
                      class="press-scale min-h-9 whitespace-nowrap rounded-md border border-[var(--border-subtle)] px-2.5 text-xs font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:opacity-50"
                    >
                      {t("settings.providers.setProviderDefault")}
                    </button>
                  </Show>
                  <button
                    ref={(el) => (detailsEditEl = el)}
                    type="button"
                    disabled={busy()}
                    onClick={event => {
                      const { provider, model } = current();
                      motion.move(editLabel(), () => openModelEditor(provider.name, model), editorLabel, event.detail === 0);
                    }}
                    class="press-scale min-h-9 whitespace-nowrap rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 text-xs font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
                  >
                    <span class="inline-block">{t("settings.providers.editOverrides")}</span>
                  </button>
                </div>
              </div>

              <ModelConfigDetails provider={current().provider} model={current().model} />

              <div class="mt-2 flex min-h-11 flex-wrap items-center justify-end gap-2 border-t border-[var(--border-subtle)] pt-4">
                <Show
                  when={confirmDeleteInspect()}
                  fallback={
                    <button
                      ref={(el) => (detailsDeleteEl = el)}
                      type="button"
                      disabled={busy() || !canDelete()}
                      onClick={() => setConfirmDeleteInspect(true)}
                      class="press-scale inline-flex min-h-9 items-center gap-1.5 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-1.5 text-xs font-medium text-[var(--danger)] transition hover:border-[var(--danger)] hover:bg-[var(--danger)] hover:text-[var(--bg-canvas)] disabled:cursor-not-allowed disabled:opacity-40"
                    >
                      <svg
                        viewBox="0 0 16 16"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="1.5"
                        aria-hidden="true"
                        class="h-3.5 w-3.5 shrink-0"
                      >
                        <path stroke-linecap="round" stroke-linejoin="round" d="M2.75 4.25h10.5M6.25 4.25V3a.75.75 0 0 1 .75-.75h2a.75.75 0 0 1 .75.75v1.25m1.5 0-.45 7.55a1.5 1.5 0 0 1-1.5 1.45H6.7a1.5 1.5 0 0 1-1.5-1.45l-.45-7.55" />
                      </svg>
                      <span>{t("settings.providers.delete")}</span>
                    </button>
                  }
                >
                  <div class="anim-inline-in flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      disabled={busy()}
                      onClick={() =>
                        void removeModel(current().provider.name, current().model.id)
                      }
                      class="press-scale inline-flex min-h-9 items-center rounded-lg border border-[var(--danger)] bg-[var(--danger)] px-3.5 py-1.5 text-xs font-medium text-[var(--bg-canvas)] transition hover:opacity-90 disabled:opacity-50"
                    >
                      {t("sidebar.deleteConfirm")}
                    </button>
                    <button
                      ref={(el) => {
                        focusLater(() => el);
                      }}
                      type="button"
                      disabled={busy()}
                      onClick={() => {
                        setConfirmDeleteInspect(false);
                        focusLater(() => detailsDeleteEl);
                      }}
                      class="press-scale inline-flex min-h-9 items-center rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3.5 py-1.5 text-xs font-medium text-[var(--text-primary)] transition hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
                    >
                      {t("sidebar.cancel")}
                    </button>
                  </div>
                </Show>
              </div>
            </div>
          );
        }}
      </Show>
    </div>
  );
}
