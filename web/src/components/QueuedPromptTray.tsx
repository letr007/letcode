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
              <circle cx="8" cy="8" r="5.5" />
              <path stroke-linecap="round" d="M8 5.2V8l2 1.2" />
            </svg>
            <span class="shrink-0 text-ui font-medium text-[var(--text-primary)]">
              {t("queue.title", { count: count() })}
            </span>
            <Show when={!open() && rows()[0]}>
              {(item) => (
                <span class="min-w-0 truncate text-meta text-[var(--text-secondary)]">
                  · {rowLabel(item())}
                </span>
              )}
            </Show>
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
                {(item) => {
                  if ("kind" in item) {
                    return (
                      <div class="flex items-center gap-2 px-4 py-2">
                        <span class="min-w-0 flex-1 truncate text-[var(--text-secondary)]" title={rowLabel(item)}>
                          {rowLabel(item)}
                        </span>
                        <Show when={item.kind !== "peer"}>
                          <span class="shrink-0 text-meta text-[var(--text-muted)]">{t("queue.pending")}</span>
                        </Show>
                      </div>
                    );
                  }
                  const busy = () => pendingIds().has(item.submission_id);
                  return (
                    <div
                      inert={prompts.isLeaving(item)}
                      aria-busy={busy()}
                      class={`${prompts.isLeaving(item) ? "list-item-leaving" : ""} flex items-center gap-1 py-1 pr-3 pl-4`}
                    >
                      <div class="flex min-w-0 flex-1 flex-col @md:flex-row @md:items-center @md:gap-2">
                        <span class="min-w-0 flex-1 truncate text-[var(--text-primary)]" title={rowLabel(item)}>
                          {rowLabel(item)}
                        </span>
                        <Show when={item.attachment_count > 0}>
                          <span class="shrink-0 text-meta text-[var(--text-muted)]">
                            {t("queue.attachments", { count: item.attachment_count })}
                          </span>
                        </Show>
                      </div>
                      <Show when={props.onEditQueued && (item.text || item.selected_skills?.length)}>
                        <button
                          type="button"
                          disabled={busy()}
                          onClick={() => void handleCancel(item.submission_id, true)}
                          class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)] disabled:opacity-50"
                          title={t("queue.edit")}
                          aria-label={t("queue.edit")}
                        >
                          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="h-4 w-4">
                            <path stroke-linecap="round" stroke-linejoin="round" d="M11.3 2.7a1.5 1.5 0 0 1 2.1 2.1L6 12.2l-3 .8.8-3 7.5-7.3Z" />
                          </svg>
                        </button>
                      </Show>
                      <button
                        type="button"
                        disabled={busy()}
                        onClick={() => void handleCancel(item.submission_id)}
                        class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] enabled:hover:bg-[var(--danger-soft)] enabled:hover:text-[var(--danger)] disabled:opacity-50"
                        title={t("queue.cancel")}
                        aria-label={t("queue.cancel")}
                      >
                        <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
                          <path stroke-linecap="round" d="m4 4 8 8m0-8-8 8" />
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
