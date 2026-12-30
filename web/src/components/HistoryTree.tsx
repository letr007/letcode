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
    <details class="pl-8 pr-2 text-ui">
      <summary class="min-h-[var(--control-height)] cursor-pointer break-words rounded-md px-2 py-2 text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] focus-visible:-outline-offset-2">
        {title()}
      </summary>
      <div class="mb-2 max-h-64 space-y-2 overflow-auto whitespace-pre-wrap break-words rounded-lg bg-[var(--bg-canvas)] p-3 text-ui text-[var(--text-secondary)]">
        {detail.kind === "tool" ? (
          <>
            <div class="font-mono text-meta text-[var(--text-muted)]">{detail.call_id}</div>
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
    return entries.map((entry, index) => {
      const parent = entry.parent_id ? byId.get(entry.parent_id) : undefined;
      const depth = parent
        ? (depths.get(parent.id) ?? 0) + Number(parent.branch_id !== entry.branch_id)
        : 0;
      depths.set(entry.id, depth);
      const branchStart = !parent || parent.branch_id !== entry.branch_id || parent.id !== entries[index - 1]?.id;
      return { entry, depth, branchStart };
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
      class={`${closing() ? "anim-modal-out" : "anim-modal"} m-auto flex max-h-[85dvh] w-[calc(100%-2rem)] max-w-2xl flex-col overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-0 text-[var(--text-primary)] shadow-[var(--shadow-elevated)] backdrop:bg-black/50`}
    >
      <header class="px-4 pt-4 sm:px-6 sm:pt-6">
        <div class="flex items-start justify-between gap-4">
          <div class="min-w-0">
            <h2 id="history-title" class="text-base font-semibold">
              {t("history.title")}
            </h2>
            <p class="mt-1 text-ui text-[var(--text-secondary)]">
              {t("history.description")}
            </p>
          </div>
          <button
            type="button"
            disabled={busy()}
            onClick={() => requestClose()}
            aria-label={t("history.close")}
            class="press-scale flex size-[var(--control-height)] shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
          >
            <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="size-5" aria-hidden="true">
              <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
            </svg>
          </button>
        </div>
      </header>

      <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 py-4 sm:px-4">
        <Show when={history.loading}>
          <p role="status" class="px-2 text-ui text-[var(--text-muted)]">{t("history.loading")}</p>
        </Show>
        <Show when={history.error || error()}>
          <p role="alert" class="mb-3 break-words rounded-lg bg-[var(--danger-soft)] px-3 py-2 text-ui text-[var(--danger)]">
            {history.error?.message ?? error()}
          </p>
        </Show>
        <Show when={!history.error && history()}>
          {(data) => (
            <fieldset class="min-w-0 space-y-1 disabled:opacity-60" disabled={busy()}>
              <legend class="sr-only">{t("history.title")}</legend>
              <label
                data-current-entry={data().current_entry_id === null ? "true" : undefined}
                class={`flex min-h-[var(--control-height)] cursor-pointer items-center gap-2 rounded-lg px-2 py-2 text-ui focus-within:outline-2 focus-within:-outline-offset-2 focus-within:outline-[var(--accent-border)] ${
                  selectedId() === "entry-0" ? "bg-[var(--session-active-bg)]" : "hover:bg-[var(--bg-surface-hover)]"
                }`}
              >
                <input
                  type="radio"
                  name="history-entry"
                  value="entry-0"
                  checked={selectedId() === "entry-0"}
                  onChange={() => setSelectedId("entry-0")}
                  class="size-4 shrink-0 accent-[var(--accent)] focus:outline-none"
                />
                <span class="font-medium text-[var(--text-primary)]">{t("history.start")}</span>
                <Show when={data().current_entry_id === null}>
                  <span class="text-meta font-semibold text-[var(--ok)]">
                    {t("history.current")}
                  </span>
                </Show>
              </label>

              <Show when={rows().length === 0}>
                <p class="py-6 text-center text-ui text-[var(--text-muted)]">{t("history.empty")}</p>
              </Show>

              <For each={rows()}>
                {({ entry, depth, branchStart }) => {
                  const selected = () => selectedId() === entry.id;
                  const isCurrent = () => data().current_entry_id === entry.id;
                  const onActivePath = () => activePathIds().has(entry.id);
                  return (
                    <div
                      data-current-entry={isCurrent() ? "true" : undefined}
                      class={`rounded-lg text-ui transition-colors duration-[var(--motion-hover)] ${
                        selected()
                          ? "bg-[var(--session-active-bg)] text-[var(--session-active-fg)]"
                          : onActivePath()
                            ? "text-[var(--text-primary)]"
                            : "text-[var(--text-secondary)]"
                      }`}
                      style={{ "margin-left": `${Math.min(depth, 6) * 12}px` }}
                    >
                      <label class={`flex min-h-[var(--control-height)] items-start gap-2 rounded-lg p-2 focus-within:outline-2 focus-within:-outline-offset-2 focus-within:outline-[var(--accent-border)] ${
                        !entry.navigable || busy() ? "cursor-default" : selected() ? "cursor-pointer" : "cursor-pointer hover:bg-[var(--bg-surface-hover)]"
                      }`}>
                        <input
                          class="size-4 shrink-0 accent-[var(--accent)] focus:outline-none disabled:opacity-45"
                          type="radio"
                          name="history-entry"
                          value={entry.id}
                          disabled={!entry.navigable}
                          checked={selected()}
                          onChange={() => setSelectedId(entry.id)}
                        />
                        <div class="min-w-0 flex-1">
                          <div class="flex flex-wrap items-center gap-x-2 gap-y-1 text-meta text-[var(--text-muted)]">
                            <span class={onActivePath() ? "font-semibold text-[var(--text-primary)]" : "font-medium text-[var(--text-secondary)]"}>
                              {t(`history.${entry.kind}`)}
                            </span>
                            <span class="break-all font-mono" title={entry.parent_id ? `${entry.branch_id} ← ${entry.parent_id}` : entry.branch_id}>
                              @{entry.sequence}
                              <Show when={branchStart}> · {entry.branch_id}</Show>
                            </span>
                            <Show when={branchStart && entry.parent_id}>
                              <span class="break-all font-mono">← {entry.parent_id}</span>
                            </Show>
                            <Show when={!entry.navigable}>
                              <span>{t("history.viewOnly")}</span>
                            </Show>
                            <Show when={isCurrent()}>
                              <span class="text-meta font-semibold text-[var(--ok)]">
                                {t("history.current")}
                              </span>
                            </Show>
                          </div>
                          <p class="mt-1 line-clamp-3 whitespace-pre-wrap break-words text-ui">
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

      <footer class="flex shrink-0 flex-wrap items-center justify-end gap-2 border-t border-[var(--border-subtle)] px-4 py-3 sm:px-6">
        <button
          type="button"
          disabled={busy()}
          onClick={() => requestClose()}
          class="press-scale min-h-[var(--control-height)] rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-40"
        >
          {t("sidebar.cancel")}
        </button>
        <button
          type="button"
          disabled={!canSelect() || busy() || closing()}
          onClick={() => void navigate()}
          class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--btn-primary-bg)] px-4 py-2 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
        >
          {selectedEntry()?.kind === "user" ? t("history.edit") : t("history.continue")}
        </button>
      </footer>
    </dialog>
  );
}
