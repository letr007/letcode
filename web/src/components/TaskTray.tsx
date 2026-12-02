import { For, Show, createSignal } from "solid-js";
import { setCommandOrigin } from "./commandOrigin";
import { t } from "../i18n";
import { store } from "../store";
import { useLeavingList } from "./useLeavingList";

interface TaskTrayProps {
  onInspectSubagent?: (childSessionId?: string | null) => void;
}

export function TaskTray(props: TaskTrayProps) {
  const [open, setOpen] = createSignal(true);
  const [expandedIds, setExpandedIds] = createSignal<Record<string, boolean>>({});
  const tasks = () => store.snapshot?.tasks ?? [];
  const rendered = useLeavingList(tasks, (task) => task.id);

  function toggleTask(id: string) {
    setExpandedIds((prev) => ({ ...prev, [id]: !prev[id] }));
  }

  return (
    <Show when={rendered().length > 0}>
      <div class="text-xs">
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open()}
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
              <rect x="2.25" y="2.75" width="11.5" height="10.5" rx="2" />
              <path stroke-linecap="round" stroke-linejoin="round" d="M5 6.5 7 8 5 9.5M8.5 9.5h2.5" />
            </svg>
            <span class="font-medium text-[var(--text-primary)]">
              {t("tasks.running", { count: tasks().length })}
            </span>
          </div>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform duration-200 ${
              open() ? "rotate-180" : ""
            }`}
          >
            <path
              fill-rule="evenodd"
              d="M4.22 9.78a.75.75 0 0 0 1.06 0L8 7.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L8.53 5.47a.75.75 0 0 0-1.06 0L4.22 8.72a.75.75 0 0 0 0 1.06Z"
              clip-rule="evenodd"
            />
          </svg>
        </button>

        <div class="accordion-grid" data-open={open() ? "true" : "false"}>
          <div class="accordion-inner">
            <div class="max-h-44 divide-y divide-[var(--border-subtle)] overflow-y-auto border-t border-[var(--border-subtle)]">
              <For each={rendered()}>
                {(task) => {
                  const isExpanded = () => Boolean(expandedIds()[task.id]);
                  return (
                    <div class={rendered.isLeaving(task) ? "list-item-leaving" : undefined}>
                      <div class="flex items-center justify-between gap-2 px-3.5 py-1.5 transition hover:bg-[var(--bg-surface-hover)]/50">
                        <button
                          type="button"
                          onClick={() => toggleTask(task.id)}
                          class="flex min-w-0 flex-1 items-center gap-2 text-left"
                        >
                          <span class="shrink-0 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-secondary)]">
                            {task.kind === "subagent" ? task.name : t("tasks.shell")}
                          </span>
                          <span class="truncate text-[12px] text-[var(--text-primary)]">
                            {task.title}
                          </span>
                        </button>
                        <div class="flex shrink-0 items-center gap-1.5">
                          <Show when={task.kind === "subagent"}>
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                setCommandOrigin(e.currentTarget.getBoundingClientRect());
                                props.onInspectSubagent?.(task.child_session_id ?? null);
                              }}
                              class="press-scale rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                            >
                              {t("tasks.inspect")}
                            </button>
                          </Show>
                          <button
                            type="button"
                            onClick={() => toggleTask(task.id)}
                            aria-label={task.title}
                            class="p-0.5 text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                          >
                            <svg
                              viewBox="0 0 16 16"
                              fill="currentColor"
                              class={`h-3.5 w-3.5 transition-transform duration-200 ${
                                isExpanded() ? "rotate-90" : ""
                              }`}
                            >
                              <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                            </svg>
                          </button>
                        </div>
                      </div>
                      <div class="accordion-grid" data-open={isExpanded() ? "true" : "false"}>
                        <div class="accordion-inner">
                          <pre class="border-t border-[var(--border-subtle)]/70 bg-[var(--bg-canvas)]/55 px-3.5 py-2 whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
                            {task.detail}
                          </pre>
                        </div>
                      </div>
                    </div>
                  );
                }}
              </For>
            </div>
          </div>
        </div>
      </div>
    </Show>
  );
}
