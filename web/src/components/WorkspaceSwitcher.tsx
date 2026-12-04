import { For, Show, createMemo, createSignal, onCleanup, onMount } from "solid-js";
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
  const [mounted, setMounted] = createSignal(false);
  const [menuKeyboard, setMenuKeyboard] = createSignal(false);
  const [retained, setRetained] = createSignal<{ id: string; item: WorkspaceView; index: number }[]>([]);
  let root: HTMLDivElement | undefined;
  let panelRef: HTMLDivElement | undefined;
  let triggerButton: HTMLButtonElement | undefined;
  let openDirectoryButton: HTMLButtonElement | undefined;
  let listRef: HTMLDivElement | undefined;
  let menuHighlight: HTMLDivElement | undefined;
  let menuChange = 0;
  const rowCache = new Map<string, { id: string; readonly item: WorkspaceView }>();
  const layoutMotions = new Map<HTMLElement, Animation>();
  const contentMotions = new Map<HTMLElement, Animation>();
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let confirmationChange = 0;

  const rows = createMemo(() => {
    const live = store.workspaces;
    const liveIds = new Set(live.map((item) => item.id));
    const entries = live.map((item) => {
      let entry = rowCache.get(item.id);
      if (!entry) {
        entry = {
          id: item.id,
          get item() { return store.workspaces.find((view) => view.id === item.id) ?? item; },
        };
        rowCache.set(item.id, entry);
      }
      return entry;
    });
    for (const entry of retained()) {
      if (!liveIds.has(entry.id)) entries.splice(entry.index, 0, rowCache.get(entry.id) ?? entry);
    }
    const keep = new Set(entries.map((entry) => entry.id));
    for (const id of [...rowCache.keys()]) if (!keep.has(id)) rowCache.delete(id);
    return entries;
  });

  function highlightMenuRow(row: HTMLElement) {
    if (!menuHighlight || !listRef) return;
    const list = listRef.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    menuHighlight.style.width = `${rect.width}px`;
    menuHighlight.style.height = `${rect.height}px`;
    menuHighlight.style.transform = `translate(${rect.left - list.left}px, ${rect.top - list.top + listRef.scrollTop}px)`;
    menuHighlight.hidden = false;
  }

  type RowRect = { top: number; height: number };
  function snapshotRows(): { rows: Map<string, RowRect>; surface?: RowRect } {
    const result = new Map<string, RowRect>();
    for (const row of panelRef?.querySelectorAll<HTMLElement>("[data-flip]") ?? []) {
      const id = row.dataset.flip;
      if (!id) continue;
      const rect = row.getBoundingClientRect();
      result.set(id, { top: rect.top, height: rect.height });
    }
    const surface = panelRef?.querySelector<HTMLElement>(".model-picker-surface");
    const rect = surface?.getBoundingClientRect();
    return {
      rows: result,
      surface: rect ? { top: rect.top, height: rect.height } : undefined,
    };
  }

  function move(node: HTMLElement, frames: Keyframe[]) {
    layoutMotions.get(node)?.cancel();
    const animation = node.animate(frames, { duration: reduced.matches ? 150 : 220, easing: "ease-in-out" });
    layoutMotions.set(node, animation);
    void animation.finished.then(() => {
      if (layoutMotions.get(node) === animation) layoutMotions.delete(node);
    }, () => {});
  }

  function fade(node: HTMLElement, entering: boolean) {
    const opacity = getComputedStyle(node).opacity;
    contentMotions.get(node)?.cancel();
    const animation = node.animate(entering
      ? [{ opacity: 0 }, { opacity: 0, offset: .5 }, { opacity: 1 }]
      : [{ opacity }, { opacity: 0 }],
      { duration: reduced.matches ? 150 : entering ? 220 : 66, easing: "ease-in-out", fill: "both" });
    contentMotions.set(node, animation);
    return animation;
  }

  function flipFrom(snapshot: ReturnType<typeof snapshotRows>) {
    const panel = panelRef;
    if (!panel) return;
    for (const row of panel.querySelectorAll<HTMLElement>("[data-flip]")) {
      const id = row.dataset.flip;
      const before = id ? snapshot.rows.get(id) : undefined;
      if (!before || row.inert) continue;
      layoutMotions.get(row)?.cancel();
      const after = row.getBoundingClientRect();
      const delta = before.top - after.top;
      if (Math.abs(delta) < 0.5) continue;
      move(row, reduced.matches ? [{ opacity: .6 }, { opacity: 1 }]
        : [{ transform: `translateY(${delta}px)` }, { transform: "none" }]);
    }
    const surface = panel.querySelector<HTMLElement>(".model-picker-surface");
    const before = snapshot.surface;
    if (!surface || !before) return;
    layoutMotions.get(surface)?.cancel();
    const after = surface.getBoundingClientRect();
    if (!before.height || !after.height) return;
    const scale = before.height / after.height;
    if (Math.abs(scale - 1) < 0.005) return;
    if (!reduced.matches) move(surface,
      [{ transform: `translateY(${before.top - after.top}px) scaleY(${scale})` }, { transform: "none" }]);
  }

  function retainRow(id: string) {
    const item = store.workspaces.find((entry) => entry.id === id);
    if (!item) return;
    setRetained((current) => [...current.filter((row) => row.id !== id),
      { id, item, index: store.workspaces.findIndex((entry) => entry.id === id) }]);
  }

  function dropRetained(id: string) {
    setRetained((current) => current.filter((row) => row.id !== id));
  }

  const active = () =>
    store.workspaces.find((item) => item.id === store.activeWorkspaceId);
  const name = () => active()?.name ?? store.snapshot?.workspace_name ?? "letcode";
  const pathText = () => active()?.path ?? store.snapshot?.workspace_dir ?? "";
  const busy = () => store.workspaceTransition || stopping() || removingId() !== null;

  function finishClose() {
    for (const motion of [...layoutMotions.values(), ...contentMotions.values()]) motion.cancel();
    layoutMotions.clear();
    contentMotions.clear();
    setMounted(false);
    setStopTargetId(null);
    setRemoveTargetId(null);
  }

  function applyGeometry(
    expanded: boolean,
    keyboard: boolean,
    touch: boolean,
    change: number,
  ) {
    const panel = root?.querySelector<HTMLElement>('[data-picker="workspace"]');
    const surface = panel?.querySelector<HTMLElement>(".model-picker-surface");
    if (!panel || !surface || !triggerButton) {
      if (!expanded && change === menuChange) finishClose();
      return;
    }
    const from = triggerButton.getBoundingClientRect();
    const to = panel.getBoundingClientRect();
    if (!from.width || !from.height || !to.width || !to.height) {
      panel.dataset.expanded = String(expanded);
      if (!expanded) finishClose();
      return;
    }
    const duration = keyboard ? 180 : touch ? 390 : 260;
    panel.style.setProperty("--picker-time", `${duration}ms`);
    panel.style.setProperty(
      "--picker-from",
      `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`,
    );
    const radius = parseFloat(getComputedStyle(triggerButton).borderTopLeftRadius) || 8;
    panel.style.setProperty(
      "--picker-radius",
      `${(radius * to.width) / from.width}px / ${(radius * to.height) / from.height}px`,
    );
    if (expanded) {
      const list = panel.querySelector<HTMLElement>("[data-picker-list]");
      const bounds = list?.getBoundingClientRect();
      let index = 0;
      for (const row of panel.querySelectorAll<HTMLElement>("[data-picker-row]")) {
        if (list && bounds && list.contains(row)) {
          const rect = row.getBoundingClientRect();
          if (rect.bottom <= bounds.top || rect.top >= bounds.bottom) continue;
        }
        row.style.setProperty("--picker-stagger", `${index++ * 25}ms`);
      }
    }
    // Commit the measured starting style before asking CSS to transition to its other endpoint.
    void getComputedStyle(surface).transform;
    delete panel.dataset.instant;
    panel.dataset.expanded = String(expanded);
    if (!expanded) {
      const motions = [...surface.getAnimations(), ...panel.getAnimations()];
      void Promise.allSettled(motions.map((motion) => motion.finished)).then(() => {
        if (change === menuChange) finishClose();
      });
    }
  }

  function setMenuOpen(
    next: boolean,
    event?: MouseEvent | KeyboardEvent,
    restoreFocus = false,
  ) {
    const change = ++menuChange;
    if (!next) ++confirmationChange;
    const keyboard =
      event instanceof KeyboardEvent || (event instanceof MouseEvent && event.detail === 0);
    const touch =
      event && "pointerType" in event
        ? (event as PointerEvent).pointerType === "touch"
        : matchMedia("(pointer: coarse)").matches;
    if (next) {
      if (!mounted()) {
        setStopTargetId(null);
        setRemoveTargetId(null);
      }
      setMounted(true);
      setMenuKeyboard(keyboard);
    }
    setOpen(next);
    if (restoreFocus) triggerButton?.focus({ preventScroll: true });
    const reveal = () => {
      applyGeometry(next, keyboard, touch, change);
      if (next && keyboard) {
        panelRef
          ?.querySelector<HTMLElement>("button:not([disabled])")
          ?.focus({ preventScroll: true });
      }
    };
    const panel = root?.querySelector('[data-picker="workspace"]');
    if (next && !panel) {
      requestAnimationFrame(() => {
        if (change === menuChange) reveal();
      });
    } else {
      reveal();
    }
  }

  function close(restoreFocus = false, event?: MouseEvent | KeyboardEvent) {
    setMenuOpen(false, event, restoreFocus);
  }

  function openPicker(event: MouseEvent) {
    if (busy()) return;
    setMenuKeyboard(event.detail === 0);
    setPickerOpen(true);
  }

  function closePicker() {
    setPickerOpen(false);
  }

  function openDirectoryTrigger() {
    return openDirectoryButton;
  }

  onMount(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (!open() || pickerOpen()) return;
      const target = event.target;
      if (root && target instanceof Node && root.contains(target)) return;
      setMenuOpen(false, event);
    };
    const settleMenu = () => {
      const panel = root?.querySelector<HTMLElement>('[data-picker="workspace"]');
      if (!panel) return;
      panel.dataset.instant = "";
      for (const motion of [...layoutMotions.values(), ...contentMotions.values()]) motion.cancel();
      layoutMotions.clear();
      contentMotions.clear();
      if (!open()) finishClose();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape" && open() && !pickerOpen()) {
        event.preventDefault();
        event.stopPropagation();
        close(true, event);
      }
    };
    reduced.addEventListener("change", settleMenu);
    window.addEventListener("resize", settleMenu);
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    onCleanup(() => {
      ++menuChange;
      ++confirmationChange;
      for (const motion of [...layoutMotions.values(), ...contentMotions.values()]) motion.cancel();
      reduced.removeEventListener("change", settleMenu);
      window.removeEventListener("resize", settleMenu);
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

  async function changeConfirmation(node: HTMLElement | null | undefined, update: () => void) {
    const version = ++confirmationChange;
    const exit = node ? fade(node, false) : undefined;
    if (exit) await exit.finished.catch(() => {});
    if (version !== confirmationChange || !open()) {
      if (node && contentMotions.get(node) === exit) {
        exit?.cancel();
        contentMotions.delete(node);
      }
      return;
    }
    const before = snapshotRows();
    const hadFocus = node?.contains(document.activeElement);
    update();
    if (hadFocus) node?.querySelector<HTMLElement>('button:not([disabled])')?.focus({ preventScroll: true });
    if (node) {
      contentMotions.get(node)?.cancel();
      const animation = fade(node, true);
      void animation.finished.then(() => {
        if (contentMotions.get(node) !== animation) return;
        animation.cancel();
        contentMotions.delete(node);
      }, () => {});
    }
    flipFrom(before);
  }

  function toggleStopConfirm(id: string | null) {
    void changeConfirmation(panelRef?.querySelector('[data-confirm="stop"]'), () => setStopTargetId(id));
  }

  function toggleRemoveConfirm(id: string | null) {
    const key = id ?? removeTargetId();
    const node = Array.from(panelRef?.querySelectorAll<HTMLElement>('[data-workspace-id]') ?? [])
      .find((element) => element.dataset.workspaceId === key);
    void changeConfirmation(node, () => setRemoveTargetId(id));
  }

  async function confirmStop() {
    const id = stopTargetId();
    if (!id || stopping()) return;
    const before = snapshotRows();
    setStopping(true);
    const ok = await stopWorkspace(id);
    setStopping(false);
    flipFrom(before);
    if (ok) close(true);
    else setStopTargetId(null);
  }

  async function confirmRemove(id: string) {
    if (removeTargetId() !== id || removingId()) return;
    const version = menuChange;
    setRemovingId(id);
    retainRow(id);
    const ok = await removeWorkspace(id);
    if (ok) {
      const row = Array.from(panelRef?.querySelectorAll<HTMLElement>('[data-workspace-id]') ?? [])
        .find((element) => element.dataset.workspaceId === id);
      if (row) await fade(row, false).finished.catch(() => {});
    }
    const before = snapshotRows();
    dropRetained(id);
    setRemovingId(null);
    if (version !== menuChange || !open()) return;
    flipFrom(before);
    if (ok) {
      const motions = [...layoutMotions.values()];
      await Promise.allSettled(motions.map((motion) => motion.finished));
      if (version === menuChange) close(true);
    }
  }

  return (
    <div ref={root} class="relative min-w-0 flex-1">
      <button
        ref={triggerButton}
        type="button"
        onClick={(event) => setMenuOpen(!open(), event)}
        title={t("workspace.title")}
        aria-label={t("workspace.title")}
        aria-expanded={open()}
        data-picker-active={mounted() ? "" : undefined}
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
          inert={!open() || pickerOpen()}
          data-picker="workspace"
          data-expanded="false"
          data-instant=""
          class="model-picker absolute right-0 top-full z-30 mt-1.5 w-[216px] max-w-[calc(100vw-2rem)] rounded-xl border border-transparent [&[data-expanded=true]>.model-picker-surface]:border-[var(--border-strong)]"
        >
          <div class="model-picker-surface" aria-hidden="true" />
          <div
            ref={listRef}
            data-picker-list
            class="relative max-h-56 overflow-y-auto px-1.5 pb-1 pt-1.5"
            onPointerLeave={() => {
              if (menuHighlight) menuHighlight.hidden = true;
            }}
          >
            <div
              ref={menuHighlight}
              hidden
              aria-hidden="true"
              class="model-picker-highlight pointer-events-none absolute left-0 top-0 rounded-xl bg-[var(--bg-surface-hover)]"
            />
            <For each={rows()}>
              {(entry) => (
                <div data-workspace-id={entry.id} data-flip={entry.id}
                  inert={retained().some((row) => row.id === entry.id)}>
                <Show
                  when={removeTargetId() === entry.id}
                  fallback={
                    <div
                      data-picker-row
                      onPointerEnter={(event) => highlightMenuRow(event.currentTarget)}
                      onFocusIn={(event) => highlightMenuRow(event.currentTarget)}
                      class={`model-picker-detail relative flex items-center gap-1 rounded-lg ${
                        entry.item.id === store.activeWorkspaceId
                          ? "bg-[var(--bg-surface-hover)]"
                          : "hover:bg-[var(--bg-surface-hover)]"
                      }`}
                    >
                      <button
                        type="button"
                        onClick={() => void selectWorkspace(entry.item)}
                        disabled={busy()}
                        class="flex min-w-0 flex-1 items-center gap-2 px-2 py-1.5 text-left disabled:cursor-not-allowed disabled:opacity-50"
                      >
                        <span class={`h-1.5 w-1.5 shrink-0 rounded-full ${dotClass(entry.item.status)}`} />
                        <span class="min-w-0 flex-1">
                          <span class="block truncate text-[12px] font-medium text-[var(--text-primary)]">
                            {entry.item.name}
                          </span>
                          <span class="block truncate font-mono text-[10px] text-[var(--text-muted)]">
                            {entry.item.path}
                          </span>
                        </span>
                        <span class="shrink-0 font-mono text-[10px] text-[var(--text-muted)]">
                          {statusLabel(entry.item.status)}
                        </span>
                      </button>
                      <Show when={entry.item.status === "stopped" || entry.item.status === "failed"}>
                        <button
                          type="button"
                          onClick={() => toggleRemoveConfirm(entry.id)}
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
                  <div
                    data-picker-row
                    class="model-picker-detail rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2 py-1.5"
                  >
                    <div class="truncate text-[12px] font-medium text-[var(--text-primary)]" title={entry.item.name}>
                      {entry.item.name}
                    </div>
                    <div class="truncate font-mono text-[10px] text-[var(--text-muted)]" title={entry.item.path}>
                      {entry.item.path}
                    </div>
                    <div class="mt-1 text-[11px] leading-snug text-[var(--danger)]">
                      {t("workspace.removeConfirm")}
                    </div>
                    <div class="mt-1.5 flex justify-end gap-1.5">
                      <button
                        type="button"
                        onClick={() => toggleRemoveConfirm(null)}
                        disabled={removingId() !== null}
                        class="rounded-md px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:text-[var(--text-primary)] disabled:opacity-45"
                      >
                        {t("workspace.cancel")}
                      </button>
                      <button
                        type="button"
                        onClick={() => void confirmRemove(entry.id)}
                        disabled={removingId() !== null}
                        class="rounded-md bg-[var(--danger)] px-2.5 py-1 text-[11px] font-medium text-white disabled:opacity-45"
                      >
                        {t("workspace.remove")}
                      </button>
                    </div>
                  </div>
                </Show>
                </div>
              )}
            </For>
            <Show when={store.workspaces.length === 0}>
              <div class="px-2 py-1.5 text-[11px] text-[var(--text-muted)]">
                {t("workspace.empty")}
              </div>
            </Show>
          </div>

          <Show when={store.workspaceError}>
            <div data-picker-row class="model-picker-detail mx-2 mb-1.5 rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2 py-1.5 text-[11px] leading-snug text-[var(--danger)]">
              {store.workspaceError}
            </div>
          </Show>

          <div data-picker-row data-flip="footer" class="model-picker-detail border-t border-[var(--border-subtle)] p-2">
            <button
              ref={openDirectoryButton}
              type="button"
              onClick={openPicker}
              disabled={busy()}
              class="w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              {t("workspace.openDirectory")}
            </button>

            <Show when={active()}>
              {(item) => (
                <div class="mt-2" data-confirm="stop">
                  <Show
                    when={item().status === "stopped" || item().status === "failed"}
                    fallback={
                      <Show
                        when={stopTargetId() === item().id}
                        fallback={
                          <button
                            type="button"
                            onClick={() => toggleStopConfirm(item().id)}
                            disabled={busy()}
                            class="w-full rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--danger)] hover:border-[var(--danger)] disabled:cursor-not-allowed disabled:opacity-45"
                          >
                            {t("workspace.stopWorker")}
                          </button>
                        }
                      >
                        <div
                          data-picker-row
                          class="model-picker-detail rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2 py-1.5"
                        >
                          <div class="text-[11px] leading-snug text-[var(--danger)]">
                            {t("workspace.stopConfirm")}
                          </div>
                          <div class="mt-1.5 flex justify-end gap-1.5">
                            <button
                              type="button"
                              onClick={() => toggleStopConfirm(null)}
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
        trigger={openDirectoryTrigger}
        keyboard={menuKeyboard()}
        onExitComplete={() => close(true)}
        onClose={closePicker}
        onOpen={openWorkspace}
      />
    </div>
  );
}
