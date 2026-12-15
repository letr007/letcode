import { For, Show, createEffect, createSignal, onCleanup } from "solid-js";
import { Portal } from "solid-js/web";
import * as api from "../api";
import { t } from "../i18n";
import type { ConnectRemoteWorkspaceRequest, RemoteServerProbe } from "../types";
import { useCommandGrow } from "./useCommandGrow";
import { useModalExit } from "./useModalExit";

export interface RemoteWorkspaceModalProps {
  open: boolean;
  error?: string | null;
  onClose: () => void;
  onConnect: (req: ConnectRemoteWorkspaceRequest) => Promise<boolean>;
}

const CUSTOM_PATH_KEY = "__custom__";

export function RemoteWorkspaceModal(props: RemoteWorkspaceModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  let urlInputRef: HTMLInputElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);

  const [url, setUrl] = createSignal("");
  const [token, setToken] = createSignal("");
  const [showToken, setShowToken] = createSignal(false);
  const [name, setName] = createSignal("");
  const [customPath, setCustomPath] = createSignal("");
  const [selectedWs, setSelectedWs] = createSignal<string>("");
  const [probe, setProbe] = createSignal<RemoteServerProbe | null>(null);
  const [probing, setProbing] = createSignal(false);
  const [submitting, setSubmitting] = createSignal(false);
  const [localError, setLocalError] = createSignal<string | null>(null);

  createEffect(() => {
    if (!props.open) return;
    setLocalError(null);
    setProbing(false);
    setSubmitting(false);
    queueMicrotask(() => urlInputRef?.focus());
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        props.onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown, true);
    onCleanup(() => window.removeEventListener("keydown", onKeyDown, true));
  });

  function resetProbeIfConnectionChanged() {
    setProbe(null);
    setSelectedWs("");
  }

  async function handleProbe() {
    const targetUrl = url().trim();
    const targetToken = token().trim();
    if (!targetUrl || !targetToken || probing() || submitting()) return;
    setProbing(true);
    setLocalError(null);
    try {
      const result = await api.probeRemoteServer(targetUrl, targetToken);
      setProbe(result);
      const preferred =
        result.default_workspace_id ?? result.workspaces[0]?.id ?? CUSTOM_PATH_KEY;
      setSelectedWs(preferred);
    } catch (err) {
      setProbe(null);
      setLocalError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setProbing(false);
    }
  }

  async function handleSubmit(event: SubmitEvent) {
    event.preventDefault();
    const targetUrl = url().trim();
    const targetToken = token().trim();
    if (!targetUrl || !targetToken || submitting() || probing()) return;

    const payload: ConnectRemoteWorkspaceRequest = {
      url: targetUrl,
      token: targetToken,
    };
    const displayName = name().trim();
    if (displayName) payload.name = displayName;

    const probed = probe();
    const chosen = selectedWs();
    if (probed) {
      if (chosen === CUSTOM_PATH_KEY) {
        const path = customPath().trim();
        if (!path) return;
        payload.path = path;
      } else if (chosen) {
        payload.workspace_id = chosen;
      }
    } else if (customPath().trim()) {
      payload.path = customPath().trim();
    }

    setSubmitting(true);
    setLocalError(null);
    try {
      const ok = await props.onConnect(payload);
      if (ok) {
        setUrl("");
        setToken("");
        setName("");
        setCustomPath("");
        setProbe(null);
        setSelectedWs("");
        props.onClose();
      }
    } finally {
      setSubmitting(false);
    }
  }

  const displayError = () => localError() || props.error || null;
  const canProbe = () => url().trim().length > 0 && token().trim().length > 0 && !probing() && !submitting();
  const canSubmit = () => {
    if (!url().trim() || !token().trim() || submitting() || probing()) return false;
    if (probe() && selectedWs() === CUSTOM_PATH_KEY && !customPath().trim()) return false;
    return true;
  };

  return (
    <Show when={mounted()}>
      <Portal>
        <div
          class={`fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4 ${
            closing() ? "anim-backdrop-out" : "anim-backdrop"
          }`}
          onClick={props.onClose}
        >
          <div
            ref={modalRef}
            role="dialog"
            aria-modal="true"
            aria-label={t("workspace.remote.title")}
            onClick={(event) => event.stopPropagation()}
            class={`flex max-h-[85vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] shadow-[var(--shadow-modal)] ${
              closing() ? "anim-modal-out" : "anim-modal"
            }`}
          >
            <div class="flex items-start justify-between gap-3 border-b border-[var(--border-subtle)] px-5 py-4">
              <div>
                <h2 class="text-sm font-semibold text-[var(--text-primary)]">
                  {t("workspace.remote.title")}
                </h2>
                <p class="mt-0.5 text-xs text-[var(--text-muted)]">
                  {t("workspace.remote.description")}
                </p>
              </div>
              <button
                type="button"
                onClick={props.onClose}
                aria-label={t("workspace.cancel")}
                class="rounded-lg p-1 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <svg viewBox="0 0 16 16" fill="currentColor" class="h-4 w-4">
                  <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                </svg>
              </button>
            </div>

            <form onSubmit={(event) => void handleSubmit(event)} class="flex min-h-0 flex-1 flex-col">
              <div class="space-y-3.5 overflow-y-auto px-5 py-4 text-xs">
                <label class="block">
                  <span class="mb-1 block font-medium text-[var(--text-secondary)]">
                    {t("workspace.remote.urlLabel")}
                  </span>
                  <input
                    ref={urlInputRef}
                    type="url"
                    required
                    value={url()}
                    onInput={(event) => {
                      setUrl(event.currentTarget.value);
                      resetProbeIfConnectionChanged();
                    }}
                    placeholder={t("workspace.remote.urlPlaceholder")}
                    class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-2 font-mono text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none"
                  />
                </label>

                <label class="block">
                  <span class="mb-1 block font-medium text-[var(--text-secondary)]">
                    {t("workspace.remote.tokenLabel")}
                  </span>
                  <div class="flex items-center gap-1.5">
                    <input
                      type={showToken() ? "text" : "password"}
                      required
                      value={token()}
                      onInput={(event) => {
                        setToken(event.currentTarget.value);
                        resetProbeIfConnectionChanged();
                      }}
                      placeholder={t("workspace.remote.tokenPlaceholder")}
                      class="min-w-0 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-2 font-mono text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none"
                    />
                    <button
                      type="button"
                      onClick={() => setShowToken((v) => !v)}
                      class="shrink-0 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-2 text-[11px] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                    >
                      {showToken()
                        ? t("workspace.remote.hideToken")
                        : t("workspace.remote.showToken")}
                    </button>
                  </div>
                </label>

                <div class="flex items-center justify-between gap-2">
                  <button
                    type="button"
                    disabled={!canProbe()}
                    onClick={() => void handleProbe()}
                    class="press-scale inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 py-1.5 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--accent)] hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    <Show when={probing()}>
                      <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                    </Show>
                    <span>
                      {probing() ? t("workspace.remote.probing") : t("workspace.remote.probe")}
                    </span>
                  </button>
                  <Show when={probe()}>
                    {(info) => (
                      <span class="font-mono text-[11px] text-[var(--ok)]">
                        {t("workspace.remote.serverVersion", { version: info().version })}
                      </span>
                    )}
                  </Show>
                </div>

                <Show when={probe()}>
                  {(info) => (
                    <div class="space-y-1.5">
                      <div class="font-medium text-[var(--text-secondary)]">
                        {t("workspace.remote.selectWorkspace")}
                      </div>
                      <div class="max-h-40 space-y-1 overflow-y-auto rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-1.5">
                        <For each={info().workspaces}>
                          {(ws) => {
                            const active = () => selectedWs() === ws.id;
                            return (
                              <button
                                type="button"
                                onClick={() => setSelectedWs(ws.id)}
                                class={`flex w-full items-start gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${
                                  active()
                                    ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                                    : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)]/60"
                                }`}
                              >
                                <span
                                  class={`mt-1.5 h-1.5 w-1.5 shrink-0 rounded-full ${
                                    ws.status === "running"
                                      ? "bg-[var(--ok)]"
                                      : "bg-[var(--text-muted)]"
                                  }`}
                                />
                                <span class="min-w-0 flex-1">
                                  <span class="block truncate font-medium">{ws.name}</span>
                                  <span class="block truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                                    {ws.path}
                                  </span>
                                </span>
                              </button>
                            );
                          }}
                        </For>
                        <Show when={info().default_workspace_id !== null}>
                          <button
                            type="button"
                            onClick={() => setSelectedWs(CUSTOM_PATH_KEY)}
                            class={`flex w-full items-center gap-2 rounded-lg px-2.5 py-1.5 text-left transition ${
                              selectedWs() === CUSTOM_PATH_KEY
                                ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                                : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)]/60"
                            }`}
                          >
                            <span class="text-[11.5px] font-medium">
                              + {t("workspace.remote.customPathOption")}
                            </span>
                          </button>
                        </Show>
                      </div>
                    </div>
                  )}
                </Show>

                <Show when={!probe() || selectedWs() === CUSTOM_PATH_KEY}>
                  <label class="block">
                    <span class="mb-1 block font-medium text-[var(--text-secondary)]">
                      {t("workspace.remote.pathLabel")}
                    </span>
                    <input
                      type="text"
                      value={customPath()}
                      onInput={(event) => setCustomPath(event.currentTarget.value)}
                      placeholder={t("workspace.remote.pathPlaceholder")}
                      class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-2 font-mono text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none"
                    />
                  </label>
                </Show>

                <label class="block">
                  <span class="mb-1 block font-medium text-[var(--text-secondary)]">
                    {t("workspace.remote.nameLabel")}
                  </span>
                  <input
                    type="text"
                    value={name()}
                    onInput={(event) => setName(event.currentTarget.value)}
                    placeholder={t("workspace.remote.namePlaceholder")}
                    class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-2 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none"
                  />
                </label>

                <Show when={displayError()}>
                  {(message) => (
                    <div class="rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-[11.5px] text-[var(--danger)]">
                      {message()}
                    </div>
                  )}
                </Show>
              </div>

              <div class="flex items-center justify-end gap-2 border-t border-[var(--border-subtle)] px-5 py-3">
                <button
                  type="button"
                  onClick={props.onClose}
                  class="rounded-lg px-3 py-1.5 text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  {t("workspace.cancel")}
                </button>
                <button
                  type="submit"
                  disabled={!canSubmit()}
                  class="press-scale inline-flex items-center gap-1.5 rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-1.5 text-xs font-medium text-[var(--btn-primary-fg)] transition hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-45"
                >
                  <Show when={submitting()}>
                    <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-current/35 border-t-current" />
                  </Show>
                  <span>
                    {submitting()
                      ? t("workspace.remote.connecting")
                      : t("workspace.remote.connect")}
                  </span>
                </button>
              </div>
            </form>
          </div>
        </div>
      </Portal>
    </Show>
  );
}
