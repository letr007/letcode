import { For, Show, createMemo } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";
import { useLeavingList } from "./useLeavingList";
import { TaskStatus } from "./TaskStatus";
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
      <span class="flex h-5 w-4 shrink-0 items-center justify-center text-[var(--text-muted)]">
        <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3">
          <path stroke-linecap="round" stroke-linejoin="round" d="M2.2 6.3 4.7 8.8 9.8 3.5" />
        </svg>
      </span>
    );
  }
  if (props.status === "in_progress") {
    return (
      <span class="flex h-5 w-4 shrink-0 items-center justify-center text-[var(--text-primary)]">
        <span class="h-3 w-3 animate-spin rounded-full motion-reduce:animate-none border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
      </span>
    );
  }
  if (props.status === "blocked") {
    return (
      <span class="flex h-5 w-4 shrink-0 items-center justify-center text-[var(--warn)]">
        <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
          <circle cx="8" cy="8" r="6" />
          <path stroke-linecap="round" d="M8 5v3m0 2.5v.1" />
        </svg>
      </span>
    );
  }
  if (props.status === "cancelled") {
    return (
      <span class="flex h-5 w-4 shrink-0 items-center justify-center text-[var(--text-muted)]">
        <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3">
          <path stroke-linecap="round" d="M3.2 3.2l5.6 5.6M8.8 3.2l-5.6 5.6" />
        </svg>
      </span>
    );
  }
  return (
    <span class="flex h-5 w-4 shrink-0 items-center justify-center">
      <span class="h-3 w-3 rounded-md border border-[var(--border-strong)]" />
    </span>
  );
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
          <div class="flex items-center justify-between gap-3 px-4 py-1 text-ui text-[var(--text-secondary)]">
            <div class="flex items-center gap-2">
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
                <rect x="2.25" y="2.25" width="11.5" height="11.5" rx="2.5" />
                <path stroke-linecap="round" stroke-linejoin="round" d="M5.2 8.2 7.1 10l3.7-4" />
              </svg>
              <span>{t("todo.empty")}</span>
            </div>
            <button
              type="button"
              onClick={() => props.onDismissEmpty()}
              aria-label={t("todo.close")}
              class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
                <path stroke-linecap="round" d="m4 4 8 8m0-8-8 8" />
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
            class="flex w-full items-center justify-between gap-3 px-4 py-2 text-left hover:bg-[var(--bg-surface-hover)]"
          >
            <div class="flex min-w-0 items-center gap-2">
              <svg
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                class="h-4 w-4 shrink-0 text-[var(--text-secondary)]"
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
                <span class="hidden text-meta text-[var(--text-muted)] sm:inline">
                  · {t("todo.allDone")}
                </span>
              </Show>
            </div>

            <div class="flex shrink-0 items-center gap-2">
              <div aria-hidden="true" class="hidden h-1 w-14 overflow-hidden rounded-full bg-[var(--border-subtle)] sm:block">
                <div
                  class="h-full origin-left rounded-full bg-[var(--text-secondary)] transition-transform duration-300 motion-reduce:transition-none"
                  style={{ transform: `scaleX(${stats().pct / 100})` }}
                />
              </div>
              <span class="text-meta tabular-nums text-[var(--text-secondary)]">
                {stats().completed}/{stats().total}
              </span>
              <svg
                viewBox="0 0 16 16"
                aria-hidden="true"
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                class={`h-4 w-4 shrink-0 text-[var(--text-muted)] transition-transform duration-200 motion-reduce:transition-none ${props.open ? "rotate-180" : ""}`}
              >
                <path stroke-linecap="round" stroke-linejoin="round" d="m4 10 4-4 4 4" />
              </svg>
            </div>
          </button>

          <div class="accordion-grid" data-open={props.open ? "true" : "false"} inert={!props.open}>
            <div class="accordion-inner">
              <div class="max-h-56 space-y-1 overflow-y-auto border-t border-[var(--border-subtle)] px-2 py-2">
                <For each={rendered()}>
                  {(item) => {
                    const active = () => item.status === "in_progress";
                    const muted = () =>
                      item.status === "completed" || item.status === "cancelled";
                    return (
                      <div
                        class={`${rendered.isLeaving(item) ? "list-item-leaving" : ""} flex items-start gap-2 rounded-lg px-2 py-1 text-ui ${
                          active() ? "bg-[var(--bg-surface-hover)]/70" : ""
                        }`}
                      >
                        <TodoStatusIcon status={item.status} />
                        <span
                          class={`min-w-0 flex-1 [overflow-wrap:anywhere] ${
                            muted()
                              ? "text-[var(--text-muted)] line-through"
                              : active()
                                ? "font-medium text-[var(--text-primary)]"
                                : "text-[var(--text-primary)]"
                          }`}
                        >
                          {item.content}
                        </span>
                        <TaskStatus status={item.status} />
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
