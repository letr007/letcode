import { For, Show, createMemo, createSignal } from "solid-js";
import { type I18nKey, formatRelativeTime, t } from "../i18n";
import {
  compact,
  redo,
  removeSession,
  renameCurrentSession,
  startNewSession,
  store,
  switchSession,
  undo,
} from "../store";
import type { SessionSummaryView } from "../types";

interface SessionSidebarProps {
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
  const [editingTitle, setEditingTitle] = createSignal(false);
  const [titleDraft, setTitleDraft] = createSignal("");
  const [renaming, setRenaming] = createSignal(false);
  const [creating, setCreating] = createSignal(false);
  const [confirmDeleteId, setConfirmDeleteId] = createSignal<string | null>(null);
  const [deletingId, setDeletingId] = createSignal<string | null>(null);

  const isIdle = () => store.snapshot?.session.status === "idle";
  const currentId = () => store.snapshot?.session.id ?? "";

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

  function beginRename() {
    setTitleDraft(store.snapshot?.session.title ?? "");
    setEditingTitle(true);
  }

  async function submitRename(e: Event) {
    e.preventDefault();
    const next = titleDraft().trim();
    if (!next || renaming()) {
      setEditingTitle(false);
      return;
    }
    setRenaming(true);
    try {
      const ok = await renameCurrentSession(next);
      if (ok) {
        setEditingTitle(false);
      }
    } finally {
      setRenaming(false);
    }
  }

  return (
    <div class="flex h-full flex-col bg-[var(--bg-sidebar)] text-[var(--text-primary)]">
      <div class="px-3 pb-2.5 pt-3">
        <div class="flex items-center justify-between gap-2 px-0.5">
          <div class="flex min-w-0 items-center gap-2.5">
            <img
              src="/icon.svg"
              alt="letcode"
              class="h-7 w-7 shrink-0 rounded-lg border border-[var(--border-subtle)]"
            />
            <div class="min-w-0">
              <div class="truncate text-[13.5px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
                {store.snapshot?.workspace_name ?? "letcode"}
              </div>
              <div
                class="truncate font-mono text-[10.5px] text-[var(--text-muted)]"
                title={store.snapshot?.workspace_dir}
              >
                {store.snapshot?.workspace_dir ?? ""}
              </div>
            </div>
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
          disabled={creating()}
          onClick={async () => {
            if (creating()) return;
            setCreating(true);
            try {
              await startNewSession();
              props.onCloseMobile?.();
            } finally {
              setCreating(false);
            }
          }}
          class="press-scale mt-3 flex w-full items-center justify-center gap-1.5 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 py-2 text-[12.5px] font-medium text-[var(--text-primary)] hover:border-[var(--accent-border)] hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
        >
          <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4 text-[var(--accent)]">
            <path d="M10.75 4.75a.75.75 0 0 0-1.5 0v4.5h-4.5a.75.75 0 0 0 0 1.5h4.5v4.5a.75.75 0 0 0 1.5 0v-4.5h4.5a.75.75 0 0 0 0-1.5h-4.5v-4.5Z" />
          </svg>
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

      <div class="flex-1 overflow-y-auto px-2 pb-3 pt-1">
        <Show
          when={store.sessions.length > 0}
          fallback={
            <div class="px-3 py-6 text-center text-xs text-[var(--text-muted)]">
              {t("sidebar.empty")}
            </div>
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
              <For each={filteredGroups()}>
                {(group) => (
                  <div>
                    <div class="px-2.5 pb-1 text-[10.5px] font-medium tracking-[0.02em] text-[var(--text-muted)]">
                      {t(group.labelKey)}
                    </div>
                    <div class="space-y-0.5">
                      <For each={group.items}>
                        {(item) => {
                          const isActive = () => item.id === currentId();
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
                              class={`group relative rounded-xl px-2.5 py-2 transition ${
                                isActive()
                                  ? "bg-[var(--bg-surface)] text-[var(--text-primary)]"
                                  : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)]/75 hover:text-[var(--text-primary)]"
                              }`}
                            >
                              <Show when={isActive()}>
                                <span class="absolute bottom-2.5 left-0 top-2.5 w-[2px] rounded-full bg-[var(--text-primary)]" />
                              </Show>

                              <Show
                                when={isActive() && editingTitle()}
                                fallback={
                                  <div class="flex items-center justify-between gap-1.5">
                                    <button
                                      type="button"
                                      onClick={() => {
                                        if (!isActive()) {
                                          void switchSession(item.id);
                                        }
                                        props.onCloseMobile?.();
                                      }}
                                      class="min-w-0 flex-1 text-left"
                                    >
                                      <div class="flex items-center gap-1.5">
                                        <Show when={isItemBusy()}>
                                          <span class="h-2.5 w-2.5 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                                        </Show>
                                        <span class="truncate text-[12.5px] font-medium leading-snug">
                                          {item.title || t("sidebar.untitled")}
                                        </span>
                                        <Show when={!isActive() && pendingCount() > 0}>
                                          <span class="ml-auto shrink-0 rounded-full border border-[var(--warn-border)] bg-[var(--warn-soft)] px-1.5 py-0.5 font-mono text-[10px] font-semibold leading-none text-[var(--warn)]">
                                            {pendingCount()}
                                          </span>
                                        </Show>
                                      </div>
                                      <div class="mt-0.5 flex items-center gap-1.5 text-[10.5px] text-[var(--text-muted)]">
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

                                    <Show
                                      when={isActive()}
                                      fallback={
                                        <Show when={!isItemBusy()}>
                                          <Show
                                            when={confirmDeleteId() === item.id}
                                            fallback={
                                              <button
                                                type="button"
                                                onClick={(e) => {
                                                  e.stopPropagation();
                                                  setConfirmDeleteId(item.id);
                                                }}
                                                title={t("sidebar.delete")}
                                                aria-label={t("sidebar.delete")}
                                                class="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] opacity-0 transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] group-hover:opacity-100 focus:opacity-100"
                                              >
                                                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" class="h-3.5 w-3.5">
                                                  <path stroke-linecap="round" stroke-linejoin="round" d="M3 4.5h10M6 4.5V3.3a.8.8 0 0 1 .8-.8h2.4a.8.8 0 0 1 .8.8v1.2m-5.5 0 .6 8a1 1 0 0 0 1 .9h3.8a1 1 0 0 0 1-.9l.6-8" />
                                                </svg>
                                              </button>
                                            }
                                          >
                                            <div class="flex shrink-0 items-center gap-1">
                                              <button
                                                type="button"
                                                disabled={deletingId() === item.id}
                                                onClick={async (e) => {
                                                  e.stopPropagation();
                                                  setDeletingId(item.id);
                                                  try {
                                                    await removeSession(item.id);
                                                  } finally {
                                                    setDeletingId(null);
                                                    setConfirmDeleteId(null);
                                                  }
                                                }}
                                                class="rounded-md bg-[var(--danger-soft)] px-1.5 py-0.5 text-[10.5px] font-medium text-[var(--danger)] hover:opacity-90 disabled:opacity-50"
                                              >
                                                {t("sidebar.deleteConfirm")}
                                              </button>
                                              <button
                                                type="button"
                                                onClick={(e) => {
                                                  e.stopPropagation();
                                                  setConfirmDeleteId(null);
                                                }}
                                                class="rounded-md px-1.5 py-0.5 text-[10.5px] text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                                              >
                                                {t("sidebar.cancel")}
                                              </button>
                                            </div>
                                          </Show>
                                        </Show>
                                      }
                                    >
                                      <button
                                        type="button"
                                        onClick={beginRename}
                                        title={t("sidebar.rename")}
                                        aria-label={t("sidebar.rename")}
                                        class="flex h-6 w-6 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] opacity-0 transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] group-hover:opacity-100 focus:opacity-100"
                                      >
                                        <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3">
                                          <path d="M11.013 1.427a1.75 1.75 0 0 1 2.474 0l1.086 1.086a1.75 1.75 0 0 1 0 2.474l-8.61 8.61c-.21.21-.47.364-.756.445l-3.251.93a.75.75 0 0 1-.927-.928l.929-3.25c.081-.286.235-.547.445-.758l8.61-8.61Zm1.414 1.06a.25.25 0 0 0-.354 0L3.463 11.1a.25.25 0 0 0-.064.108l-.631 2.208 2.208-.63a.25.25 0 0 0 .108-.064l8.609-8.61a.25.25 0 0 0 0-.353l-1.086-1.086Z" />
                                        </svg>
                                      </button>
                                    </Show>
                                  </div>
                                }
                              >
                                <form onSubmit={submitRename} class="flex items-center gap-1.5">
                                  <input
                                    type="text"
                                    autofocus
                                    value={titleDraft()}
                                    onInput={(e) => setTitleDraft(e.currentTarget.value)}
                                    onKeyDown={(e) => {
                                      if (e.key === "Escape") {
                                        setEditingTitle(false);
                                      }
                                    }}
                                    class="min-w-0 flex-1 rounded-lg border border-[var(--accent-border)] bg-[var(--bg-input)] px-2 py-1 text-xs text-[var(--text-primary)] focus:outline-none"
                                  />
                                  <button
                                    type="submit"
                                    disabled={renaming()}
                                    class="rounded-lg bg-[var(--accent)] px-2 py-1 text-[11px] font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
                                  >
                                    {t("sidebar.save")}
                                  </button>
                                </form>
                              </Show>
                            </div>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </Show>
      </div>

      <div class="border-t border-[var(--border-subtle)] p-2.5">
        <div class="grid grid-cols-3 gap-1.5">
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

          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void compact()}
            title={t("sidebar.compact")}
            class="press-scale flex items-center justify-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
              <path stroke-linecap="round" stroke-linejoin="round" d="M3 4.5h10M4.5 8h7M6 11.5h4" />
            </svg>
            <span>{t("sidebar.compact")}</span>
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
    </div>
  );
}
