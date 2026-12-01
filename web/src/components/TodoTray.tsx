import { For, Show, createMemo } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";
import type { TodoItemView } from "../types";

interface TodoTrayProps {
  open: boolean;
  forceShowEmpty: boolean;
  onToggle: () => void;
  onDismissEmpty: () => void;
}

function TodoStatusIcon(props: { status: string }) {
  if (props.status === "completed") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-full bg-[var(--ok-soft)] text-[var(--ok)]">
        <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" class="h-2.5 w-2.5">
          <path stroke-linecap="round" stroke-linejoin="round" d="M2.5 6.3 4.8 8.6 9.5 3.6" />
        </svg>
      </span>
    );
  }
  if (props.status === "in_progress") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-full bg-[var(--accent-soft)]">
        <span class="h-2 w-2 animate-pulse rounded-full bg-[var(--accent)]" />
      </span>
    );
  }
  if (props.status === "blocked") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-full bg-[var(--warn-soft)] text-[10px] font-bold text-[var(--warn)]">
        !
      </span>
    );
  }
  if (props.status === "cancelled") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center rounded-full bg-[var(--border-subtle)] text-[var(--text-muted)]">
        <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" class="h-2.5 w-2.5">
          <path stroke-linecap="round" d="M3.5 3.5l5 5M8.5 3.5l-5 5" />
        </svg>
      </span>
    );
  }
  return (
    <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center">
      <span class="h-2.5 w-2.5 rounded-full border border-[var(--border-strong)]" />
    </span>
  );
}

function todoStatusLabel(status: string): string {
  switch (status) {
    case "in_progress":
      return t("todo.in_progress");
    case "blocked":
      return t("todo.blocked");
    case "completed":
      return t("todo.completed");
    case "cancelled":
      return t("todo.cancelled");
    default:
      return t("todo.pending");
  }
}

export function TodoTray(props: TodoTrayProps) {
  const todos = () => store.snapshot?.todos ?? [];

  const stats = createMemo(() => {
    const list = todos();
    let completed = 0;
    let inProgress = 0;
    let blocked = 0;
    let activeItem: TodoItemView | null = null;
    for (const item of list) {
      if (item.status === "completed") completed += 1;
      else if (item.status === "in_progress") {
        inProgress += 1;
        if (!activeItem) activeItem = item;
      } else if (item.status === "blocked") {
        blocked += 1;
      }
    }
    const total = list.length;
    const pct = total > 0 ? Math.round((completed / total) * 100) : 0;
    const allDone = total > 0 && completed === total;
    return { total, completed, inProgress, blocked, pct, allDone, activeItem };
  });

  const visible = () => todos().length > 0 || props.forceShowEmpty;

  return (
    <Show when={visible()}>
      <div class="shrink-0 px-3 pb-1.5 sm:px-5">
        <div class="mx-auto max-w-[760px]">
          <Show
            when={todos().length > 0}
            fallback={
              <div class="anim-fade-up flex items-center justify-between gap-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2 text-xs text-[var(--text-muted)]">
                <div class="flex items-center gap-2">
                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0">
                    <rect x="2.25" y="2.25" width="11.5" height="11.5" rx="2.5" />
                    <path stroke-linecap="round" stroke-linejoin="round" d="M5.2 8.2 7.1 10l3.7-4" />
                  </svg>
                  <span>{t("todo.empty")}</span>
                </div>
                <button
                  type="button"
                  onClick={() => props.onDismissEmpty()}
                  aria-label={t("todo.close")}
                  class="rounded-md p-1 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                    <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                  </svg>
                </button>
              </div>
            }
          >
            <div class="anim-fade-up overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
              <button
                type="button"
                onClick={() => props.onToggle()}
                aria-expanded={props.open}
                title={t("todo.toggle")}
                class="flex w-full items-center justify-between gap-3 px-3.5 py-2 text-left transition hover:bg-[var(--bg-surface-hover)]/60"
              >
                <div class="flex min-w-0 items-center gap-2">
                  <Show
                    when={stats().allDone}
                    fallback={
                      <span
                        class={`h-2 w-2 shrink-0 rounded-full ${
                          stats().inProgress > 0
                            ? "animate-pulse bg-[var(--accent)]"
                            : stats().blocked > 0
                              ? "bg-[var(--warn)]"
                              : "bg-[var(--text-muted)]/60"
                        }`}
                      />
                    }
                  >
                    <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.9" class="h-3 w-3 shrink-0 text-[var(--ok)]">
                      <path stroke-linecap="round" stroke-linejoin="round" d="M2.2 6.3 4.7 8.8 9.8 3.5" />
                    </svg>
                  </Show>

                  <span class="shrink-0 font-semibold text-[var(--text-primary)]">
                    {t("messages.todos")}
                  </span>

                  <Show when={!props.open && stats().activeItem}>
                    {(active) => (
                      <span class="hidden min-w-0 truncate text-[11.5px] text-[var(--text-secondary)] sm:inline">
                        · {active().content}
                      </span>
                    )}
                  </Show>

                  <Show when={!props.open && stats().allDone}>
                    <span class="hidden text-[11.5px] text-[var(--ok)] sm:inline">
                      · {t("todo.allDone")}
                    </span>
                  </Show>
                </div>

                <div class="flex shrink-0 items-center gap-2.5">
                  <div class="h-1.5 w-16 overflow-hidden rounded-full bg-[var(--border-subtle)]">
                    <div
                      class="h-full rounded-full bg-[var(--ok)] transition-all duration-300"
                      style={{ width: `${stats().pct}%` }}
                    />
                  </div>
                  <span class="font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
                    {stats().completed}/{stats().total}
                  </span>
                  <svg
                    viewBox="0 0 16 16"
                    fill="currentColor"
                    class={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform duration-200 ${
                      props.open ? "rotate-180" : ""
                    }`}
                  >
                    <path
                      fill-rule="evenodd"
                      d="M4.22 9.78a.75.75 0 0 0 1.06 0L8 7.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L8.53 5.47a.75.75 0 0 0-1.06 0L4.22 8.72a.75.75 0 0 0 0 1.06Z"
                      clip-rule="evenodd"
                    />
                  </svg>
                </div>
              </button>

              <div class="accordion-grid" data-open={props.open ? "true" : "false"}>
                <div class="accordion-inner">
                  <div class="max-h-[216px] space-y-1 overflow-y-auto border-t border-[var(--border-subtle)] px-2.5 py-2">
                    <For each={todos()}>
                      {(item) => {
                        const active = () => item.status === "in_progress";
                        const muted = () =>
                          item.status === "completed" || item.status === "cancelled";
                        return (
                          <div
                            class={`flex items-start gap-2.5 rounded-lg px-2 py-1.5 text-[12.5px] leading-snug transition ${
                              active() ? "bg-[var(--accent-soft)]/70" : ""
                            }`}
                          >
                            <TodoStatusIcon status={item.status} />
                            <span
                              class={`min-w-0 flex-1 break-words ${
                                muted()
                                  ? "text-[var(--text-muted)] line-through"
                                  : active()
                                    ? "font-medium text-[var(--text-primary)]"
                                    : "text-[var(--text-primary)]"
                              }`}
                            >
                              {item.content}
                            </span>
                            <span
                              class={`shrink-0 rounded px-1.5 py-0.5 text-[10.5px] font-medium ${
                                active()
                                  ? "text-[var(--accent)]"
                                  : item.status === "blocked"
                                    ? "text-[var(--warn)]"
                                    : item.status === "completed"
                                      ? "text-[var(--ok)]"
                                      : "text-[var(--text-muted)]"
                              }`}
                            >
                              {todoStatusLabel(item.status)}
                            </span>
                          </div>
                        );
                      }}
                    </For>
                  </div>
                </div>
              </div>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
