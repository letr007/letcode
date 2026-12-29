import { For, Show, createMemo, createSignal } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";
import { timelineRows } from "./timelineRows";
import {
  DiffPreview,
  buildFileDiff,
  diffStats,
  extractHeadline,
  isFileChange,
  parseArgsObject,
  toolDisplayName,
  type ToolCardItem,
} from "./ToolCard";

function ChangeRow(props: { tool: ToolCardItem; latest: boolean }) {
  const [expanded, setExpanded] = createSignal(props.latest);
  const args = createMemo(() => parseArgsObject(props.tool.arguments));
  const patch = createMemo(() => buildFileDiff(props.tool, args()));
  const stats = createMemo(() => {
    const text = patch();
    return text ? diffStats(text) : null;
  });
  const label = () => extractHeadline(props.tool, "edit", args());

  return (
    <div>
      <button
        type="button"
        class="flex min-h-11 w-full items-center gap-2 px-4 py-2 text-left text-ui hover:bg-[var(--bg-surface-hover)] focus-visible:-outline-offset-2"
        aria-expanded={expanded()}
        onClick={() => setExpanded((value) => !value)}
      >
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"
          class={`size-3.5 shrink-0 text-[var(--text-muted)] transition-transform motion-reduce:transition-none ${expanded() ? "rotate-90" : ""}`}>
          <path d="m6 3 5 5-5 5" />
        </svg>
        <span class="min-w-0 flex-1">
          <span class="font-medium">{toolDisplayName(props.tool.name, args())}</span>
          <Show when={label()}>
            <span class="block truncate font-mono text-meta text-[var(--text-secondary)]" title={label() ?? undefined}>{label()}</span>
          </Show>
        </span>
        <Show when={stats()}>
          {(count) => (
            <span class="flex shrink-0 gap-2 font-mono text-meta">
              <span class="text-[var(--ok)]">+{count().added}</span>
              <span class="text-[var(--danger)]">−{count().removed}</span>
            </span>
          )}
        </Show>
      </button>
      <Show when={expanded()}>
        <div class="px-2 pb-3 sm:px-4">
          <Show when={patch()} fallback={<p class="px-2 py-1 text-meta text-[var(--text-muted)]">{t("changes.noPreview")}</p>}>
            {(text) => <DiffPreview text={text()} maxHeightClass="max-h-[44dvh]" />}
          </Show>
        </div>
      </Show>
    </div>
  );
}

export function ChangeReview() {
  let dialog!: HTMLDialogElement;
  const [open, setOpen] = createSignal(false);
  const changes = createMemo(() => {
    const rows = timelineRows(store.messages, store.snapshot?.active_turn?.steps ?? [], []);
    return rows.flatMap((row) => "tools" in row
      ? row.tools.filter((tool) => tool.status === "success" && isFileChange(tool))
      : []).reverse();
  });

  return (
    <Show when={changes().length}>
      <button
        type="button"
        title={t("changes.title")}
        aria-label={t("changes.title")}
        aria-haspopup="dialog"
        class="press-scale session-bar-action gap-1.5 sm:px-2"
        onClick={() => { setOpen(true); dialog.showModal(); }}
      >
        <svg viewBox="0 0 20 20" class="size-[17px]" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">
          <rect x="3" y="2.5" width="14" height="15" rx="2.5" />
          <path d="M7.5 7h5M10 4.5v5M7.5 13h5" />
        </svg>
        <span class="hidden text-meta sm:inline">{t("changes.title")}</span>
      </button>
      <dialog
        ref={dialog}
        aria-labelledby="changes-title"
        onClose={() => setOpen(false)}
        onClick={(event) => { if (event.target === dialog) dialog.close(); }}
        class="m-auto w-[calc(100%-1rem)] max-w-4xl overflow-hidden rounded-2xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-primary)] shadow-[var(--shadow-elevated)] backdrop:bg-black/40"
      >
        <Show when={open()}>
          <div class="anim-modal flex max-h-[85dvh] min-w-0 flex-col">
            <div class="flex items-start gap-3 border-b border-[var(--border-subtle)] px-4 py-3">
              <div class="min-w-0 flex-1">
                <h2 id="changes-title" class="text-body font-semibold">{t("changes.title")}</h2>
                <p class="text-meta text-[var(--text-muted)]">{t("changes.description")}</p>
              </div>
              <button type="button" class="session-bar-action" onClick={() => dialog.close()} aria-label={t("settings.close")}>
                <svg viewBox="0 0 16 16" class="size-4" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" aria-hidden="true">
                  <path d="m3.5 3.5 9 9m0-9-9 9" />
                </svg>
              </button>
            </div>
            <div class="min-h-0 divide-y divide-[var(--border-subtle)] overflow-y-auto overscroll-contain">
              <For each={changes()}>{(tool, index) => <ChangeRow tool={tool} latest={index() === 0} />}</For>
            </div>
          </div>
        </Show>
      </dialog>
    </Show>
  );
}
