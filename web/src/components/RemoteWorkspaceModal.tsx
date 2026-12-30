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
  }

  async function handleProbe() {
    const targetUrl = url().trim();
    const targetToken = token().trim();
    if (!targetUrl || !targetToken || probing() || submitting()) return;
    setProbing(true);
    setLocalError(null);
    try {
      const result = await api.probeRemoteServer(targetUrl, targetToken);
      if (targetUrl === url().trim() && targetToken === token().trim()) setProbe(result);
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

    if (probe()?.default_workspace_id !== null && customPath().trim()) payload.path = customPath().trim();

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
        props.onClose();
      }
    } finally {
      setSubmitting(false);
    }
  }

  const displayError = () => localError() || props.error || null;
  const canProbe = () => url().trim().length > 0 && token().trim().length > 0 && !probing() && !submitting();
  const canSubmit = canProbe;

  return (
    <Show when={mounted()}>
      <Portal>
        <div
          data-sessions-overlay
          class={`fixed inset-0 z-50 flex items-center justify-center bg-black/50 p-4 ${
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
            class={`flex max-h-[85dvh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-ui shadow-[var(--shadow-elevated)] ${
              closing() ? "anim-modal-out" : "anim-modal"
            }`}
          >
            <div class="flex items-start justify-between gap-3 px-4 pt-4 sm:px-6 sm:pt-6">
              <div>
                <h2 class="text-base font-semibold text-[var(--text-primary)]">
                  {t("workspace.remote.title")}
                </h2>
                <p class="mt-1 text-ui text-[var(--text-secondary)]">
                  {t("workspace.remote.description")}
                </p>
              </div>
              <button
                type="button"
                onClick={props.onClose}
                aria-label={t("workspace.cancel")}
                class="press-scale flex size-[var(--control-height)] shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="size-5" aria-hidden="true">
                  <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
                </svg>
              </button>
            </div>

            <form onSubmit={(event) => void handleSubmit(event)} class="flex min-h-0 flex-1 flex-col">
              <div class="space-y-4 overflow-y-auto overscroll-contain px-4 py-4 sm:px-6">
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
                    class="w-full h-[var(--control-height)] rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 font-mono text-base text-[var(--text-primary)] placeholder:text-ui placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-2 focus:-outline-offset-2 focus:outline-[var(--accent-border)] lg:text-ui"
                  />
                </label>

                <div>
                  <label for="remote-workspace-token" class="mb-1 block font-medium text-[var(--text-secondary)]">
                    {t("workspace.remote.tokenLabel")}
                  </label>
                  <div class="flex items-center gap-2">
                    <input
                      id="remote-workspace-token"
                      type={showToken() ? "text" : "password"}
                      required
                      value={token()}
                      onInput={(event) => {
                        setToken(event.currentTarget.value);
                        resetProbeIfConnectionChanged();
                      }}
                      placeholder={t("workspace.remote.tokenPlaceholder")}
                      class="min-w-0 flex-1 h-[var(--control-height)] rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 font-mono text-base text-[var(--text-primary)] placeholder:text-ui placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-2 focus:-outline-offset-2 focus:outline-[var(--accent-border)] lg:text-ui"
                    />
                    <button
                      type="button"
                      onClick={() => setShowToken((v) => !v)}
                      class="min-h-[var(--control-height)] shrink-0 rounded-lg px-2 text-ui text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                    >
                      {showToken()
                        ? t("workspace.remote.hideToken")
                        : t("workspace.remote.showToken")}
                    </button>
                  </div>
                </div>

                <div class="flex flex-wrap items-center justify-between gap-2">
                  <button
                    type="button"
                    disabled={!canProbe()}
                    onClick={() => void handleProbe()}
                    class="press-scale inline-flex min-h-[var(--control-height)] items-center gap-2 rounded-lg bg-[var(--accent-soft)] px-3 py-2 text-ui font-medium text-[var(--text-primary)] enabled:hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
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
                      <span role="status" class="break-all text-meta text-[var(--ok)]">
                        {t("workspace.remote.serverVersion", { version: info().version })}
                      </span>
                    )}
                  </Show>
                </div>

                <Show when={probe()}>
                  {(info) => (
                    <div class="space-y-2">
                      <div class="font-medium text-[var(--text-secondary)]">
                        {t("workspace.remote.selectWorkspace")}
                      </div>
                      <div class="max-h-40 space-y-1 overflow-y-auto rounded-lg bg-[var(--bg-surface)] p-2">
                        <For each={info().workspaces}>
                          {(ws) => (
                            <div class="px-1 py-1 text-[var(--text-secondary)]">
                              <div class="truncate font-medium">{ws.name}</div>
                              <div class="truncate font-mono text-meta text-[var(--text-muted)]" title={ws.path}>
                                {ws.path}
                              </div>
                            </div>
                          )}
                        </For>
                      </div>
                    </div>
                  )}
                </Show>

                <Show when={probe()?.default_workspace_id !== null}>
                  <label class="block">
                    <span class="mb-1 block font-medium text-[var(--text-secondary)]">
                      {t("workspace.remote.pathLabel")}
                    </span>
                    <input
                      type="text"
                      value={customPath()}
                      onInput={(event) => setCustomPath(event.currentTarget.value)}
                      placeholder={t("workspace.remote.pathPlaceholder")}
                      class="w-full h-[var(--control-height)] rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 font-mono text-base text-[var(--text-primary)] placeholder:text-ui placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-2 focus:-outline-offset-2 focus:outline-[var(--accent-border)] lg:text-ui"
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
                    class="w-full h-[var(--control-height)] rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 text-base text-[var(--text-primary)] placeholder:text-ui placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-2 focus:-outline-offset-2 focus:outline-[var(--accent-border)] lg:text-ui"
                  />
                </label>

                <Show when={displayError()}>
                  {(message) => (
                    <div role="alert" class="break-words rounded-lg bg-[var(--danger-soft)] px-3 py-2 text-ui text-[var(--danger)]">
                      {message()}
                    </div>
                  )}
                </Show>
              </div>

              <div class="flex shrink-0 items-center justify-end gap-2 px-4 pb-4 pt-2 sm:px-6">
                <button
                  type="button"
                  onClick={props.onClose}
                  class="press-scale min-h-[var(--control-height)] rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  {t("workspace.cancel")}
                </button>
                <button
                  type="submit"
                  disabled={!canSubmit()}
                  class="press-scale inline-flex min-h-[var(--control-height)] items-center gap-2 rounded-lg bg-[var(--btn-primary-bg)] px-4 py-2 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-45"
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
