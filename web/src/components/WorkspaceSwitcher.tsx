import { For, Show, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { t } from "../i18n";
import {
  openWorkspace,
  removeWorkspace,
  startActiveWorkspace,
  stopWorkspace,
  store,
  switchWorkspace,
} from "../store";
import type { WorkspaceStatus, WorkspaceView } from "../types";
import { DirectoryPicker } from "./DirectoryPicker";
import { useModalExit } from "./useModalExit";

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
  const [pickerOpen, setPickerOpen] = createSignal(false);
  const [stopping, setStopping] = createSignal(false);
  const [stopTargetId, setStopTargetId] = createSignal<string | null>(null);
  const [removeTargetId, setRemoveTargetId] = createSignal<string | null>(null);
  const [removingId, setRemovingId] = createSignal<string | null>(null);
  const { mounted, closing } = useModalExit(open, 150);
  let root: HTMLDivElement | undefined;
  let panelRef: HTMLDivElement | undefined;
  let triggerButton: HTMLButtonElement | undefined;

  const active = () =>
    store.workspaces.find((item) => item.id === store.activeWorkspaceId);
  const name = () => active()?.name ?? store.snapshot?.workspace_name ?? "letcode";
  const pathText = () => active()?.path ?? store.snapshot?.workspace_dir ?? "";
  const busy = () => store.workspaceTransition || stopping() || removingId() !== null;

  function close(restoreFocus = false) {
    setOpen(false);
    setStopTargetId(null);
    setRemoveTargetId(null);
    if (restoreFocus) triggerButton?.focus({ preventScroll: true });
  }

  createEffect(() => {
    if (!open()) return;
    requestAnimationFrame(() => {
      if (!open()) return;
      panelRef
        ?.querySelector<HTMLElement>("button:not([disabled])")
        ?.focus({ preventScroll: true });
    });
  });

  function openPicker() {
    if (busy()) return;
    setOpen(false);
    setStopTargetId(null);
    setPickerOpen(true);
  }

  function closePicker() {
    setPickerOpen(false);
    triggerButton?.focus({ preventScroll: true });
  }

  onMount(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (!open()) return;
      const target = event.target;
      if (root && target instanceof Node && root.contains(target)) return;
      close();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && open()) {
        event.preventDefault();
        event.stopPropagation();
        close(true);
      }
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    onCleanup(() => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    });
  });

  async function selectWorkspace(item: WorkspaceView) {
    if (item.id === store.activeWorkspaceId) {
      close(true);
      return;
    }
    if (busy()) return;
    close(true);
    await switchWorkspace(item.id);
  }

  async function confirmStop() {
    const id = stopTargetId();
    if (!id || stopping()) return;
    setStopping(true);
    const ok = await stopWorkspace(id);
    setStopping(false);
    setStopTargetId(null);
    if (ok) close(true);
  }

  async function confirmRemove(id: string) {
    if (removeTargetId() !== id || removingId()) return;
    setRemovingId(id);
    const ok = await removeWorkspace(id);
    setRemovingId(null);
    if (ok) close(true);
  }

  return (
    <div ref={root} class="relative min-w-0 flex-1">
      <button
        ref={triggerButton}
        type="button"
        onClick={() => setOpen((value) => !value)}
        title={t("workspace.title")}
        aria-label={t("workspace.title")}
        aria-expanded={open()}
        aria-haspopup="dialog"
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

      <Show when={mounted()}>
        <div
          ref={panelRef}
          role="dialog"
          aria-label={t("workspace.title")}
          inert={closing()}
          class={`${closing() ? "anim-popover-out" : "anim-popover"} absolute right-0 top-full z-30 mt-1.5 w-[216px] max-w-[calc(100vw-2rem)] origin-top-right overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] shadow-[var(--shadow-popover)]`}
        >
          <div class="max-h-56 overflow-y-auto px-1.5 pb-1 pt-1.5">
            <For each={store.workspaces}>
              {(item) => (
                <Show
                  when={removeTargetId() === item.id}
                  fallback={
                    <div
                      class={`flex items-center gap-1 rounded-lg ${
                        item.id === store.activeWorkspaceId
                          ? "bg-[var(--bg-surface-hover)]"
                          : "hover:bg-[var(--bg-surface-hover)]"
                      }`}
                    >
                      <button
                        type="button"
                        onClick={() => void selectWorkspace(item)}
                        disabled={busy()}
                        class="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left disabled:cursor-not-allowed disabled:opacity-50"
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
                      <Show when={item.status === "stopped" || item.status === "failed"}>
                        <button
                          type="button"
                          onClick={() => setRemoveTargetId(item.id)}
                          disabled={busy() || removingId() !== null}
                          aria-label={t("workspace.remove")}
                          title={t("workspace.remove")}
                          class="shrink-0 rounded-md px-1.5 py-1 text-[10.5px] text-[var(--danger)] hover:bg-[var(--danger-soft)] disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          {t("workspace.remove")}
                        </button>
                      </Show>
                    </div>
                  }
                >
                  <div class="rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2 py-1.5">
                    <div class="truncate text-[12px] font-medium text-[var(--text-primary)]" title={item.name}>
                      {item.name}
                    </div>
                    <div class="truncate font-mono text-[10px] text-[var(--text-muted)]" title={item.path}>
                      {item.path}
                    </div>
                    <div class="mt-1 text-[11px] leading-snug text-[var(--danger)]">
                      {t("workspace.removeConfirm")}
                    </div>
                    <div class="mt-1.5 flex justify-end gap-1.5">
                      <button
                        type="button"
                        onClick={() => setRemoveTargetId(null)}
                        disabled={removingId() !== null}
                        class="rounded-md px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] disabled:opacity-45"
                      >
                        {t("workspace.cancel")}
                      </button>
                      <button
                        type="button"
                        onClick={() => void confirmRemove(item.id)}
                        disabled={removingId() !== null}
                        class="rounded-md bg-[var(--danger)] px-2.5 py-1 text-[11px] font-medium text-white disabled:opacity-45"
                      >
                        {t("workspace.remove")}
                      </button>
                    </div>
                  </div>
                </Show>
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
            <button
              type="button"
              onClick={openPicker}
              disabled={busy()}
              class="w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              {t("workspace.openDirectory")}
            </button>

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

      <DirectoryPicker
        open={pickerOpen()}
        initialPath={active()?.path ?? store.snapshot?.workspace_dir ?? ""}
        error={store.workspaceError}
        onClose={closePicker}
        onOpen={openWorkspace}
      />
    </div>
  );
}
