import { For, Show, createSignal } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";

export function TaskTray() {
  const [open, setOpen] = createSignal(true);
  const [expandedIds, setExpandedIds] = createSignal<Record<string, boolean>>({});
  const tasks = () => store.snapshot?.tasks ?? [];

  function toggleTask(id: string) {
    setExpandedIds((prev) => ({ ...prev, [id]: !prev[id] }));
  }

  return (
    <Show when={tasks().length > 0}>
      <div class="shrink-0 px-3 pb-1.5 sm:px-5">
        <div class="mx-auto max-w-[760px]">
          <div class="anim-fade-up overflow-hidden rounded-xl border border-[var(--accent-border)]/70 bg-[var(--bg-surface)] text-xs">
            <button
              type="button"
              onClick={() => setOpen((v) => !v)}
              aria-expanded={open()}
              class="flex w-full items-center justify-between gap-3 px-3.5 py-2 text-left transition hover:bg-[var(--bg-surface-hover)]/60"
            >
              <div class="flex min-w-0 items-center gap-2">
                <span class="h-2 w-2 shrink-0 animate-pulse rounded-full bg-[var(--accent)]" />
                <span class="font-semibold text-[var(--text-primary)]">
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
                  <For each={tasks()}>
                    {(task) => {
                      const isExpanded = () => Boolean(expandedIds()[task.id]);
                      return (
                        <div>
                          <button
                            type="button"
                            onClick={() => toggleTask(task.id)}
                            class="flex w-full items-center justify-between gap-2.5 px-3.5 py-2 text-left transition hover:bg-[var(--bg-surface-hover)]/50"
                          >
                            <div class="flex min-w-0 items-center gap-2">
                              <span class="shrink-0 rounded bg-[var(--accent-soft)] px-1.5 py-0.5 font-mono text-[10px] font-medium text-[var(--accent)]">
                                {task.kind === "subagent"
                                  ? `${t("tasks.subagent")} · ${task.name}`
                                  : t("tasks.shell")}
                              </span>
                              <span class="truncate text-[12px] text-[var(--text-primary)]">
                                {task.title}
                              </span>
                            </div>
                            <svg
                              viewBox="0 0 16 16"
                              fill="currentColor"
                              class={`h-3.5 w-3.5 shrink-0 text-[var(--text-muted)] transition-transform duration-200 ${
                                isExpanded() ? "rotate-90" : ""
                              }`}
                            >
                              <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                            </svg>
                          </button>
                          <div class="accordion-grid" data-open={isExpanded() ? "true" : "false"}>
                            <div class="accordion-inner">
                              <pre class="border-t border-[var(--border-subtle)]/70 bg-[var(--bg-canvas)]/60 px-3.5 py-2 whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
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
        </div>
      </div>
    </Show>
  );
}
