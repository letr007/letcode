import { For, Show, createMemo, createResource, createSignal, onMount } from "solid-js";
import { fetchSessionHistory, navigateHistory } from "../api";
import { t } from "../i18n";

interface HistoryTreeProps {
  sessionId: string;
  onClose: () => void;
}

export function HistoryTree(props: HistoryTreeProps) {
  const [history] = createResource(() => props.sessionId, fetchSessionHistory);
  const [selectedId, setSelectedId] = createSignal<string | null>(null);
  const [busy, setBusy] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  let dialog!: HTMLDialogElement;

  onMount(() => dialog.showModal());

  const rows = createMemo(() => {
    const entries = history.error ? [] : history()?.entries ?? [];
    const depths = new Map<string, number>();
    const byId = new Map(entries.map((entry) => [entry.id, entry]));
    return entries.map((entry) => {
      const parent = entry.parent_id ? byId.get(entry.parent_id) : undefined;
      const depth = parent
        ? depths.get(parent.id)! + Number(parent.branch_id !== entry.branch_id)
        : 0;
      depths.set(entry.id, depth);
      return { entry, depth };
    });
  });

  async function navigate() {
    setBusy(true);
    setError(null);
    try {
      await navigateHistory(props.sessionId, selectedId()!);
      props.onClose();
    } catch (error) {
      setError((error as Error).message);
    } finally {
      setBusy(false);
    }
  }

  return (
    <dialog
      ref={dialog}
      aria-labelledby="history-title"
      onClose={() => props.onClose()}
      class="m-auto flex max-h-[85dvh] w-[calc(100%-2rem)] max-w-3xl flex-col rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-0 text-[var(--text-primary)] shadow-[var(--shadow-elevated)] backdrop:bg-black/60"
    >
      <header class="border-b border-[var(--border-subtle)] p-4">
        <div class="flex items-center justify-between gap-4">
          <h2 id="history-title" class="text-sm font-semibold">{t("history.title")}</h2>
          <button type="button" onClick={props.onClose} aria-label={t("history.close")} class="px-2 text-lg text-[var(--text-secondary)]">×</button>
        </div>
        <p class="mt-2 text-xs leading-relaxed text-[var(--text-secondary)]">{t("history.description")}</p>
      </header>
      <div class="min-h-0 flex-1 overflow-auto p-4">
        <Show when={history.loading}><p class="text-sm">{t("history.loading")}</p></Show>
        <Show when={history.error || error()}>
          <p role="alert" class="mb-3 text-sm text-[var(--danger)]">{history.error?.message ?? error()}</p>
        </Show>
        <Show when={!history.error && history()}>
          {(data) => (
            <fieldset class="min-w-0 space-y-2" disabled={busy()}>
              <legend class="sr-only">{t("history.title")}</legend>
              <label class="flex cursor-pointer items-center gap-2 text-sm">
                <input type="radio" name="history-entry" value="entry-0" checked={selectedId() === "entry-0"} onChange={() => setSelectedId("entry-0")} />
                {t("history.start")}
                <Show when={data().current_entry_id === null}><span class="text-xs text-[var(--text-muted)]">{t("history.current")}</span></Show>
              </label>
              <Show when={rows().length === 0}><p class="py-3 text-sm text-[var(--text-muted)]">{t("history.empty")}</p></Show>
              <For each={rows()}>
                {({ entry, depth }) => (
                  <label
                    class="flex cursor-pointer items-start gap-3 rounded-lg border border-[var(--border-subtle)] p-3 text-sm hover:bg-[var(--bg-hover)]"
                    style={{ "margin-left": `${depth * 12}px` }}
                  >
                    <input class="mt-1 shrink-0" type="radio" name="history-entry" value={entry.id} checked={selectedId() === entry.id} onChange={() => setSelectedId(entry.id)} />
                    <div class="min-w-0 flex-1">
                      <div class="flex flex-wrap gap-x-2 text-xs text-[var(--text-muted)]">
                        <span>{t(`history.${entry.kind}`)}</span>
                        <span class="break-all font-mono">@{entry.sequence} · {entry.branch_id}</span>
                        <Show when={entry.parent_id}><span class="font-mono">← {entry.parent_id}</span></Show>
                        <Show when={data().current_entry_id === entry.id}><span class="text-[var(--accent)]">{t("history.current")}</span></Show>
                      </div>
                      <p class="mt-1 line-clamp-3 whitespace-pre-wrap break-words">{entry.label}</p>
                    </div>
                  </label>
                )}
              </For>
            </fieldset>
          )}
        </Show>
      </div>
      <footer class="flex justify-end border-t border-[var(--border-subtle)] p-4">
        <button type="button" disabled={!selectedId() || busy()} onClick={() => void navigate()} class="rounded-lg bg-[var(--accent)] px-4 py-2 text-sm text-white disabled:opacity-40">
          {t("history.continue")}
        </button>
      </footer>
    </dialog>
  );
}
