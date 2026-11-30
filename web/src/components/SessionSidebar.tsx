import { For, Show, createSignal } from "solid-js";
import { formatRelativeTime, t } from "../i18n";
import {
  compact,
  redo,
  renameCurrentSession,
  startNewSession,
  store,
  switchSession,
  undo,
} from "../store";

interface SessionSidebarProps {
  onCloseMobile?: () => void;
}

export function SessionSidebar(props: SessionSidebarProps) {
  const [editingTitle, setEditingTitle] = createSignal(false);
  const [titleDraft, setTitleDraft] = createSignal("");
  const [renaming, setRenaming] = createSignal(false);

  const isIdle = () => store.snapshot?.session.status === "idle";
  const currentId = () => store.snapshot?.session.id ?? "";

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
      <div class="px-3.5 pb-3 pt-3.5">
        <div class="flex items-center justify-between gap-2">
          <div class="flex min-w-0 items-center gap-2.5">
            <img
              src="/icon.svg"
              alt="letcode"
              class="h-7 w-7 shrink-0 rounded-lg border border-[var(--border-subtle)]"
            />
            <div class="min-w-0">
              <div class="truncate text-[13.5px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
                {store.snapshot?.workspace_name ?? "letcode"}
              </div>
              <div
                class="truncate font-mono text-[11px] text-[var(--text-muted)]"
                title={store.snapshot?.workspace_dir}
              >
                {store.snapshot?.workspace_dir ?? ""}
              </div>
            </div>
          </div>

          <Show when={props.onCloseMobile}>
            <button
              type="button"
              onClick={props.onCloseMobile}
              aria-label={t("sidebar.close")}
              class="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] lg:hidden"
            >
              <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
              </svg>
            </button>
          </Show>
        </div>

        <button
          type="button"
          disabled={!isIdle()}
          onClick={() => {
            void startNewSession();
            props.onCloseMobile?.();
          }}
          class="mt-3.5 flex w-full items-center justify-center gap-2 rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 py-2 text-[13px] font-medium text-[var(--text-primary)] transition hover:border-[var(--accent-border)] hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
        >
          <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4 text-[var(--accent)]">
            <path d="M10.75 4.75a.75.75 0 0 0-1.5 0v4.5h-4.5a.75.75 0 0 0 0 1.5h4.5v4.5a.75.75 0 0 0 1.5 0v-4.5h4.5a.75.75 0 0 0 0-1.5h-4.5v-4.5Z" />
          </svg>
          <span>{t("sidebar.newSession")}</span>
        </button>
      </div>

      <div class="flex-1 overflow-y-auto px-2.5 pb-3 pt-1">
        <div class="px-2 pb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
          {t("sidebar.sessions")}
        </div>

        <Show
          when={store.sessions.length > 0}
          fallback={
            <div class="px-2 py-4 text-xs text-[var(--text-muted)]">
              {t("sidebar.empty")}
            </div>
          }
        >
          <div class="space-y-0.5">
            <For each={store.sessions}>
              {(item) => {
                const isActive = () => item.id === currentId();
                return (
                  <div
                    class={`group relative rounded-xl px-2.5 py-2 transition ${
                      isActive()
                        ? "bg-[var(--bg-surface)] text-[var(--text-primary)]"
                        : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)]/70 hover:text-[var(--text-primary)]"
                    }`}
                  >
                    <Show when={isActive()}>
                      <span class="absolute left-0 top-2.5 bottom-2.5 w-[2.5px] rounded-full bg-[var(--accent)]" />
                    </Show>

                    <Show
                      when={isActive() && editingTitle()}
                      fallback={
                        <div class="flex items-center justify-between gap-1.5">
                          <button
                            type="button"
                            disabled={!isIdle() && !isActive()}
                            onClick={() => {
                              if (!isActive()) {
                                void switchSession(item.id);
                              }
                              props.onCloseMobile?.();
                            }}
                            class="min-w-0 flex-1 text-left disabled:cursor-not-allowed disabled:opacity-55"
                          >
                            <div class="truncate text-[13px] font-medium leading-snug">
                              {item.title || t("sidebar.untitled")}
                            </div>
                            <div class="mt-0.5 flex items-center gap-1.5 text-[11px] text-[var(--text-muted)]">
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

                          <Show when={isActive()}>
                            <button
                              type="button"
                              onClick={beginRename}
                              title={t("sidebar.rename")}
                              aria-label={t("sidebar.rename")}
                              class="flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] opacity-75 transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] hover:opacity-100"
                            >
                              <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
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
                          class="rounded-lg bg-[var(--accent)] px-2.5 py-1 text-[11px] font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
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
        </Show>
      </div>

      <div class="border-t border-[var(--border-subtle)] p-2.5">
        <div class="grid grid-cols-3 gap-1.5">
          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void undo()}
            title={t("sidebar.undo")}
            class="flex items-center justify-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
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
            class="flex items-center justify-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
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
            class="flex items-center justify-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1.5 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
              <path stroke-linecap="round" stroke-linejoin="round" d="M3 4.5h10M4.5 8h7M6 11.5h4" />
            </svg>
            <span>{t("sidebar.compact")}</span>
          </button>
        </div>
      </div>
    </div>
  );
}
