import { For, Show, createSignal } from "solid-js";
import * as api from "../api";
import { t } from "../i18n";
import { showNotice } from "../store";
import type { ConfigEntryView, ConfigSnapshotResponse, ProviderConfigView } from "../types";

const PROTOCOLS = ["responses", "completions", "anthropic", "google"] as const;

interface ProvidersConfigSectionProps {
  config: ConfigSnapshotResponse | null;
  loading: boolean;
  onUpdated: (next: ConfigSnapshotResponse) => void;
}

export function ProvidersConfigSection(props: ProvidersConfigSectionProps) {
  const [editingProvider, setEditingProvider] = createSignal<string | null>(null);
  const [creating, setCreating] = createSignal(false);
  const [addingModelFor, setAddingModelFor] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [confirmDeleteProvider, setConfirmDeleteProvider] = createSignal<string | null>(null);
  const [confirmDeleteModel, setConfirmDeleteModel] = createSignal<string | null>(null);

  const [formName, setFormName] = createSignal("");
  const [formProtocol, setFormProtocol] = createSignal("responses");
  const [formBaseUrl, setFormBaseUrl] = createSignal("");
  const [formDefaultModel, setFormDefaultModel] = createSignal("");
  const [formApiKey, setFormApiKey] = createSignal("");

  const [modelId, setModelId] = createSignal("");
  const [modelDisplayName, setModelDisplayName] = createSignal("");
  const [modelCtx, setModelCtx] = createSignal("");

  function openCreate() {
    setEditingProvider(null);
    setCreating(true);
    setFormName("");
    setFormProtocol("responses");
    setFormBaseUrl("https://api.openai.com/v1");
    setFormDefaultModel("");
    setFormApiKey("");
    setError(null);
  }

  function openEdit(prov: ProviderConfigView) {
    setCreating(false);
    setEditingProvider(prov.name);
    setFormName(prov.name);
    setFormProtocol(prov.protocol);
    setFormBaseUrl(prov.base_url);
    setFormDefaultModel(prov.default_model);
    setFormApiKey("");
    setError(null);
  }

  function closeForm() {
    setCreating(false);
    setEditingProvider(null);
    setError(null);
  }

  async function submitProvider(e: Event) {
    e.preventDefault();
    if (busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        upsert_provider: {
          name: formName().trim(),
          protocol: formProtocol(),
          base_url: formBaseUrl().trim(),
          default_model: formDefaultModel().trim(),
          api_key: formApiKey().trim() || undefined,
        },
      });
      props.onUpdated(next);
      closeForm();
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
      props.onUpdated(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
      setConfirmDeleteProvider(null);
    }
  }

  async function submitAddModel(providerName: string, e: Event) {
    e.preventDefault();
    if (busy() || !modelId().trim()) return;
    setBusy(true);
    setError(null);
    try {
      const ctxNum = Number.parseInt(modelCtx().trim(), 10);
      const next = await api.updateConfig({
        upsert_model: {
          provider: providerName,
          model_id: modelId().trim(),
          display_name: modelDisplayName().trim() || undefined,
          context_window: Number.isFinite(ctxNum) && ctxNum > 0 ? ctxNum : undefined,
        },
      });
      props.onUpdated(next);
      setAddingModelFor(null);
      setModelId("");
      setModelDisplayName("");
      setModelCtx("");
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      setError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setBusy(false);
    }
  }

  async function removeModel(providerName: string, id: string) {
    if (busy()) return;
    setBusy(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        delete_model: { provider: providerName, model_id: id },
      });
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
        <button
          type="button"
          onClick={openCreate}
          class="press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
        >
          + {t("settings.providers.add")}
        </button>
      </div>

      <Show when={error()}>
        {(err) => (
          <div class="rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
            {err()}
          </div>
        )}
      </Show>

      <Show when={creating() || editingProvider() !== null}>
        <form
          onSubmit={(e) => void submitProvider(e)}
          class="space-y-3 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-4 text-xs"
        >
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
              <input
                type="text"
                required
                value={formDefaultModel()}
                onInput={(e) => setFormDefaultModel(e.currentTarget.value)}
                placeholder="gpt-5"
                class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
              />
            </div>
            <div>
              <label class="mb-1 block text-[11px] text-[var(--text-muted)]">
                {t("settings.providers.apiKey")}
              </label>
              <input
                type="password"
                value={formApiKey()}
                onInput={(e) => setFormApiKey(e.currentTarget.value)}
                placeholder={
                  editingProvider()
                    ? t("settings.providers.apiKeyKeep")
                    : "sk-..."
                }
                class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--text-muted)] focus:outline-none"
              />
            </div>
          </div>

          <div class="flex justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={closeForm}
              class="rounded-lg px-3 py-1.5 text-[11.5px] text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              {t("sidebar.cancel")}
            </button>
            <button
              type="submit"
              disabled={busy()}
              class="press-scale rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-1.5 text-[11.5px] font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-40"
            >
              {t("settings.providers.save")}
            </button>
          </div>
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
          <For each={props.config?.providers ?? []}>
            {(prov) => {
              const isActive = () => props.config?.active_provider === prov.name;
              const isAddingModel = () => addingModelFor() === prov.name;
              return (
                <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
                  <div class="flex flex-wrap items-start justify-between gap-3 px-4 py-3">
                    <div class="min-w-0">
                      <div class="flex flex-wrap items-center gap-2">
                        <span class="font-mono text-[13px] font-semibold text-[var(--text-primary)]">
                          {prov.name}
                        </span>
                        <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                          {prov.protocol}
                        </span>
                        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
                          {prov.has_credential
                            ? t("settings.providers.keySet")
                            : t("settings.providers.keyMissing")}
                        </span>
                        <Show when={isActive()}>
                          <span class="rounded border border-[var(--border-strong)] bg-[var(--bg-surface-hover)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-primary)]">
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
                          class="rounded-md border border-[var(--border-subtle)] px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                        >
                          {t("settings.providers.setActive")}
                        </button>
                      </Show>
                      <button
                        type="button"
                        onClick={() => openEdit(prov)}
                        class="rounded-md border border-[var(--border-subtle)] px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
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
                              class="rounded-md px-2 py-1 text-[11px] text-[var(--text-muted)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                            >
                              {t("settings.providers.delete")}
                            </button>
                          }
                        >
                          <button
                            type="button"
                            disabled={busy()}
                            onClick={() => void deleteProvider(prov.name)}
                            class="rounded-md bg-[var(--danger-soft)] px-2 py-1 text-[11px] font-medium text-[var(--danger)]"
                          >
                            {t("sidebar.deleteConfirm")}
                          </button>
                          <button
                            type="button"
                            disabled={busy()}
                            onClick={() => setConfirmDeleteProvider(null)}
                            class="rounded-md px-2 py-1 text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                          >
                            {t("sidebar.cancel")}
                          </button>
                        </Show>
                      </Show>
                    </div>
                  </div>

                  <div class="border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)]/45 px-4 py-2.5">
                    <div class="mb-2 flex items-center justify-between">
                      <span class="font-mono text-[10.5px] uppercase tracking-wider text-[var(--text-muted)]">
                        models ({prov.models.length})
                      </span>
                      <button
                        type="button"
                        onClick={() => {
                          setAddingModelFor(isAddingModel() ? null : prov.name);
                          setModelId("");
                          setModelDisplayName("");
                          setModelCtx("");
                          setError(null);
                        }}
                        class="text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      >
                        + {t("settings.providers.addModel")}
                      </button>
                    </div>

                    <Show when={isAddingModel()}>
                      <form
                        onSubmit={(e) => void submitAddModel(prov.name, e)}
                        class="mb-2.5 grid grid-cols-1 gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5 sm:grid-cols-5"
                      >
                        <input
                          type="text"
                          required
                          value={modelId()}
                          onInput={(e) => setModelId(e.currentTarget.value)}
                          placeholder={t("settings.providers.modelId")}
                          class="rounded border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2 py-1 font-mono text-[11.5px] text-[var(--text-primary)] focus:outline-none"
                        />
                        <input
                          type="text"
                          value={modelDisplayName()}
                          onInput={(e) => setModelDisplayName(e.currentTarget.value)}
                          placeholder={t("settings.providers.displayName")}
                          class="rounded border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2 py-1 text-[11.5px] text-[var(--text-primary)] focus:outline-none"
                        />
                        <input
                          type="number"
                          value={modelCtx()}
                          onInput={(e) => setModelCtx(e.currentTarget.value)}
                          placeholder={t("settings.providers.contextWindow")}
                          class="rounded border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2 py-1 font-mono text-[11.5px] text-[var(--text-primary)] focus:outline-none"
                        />
                        <button
                          type="submit"
                          disabled={busy()}
                          class="rounded bg-[var(--btn-primary-bg)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-40"
                        >
                          {t("settings.providers.save")}
                        </button>
                        <button
                          type="button"
                          disabled={busy()}
                          onClick={() => {
                            setAddingModelFor(null);
                            setError(null);
                            setModelId("");
                            setModelDisplayName("");
                            setModelCtx("");
                          }}
                          class="rounded border border-[var(--border-subtle)] px-2.5 py-1 text-[11.5px] text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
                        >
                          {t("sidebar.cancel")}
                        </button>
                      </form>
                    </Show>

                    <div class="space-y-1">
                      <For each={prov.models}>
                        {(model) => (
                          <div class="flex items-center justify-between gap-2 rounded-md px-2 py-1 hover:bg-[var(--bg-surface-hover)]/60">
                            <div class="flex min-w-0 items-center gap-2">
                              <span class="truncate font-mono text-[11.5px] text-[var(--text-primary)]">
                                {model.id}
                              </span>
                              <Show when={model.label !== model.id}>
                                <span class="truncate text-[11px] text-[var(--text-muted)]">
                                  {model.label}
                                </span>
                              </Show>
                              <Show when={prov.default_model === model.id}>
                                <span class="font-mono text-[10px] text-[var(--text-muted)]">
                                  default
                                </span>
                              </Show>
                            </div>
                            <Show when={prov.models.length > 1 && prov.default_model !== model.id}>
                              <Show
                                when={confirmDeleteModel() === `${prov.name}\0${model.id}`}
                                fallback={
                                  <button
                                    type="button"
                                    disabled={busy()}
                                    onClick={() =>
                                      setConfirmDeleteModel(`${prov.name}\0${model.id}`)
                                    }
                                    class="text-[11px] text-[var(--text-muted)] hover:text-[var(--danger)]"
                                  >
                                    ×
                                  </button>
                                }
                              >
                                <div class="flex items-center gap-1">
                                  <button
                                    type="button"
                                    disabled={busy()}
                                    onClick={() => void removeModel(prov.name, model.id)}
                                    class="rounded px-1 py-0.5 text-[10.5px] font-medium text-[var(--danger)]"
                                  >
                                    {t("sidebar.deleteConfirm")}
                                  </button>
                                  <button
                                    type="button"
                                    disabled={busy()}
                                    onClick={() => setConfirmDeleteModel(null)}
                                    class="rounded px-1 py-0.5 text-[10.5px] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                                  >
                                    {t("sidebar.cancel")}
                                  </button>
                                </div>
                              </Show>
                            </Show>
                          </div>
                        )}
                      </For>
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
        onClick={() => setOpen((v) => !v)}
        class="flex w-full items-center justify-between gap-2 px-4 py-2.5 text-left hover:bg-[var(--bg-surface-hover)]/50"
      >
        <span class="text-[11.5px] font-semibold text-[var(--text-primary)]">
          {t("settings.advanced.title")}
        </span>
        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
          {props.entries.length}
        </span>
      </button>

      <Show when={open()}>
        <div class="border-t border-[var(--border-subtle)]">
          <Show when={error()}>
            {(err) => (
              <div class="border-b border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-2 text-[11.5px] text-[var(--danger)]">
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
                              setDraftValue(entry.sensitive ? "" : entry.display);
                              setError(null);
                            }}
                            class="max-w-[50%] truncate rounded px-1.5 py-0.5 font-mono text-[11px] text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)] disabled:cursor-default disabled:opacity-60"
                          >
                            {entry.display}
                          </button>
                        }
                      >
                        <div class="flex items-center gap-1.5">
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
                            class="rounded bg-[var(--btn-primary-bg)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--btn-primary-fg)]"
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
      </Show>
    </section>
  );
}
