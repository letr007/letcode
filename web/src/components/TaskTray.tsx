import { For, Show, createEffect, createSignal } from "solid-js";
import { cancelTask } from "../api";
import type { RunningTaskView } from "../types";
import { setCommandOrigin } from "./commandOrigin";
import { t } from "../i18n";
import { store } from "../store";
import { useLeavingList } from "./useLeavingList";
import { TaskTime } from "./TimingLabel";

interface TaskTrayProps {
  onInspectSubagent?: (childSessionId?: string | null) => void;
}

export function TaskTray(props: TaskTrayProps) {
  const [open, setOpen] = createSignal(true);
  const [expandedIds, setExpandedIds] = createSignal<Record<string, boolean>>({});
  const tasks = () => store.snapshot?.tasks ?? [];
  const taskKey = (task: RunningTaskView) => JSON.stringify([task.kind, task.id, task.stop_id]);
  const rendered = useLeavingList(tasks, taskKey);
  const rows = () => rendered().filter((task) =>
    task.kind !== "subagent" || task.stop_id || !rendered.isLeaving(task),
  );
  const [requests, setRequests] = createSignal<Record<string, "pending" | "failed">>({});
  const instanceId = () => store.snapshot?.instance_id;
  const requestKey = (id: string | undefined, task: RunningTaskView) => JSON.stringify([id, task.kind, task.stop_id]);

  createEffect(() => {
    const id = instanceId();
    const active = new Set(tasks().filter((task) => task.status === "running").map((task) => requestKey(id, task)));
    setRequests((current) => Object.fromEntries(Object.entries(current).filter(([key]) => active.has(key))));
  });

  async function stopTask(task: RunningTaskView) {
    const id = instanceId();
    const sessionId = store.snapshot?.session.id;
    const target = task.stop_id;
    const key = requestKey(id, task);
    if (!id || !sessionId || !target || task.status !== "running" || rendered.isLeaving(task) || requests()[key] === "pending") return;
    setRequests((current) => ({ ...current, [key]: "pending" }));
    try {
      await cancelTask(task.kind, target, { session_id: sessionId, instance_id: id });
    } catch {
      if (instanceId() === id && tasks().some((item) => requestKey(id, item) === key && item.status === "running")) {
        setRequests((current) => ({ ...current, [key]: "failed" }));
      }
    }
  }

  function toggleTask(id: string) {
    setExpandedIds((prev) => ({ ...prev, [id]: !prev[id] }));
  }

  return (
    <Show when={rows().length > 0}>
      <div class="@container text-ui">
        <button
          type="button"
          onClick={() => setOpen((v) => !v)}
          aria-expanded={open()}
          class="flex w-full items-center justify-between gap-3 px-4 py-2 text-left hover:bg-[var(--bg-surface-hover)]"
        >
          <div class="flex min-w-0 items-center gap-2">
            <svg
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              stroke-width="1.5"
              aria-hidden="true"
              class="h-4 w-4 shrink-0 text-[var(--text-secondary)]"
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
            aria-hidden="true"
            fill="none"
            stroke="currentColor"
            stroke-width="1.5"
            class={`h-4 w-4 shrink-0 text-[var(--text-muted)] transition-transform duration-200 motion-reduce:transition-none ${open() ? "rotate-180" : ""}`}
          >
            <path stroke-linecap="round" stroke-linejoin="round" d="m4 10 4-4 4 4" />
          </svg>
        </button>

        <div class="accordion-grid" data-open={open() ? "true" : "false"} inert={!open()}>
          <div class="accordion-inner">
            <div class="max-h-44 divide-y divide-[var(--border-subtle)] overflow-y-auto border-t border-[var(--border-subtle)]">
              <For each={rows()}>
                {(task) => {
                  const isExpanded = () => Boolean(expandedIds()[taskKey(task)]);
                  const request = () => requests()[requestKey(instanceId(), task)];
                  const status = () => request() === "pending" && task.status === "running" ? "stopping" : task.status;
                  const toggle = () => toggleTask(taskKey(task));
                  return (
                    <div inert={rendered.isLeaving(task)} class={rendered.isLeaving(task) ? "list-item-leaving" : undefined}>
                      <div class="flex items-center gap-1 px-3 @md:gap-2 @md:py-1">
                        <button
                          type="button"
                          onClick={toggle}
                          aria-expanded={isExpanded()}
                          title={task.title}
                          class="flex min-h-8 min-w-0 flex-1 items-center gap-2 rounded-lg px-1 text-left hover:bg-[var(--bg-surface-hover)]"
                        >
                          <svg
                            aria-hidden="true"
                            viewBox="0 0 16 16"
                            fill="none"
                            stroke="currentColor"
                            stroke-width="1.5"
                            class={`h-4 w-4 shrink-0 text-[var(--text-muted)] transition-transform duration-200 motion-reduce:transition-none ${isExpanded() ? "rotate-90" : ""}`}
                          >
                            <path stroke-linecap="round" stroke-linejoin="round" d="m6 4 4 4-4 4" />
                          </svg>
                          <span class="flex min-w-0 flex-col @md:contents">
                            <span
                              class="shrink-0 truncate font-mono text-meta text-[var(--text-secondary)] @md:max-w-[40%]"
                              classList={{ "@max-md:sr-only": task.kind === "shell" }}
                              title={task.name}
                            >
                              {task.kind === "subagent" ? task.name : t("tasks.shell")}
                            </span>
                            <span class="truncate text-ui text-[var(--text-primary)]">
                              {task.title}
                            </span>
                          </span>
                        </button>
                        <div class="flex shrink-0 flex-wrap items-center gap-1">
                          <span class="flex flex-col items-end gap-x-2 px-1 tabular-nums @md:flex-row @md:items-center">
                            <span
                              role="status"
                              class="text-meta text-[var(--text-secondary)]"
                              classList={{ "@max-md:sr-only": status() === "running" }}
                            >
                              {t(`tasks.state.${status()}`)}
                            </span>
                            <TaskTime start={task.started_at_ms} />
                          </span>
                          <Show when={task.kind === "subagent"}>
                            <button
                              type="button"
                              onClick={(e) => {
                                e.stopPropagation();
                                setCommandOrigin(e.currentTarget.getBoundingClientRect());
                                props.onInspectSubagent?.(task.child_session_id ?? null);
                              }}
                              class="press-scale min-h-8 rounded-lg px-2 py-1 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                            >
                              {t("tasks.inspect")}
                            </button>
                          </Show>
                          <Show when={task.stop_id && !rendered.isLeaving(task)}>
                            <button
                              type="button"
                              aria-label={t("tasks.stop", { name: task.title })}
                              title={t("tasks.stop", { name: task.title })}
                              disabled={status() !== "running"}
                              onClick={() => void stopTask(task)}
                              class="press-scale grid h-8 w-8 place-items-center rounded-lg text-[var(--text-secondary)] enabled:hover:bg-[var(--danger-soft)] enabled:hover:text-[var(--danger)] disabled:opacity-50"
                            >
                              <Show when={status() === "stopping"} fallback={<svg viewBox="0 0 16 16" class="h-4 w-4" aria-hidden="true"><rect x="4" y="4" width="8" height="8" rx="1.25" fill="currentColor" /></svg>}>
                                <span class="h-3 w-3 animate-spin rounded-full border border-current border-t-transparent motion-reduce:animate-none" aria-hidden="true" />
                              </Show>
                            </button>
                          </Show>
                        </div>
                      </div>
                      <Show when={request() === "failed" && task.status === "running" && !rendered.isLeaving(task)}>
                        <p role="status" class="px-4 pb-2 text-meta text-[var(--danger)]">{t("tasks.stop_failed")}</p>
                      </Show>
                      <div class="accordion-grid" data-open={isExpanded() ? "true" : "false"} inert={!isExpanded()}>
                        <div class="accordion-inner">
                          <pre class="border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-4 py-2 font-mono text-meta whitespace-pre-wrap text-[var(--text-secondary)] [overflow-wrap:anywhere]">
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
