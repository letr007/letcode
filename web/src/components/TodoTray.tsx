import { For, Show, createMemo } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";
import { useLeavingList } from "./useLeavingList";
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
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center text-[var(--text-muted)]">
        <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3 w-3">
          <path stroke-linecap="round" stroke-linejoin="round" d="M2.2 6.3 4.7 8.8 9.8 3.5" />
        </svg>
      </span>
    );
  }
  if (props.status === "in_progress") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center text-[var(--text-primary)]">
        <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
      </span>
    );
  }
  if (props.status === "blocked") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center font-mono text-[11px] font-bold text-[var(--warn)]">
        !
      </span>
    );
  }
  if (props.status === "cancelled") {
    return (
      <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center text-[var(--text-muted)]">
        <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.6" class="h-2.5 w-2.5">
          <path stroke-linecap="round" d="M3.2 3.2l5.6 5.6M8.8 3.2l-5.6 5.6" />
        </svg>
      </span>
    );
  }
  return (
    <span class="mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center">
      <span class="h-2.5 w-2.5 rounded-[2.5px] border border-[var(--border-strong)]" />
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
  const rendered = useLeavingList(todos, (item) => item.id);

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

  const visible = () => rendered().length > 0 || props.forceShowEmpty;

  return (
    <Show when={visible()}>
      <Show
        when={rendered().length > 0}
        fallback={
          <div class="flex items-center justify-between gap-3 px-3.5 py-2 text-xs text-[var(--text-muted)]">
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
        <div class="text-ui">
          <button
            type="button"
            onClick={() => props.onToggle()}
            aria-expanded={props.open}
            title={t("todo.toggle")}
            class="flex w-full items-center justify-between gap-3 px-3.5 py-2 text-left transition hover:bg-[var(--bg-surface-hover)]/60"
          >
            <div class="flex min-w-0 items-center gap-2">
              <svg
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                class="h-3.5 w-3.5 shrink-0 text-[var(--text-secondary)]"
              >
                <rect x="2.25" y="2.25" width="11.5" height="11.5" rx="2.5" />
                <path stroke-linecap="round" stroke-linejoin="round" d="M5.2 8.2 7.1 10l3.7-4" />
              </svg>

              <span class="shrink-0 font-medium text-[var(--text-primary)]">
                {t("messages.todos")}
              </span>

              <Show when={!props.open && stats().activeItem}>
                {(active) => (
                  <span class="min-w-0 truncate text-meta text-[var(--text-secondary)]">
                    · {active().content}
                  </span>
                )}
              </Show>

              <Show when={!props.open && stats().allDone}>
                <span class="hidden text-[11.5px] text-[var(--text-muted)] sm:inline">
                  · {t("todo.allDone")}
                </span>
              </Show>
            </div>

            <div class="flex shrink-0 items-center gap-2.5">
              <div class="h-1 w-14 overflow-hidden rounded-full bg-[var(--border-subtle)]">
                <div
                  class={`h-full origin-left rounded-full transition-transform duration-300 motion-reduce:transition-none ${stats().allDone ? "bg-[var(--ok)]" : "bg-[var(--text-secondary)]"}`}
                  style={{ transform: `scaleX(${stats().pct / 100})` }}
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
              <div class="max-h-[216px] space-y-0.5 overflow-y-auto border-t border-[var(--border-subtle)] px-2.5 py-2">
                <For each={rendered()}>
                  {(item) => {
                    const active = () => item.status === "in_progress";
                    const muted = () =>
                      item.status === "completed" || item.status === "cancelled";
                    return (
                      <div
                        class={`${rendered.isLeaving(item) ? "list-item-leaving" : ""} flex items-start gap-2.5 rounded-md px-2 py-1 text-[12.5px] leading-snug transition ${
                          active() ? "bg-[var(--bg-surface-hover)]/70" : ""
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
                          class={`shrink-0 font-mono text-[10.5px] ${
                            active()
                              ? "text-[var(--text-primary)]"
                              : item.status === "blocked"
                                ? "text-[var(--warn)]"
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
    </Show>
  );
}
