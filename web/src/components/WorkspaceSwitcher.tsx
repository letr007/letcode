import { For, Show, createEffect, createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { t } from "../i18n";
import {
  clearWorkspaceError,
  disconnectRemoteClient,
  openRemoteWorkspace,
  syncRemoteClient,
  openWorkspace,
  refreshWorkspaces,
  removeWorkspace,
  restartWorkspace,
  startActiveWorkspace,
  stopWorkspace,
  store,
  switchWorkspace,
} from "../store";
import type { ConnectRemoteWorkspaceRequest, RemoteClientView, WorkspaceStatus, WorkspaceView } from "../types";
import { compactWorkspacePath } from "../workspace/path";
import { DirectoryPicker } from "./DirectoryPicker";
import { RemoteWorkspaceModal } from "./RemoteWorkspaceModal";

function remoteHostLabel(url?: string | null): string | null {
  if (!url) return null;
  try {
    return new URL(url).host;
  } catch {
    return url;
  }
}

export function directoryClient(client: RemoteClientView) {
  return { id: client.id, url: client.url, label: client.name || remoteHostLabel(client.url) || client.url };
}

export function remoteClientIdFor(url?: string | null): string | undefined {
  return url ? store.remoteClients.find((client) => client.url === url)?.id : undefined;
}

export interface WorkspaceSwitcherProps {
  variant?: "sidebar" | "header";
  onSwitch?: () => void;
}

type ConfirmAction = { id: string; kind: "stop" | "restart" | "remove" | "disconnect" };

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

export function workspaceDotClass(status: WorkspaceStatus | undefined): string {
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

export function WorkspaceSwitcher(props: WorkspaceSwitcherProps) {
  const variant = () => props.variant ?? "sidebar";
  const [open, setOpen] = createSignal(false);
  const [mounted, setMounted] = createSignal(false);
  const [usePortal, setUsePortal] = createSignal(true);
  const [panelStyle, setPanelStyle] = createSignal({
    left: 8,
    top: 56,
    width: 316,
    maxListHeight: 280,
  });
  const [pickerOpen, setPickerOpen] = createSignal(false);
  const [remoteModalOpen, setRemoteModalOpen] = createSignal(false);
  const [query, setQuery] = createSignal("");
  const [confirmAction, setConfirmAction] = createSignal<ConfirmAction | null>(null);
  const [pendingActionId, setPendingActionId] = createSignal<string | null>(null);
  const [menuKeyboard, setMenuKeyboard] = createSignal(false);
  const [activeIndex, setActiveIndex] = createSignal(0);

  let triggerButton: HTMLButtonElement | undefined;
  let panelRef: HTMLDivElement | undefined;
  let listRef: HTMLDivElement | undefined;
  let searchInputRef: HTMLInputElement | undefined;
  let openDirectoryButton: HTMLButtonElement | undefined;
  let menuChange = 0;
  let closeFallbackTimer: number | undefined;
  let pendingCloseAfterPicker = false;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");

  const active = () =>
    store.workspaces.find((item) => item.id === store.activeWorkspaceId);
  const name = () => active()?.name ?? store.snapshot?.workspace_name ?? "letcode";
  const fullPath = () => active()?.path ?? store.snapshot?.workspace_dir ?? "";
  const activeRemoteHost = () => active()?.remote_client_name || remoteHostLabel(active()?.remote_url);
  const activeClientId = () => remoteClientIdFor(active()?.remote_url);
  const shortPath = () => {
    const compact = compactWorkspacePath(fullPath(), 2);
    const host = activeRemoteHost();
    return host ? `${host} · ${compact}` : compact;
  };
  const activeStatus = (): WorkspaceStatus | undefined =>
    active()?.status ?? (store.snapshot ? "running" : undefined);
  const busy = () => store.workspaceTransition || pendingActionId() !== null;
  const showSearch = () => store.workspaces.length >= 5;

  const filteredWorkspaces = createMemo(() => {
    const q = query().trim().toLowerCase();
    const list = [...store.workspaces].sort((a, b) =>
      (a.remote_url ?? "").localeCompare(b.remote_url ?? ""),
    );
    if (!q) return list;
    return list.filter(
      (item) =>
        item.name.toLowerCase().includes(q) ||
        item.path.toLowerCase().includes(q) ||
        item.remote_client_name?.toLowerCase().includes(q) ||
        item.remote_url?.toLowerCase().includes(q),
    );
  });

  createEffect(() => {
    const list = filteredWorkspaces();
    if (activeIndex() >= list.length) {
      setActiveIndex(Math.max(0, list.length - 1));
    }
  });

  function clearCloseTimer() {
    if (closeFallbackTimer !== undefined) {
      window.clearTimeout(closeFallbackTimer);
      closeFallbackTimer = undefined;
    }
  }

  function updatePosition(): boolean {
    if (!triggerButton) return false;
    const triggerRect = triggerButton.getBoundingClientRect();
    if (triggerRect.width === 0 || triggerRect.height === 0) return false;
    const drawer = triggerButton.closest<HTMLElement>('[aria-modal="true"]');
    setUsePortal(!drawer);
    const drawerRect = drawer?.getBoundingClientRect();
    const offsetLeft = drawerRect ? drawerRect.left : 0;
    const offsetTop = drawerRect ? drawerRect.top : 0;
    const containerWidth = drawer ? drawer.clientWidth : window.innerWidth;
    const containerHeight = drawer ? drawer.clientHeight : window.innerHeight;
    const anchor =
      triggerButton.closest<HTMLElement>("[data-workspace-anchor]") ?? triggerButton;
    const anchorRect = anchor.getBoundingClientRect();
    const margin = 8;
    const gap = 6;
    const width = Math.min(316, containerWidth - margin * 2);
    const left = Math.max(
      margin,
      Math.min(anchorRect.left - offsetLeft, containerWidth - margin - width),
    );
    const top = Math.max(
      margin,
      Math.min(containerHeight - margin - 160, triggerRect.bottom - offsetTop + gap),
    );
    const maxListHeight = Math.max(120, Math.min(300, containerHeight - top - margin - 110));
    setPanelStyle({ left, top, width, maxListHeight });
    return true;
  }

  function finishClose() {
    clearCloseTimer();
    panelRef = undefined;
    setMounted(false);
    setConfirmAction(null);
    setQuery("");
  }

  function applyGeometry(
    expanded: boolean,
    keyboard: boolean,
    touch: boolean,
    change: number,
  ) {
    const panel = panelRef;
    const surface = panel?.querySelector<HTMLElement>(".model-picker-surface");
    if (!panel || !panel.isConnected || !surface || !triggerButton) {
      if (!expanded && change === menuChange) finishClose();
      return;
    }
    if (expanded && !updatePosition()) {
      setOpen(false);
      finishClose();
      return;
    }
    const from = triggerButton.getBoundingClientRect();
    const to = panel.getBoundingClientRect();
    if (!from.width || !from.height || !to.width || !to.height) {
      panel.dataset.expanded = String(expanded);
      if (!expanded && change === menuChange) finishClose();
      return;
    }
    const duration = keyboard ? 180 : touch ? 340 : 240;
    panel.style.setProperty("--picker-time", `${duration}ms`);
    panel.style.setProperty(
      "--picker-from",
      `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`,
    );
    const radius = parseFloat(getComputedStyle(triggerButton).borderTopLeftRadius) || 6;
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
        row.style.setProperty("--picker-stagger", `${Math.min(index++, 6) * 50}ms`);
      }
    }
    // Commit starting geometry before enabling CSS transitions.
    void getComputedStyle(surface).transform;
    delete panel.dataset.instant;
    panel.dataset.expanded = String(expanded);
    if (!expanded) {
      clearCloseTimer();
      closeFallbackTimer = window.setTimeout(() => {
        if (change === menuChange) finishClose();
      }, (reduced.matches ? 160 : duration) + 60);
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
    const keyboard =
      event instanceof KeyboardEvent || (event instanceof MouseEvent && event.detail === 0);
    const touch =
      event && "pointerType" in event
        ? (event as PointerEvent).pointerType === "touch"
        : matchMedia("(pointer: coarse)").matches;
    if (next) {
      clearCloseTimer();
      if (!updatePosition()) return;
      if (!mounted()) {
        setConfirmAction(null);
        setQuery("");
        const currentIdx = filteredWorkspaces().findIndex(
          (item) => item.id === store.activeWorkspaceId,
        );
        setActiveIndex(currentIdx >= 0 ? currentIdx : 0);
      }
      setMounted(true);
      setMenuKeyboard(keyboard);
      void refreshWorkspaces();
    }
    setOpen(next);
    if (restoreFocus) triggerButton?.focus({ preventScroll: true });
    const reveal = () => {
      applyGeometry(next, keyboard, touch, change);
      if (next) {
        if (showSearch()) {
          searchInputRef?.focus({ preventScroll: true });
        } else if (keyboard) {
          panelRef
            ?.querySelector<HTMLElement>("[data-workspace-select]:not([disabled])")
            ?.focus({ preventScroll: true });
        }
      }
    };
    if (next && !panelRef?.isConnected) {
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
    pendingCloseAfterPicker = false;
    setConfirmAction(null);
    setMenuKeyboard(event.detail === 0);
    setPickerOpen(true);
  }

  function closePicker() {
    setPickerOpen(false);
    clearWorkspaceError();
    if (pendingCloseAfterPicker) {
      pendingCloseAfterPicker = false;
      close(true);
      props.onSwitch?.();
    }
  }

  async function handlePickerOpen(path: string, clientId?: string): Promise<boolean> {
    const ok = await openWorkspace(path, clientId);
    if (ok) {
      pendingCloseAfterPicker = true;
    }
    return ok;
  }

  function openRemoteModal() {
    clearWorkspaceError();
    setConfirmAction(null);
    setRemoteModalOpen(true);
  }

  function closeRemoteModal() {
    setRemoteModalOpen(false);
    clearWorkspaceError();
  }

  async function handleRemoteConnect(req: ConnectRemoteWorkspaceRequest): Promise<boolean> {
    const ok = await openRemoteWorkspace(req);
    if (ok) {
      setRemoteModalOpen(false);
      setQuery("");
    }
    return ok;
  }

  onMount(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (!open() || pickerOpen() || remoteModalOpen()) return;
      const target = event.target;
      if (
        target instanceof Node &&
        (triggerButton?.contains(target) || panelRef?.contains(target))
      ) {
        return;
      }
      setMenuOpen(false, event);
    };
    const onResize = () => {
      if (!mounted()) return;
      if (panelRef) panelRef.dataset.instant = "";
      if (!open() || !updatePosition()) {
        setOpen(false);
        finishClose();
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (!open() || pickerOpen() || remoteModalOpen()) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        if (confirmAction() && pendingActionId() === null) {
          setConfirmAction(null);
          return;
        }
        close(true, event);
        return;
      }
      if (confirmAction()) return;
      const list = filteredWorkspaces();
      if (list.length === 0) return;
      if (event.key === "ArrowDown") {
        event.preventDefault();
        const next = (activeIndex() + 1) % list.length;
        setActiveIndex(next);
        const row = listRef?.querySelector<HTMLElement>(`[data-workspace-index="${next}"]`);
        row?.scrollIntoView({ block: "nearest" });
        if (document.activeElement !== searchInputRef) {
          row?.querySelector<HTMLElement>("[data-workspace-select]")?.focus({ preventScroll: true });
        }
      } else if (event.key === "ArrowUp") {
        event.preventDefault();
        const next = (activeIndex() - 1 + list.length) % list.length;
        setActiveIndex(next);
        const row = listRef?.querySelector<HTMLElement>(`[data-workspace-index="${next}"]`);
        row?.scrollIntoView({ block: "nearest" });
        if (document.activeElement !== searchInputRef) {
          row?.querySelector<HTMLElement>("[data-workspace-select]")?.focus({ preventScroll: true });
        }
      } else if (
        event.key === "Enter" &&
        document.activeElement === searchInputRef
      ) {
        const target = list[activeIndex()];
        if (target) {
          event.preventDefault();
          void selectWorkspace(target);
        }
      }
    };
    reduced.addEventListener("change", onResize);
    window.addEventListener("resize", onResize);
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown, true);
    onCleanup(() => {
      ++menuChange;
      clearCloseTimer();
      reduced.removeEventListener("change", onResize);
      window.removeEventListener("resize", onResize);
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown, true);
    });
  });

  async function selectWorkspace(item: WorkspaceView) {
    if (busy() || item.status === "starting" || item.status === "stopping") return;
    if (item.id === store.activeWorkspaceId) {
      if (item.status === "stopped" || item.status === "failed") {
        close(true);
        props.onSwitch?.();
        await startActiveWorkspace();
      } else {
        close(true);
      }
      return;
    }
    close(true);
    props.onSwitch?.();
    await switchWorkspace(item.id);
  }

  async function handleRestart(item: WorkspaceView) {
    if (busy() || item.status !== "running") return;
    setConfirmAction(null);
    const isActive = item.id === store.activeWorkspaceId;
    if (isActive) {
      close(true);
      props.onSwitch?.();
    }
    setPendingActionId(item.id);
    try {
      await restartWorkspace(item.id);
    } finally {
      setPendingActionId(null);
    }
  }

  async function refreshClient(id: string) {
    setConfirmAction(null);
    setPendingActionId(id);
    try {
      await syncRemoteClient(id);
    } finally {
      setPendingActionId(null);
    }
  }

  const emptyClients = createMemo(() => {
    const q = query().trim().toLowerCase();
    return store.remoteClients.filter((client) =>
      !store.workspaces.some((item) => item.remote_url === client.url) &&
      (!q || client.url.toLowerCase().includes(q) || client.name?.toLowerCase().includes(q)),
    );
  });

  function ClientHeader(props: { client: RemoteClientView }) {
    const label = () => props.client.name || remoteHostLabel(props.client.url);
    const confirming = () => confirmAction()?.kind === "disconnect" && confirmAction()?.id === props.client.id;
    return (
      <div class="px-2 py-1.5 text-[11px] text-[var(--text-muted)]">
        <div class="flex items-center gap-2">
          <span class="min-w-0 flex-1 truncate font-medium" title={props.client.url}>{label()}</span>
          <button type="button" disabled={busy()} onClick={() => void refreshClient(props.client.id)}
            class="py-1 hover:text-[var(--text-primary)] disabled:opacity-40">{t("workspace.remote.sync")}</button>
          <button type="button" disabled={busy()} onClick={() => setConfirmAction({ id: props.client.id, kind: "disconnect" })}
            class="py-1 hover:text-[var(--danger)] disabled:opacity-40">{t("workspace.remote.disconnect")}</button>
        </div>
        <Show when={confirming()}>
          <div class="py-1 text-[var(--danger)]">{t("workspace.remote.disconnectConfirm")}</div>
          <div class="flex justify-end gap-3">
            <button type="button" disabled={busy()} onClick={() => setConfirmAction(null)}>{t("workspace.cancel")}</button>
            <button type="button" disabled={busy()} onClick={() => void runConfirmedAction()}
              class="py-1 text-[var(--danger)]">{t("workspace.remote.disconnect")}</button>
          </div>
        </Show>
      </div>
    );
  }

  async function runConfirmedAction() {
    const action = confirmAction();
    if (!action || pendingActionId() !== null) return;
    setPendingActionId(action.id);
    try {
      if (action.kind === "stop" || action.kind === "restart") {
        if (action.kind === "restart") await restartWorkspace(action.id);
        else await stopWorkspace(action.id);
        setConfirmAction(null);
      } else {
        const before = store.activeWorkspaceId;
        const ok = action.kind === "disconnect"
          ? await disconnectRemoteClient(action.id)
          : await removeWorkspace(action.id);
        setConfirmAction(null);
        if (ok && before !== store.activeWorkspaceId && store.activeWorkspaceId !== null) {
          close(true);
        }
      }
    } finally {
      setPendingActionId(null);
    }
  }

  return (
    <div class={variant() === "sidebar" ? "relative min-w-0 flex-1" : "relative min-w-0"}>
      <Show
        when={variant() === "header"}
        fallback={
          <button
            ref={triggerButton}
            type="button"
            onClick={(event) => setMenuOpen(!open(), event)}
            title={fullPath() || t("workspace.title")}
            aria-label={t("workspace.title")}
            aria-expanded={open()}
            data-picker-active={mounted() ? "" : undefined}
            aria-haspopup="dialog"
            class="press-scale flex w-full min-w-0 items-center gap-1.5 rounded-lg bg-[var(--bg-sidebar)] px-1.5 py-1 text-left transition hover:bg-[var(--bg-surface-hover)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--border-strong)]"
          >
            <span
              class={`h-1.5 w-1.5 shrink-0 rounded-full ${workspaceDotClass(activeStatus())}`}
              aria-hidden="true"
            />
            <span class="min-w-0 flex-1">
              <span class="block truncate text-[13px] font-semibold leading-tight tracking-[-0.015em] text-[var(--text-primary)]">
                {name()}
              </span>
              <Show when={shortPath()}>
                <span
                  class="block truncate font-mono text-[10px] leading-tight text-[var(--text-muted)]"
                  title={fullPath()}
                >
                  {shortPath()}
                </span>
              </Show>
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
        }
      >
        <button
          ref={triggerButton}
          type="button"
          onClick={(event) => setMenuOpen(!open(), event)}
          title={fullPath() || t("workspace.title")}
          aria-label={t("workspace.title")}
          aria-expanded={open()}
          data-picker-active={mounted() ? "" : undefined}
          aria-haspopup="dialog"
          class="press-scale inline-flex h-7 max-w-[140px] items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-[var(--border-strong)] sm:max-w-[180px]"
        >
          <span
            class={`h-1.5 w-1.5 shrink-0 rounded-full ${workspaceDotClass(activeStatus())}`}
            aria-hidden="true"
          />
          <Show when={active()?.remote_url}>
            <span class="shrink-0 rounded bg-[var(--accent-soft)] px-1 py-px font-mono text-[9.5px] text-[var(--accent)]">
              {active()?.remote_client_name || "remote"}
            </span>
          </Show>
          <span class="min-w-0 truncate">{name()}</span>
          <Show
            when={busy()}
            fallback={
              <svg
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                stroke-width="1.6"
                class="h-3 w-3 shrink-0 text-[var(--text-muted)]"
              >
                <path stroke-linecap="round" stroke-linejoin="round" d="m4.5 6 3.5 3.5L11.5 6" />
              </svg>
            }
          >
            <span class="h-2.5 w-2.5 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
          </Show>
        </button>
      </Show>

      <Show when={mounted()}>
        {(() => {
          const panelNode = () => (
            <div
              ref={panelRef}
              role="dialog"
              aria-label={t("workspace.title")}
              data-sessions-overlay
              inert={!open() || pickerOpen() || remoteModalOpen()}
              data-picker="workspace"
              data-expanded="false"
              data-instant=""
              style={{
                left: `${panelStyle().left}px`,
                top: `${panelStyle().top}px`,
                width: `${panelStyle().width}px`,
              }}
              class="model-picker fixed z-30 rounded-xl border border-transparent [&[data-expanded=true]>.model-picker-surface]:border-[var(--border-strong)]"
            >
            <div class="model-picker-surface" aria-hidden="true" />

            <Show when={showSearch()}>
              <div
                data-picker-row
                class="model-picker-detail flex items-center gap-2 border-b border-[var(--border-subtle)] px-2.5 py-2"
              >
                <svg
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.5"
                  class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
                >
                  <circle cx="7.2" cy="7.2" r="4.2" />
                  <path stroke-linecap="round" d="m10.5 10.5 3 3" />
                </svg>
                <input
                  ref={searchInputRef}
                  type="text"
                  value={query()}
                  onInput={(event) => {
                    setQuery(event.currentTarget.value);
                    setActiveIndex(0);
                  }}
                  placeholder={t("workspace.searchPlaceholder")}
                  class="min-w-0 flex-1 bg-transparent text-[12px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
                />
                <Show when={query().length > 0}>
                  <button
                    type="button"
                    onClick={() => setQuery("")}
                    aria-label={t("sidebar.clearSearch")}
                    class="rounded p-0.5 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                  >
                    <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3">
                      <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                    </svg>
                  </button>
                </Show>
              </div>
            </Show>

            <div
              ref={listRef}
              data-picker-list
              style={{ "max-height": `${panelStyle().maxListHeight}px` }}
              class="relative overflow-y-auto p-1.5"
            >
              <div class="space-y-0.5">
                <For each={filteredWorkspaces()}>
                  {(item, index) => {
                    const isActive = () => item.id === store.activeWorkspaceId;
                    const isConfirming = () => confirmAction()?.kind !== "disconnect" && confirmAction()?.id === item.id;
                    const confirmKind = () => confirmAction()?.kind;
                    const isRowBusy = () =>
                      pendingActionId() === item.id ||
                      item.status === "starting" ||
                      item.status === "stopping";
                    const canStopOrRestart = () => item.status === "running";
                    const canRemove = () =>
                      item.status === "stopped" || item.status === "failed";
                    const firstInGroup = () =>
                      index() === 0 || filteredWorkspaces()[index() - 1]?.remote_url !== item.remote_url;
                    return (
                      <div data-workspace-index={index()}>
                        <Show when={firstInGroup() && store.remoteClients.length}>
                          <Show when={store.remoteClients.find((client) => client.url === item.remote_url)}
                            fallback={<div class="px-2 py-1.5 text-[11px] text-[var(--text-muted)]">{t("workspace.local")}</div>}>
                            {(client) => <ClientHeader client={client()} />}
                          </Show>
                        </Show>
                        <Show
                          when={isConfirming()}
                          fallback={
                            <div
                              data-picker-row
                              onPointerEnter={() => setActiveIndex(index())}
                              class={`model-picker-detail group relative flex items-center gap-1 rounded-lg transition ${
                                isActive()
                                  ? "bg-[var(--bg-surface-hover)]"
                                  : activeIndex() === index()
                                    ? "bg-[var(--bg-surface-hover)]/70"
                                    : "hover:bg-[var(--bg-surface-hover)]"
                              }`}
                            >
                              <button
                                type="button"
                                data-workspace-select
                                onClick={() => void selectWorkspace(item)}
                                disabled={busy() || isRowBusy()}
                                class="flex min-w-0 flex-1 items-start gap-2 px-2 py-1.5 text-left disabled:cursor-not-allowed disabled:opacity-55"
                              >
                                <span
                                  class={`mt-1.5 h-1.5 w-1.5 shrink-0 rounded-full ${workspaceDotClass(item.status)}`}
                                  title={statusLabel(item.status)}
                                />
                                <span class="min-w-0 flex-1">
                                  <span class="flex items-center gap-1.5">
                                    <span class="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                                      {item.name}
                                    </span>
                                    <Show when={item.remote_url}>
                                      <span class="shrink-0 rounded border border-[var(--accent-border)] bg-[var(--accent-soft)] px-1 py-px font-mono text-[9.5px] leading-tight text-[var(--accent)]">
                                        {t("workspace.remoteBadge")}
                                      </span>
                                    </Show>
                                    <Show when={isActive()}>
                                      <svg
                                        viewBox="0 0 16 16"
                                        fill="none"
                                        stroke="currentColor"
                                        stroke-width="2"
                                        class="h-3 w-3 shrink-0 text-[var(--text-primary)]"
                                        aria-hidden="true"
                                      >
                                        <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                                      </svg>
                                    </Show>
                                  </span>
                                  <span
                                    class="block truncate font-mono text-[10.5px] text-[var(--text-muted)]"
                                    title={item.remote_url ? `${item.remote_url} · ${item.path}` : item.path}
                                  >
                                    {item.remote_url
                                      ? `${remoteHostLabel(item.remote_url)} · ${compactWorkspacePath(item.path, 2)}`
                                      : compactWorkspacePath(item.path, 3)}
                                  </span>
                                  <Show when={item.status === "failed" && item.error}>
                                    <span
                                      class="mt-0.5 block truncate text-[10.5px] text-[var(--danger)]"
                                      title={item.error ?? undefined}
                                    >
                                      {item.error}
                                    </span>
                                  </Show>
                                </span>
                              </button>

                              <div class="flex shrink-0 items-center gap-0.5 pr-1.5">
                                <Show when={isRowBusy()}>
                                  <span class="inline-flex items-center gap-1 px-1 font-mono text-[10px] text-[var(--text-muted)]">
                                    <span class="h-2.5 w-2.5 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                                    <span>{statusLabel(item.status)}</span>
                                  </span>
                                </Show>

                                <Show when={!isRowBusy() && canStopOrRestart()}>
                                  <button
                                    type="button"
                                    onClick={() => item.remote_workspace_id
                                      ? setConfirmAction({ id: item.id, kind: "restart" })
                                      : void handleRestart(item)}
                                    disabled={busy()}
                                    title={t("workspace.restart")}
                                    aria-label={t("workspace.restart")}
                                    class="press-scale flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-muted)] opacity-55 transition hover:bg-[var(--bg-surface)] hover:text-[var(--text-primary)] hover:opacity-100 focus-visible:opacity-100 group-hover:opacity-100 disabled:cursor-not-allowed disabled:opacity-30"
                                  >
                                    <svg
                                      viewBox="0 0 16 16"
                                      fill="none"
                                      stroke="currentColor"
                                      stroke-width="1.5"
                                      class="h-3.5 w-3.5"
                                    >
                                      <path
                                        stroke-linecap="round"
                                        stroke-linejoin="round"
                                        d="M13 8a5 5 0 1 1-1.35-3.42M13 3.2v2.4h-2.4"
                                      />
                                    </svg>
                                  </button>
                                  <button
                                    type="button"
                                    onClick={() =>
                                      setConfirmAction({ id: item.id, kind: "stop" })
                                    }
                                    disabled={busy()}
                                    title={
                                      item.remote_url && !item.remote_workspace_id
                                        ? t("workspace.disconnect")
                                        : t("workspace.stopWorker")
                                    }
                                    aria-label={
                                      item.remote_url && !item.remote_workspace_id
                                        ? t("workspace.disconnect")
                                        : t("workspace.stopWorker")
                                    }
                                    class="press-scale flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-muted)] opacity-55 transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] hover:opacity-100 focus-visible:opacity-100 group-hover:opacity-100 disabled:cursor-not-allowed disabled:opacity-30"
                                  >
                                    <svg
                                      viewBox="0 0 16 16"
                                      fill="currentColor"
                                      class="h-3 w-3"
                                    >
                                      <rect x="3.5" y="3.5" width="9" height="9" rx="1.5" />
                                    </svg>
                                  </button>
                                </Show>

                                <Show when={!isRowBusy() && canRemove()}>
                                  <span class="px-1 font-mono text-[10px] text-[var(--text-muted)]">
                                    {statusLabel(item.status)}
                                  </span>
                                  <button
                                    type="button"
                                    onClick={() =>
                                      setConfirmAction({ id: item.id, kind: "remove" })
                                    }
                                    disabled={busy()}
                                    title={t("workspace.remove")}
                                    aria-label={t("workspace.remove")}
                                    class="press-scale flex h-6 w-6 items-center justify-center rounded-md text-[var(--text-muted)] opacity-65 transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] hover:opacity-100 focus-visible:opacity-100 group-hover:opacity-100 disabled:cursor-not-allowed disabled:opacity-30"
                                  >
                                    <svg
                                      viewBox="0 0 16 16"
                                      fill="none"
                                      stroke="currentColor"
                                      stroke-width="1.45"
                                      class="h-3.5 w-3.5"
                                    >
                                      <path
                                        stroke-linecap="round"
                                        stroke-linejoin="round"
                                        d="M3 4.5h10M6 4.5V3.3a.8.8 0 0 1 .8-.8h2.4a.8.8 0 0 1 .8.8v1.2m-5.5 0 .6 8a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8"
                                      />
                                    </svg>
                                  </button>
                                </Show>
                              </div>
                            </div>
                          }
                        >
                          <div class="rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 py-2">
                            <div
                              class="truncate text-[12px] font-medium text-[var(--text-primary)]"
                              title={item.name}
                            >
                              {item.name}
                            </div>
                            <div
                              class="truncate font-mono text-[10px] text-[var(--text-muted)]"
                              title={item.path}
                            >
                              {compactWorkspacePath(item.path, 3)}
                            </div>
                            <div class="mt-1 text-[11px] leading-snug text-[var(--danger)]">
                              {confirmKind() === "restart" ? t("workspace.remote.restartConfirm")
                                : confirmKind() === "stop"
                                ? item.remote_workspace_id ? t("workspace.remote.stopConfirm")
                                  : item.remote_url ? t("workspace.disconnectConfirm") : t("workspace.stopConfirm")
                                : item.remote_workspace_id ? t("workspace.remote.removeConfirm") : t("workspace.removeConfirm")}
                            </div>
                            <div class="mt-2 flex justify-end gap-1.5">
                              <button
                                type="button"
                                onClick={() => setConfirmAction(null)}
                                disabled={pendingActionId() !== null}
                                class="rounded-md px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-surface)] hover:text-[var(--text-primary)] disabled:opacity-45"
                              >
                                {t("workspace.cancel")}
                              </button>
                              <button
                                type="button"
                                onClick={() => void runConfirmedAction()}
                                disabled={pendingActionId() !== null}
                                class="inline-flex items-center gap-1 rounded-md bg-[var(--danger)] px-2.5 py-1 text-[11px] font-medium text-white disabled:opacity-45"
                              >
                                <Show when={pendingActionId() === item.id}>
                                  <span class="h-2.5 w-2.5 animate-spin rounded-full border-[1.5px] border-white/35 border-t-white" />
                                </Show>
                                <span>
                                  {confirmKind() === "restart" ? t("workspace.restart")
                                    : confirmKind() === "stop"
                                    ? item.remote_url && !item.remote_workspace_id
                                      ? t("workspace.disconnect")
                                      : t("workspace.stop")
                                    : t("workspace.remove")}
                                </span>
                              </button>
                            </div>
                          </div>
                        </Show>
                      </div>
                    );
                  }}
                </For>

                <For each={emptyClients()}>{(client) => <ClientHeader client={client} />}</For>
                <Show when={store.workspaces.length === 0 && emptyClients().length === 0}>
                  <div class="px-2.5 py-3 text-center text-[11.5px] text-[var(--text-muted)]">
                    {t("workspace.empty")}
                  </div>
                </Show>

                <Show when={store.workspaces.length > 0 && filteredWorkspaces().length === 0 && emptyClients().length === 0}>
                  <div class="px-2.5 py-3 text-center text-[11.5px] text-[var(--text-muted)]">
                    {t("workspace.noMatches")}
                  </div>
                </Show>
              </div>
            </div>

            <div
              data-picker-row
              class="model-picker-detail space-y-1.5 border-t border-[var(--border-subtle)] p-1.5"
            >
              <button
                ref={openDirectoryButton}
                type="button"
                onClick={openPicker}
                disabled={busy()}
                class="press-scale flex w-full items-center justify-center gap-1.5 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11.5px] font-medium text-[var(--text-primary)] transition hover:border-[var(--accent)] hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
              >
                <svg
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                  class="h-3.5 w-3.5"
                >
                  <path stroke-linecap="round" d="M8 3.5v9M3.5 8h9" />
                </svg>
                <span>{t("workspace.openDirectory")}</span>
              </button>
              <button
                type="button"
                onClick={openRemoteModal}
                disabled={busy()}
                class="press-scale flex w-full items-center justify-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-transparent px-2.5 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-45"
              >
                <svg
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.45"
                  class="h-3.5 w-3.5"
                >
                  <circle cx="8" cy="8" r="5.5" />
                  <path stroke-linecap="round" d="M2.8 8h10.4M8 2.5c1.7 1.6 1.7 9.4 0 11M8 2.5c-1.7 1.6-1.7 9.4 0 11" />
                </svg>
                <span>{t("workspace.addRemote")}</span>
              </button>
            </div>
            </div>
          );
          return (
            <>
              <Show when={usePortal()}>
                <Portal>{panelNode()}</Portal>
              </Show>
              <Show when={!usePortal()}>{panelNode()}</Show>
            </>
          );
        })()}
      </Show>

      <DirectoryPicker
        open={pickerOpen()}
        clients={store.remoteClients.map(directoryClient)}
        initialClientId={activeClientId()}
        initialPath={fullPath()}
        error={store.workspaceError}
        trigger={() => openDirectoryButton}
        keyboard={menuKeyboard()}
        onClose={closePicker}
        onOpen={handlePickerOpen}
      />

      <RemoteWorkspaceModal
        open={remoteModalOpen()}
        error={store.workspaceError}
        onClose={closeRemoteModal}
        onConnect={handleRemoteConnect}
      />
    </div>
  );
}
