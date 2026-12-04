import { For, Show, createSignal, onCleanup, onMount } from "solid-js";
import { t } from "../i18n";
import {
  openWorkspace,
  startActiveWorkspace,
  stopWorkspace,
  store,
  switchWorkspace,
} from "../store";
import type { WorkspaceStatus, WorkspaceView } from "../types";

function statusLabel(status: WorkspaceStatus): string {
  switch (status) {
    case "running":
      return t("workspace.status.running");
    case "starting":
      return t("workspace.status.starting");
    case "stopping":
      return t("workspace.status.stopping");
    case "failed":
      return t("workspace.status.failed");
    default:
      return t("workspace.status.stopped");
  }
}

function dotClass(status: WorkspaceStatus): string {
  switch (status) {
    case "running":
      return "bg-[var(--ok)]";
    case "starting":
    case "stopping":
      return "animate-pulse bg-[var(--warn)]";
    case "failed":
      return "bg-[var(--danger)]";
    default:
      return "bg-[var(--text-muted)]";
  }
}

export function WorkspaceSwitcher() {
  const [open, setOpen] = createSignal(false);
  const [path, setPath] = createSignal("");
  const [opening, setOpening] = createSignal(false);
  const [stopping, setStopping] = createSignal(false);
  const [stopTargetId, setStopTargetId] = createSignal<string | null>(null);
  let root: HTMLDivElement | undefined;

  const active = () =>
    store.workspaces.find((item) => item.id === store.activeWorkspaceId);
  const name = () => active()?.name ?? store.snapshot?.workspace_name ?? "letcode";
  const pathText = () => active()?.path ?? store.snapshot?.workspace_dir ?? "";
  const busy = () => store.workspaceTransition;

  function close() {
    setOpen(false);
    setStopTargetId(null);
  }

  onMount(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (!open()) return;
      const target = event.target;
      if (root && target instanceof Node && root.contains(target)) return;
      close();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && open()) close();
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    });
  });

  async function selectWorkspace(item: WorkspaceView) {
    if (item.id === store.activeWorkspaceId) {
      close();
      return;
    }
    if (busy()) return;
    close();
    await switchWorkspace(item.id);
  }

  async function submitPath(event: SubmitEvent) {
    event.preventDefault();
    const value = path().trim();
    if (!value || opening()) return;
    setOpening(true);
    const ok = await openWorkspace(value);
    setOpening(false);
    if (ok) setPath("");
  }

  async function confirmStop() {
    const id = stopTargetId();
    if (!id || stopping()) return;
    setStopping(true);
    const ok = await stopWorkspace(id);
    setStopping(false);
    setStopTargetId(null);
    if (ok) close();
  }

  return (
    <div ref={root} class="relative min-w-0 flex-1">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        title={t("workspace.title")}
        class="press-scale flex w-full min-w-0 items-center gap-1.5 rounded-lg px-1 py-0.5 text-left hover:bg-[var(--bg-surface-hover)]"
      >
        <span class="min-w-0 flex-1">
          <span class="block truncate text-[13.5px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
            {name()}
          </span>
          <span
            class="block truncate font-mono text-[10.5px] text-[var(--text-muted)]"
            title={pathText()}
          >
            {pathText()}
          </span>
        </span>
        <Show when={busy()}>
          <span class="h-3 w-3 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
        </Show>
        <svg
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="1.6"
          class="h-3 w-3 shrink-0 text-[var(--text-muted)]"
        >
          <path stroke-linecap="round" stroke-linejoin="round" d="m4.5 6 3.5 3.5L11.5 6" />
        </svg>
      </button>

      <Show when={open()}>
        <div class="absolute left-0 right-0 top-full z-30 mt-1.5 overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] shadow-xl">
          <div class="px-2.5 pb-1 pt-2 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            {t("workspace.title")}
          </div>

          <div class="max-h-56 overflow-y-auto px-1.5 pb-1">
            <For each={store.workspaces}>
              {(item) => (
                <button
                  type="button"
                  onClick={() => void selectWorkspace(item)}
                  disabled={busy()}
                  class={`flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left disabled:cursor-not-allowed disabled:opacity-50 ${
                    item.id === store.activeWorkspaceId
                      ? "bg-[var(--bg-surface-hover)]"
                      : "hover:bg-[var(--bg-surface-hover)]"
                  }`}
                >
                  <span class={`h-1.5 w-1.5 shrink-0 rounded-full ${dotClass(item.status)}`} />
                  <span class="min-w-0 flex-1">
                    <span class="block truncate text-[12px] font-medium text-[var(--text-primary)]">
                      {item.name}
                    </span>
                    <span class="block truncate font-mono text-[10px] text-[var(--text-muted)]">
                      {item.path}
                    </span>
                  </span>
                  <span class="shrink-0 font-mono text-[10px] text-[var(--text-muted)]">
                    {statusLabel(item.status)}
                  </span>
                </button>
              )}
            </For>
            <Show when={store.workspaces.length === 0}>
              <div class="px-2 py-1.5 text-[11px] text-[var(--text-muted)]">
                {t("workspace.empty")}
              </div>
            </Show>
          </div>

          <Show when={store.workspaceError}>
            <div class="mx-2 mb-1.5 rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2 py-1.5 text-[11px] leading-snug text-[var(--danger)]">
              {store.workspaceError}
            </div>
          </Show>

          <div class="border-t border-[var(--border-subtle)] p-2">
            <div class="mb-1 text-[10.5px] font-medium text-[var(--text-muted)]">
              {t("workspace.openDirectory")}
            </div>
            <form onSubmit={(event) => void submitPath(event)} class="flex gap-1.5">
              <input
                type="text"
                value={path()}
                onInput={(event) => setPath(event.currentTarget.value)}
                placeholder={t("workspace.pathPlaceholder")}
                spellcheck={false}
                class="min-w-0 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2 py-1.5 font-mono text-[11px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
              />
              <button
                type="submit"
                disabled={!path().trim() || opening()}
                class="press-scale shrink-0 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-45"
              >
                {opening() ? "…" : t("workspace.open")}
              </button>
            </form>

            <Show when={active()}>
              {(item) => (
                <div class="mt-2">
                  <Show
                    when={item().status === "stopped" || item().status === "failed"}
                    fallback={
                      <Show
                        when={stopTargetId() === item().id}
                        fallback={
                          <button
                            type="button"
                            onClick={() => setStopTargetId(item().id)}
                            disabled={busy()}
                            class="w-full rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--danger)] hover:border-[var(--danger)] disabled:cursor-not-allowed disabled:opacity-45"
                          >
                            {t("workspace.stopWorker")}
                          </button>
                        }
                      >
                        <div class="rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2 py-1.5">
                          <div class="text-[11px] leading-snug text-[var(--danger)]">
                            {t("workspace.stopConfirm")}
                          </div>
                          <div class="mt-1.5 flex justify-end gap-1.5">
                            <button
                              type="button"
                              onClick={() => setStopTargetId(null)}
                              disabled={stopping()}
                              class="rounded-md px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] disabled:opacity-45"
                            >
                              {t("workspace.cancel")}
                            </button>
                            <button
                              type="button"
                              onClick={() => void confirmStop()}
                              disabled={stopping()}
                              class="rounded-md bg-[var(--danger)] px-2.5 py-1 text-[11px] font-medium text-white disabled:opacity-45"
                            >
                              {t("workspace.stop")}
                            </button>
                          </div>
                        </div>
                      </Show>
                    }
                  >
                    <button
                      type="button"
                      onClick={() => void startActiveWorkspace()}
                      disabled={busy()}
                      class="w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      {t("workspace.start")}
                    </button>
                  </Show>
                </div>
              )}
            </Show>
          </div>
        </div>
      </Show>
    </div>
  );
}
