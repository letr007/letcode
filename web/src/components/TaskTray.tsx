import { For, Show } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";

export function TaskTray() {
  const tasks = () => store.snapshot?.tasks ?? [];

  return (
    <Show when={tasks().length > 0}>
      <div class="shrink-0 px-4 py-2 sm:px-6">
        <details class="mx-auto max-w-[780px] text-xs" open>
          <summary class="cursor-pointer py-1 font-medium text-[var(--text-secondary)]">
            {t("tasks.running", { count: tasks().length })}
          </summary>
          <div class="max-h-40 overflow-y-auto divide-y divide-[var(--border-subtle)]">
            <For each={tasks()}>
              {(task) => (
                <details class="py-2">
                  <summary class="cursor-pointer break-words text-[var(--text-primary)]">
                    <span class="mr-2 text-[var(--text-muted)]">
                      {task.kind === "subagent"
                        ? `${t("tasks.subagent")} · ${task.name}`
                        : t("tasks.shell")}
                    </span>
                    {task.title}
                  </summary>
                  <pre class="mt-2 whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
                    {task.detail}
                  </pre>
                </details>
              )}
            </For>
          </div>
        </details>
      </div>
    </Show>
  );
}
