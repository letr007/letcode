import { For, Index, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { type I18nKey, formatRelativeTime, t } from "../i18n";
import {
  closeSession,
  deselectSession,
  redo,
  removeSession,
  renameSession,
  startNewSession,
  store,
  switchSession,
  undo,
} from "../store";
import type { SessionSummaryView } from "../types";
import { captureSessionTitleTransition } from "./SessionHeading";
import { SessionTitle } from "./SessionTitle";
import { WorkspaceSwitcher } from "./WorkspaceSwitcher";

interface SessionSidebarProps {
  open: boolean;
  onCloseMobile?: () => void;
  onCollapseDesktop?: () => void;
  onOpenHistory: () => void;
}

type GroupKey = "today" | "yesterday" | "week" | "older";

interface SessionGroup {
  key: GroupKey;
  labelKey: I18nKey;
  items: SessionSummaryView[];
}

function classifyGroup(ms?: number | null): GroupKey {
  if (!ms) {
    return "older";
  }
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const dayMs = 24 * 60 * 60 * 1000;
  if (ms >= startOfToday) {
    return "today";
  }
  if (ms >= startOfToday - dayMs) {
    return "yesterday";
  }
  if (ms >= startOfToday - 7 * dayMs) {
    return "week";
  }
  return "older";
}

export function SessionSidebar(props: SessionSidebarProps) {
  const [query, setQuery] = createSignal("");
  let listRef: HTMLDivElement | undefined;
  let newSessionButton: HTMLButtonElement | undefined;

  createEffect(
    on(() => props.open, (open, previous) => {
      if (!open || (previous === undefined && !props.onCloseMobile) || !listRef ||
          matchMedia("(prefers-reduced-motion: reduce)").matches) return;
      const bounds = listRef.getBoundingClientRect();
      if (bounds.height === 0) return;
      const rows = Array.from(listRef.querySelectorAll<HTMLElement>("[data-session-row]")).filter((row) => {
        const rect = row.getBoundingClientRect();
        return rect.height > 0 && rect.bottom > bounds.top && rect.top < bounds.bottom;
      });
      const baseDelay = props.onCloseMobile ? 80 : 0;
      const animations = rows.map((row, index) => row.animate(
        [{ opacity: 0, transform: "translateX(-10px)" }, { opacity: 1, transform: "translateX(0)" }],
        {
          duration: 180,
          delay: baseDelay + Math.min(index * 20, 100),
          easing: "cubic-bezier(0.2, 0, 0, 1)",
          fill: "backwards",
        },
      ));
      onCleanup(() => animations.forEach((animation) => animation.cancel()));
    }),
  );

  createEffect(
    on(
      query,
      () => {
        if (!listRef || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
        listRef.animate([{ opacity: 0.45 }, { opacity: 1 }], {
          duration: 100,
          easing: "ease-out",
        });
      },
      { defer: true },
    ),
  );
  const [editingSessionId, setEditingSessionId] = createSignal<string | null>(null);
  const [titleDraft, setTitleDraft] = createSignal("");
  const [originalTitle, setOriginalTitle] = createSignal("");
  const [renaming, setRenaming] = createSignal(false);
  let skipBlurCommit = false;
  const [confirmingDelete, setConfirmingDelete] = createSignal(false);
  const [deletingId, setDeletingId] = createSignal<string | null>(null);
  const [contextMenu, setContextMenu] = createSignal<{
    x: number;
    y: number;
    sessionId: string;
  } | null>(null);
  const [contextMenuClosing, setContextMenuClosing] = createSignal(false);
  let menuTimer: number | undefined;
  let menuRef: HTMLDivElement | undefined;
  let longPressTimer: number | null = null;
  let longPressOpened = false;
  let suppressClickUntil = 0;

  const workspaceRunning = () => store.workspaces.some(
    (entry) => entry.id === store.activeWorkspaceId && entry.status === "running",
  );
  const isIdle = () => store.snapshot?.session.status === "idle";
  const currentId = () => store.snapshot?.session.id ?? "";

  createEffect(on(() => store.snapshot?.instance_id, () => {
    setEditingSessionId(null);
    setRenaming(false);
  }, { defer: true }));

  createEffect(
    on(
      () => store.activeWorkspaceId,
      () => {
        setQuery("");
        setEditingSessionId(null);
        closeContextMenu();
      },
      { defer: true },
    ),
  );

  const filteredGroups = createMemo<SessionGroup[]>(() => {
    const q = query().trim().toLowerCase();
    const list = q
      ? store.sessions.filter((item) => {
          const title = (item.title ?? "").toLowerCase();
          return title.includes(q) || item.id.toLowerCase().includes(q);
        })
      : store.sessions;

    const buckets: Record<GroupKey, SessionSummaryView[]> = {
      today: [],
      yesterday: [],
      week: [],
      older: [],
    };
    for (const item of list) {
      buckets[classifyGroup(item.updated_at_ms)].push(item);
    }

    const order: { key: GroupKey; labelKey: I18nKey }[] = [
      { key: "today", labelKey: "sidebar.group.today" },
      { key: "yesterday", labelKey: "sidebar.group.yesterday" },
      { key: "week", labelKey: "sidebar.group.week" },
      { key: "older", labelKey: "sidebar.group.older" },
    ];
    return order
      .filter((entry) => buckets[entry.key].length > 0)
      .map((entry) => ({
        key: entry.key,
        labelKey: entry.labelKey,
        items: buckets[entry.key],
      }));
  });

  function itemBusy(item: SessionSummaryView): boolean {
    const status =
      item.id === currentId()
        ? (store.snapshot?.session.status ?? "idle")
        : (item.status ?? "idle");
    return status !== "idle";
  }

  const menuSession = createMemo(() => {
    const menu = contextMenu();
    return menu && store.sessions.find((item) => item.id === menu.sessionId);
  });
  const canDelete = () => {
    const item = menuSession();
    return !!item && !itemBusy(item) && !deletingId();
  };

  function focusMenuAction(action: "rename" | "cancel" | "delete") {
    queueMicrotask(() => {
      if (!contextMenu() || contextMenuClosing()) return;
      menuRef?.querySelector<HTMLButtonElement>(`[data-session-action="${action}"]:not(:disabled)`)?.focus({ preventScroll: true });
    });
  }

  function showDeleteConfirmation(show: boolean) {
    setConfirmingDelete(show);
    focusMenuAction(show ? "cancel" : "delete");
  }

  function closeContextMenu(restoreFocus = false) {
    const menu = contextMenu();
    if (!menu || contextMenuClosing()) return;
    setContextMenuClosing(true);
    if (restoreFocus) {
      const id = CSS.escape(menu.sessionId);
      const target = listRef?.querySelector<HTMLButtonElement>(`[data-session-trigger="${id}"]`)
        ?? listRef?.querySelector<HTMLButtonElement>("[data-session-trigger]") ?? newSessionButton;
      target?.focus({ preventScroll: true });
    }
    window.clearTimeout(menuTimer);
    menuTimer = window.setTimeout(() => {
      setContextMenu(null);
      setContextMenuClosing(false);
    }, 150);
  }

  async function confirmDelete() {
    const menu = contextMenu();
    if (!menu || !confirmingDelete() || contextMenuClosing() || !canDelete()) return;
    setDeletingId(menu.sessionId);
    try {
      const removed = await removeSession(menu.sessionId);
      if (contextMenu() === menu && !contextMenuClosing()) {
        if (removed) closeContextMenu(true);
        else focusMenuAction("cancel");
      }
    } finally {
      setDeletingId(null);
    }
  }

  function openContextMenu(x: number, y: number, item: SessionSummaryView) {
    window.clearTimeout(menuTimer);
    setContextMenuClosing(false);
    setConfirmingDelete(false);
    const width = 176;
    const height = item.id === currentId() ? 168 : 96;
    setContextMenu({
      x: Math.max(8, Math.min(x, window.innerWidth - width - 8)),
      y: Math.max(8, Math.min(y, window.innerHeight - height - 8)),
      sessionId: item.id,
    });
    focusMenuAction("rename");
  }

  function clearLongPress() {
    if (longPressTimer !== null) {
      window.clearTimeout(longPressTimer);
      longPressTimer = null;
    }
  }

  function handleItemTouchStart(event: TouchEvent, item: SessionSummaryView) {
    clearLongPress();
    longPressOpened = false;
    if (event.touches.length !== 1) return;
    const touch = event.touches[0];
    longPressTimer = window.setTimeout(() => {
      longPressTimer = null;
      longPressOpened = true;
      openContextMenu(touch.clientX, touch.clientY, item);
    }, 450);
  }

  onMount(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (!contextMenu()) return;
      const target = event.target as Node | null;
      if (menuRef && target && menuRef.contains(target)) return;
      closeContextMenu();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !contextMenu() || contextMenuClosing()) return;
      event.preventDefault();
      if (confirmingDelete() && !deletingId()) showDeleteConfirmation(false);
      else closeContextMenu(true);
    };
    const onScroll = () => closeContextMenu();
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    window.addEventListener("scroll", onScroll, true);
    onCleanup(() => {
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("scroll", onScroll, true);
      clearLongPress();
      window.clearTimeout(menuTimer);
    });
  });

  function captureTitleMotion(
    sessionId: string,
    el: HTMLElement | undefined,
    keyboard: boolean,
  ) {
    if (!el) return;
    const rect = el.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;
    const style = window.getComputedStyle(el);
    captureSessionTitleTransition({
      sessionId,
      title: el.dataset.sessionTitle ?? el.textContent ?? "",
      rect,
      fontSize: Number.parseFloat(style.fontSize),
      keyboard,
    });
  }

  async function beginRename(item: SessionSummaryView) {
    if (item.id !== currentId()) {
      await switchSession(item.id);
      if (currentId() !== item.id) {
        return;
      }
    }
    const initial = store.snapshot?.session.title ?? item.title ?? "";
    skipBlurCommit = false;
    setOriginalTitle(initial);
    setTitleDraft(initial);
    setEditingSessionId(item.id);
  }

  function cancelRename(restoreFocus = false) {
    const id = editingSessionId();
    skipBlurCommit = true;
    setEditingSessionId(null);
    if (restoreFocus && id) {
      queueMicrotask(() => {
        listRef
          ?.querySelector<HTMLButtonElement>(`[data-session-trigger="${CSS.escape(id)}"]`)
          ?.focus({ preventScroll: true });
      });
    }
  }

  async function commitRename(restoreFocus = false) {
    const sessionId = editingSessionId();
    const instanceId = store.snapshot?.instance_id;
    const next = titleDraft().trim();
    if (!sessionId || renaming()) return;
    if (!next || next === originalTitle().trim()) {
      cancelRename(restoreFocus);
      return;
    }
    skipBlurCommit = true;
    setRenaming(true);
    try {
      const ok = await renameSession(sessionId, next);
      if (store.snapshot?.instance_id !== instanceId) return;
      if (ok) {
        setEditingSessionId(null);
        if (restoreFocus) {
          queueMicrotask(() => {
            listRef
              ?.querySelector<HTMLButtonElement>(
                `[data-session-trigger="${CSS.escape(sessionId)}"]`,
              )
              ?.focus({ preventScroll: true });
          });
        }
      } else {
        skipBlurCommit = false;
      }
    } finally {
      if (store.snapshot?.instance_id === instanceId) setRenaming(false);
    }
  }

  async function submitRename(e: Event) {
    e.preventDefault();
    await commitRename(true);
  }

  return (
    <div class="flex h-full flex-col bg-[var(--bg-sidebar)] text-[var(--text-primary)]">
      <div class="px-3 pb-2.5 pt-3">
        <div class="flex items-center justify-between gap-2 px-0.5">
          <div data-workspace-anchor class="flex min-w-0 flex-1 items-center gap-2">
            <img
              src="/icon.svg"
              alt="letcode"
              class="h-7 w-7 shrink-0 rounded-lg border border-[var(--border-subtle)]"
            />
            <WorkspaceSwitcher onSwitch={props.onCloseMobile} />
          </div>

          <Show when={props.onCollapseDesktop}>
            <button
              type="button"
              onClick={props.onCollapseDesktop}
              title={t("sidebar.collapse")}
              aria-label={t("sidebar.collapse")}
              class="press-scale hidden h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] lg:flex"
            >
              <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4">
                <rect x="2.75" y="3.75" width="14.5" height="12.5" rx="2.5" />
                <path d="M7.5 3.75v12.5" />
              </svg>
            </button>
          </Show>

          <Show when={props.onCloseMobile}>
            <button
              type="button"
              onClick={props.onCloseMobile}
              aria-label={t("sidebar.close")}
              class="press-scale flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] lg:hidden"
            >
              <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
              </svg>
            </button>
          </Show>
        </div>

        <button
          type="button"
          ref={newSessionButton}
          disabled={!workspaceRunning() || store.workspaceTransition || !!store.sessionTransition}
          onClick={() => {
            if (store.sessionTransition) return;
            void startNewSession();
            props.onCloseMobile?.();
          }}
          class="press-scale mt-3 flex w-full items-center justify-center gap-1.5 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 py-2 font-mono text-[12px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)] hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
        >
          <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4 text-[var(--accent)]">
            <path d="M10.75 4.75a.75.75 0 0 0-1.5 0v4.5h-4.5a.75.75 0 0 0 0 1.5h4.5v4.5a.75.75 0 0 0 1.5 0v-4.5h4.5a.75.75 0 0 0 0-1.5h-4.5v-4.5Z" />
          </svg>
          <Show when={store.sessionTransition?.kind === "create"}>
            <span class="h-3.5 w-3.5 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
          </Show>
          <span>{t("sidebar.newSession")}</span>
        </button>

        <Show when={store.sessions.length > 0}>
          <div class="relative mt-2">
            <svg
              viewBox="0 0 20 20"
              fill="none"
              stroke="currentColor"
              stroke-width="1.6"
              class="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-[var(--text-muted)]"
            >
              <circle cx="9" cy="9" r="5.5" />
              <path stroke-linecap="round" d="m13.2 13.2 3.3 3.3" />
            </svg>
            <input
              type="text"
              value={query()}
              onInput={(e) => setQuery(e.currentTarget.value)}
              placeholder={t("sidebar.searchPlaceholder")}
              aria-label={t("sidebar.searchPlaceholder")}
              class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] py-1.5 pl-8 pr-7 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
            />
            <Show when={query().length > 0}>
              <button
                type="button"
                onClick={() => setQuery("")}
                aria-label={t("sidebar.clearSearch")}
                class="absolute right-2 top-1/2 -translate-y-1/2 rounded p-0.5 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
              >
                <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3">
                  <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                </svg>
              </button>
            </Show>
          </div>
        </Show>
      </div>

      <div ref={listRef} class="flex-1 overflow-y-auto px-2 pb-3 pt-1">
        <Show
          when={store.sessions.length > 0}
          fallback={
            <Show
              when={!store.workspaceTransition}
              fallback={
                <div class="flex items-center justify-center gap-2 px-3 py-6 text-xs text-[var(--text-muted)]">
                  <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                  <span>{t("messages.loading")}</span>
                </div>
              }
            >
              <div class="px-3 py-6 text-center text-xs text-[var(--text-muted)]">
                {workspaceRunning() ? t("sidebar.empty") : t("workspace.inactiveSessions")}
              </div>
            </Show>
          }
        >
          <Show
            when={filteredGroups().length > 0}
            fallback={
              <div class="px-3 py-6 text-center text-xs text-[var(--text-muted)]">
                {t("sidebar.noMatches")}
              </div>
            }
          >
            <div class="space-y-3.5">
              <Index each={filteredGroups()}>
                {(group) => (
                  <div>
                    <div class="flex items-center gap-2 px-2 pb-1.5 font-mono text-[10px] font-medium uppercase tracking-[0.04em] text-[var(--text-muted)]">
                      <span>{t(group().labelKey)}</span>
                      <span class="h-px flex-1 bg-[var(--border-subtle)]" aria-hidden="true" />
                    </div>
                    <div class="space-y-0.5">
                      <For each={group().items}>
                        {(item) => {
                          let titleEl: HTMLSpanElement | undefined;
                          const isActive = () => item.id === currentId();
                          const isEditing = () => editingSessionId() === item.id;
                          const isTargetPending = () =>
                            store.sessionTransition?.kind === "switch" &&
                            store.sessionTransition.sessionId === item.id;
                          const itemStatus = () =>
                            isActive()
                              ? (store.snapshot?.session.status ?? "idle")
                              : (item.status ?? "idle");
                          const isItemBusy = () => itemStatus() !== "idle";
                          const pendingCount = () =>
                            isActive()
                              ? (store.snapshot?.pending_permissions.length ?? 0) +
                                (store.snapshot?.pending_questions.length ?? 0)
                              : (item.pending_permissions_count ?? 0) +
                                (item.pending_questions_count ?? 0);
                          return (
                            <div
                              data-session-row
                              onContextMenu={(event) => {
                                event.preventDefault();
                                openContextMenu(event.clientX, event.clientY, item);
                              }}
                              onTouchStart={(event) => handleItemTouchStart(event, item)}
                              onTouchMove={clearLongPress}
                              on:touchend={(event) => {
                                clearLongPress();
                                if (!longPressOpened) return;
                                longPressOpened = false;
                                if (event.cancelable) event.preventDefault();
                                suppressClickUntil = performance.now() + 700;
                              }}
                              onTouchCancel={clearLongPress}
                              data-active={isActive()}
                              class={`terminal-session-row relative rounded-lg px-2.5 py-2 transition ${
                                isEditing()
                                  ? "bg-[var(--bg-surface)] text-[var(--text-primary)] ring-1 ring-inset ring-[var(--border-strong)]"
                                  : isActive() || isTargetPending()
                                    ? "bg-[var(--session-active-bg)] text-[var(--session-active-fg)]"
                                    : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              <Show
                                when={isEditing()}
                                fallback={
                                  <div class="flex items-center justify-between gap-1.5">
                                    <button
                                      type="button"
                                      data-session-trigger={item.id}
                                      aria-haspopup="menu"
                                      onKeyDown={(event) => {
                                        if (event.key === "F2") {
                                          event.preventDefault();
                                          void beginRename(item);
                                          return;
                                        }
                                        if (event.key !== "ContextMenu" && !(event.shiftKey && event.key === "F10")) return;
                                        event.preventDefault();
                                        const rect = event.currentTarget.getBoundingClientRect();
                                        openContextMenu(rect.left, rect.bottom, item);
                                      }}
                                      onClick={(event) => {
                                        if (performance.now() < suppressClickUntil) {
                                          return;
                                        }
                                        if (!isActive()) {
                                          captureTitleMotion(item.id, titleEl, event.detail === 0);
                                          void switchSession(item.id);
                                        }
                                        props.onCloseMobile?.();
                                      }}
                                      class="min-w-0 flex-1 text-left"
                                      aria-busy={isTargetPending()}
                                    >
                                      <div class="flex items-center gap-1.5">
                                        <Show when={isActive() || isTargetPending()}>
                                          <span class="shrink-0 font-mono text-[11px] font-bold" aria-hidden="true">
                                            &gt;
                                          </span>
                                        </Show>
                                        <Show when={isTargetPending() || isItemBusy()}>
                                          <span class="h-2.5 w-2.5 shrink-0 animate-spin rounded-full border-[1.5px] border-current/25 border-t-current" />
                                        </Show>
                                        <SessionTitle
                                          ref={(el) => {
                                            titleEl = el;
                                          }}
                                          sessionId={item.id}
                                          title={item.title}
                                          placeholder={t("sidebar.untitled")}
                                          class="text-[12.5px] font-medium leading-snug"
                                        />
                                        <Show when={!isActive() && pendingCount() > 0}>
                                          <span class="ml-auto shrink-0 rounded-full border border-[var(--warn-border)] bg-[var(--warn-soft)] px-1.5 py-0.5 font-mono text-[10px] font-semibold leading-none text-[var(--warn)]">
                                            {pendingCount()}
                                          </span>
                                        </Show>
                                      </div>
                                      <div
                                        class={`mt-0.5 flex items-center gap-1.5 font-mono text-[10.5px] ${
                                          isActive() || isTargetPending()
                                            ? "text-[var(--session-active-muted)]"
                                            : "text-[var(--text-muted)]"
                                        }`}
                                      >
                                        <Show when={item.updated_at_ms}>
                                          <span class="truncate">
                                            {formatRelativeTime(item.updated_at_ms)}
                                          </span>
                                        </Show>
                                        <Show when={item.archived}>
                                          <span>· {t("sidebar.archived")}</span>
                                        </Show>
                                      </div>
                                    </button>

                                  </div>
                                }
                              >
                                <form onSubmit={submitRename} class="min-w-0">
                                  <div class="flex items-center gap-1.5">
                                    <Show when={isActive()}>
                                      <span class="shrink-0 font-mono text-[11px] font-bold text-[var(--text-muted)]" aria-hidden="true">
                                        &gt;
                                      </span>
                                    </Show>
                                    <input
                                      ref={(el) => {
                                        queueMicrotask(() => {
                                          if (!el.isConnected) return;
                                          el.focus({ preventScroll: true });
                                          el.select();
                                        });
                                      }}
                                      type="text"
                                      value={titleDraft()}
                                      disabled={renaming()}
                                      placeholder={t("sidebar.untitled")}
                                      aria-label={t("sidebar.rename")}
                                      onInput={(e) => setTitleDraft(e.currentTarget.value)}
                                      onBlur={() => {
                                        if (skipBlurCommit || renaming()) return;
                                        void commitRename(false);
                                      }}
                                      onKeyDown={(e) => {
                                        if (e.isComposing) {
                                          if (e.key === "Enter") e.preventDefault();
                                          return;
                                        }
                                        if (e.key === "Escape") {
                                          e.preventDefault();
                                          e.stopPropagation();
                                          cancelRename(true);
                                        }
                                      }}
                                      class="min-w-0 flex-1 bg-transparent p-0 text-[12.5px] font-medium leading-snug text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none disabled:opacity-60"
                                    />
                                    <Show
                                      when={!renaming()}
                                      fallback={
                                        <span class="h-3 w-3 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                                      }
                                    >
                                      <div class="flex shrink-0 items-center gap-0.5">
                                        <button
                                          type="submit"
                                          onMouseDown={(e) => e.preventDefault()}
                                          title={t("sidebar.save")}
                                          aria-label={t("sidebar.save")}
                                          class="press-scale flex h-5 w-5 items-center justify-center rounded text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                                        >
                                          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3 w-3">
                                            <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                                          </svg>
                                        </button>
                                        <button
                                          type="button"
                                          onMouseDown={(e) => e.preventDefault()}
                                          onClick={() => cancelRename(true)}
                                          title={t("sidebar.cancel")}
                                          aria-label={t("sidebar.cancel")}
                                          class="press-scale flex h-5 w-5 items-center justify-center rounded text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                                        >
                                          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3 w-3">
                                            <path stroke-linecap="round" d="m4.5 4.5 7 7m0-7-7 7" />
                                          </svg>
                                        </button>
                                      </div>
                                    </Show>
                                  </div>
                                  <div class="mt-0.5 flex items-center gap-1.5 font-mono text-[10.5px] text-[var(--text-muted)]">
                                    <Show when={item.updated_at_ms}>
                                      <span class="truncate">
                                        {formatRelativeTime(item.updated_at_ms)}
                                      </span>
                                    </Show>
                                    <Show when={item.archived}>
                                      <span>· {t("sidebar.archived")}</span>
                                    </Show>
                                  </div>
                                </form>
                              </Show>
                            </div>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                )}
              </Index>
            </div>
          </Show>
        </Show>
      </div>

      <div class="border-t border-[var(--border-subtle)] p-2.5">
        <div class="grid grid-cols-2 gap-1.5">
          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void undo()}
            title={t("sidebar.undo")}
            class="press-scale flex items-center justify-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
              <path stroke-linecap="round" stroke-linejoin="round" d="M3.5 6.5h6a3.5 3.5 0 1 1 0 7H8M6 4 3.5 6.5 6 9" />
            </svg>
            <span>{t("sidebar.undo")}</span>
          </button>

          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void redo()}
            title={t("sidebar.redo")}
            class="press-scale flex items-center justify-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
              <path stroke-linecap="round" stroke-linejoin="round" d="M12.5 6.5h-6a3.5 3.5 0 1 0 0 7H8M10 4l2.5 2.5L10 9" />
            </svg>
            <span>{t("sidebar.redo")}</span>
          </button>

        </div>
        <button
          type="button"
          disabled={!isIdle()}
          onClick={() => {
            props.onOpenHistory();
            props.onCloseMobile?.();
          }}
          class="press-scale mt-1.5 flex w-full items-center justify-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
        >
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
            <circle cx="4.5" cy="3.5" r="1.5" />
            <circle cx="4.5" cy="12.5" r="1.5" />
            <circle cx="11.5" cy="8" r="1.5" />
            <path stroke-linecap="round" d="M4.5 5v6M4.5 9.5c0-1.5 2-1.5 5.5-1.5" />
          </svg>
          <span>{t("history.title")}</span>
        </button>
      </div>

      <Show when={contextMenu()}>
        {(menu) => (
          <Portal>
            <div
              ref={menuRef}
              role="menu"
              data-sessions-overlay
              inert={contextMenuClosing()}
              aria-label={menuSession()?.title || t("sidebar.untitled")}
              onKeyDown={(event) => {
                if (event.key !== "ArrowDown" && event.key !== "ArrowUp") return;
                const items = [...event.currentTarget.querySelectorAll<HTMLButtonElement>("[role=menuitem]:not(:disabled)")]
                  .filter((button) => !button.closest("[inert]"));
                const index = items.indexOf(document.activeElement as HTMLButtonElement);
                event.preventDefault();
                items[(index + (event.key === "ArrowDown" ? 1 : -1) + items.length) % items.length]?.focus();
              }}
              onFocusOut={(event) => {
                if (event.relatedTarget instanceof Node && !event.currentTarget.contains(event.relatedTarget)) closeContextMenu();
              }}
              class={`fixed z-[70] min-w-[176px] origin-top-left overflow-hidden rounded-xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] p-1 shadow-[var(--shadow-popover)] ${contextMenuClosing() ? "anim-popover-out" : "anim-popover"}`}
              style={{ left: `${menu().x}px`, top: `${menu().y}px` }}
            >
              <div class="session-menu-pages">
                <div class="session-menu-actions" inert={confirmingDelete()}>
                    <button
                      type="button"
                      role="menuitem"
                      data-session-action="rename"
                      onClick={() => {
                        const item = menuSession();
                        if (item) void beginRename(item);
                        closeContextMenu();
                      }}
                      class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[12px] text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
                    >
                      <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5 text-[var(--text-muted)]">
                        <path d="M11.013 1.427a1.75 1.75 0 0 1 2.474 0l1.086 1.086a1.75 1.75 0 0 1 0 2.474l-8.61 8.61c-.21.21-.47.364-.756.445l-3.251.93a.75.75 0 0 1-.927-.928l.929-3.25c.081-.286.235-.547.445-.758l8.61-8.61Zm1.414 1.06a.25.25 0 0 0-.354 0L3.463 11.1a.25.25 0 0 0-.064.108l-.631 2.208 2.208-.63a.25.25 0 0 0 .108-.064l8.609-8.61a.25.25 0 0 0 0-.353l-1.086-1.086Z" />
                      </svg>
                      <span>{t("sidebar.rename")}</span>
                    </button>
                    <Show when={menu().sessionId === currentId()}>
                      <button
                        type="button"
                        role="menuitem"
                        data-session-action="deselect"
                        disabled={!!store.sessionTransition}
                        onClick={() => {
                          closeContextMenu();
                          deselectSession();
                        }}
                        class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[12px] text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-40"
                      >
                        <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
                          <path stroke-linecap="round" stroke-linejoin="round" d="M9 5H4v11h11v-5M10 10l6-6M11 4h5v5" />
                        </svg>
                        <span>{t("sidebar.deselect")}</span>
                      </button>
                      <button
                        type="button"
                        role="menuitem"
                        data-session-action="close"
                        disabled={!!store.sessionTransition}
                        onClick={() => {
                          closeContextMenu();
                          void closeSession();
                        }}
                        class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[12px] text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-40"
                      >
                        <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
                          <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
                        </svg>
                        <span>{t("sidebar.closeSession")}</span>
                      </button>
                    </Show>
                    <button
                      type="button"
                      role="menuitem"
                      data-session-action="delete"
                      disabled={!canDelete()}
                      onClick={() => showDeleteConfirmation(true)}
                      class="flex w-full items-center gap-2 rounded-lg px-2.5 py-2 text-left text-[12px] text-[var(--danger)] hover:bg-[var(--danger-soft)] disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent"
                    >
                      <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" class="h-3.5 w-3.5">
                        <path stroke-linecap="round" stroke-linejoin="round" d="M3 4.5h10M6 4.5V3.3a.8.8 0 0 1 .8-.8h2.4a.8.8 0 0 1 .8.8v1.2m-5.5 0 .6 8a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8" />
                      </svg>
                      <span>{t("sidebar.delete")}</span>
                    </button>
                </div>
                <div class="session-menu-confirm" inert={!confirmingDelete()}>
                  <button
                    type="button"
                    role="menuitem"
                    data-session-action="confirm"
                    disabled={!canDelete()}
                    onClick={() => void confirmDelete()}
                    class="block w-full rounded-lg px-2.5 py-2 text-left text-[12px] font-medium text-[var(--danger)] hover:bg-[var(--danger-soft)] disabled:opacity-40"
                  >
                    {t("sidebar.deleteConfirm")}
                  </button>
                  <button
                    type="button"
                    role="menuitem"
                    data-session-action="cancel"
                    onClick={() => showDeleteConfirmation(false)}
                    disabled={deletingId() === menu().sessionId}
                    class="block w-full rounded-lg px-2.5 py-2 text-left text-[12px] text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-40"
                  >
                    {t("sidebar.cancel")}
                  </button>
                </div>
              </div>
            </div>
          </Portal>
        )}
      </Show>
    </div>
  );
}
