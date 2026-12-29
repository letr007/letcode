import { For, Show, createEffect, createMemo, createResource, createSignal, onMount } from "solid-js";
import { fetchSessionHistory } from "../api";
import { selectHistoryEntry } from "../store";
import type { HistoryDraft, HistoryEntryDetail } from "../types";
import { t } from "../i18n";

interface HistoryTreeProps {
  sessionId: string;
  onClose: (draft?: HistoryDraft) => void;
}

function HistoryDetail(props: { detail: HistoryEntryDetail }) {
  const detail = props.detail;
  const status = {
    pending: "tool.status.pending",
    completed: "tool.status.success",
    failed: "tool.status.failure",
    cancelled: "tool.status.cancelled",
  } as const;
  const title = () => {
    switch (detail.kind) {
      case "tool": return `${detail.name} · ${t(status[detail.status])}`;
      case "reasoning": {
        const duration = detail.duration_ms;
        return duration == null
          ? t("messages.reasoning")
          : `${t("messages.reasoning")} · ${duration} ms`;
      }
      case "compaction": return t("history.compaction");
      case "shell": return t("history.shell");
    }
  };
  return (
    <details class="border-t border-[var(--border-subtle)] px-3 text-xs">
      <summary class="cursor-pointer break-words py-2 font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]">
        {title()}
      </summary>
      <div class="mb-3 max-h-64 space-y-2 overflow-auto whitespace-pre-wrap break-words rounded-lg bg-[var(--bg-canvas)] p-3 leading-relaxed text-[var(--text-secondary)]">
        {detail.kind === "tool" ? (
          <>
            <div class="font-mono text-[11px] text-[var(--text-muted)]">{detail.call_id}</div>
            <div class="font-medium">{t("tool.arguments")}</div>
            <pre class="whitespace-pre-wrap break-words">{detail.arguments}</pre>
            <Show when={detail.output != null}>
              <div class="font-medium">{t("tool.output")}</div>
              <pre class="whitespace-pre-wrap break-words">{detail.output}</pre>
            </Show>
          </>
        ) : detail.kind === "shell" ? (
          <pre class="whitespace-pre-wrap break-words">{detail.output}</pre>
        ) : detail.content}
      </div>
    </details>
  );
}

export function HistoryTree(props: HistoryTreeProps) {
  const [history] = createResource(() => props.sessionId, fetchSessionHistory);
  const [selectedId, setSelectedId] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [closing, setClosing] = createSignal(false);
  let dialog!: HTMLDialogElement;
  let scrolledToCurrent = false;

  function requestClose(draft?: HistoryDraft) {
    if (closing() || busy()) return;
    setClosing(true);
    void Promise.allSettled(dialog.getAnimations().map(animation => animation.finished)).then(() => {
      if (dialog.isConnected) {
        dialog.close();
        props.onClose(draft);
      }
    });
  }

  onMount(() => dialog.showModal());

  const activePathIds = createMemo(() => {
    const data = history.error ? undefined : history();
    const set = new Set<string>();
    if (!data || !data.current_entry_id) return set;
    const byId = new Map(data.entries.map((entry) => [entry.id, entry]));
    let cur: string | null | undefined = data.current_entry_id;
    while (cur && !set.has(cur)) {
      set.add(cur);
      cur = byId.get(cur)?.parent_id;
    }
    return set;
  });

  createEffect(() => {
    const data = history.error ? undefined : history();
    if (!data || scrolledToCurrent) return;
    scrolledToCurrent = true;
    requestAnimationFrame(() => {
      dialog
        .querySelector<HTMLElement>('[data-current-entry="true"]')
        ?.scrollIntoView({ block: "center" });
    });
  });

  const selectedEntry = createMemo(() =>
    history.error ? undefined : history()?.entries.find((entry) => entry.id === selectedId()),
  );
  const canSelect = () => {
    const entry = selectedEntry();
    return selectedId() === "entry-0" ||
      (entry?.navigable && (entry.kind === "user" || entry.id !== history()?.current_entry_id));
  };

  const rows = createMemo(() => {
    const entries = history.error ? [] : history()?.entries ?? [];
    const depths = new Map<string, number>();
    const byId = new Map(entries.map((entry) => [entry.id, entry]));
    return entries.map((entry) => {
      const parent = entry.parent_id ? byId.get(entry.parent_id) : undefined;
      const depth = parent
        ? (depths.get(parent.id) ?? 0) + Number(parent.branch_id !== entry.branch_id)
        : 0;
      depths.set(entry.id, depth);
      return { entry, depth };
    });
  });

  async function navigate() {
    const target = selectedId();
    if (!target || !canSelect() || busy() || closing()) return;
    setBusy(true);
    setError(null);
    try {
      const draft = await selectHistoryEntry(props.sessionId, target);
      setBusy(false);
      requestClose(draft ?? undefined);
    } catch (err) {
      setError((err as Error).message);
      setBusy(false);
    }
  }

  return (
    <dialog
      ref={dialog}
      aria-labelledby="history-title"
      onCancel={(e) => {
        e.preventDefault();
        requestClose();
      }}
      onClick={(e) => {
        if (e.target === dialog) {
          requestClose();
        }
      }}
      class={`${closing() ? "anim-modal-out" : "anim-modal"} m-auto flex max-h-[85dvh] w-[calc(100%-2rem)] max-w-2xl flex-col overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0 text-[var(--text-primary)] shadow-[var(--shadow-elevated)] backdrop:bg-black/55 backdrop:backdrop-blur-[2px]`}
    >
      <header class="border-b border-[var(--border-subtle)] px-5 py-4">
        <div class="flex items-start justify-between gap-4">
          <div class="min-w-0">
            <h2 id="history-title" class="text-body font-semibold tracking-[-0.015em]">
              {t("history.title")}
            </h2>
            <p class="mt-1 text-xs leading-relaxed text-[var(--text-muted)]">
              {t("history.description")}
            </p>
          </div>
          <button
            type="button"
            disabled={busy()}
            onClick={() => requestClose()}
            aria-label={t("history.close")}
            class="press-scale flex size-11 shrink-0 sm:size-8 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
          >
            <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
              <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
            </svg>
          </button>
        </div>
      </header>

      <div class="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        <Show when={history.loading}>
          <p class="text-xs text-[var(--text-muted)]">{t("history.loading")}</p>
        </Show>
        <Show when={history.error || error()}>
          <p role="alert" class="mb-3 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-2.5 text-xs text-[var(--danger)]">
            {history.error?.message ?? error()}
          </p>
        </Show>
        <Show when={!history.error && history()}>
          {(data) => (
            <fieldset class="min-w-0 space-y-2" disabled={busy()}>
              <legend class="sr-only">{t("history.title")}</legend>
              <label
                data-current-entry={data().current_entry_id === null ? "true" : undefined}
                class={`flex cursor-pointer items-center gap-2.5 rounded-xl border px-3.5 py-2.5 text-xs transition ${
                  selectedId() === "entry-0"
                    ? "border-[var(--accent-border)] bg-[var(--accent-soft)]"
                    : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:bg-[var(--bg-surface-hover)]"
                }`}
              >
                <input
                  type="radio"
                  name="history-entry"
                  value="entry-0"
                  checked={selectedId() === "entry-0"}
                  onChange={() => setSelectedId("entry-0")}
                  class="accent-[var(--accent)]"
                />
                <span class="font-medium text-[var(--text-primary)]">{t("history.start")}</span>
                <Show when={data().current_entry_id === null}>
                  <span class="rounded-full bg-[var(--accent-soft)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--accent)]">
                    {t("history.current")}
                  </span>
                </Show>
              </label>

              <Show when={rows().length === 0}>
                <p class="py-6 text-center text-xs text-[var(--text-muted)]">{t("history.empty")}</p>
              </Show>

              <For each={rows()}>
                {({ entry, depth }) => {
                  const selected = () => selectedId() === entry.id;
                  const isCurrent = () => data().current_entry_id === entry.id;
                  const onActivePath = () => activePathIds().has(entry.id);
                  return (
                    <div
                      data-current-entry={isCurrent() ? "true" : undefined}
                      class={`rounded-xl border text-xs transition ${
                        selected()
                          ? "border-[var(--accent-border)] bg-[var(--accent-soft)]"
                          : onActivePath()
                            ? "border-[var(--border-subtle)] border-l-2 border-l-[var(--accent)] bg-[var(--bg-surface)] hover:bg-[var(--bg-surface-hover)]"
                            : "border-[var(--border-subtle)] bg-[var(--bg-surface)] opacity-80 hover:bg-[var(--bg-surface-hover)] hover:opacity-100"
                      }`}
                      style={{ "margin-left": `${Math.min(depth, 6) * 14}px` }}
                    >
                      <label class={`flex items-start gap-3 p-3 ${entry.navigable ? "cursor-pointer" : ""}`}>
                        <input
                          class="mt-0.5 shrink-0 accent-[var(--accent)]"
                          type="radio"
                          name="history-entry"
                          value={entry.id}
                          disabled={!entry.navigable}
                          checked={selected()}
                          onChange={() => setSelectedId(entry.id)}
                        />
                        <div class="min-w-0 flex-1">
                          <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-[var(--text-muted)]">
                            <span
                              class={`rounded px-1.5 py-0.5 font-medium ${
                                entry.kind === "user"
                                  ? "bg-[var(--bg-user-bubble)] text-[var(--text-primary)]"
                                  : "bg-[var(--bg-canvas)] text-[var(--text-secondary)]"
                              }`}
                            >
                              {t(`history.${entry.kind}`)}
                            </span>
                            <span class="break-all font-mono">
                              @{entry.sequence} · {entry.branch_id}
                            </span>
                            <Show when={entry.parent_id}>
                              <span class="font-mono opacity-75">← {entry.parent_id}</span>
                            </Show>
                            <Show when={!entry.navigable}>
                              <span>{t("history.viewOnly")}</span>
                            </Show>
                            <Show when={isCurrent()}>
                              <span class="rounded-full bg-[var(--accent-soft)] px-2 py-0.5 text-[10.5px] font-medium text-[var(--accent)]">
                                {t("history.current")}
                              </span>
                            </Show>
                          </div>
                          <p class="mt-1.5 line-clamp-3 whitespace-pre-wrap break-words text-[12.5px] leading-snug text-[var(--text-primary)]">
                            {entry.label}
                          </p>
                        </div>
                      </label>
                      <For each={entry.details}>
                        {(detail) => <HistoryDetail detail={detail} />}
                      </For>
                    </div>
                  );
                }}
              </For>
            </fieldset>
          )}
        </Show>
      </div>

      <footer class="flex items-center justify-end gap-2 border-t border-[var(--border-subtle)] px-5 py-3.5">
        <button
          type="button"
          disabled={busy()}
          onClick={() => requestClose()}
          class="press-scale rounded-lg border border-[var(--border-subtle)] px-3.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
        >
          {t("sidebar.cancel")}
        </button>
        <button
          type="button"
          disabled={!canSelect() || busy() || closing()}
          onClick={() => void navigate()}
          class="press-scale rounded-lg bg-[var(--accent)] px-4 py-1.5 text-xs font-medium text-[var(--accent-ink)] hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
        >
          {selectedEntry()?.kind === "user" ? t("history.edit") : t("history.continue")}
        </button>
      </footer>
    </dialog>
  );
}
