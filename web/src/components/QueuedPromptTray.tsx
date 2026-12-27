import { For, Show, createMemo, createSignal } from "solid-js";
import { t } from "../i18n";
import { queueRows, rowLabel } from "../session/queue";
import { cancelPrompt, store } from "../store";
import { useLeavingList } from "./useLeavingList";
import type { QueuedPromptView } from "../types";

export function QueuedPromptTray(props: { onEditQueued?: (prompt: QueuedPromptView) => void }) {
  const [open, setOpen] = createSignal(true);
  const [pendingIds, setPendingIds] = createSignal<Set<string>>(new Set());
  const queued = () => store.snapshot?.queued_prompts ?? [];
  const prompts = useLeavingList(queued, (item) => item.submission_id);
  const rows = createMemo(() => queueRows(store.snapshot?.pending_queue ?? [], prompts()));
  const count = () => queued().length + rows().filter((row) => "kind" in row).length;

  function setRowPending(id: string, active: boolean) {
    setPendingIds((prev) => {
      const next = new Set(prev);
      if (active) next.add(id);
      else next.delete(id);
      return next;
    });
  }

  async function handleCancel(id: string, edit = false) {
    if (pendingIds().has(id)) return;
    setRowPending(id, true);
    try {
      await cancelPrompt(id, edit ? props.onEditQueued : undefined);
    } finally {
      setRowPending(id, false);
    }
  }

  return (
    <Show when={rows().length > 0}>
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
              <circle cx="8" cy="8" r="5.5" />
              <path stroke-linecap="round" d="M8 5.2V8l2 1.2" />
            </svg>
            <span class="font-medium text-[var(--text-primary)]">
              {t("queue.title", { count: count() })}
            </span>
            <Show when={!open() && rows()[0]}>
              {(item) => (
                <span class="hidden min-w-0 truncate text-[11.5px] text-[var(--text-secondary)] sm:inline">
                  · {rowLabel(item())}
                </span>
              )}
            </Show>
          </div>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3.5 w-3.5 shrink-0 text-[var(--text-muted)] transition-transform duration-200 ${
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
              <For each={rows()}>
                {(item) => {
                  if ("kind" in item) {
                    return (
                      <div class="flex items-center gap-2 px-3.5 py-1.5 text-[12px]">
                        <span class="min-w-0 flex-1 truncate text-[var(--text-secondary)]" title={rowLabel(item)}>
                          {rowLabel(item)}
                        </span>
                        <Show when={item.kind !== "peer"}>
                          <span class="shrink-0 text-[10.5px] text-[var(--text-muted)]">{t("queue.pending")}</span>
                        </Show>
                      </div>
                    );
                  }
                  const busy = () => pendingIds().has(item.submission_id);
                  return (
                    <div
                      class={`${prompts.isLeaving(item) ? "list-item-leaving" : ""} flex items-center gap-2 px-3.5 py-1.5`}
                    >
                      <span
                        class="min-w-0 flex-1 truncate text-[12px] text-[var(--text-primary)]"
                        title={rowLabel(item)}
                      >
                        {rowLabel(item)}
                      </span>
                      <Show when={item.attachment_count > 0}>
                        <span class="shrink-0 font-mono text-[10.5px] text-[var(--text-muted)]">
                          {t("queue.attachments", { count: item.attachment_count })}
                        </span>
                      </Show>
                      <Show when={props.onEditQueued && (item.text || item.selected_skills?.length)}>
                        <button
                          type="button"
                          disabled={busy()}
                          onClick={() => void handleCancel(item.submission_id, true)}
                          class="rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
                          title={t("queue.edit")}
                          aria-label={t("queue.edit")}
                        >
                          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
                            <path stroke-linecap="round" stroke-linejoin="round" d="M11.3 2.7a1.5 1.5 0 0 1 2.1 2.1L6 12.2l-3 .8.8-3 7.5-7.3Z" />
                          </svg>
                        </button>
                      </Show>
                      <button
                        type="button"
                        disabled={busy()}
                        onClick={() => void handleCancel(item.submission_id)}
                        class="rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--danger)] disabled:opacity-40"
                        title={t("queue.cancel")}
                        aria-label={t("queue.cancel")}
                      >
                        <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                          <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                        </svg>
                      </button>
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
