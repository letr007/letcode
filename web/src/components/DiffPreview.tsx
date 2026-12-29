import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import { t } from "../i18n";
import { type DiffDisplayMode, diffMode } from "../preferences";
import { parseDiff } from "./diff";
import "./DiffPreview.css";

const limits: Record<DiffDisplayMode, number> = { compact: 40, standard: 120, full: Infinity };

export function DiffPreview(props: { text: string; maxHeightClass?: string }) {
  const [wrap, setWrap] = createSignal(true);
  const [showAll, setShowAll] = createSignal(false);
  const files = createMemo(() => parseDiff(props.text));
  const count = createMemo(() => files().reduce((sum, file) => sum + file.rows.length, 0));
  const visible = createMemo(() => {
    let remaining = showAll() ? Infinity : limits[diffMode()];
    const result = [];
    for (const file of files()) {
      if (remaining <= 0) break;
      result.push(file.rows.length <= remaining ? file : { ...file, rows: file.rows.slice(0, remaining) });
      remaining -= file.rows.length;
    }
    return result;
  });
  let viewport!: HTMLDivElement;
  createEffect(() => {
    props.text;
    diffMode();
    setShowAll(false);
    viewport.scrollTop = 0;
  });

  return (
    <div class="tool-diff text-meta" data-wrap={wrap()}>
      <div ref={viewport} class={`diff-scroll ${props.maxHeightClass ?? "max-h-80"}`}>
        <For each={visible()}>
          {(file) => (
            <section class="diff-file">
              <div class="diff-file-bar">
                <span class="diff-filename font-mono">{file.path || t("tool.diff.title")}</span>
                <span class="diff-totals font-mono tabular-nums">
                  <Show when={file.added}><span class="text-[var(--ok)]">+{file.added}</span></Show>
                  <Show when={file.removed}><span class="text-[var(--danger)]">−{file.removed}</span></Show>
                </span>
                <button type="button" class="diff-wrap" aria-pressed={wrap()} onClick={() => setWrap(v => !v)}
                  title={t("tool.diff.wrap")} aria-label={t("tool.diff.wrap")}>
                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" class="size-4">
                    <path d="M2 3h12M2 7h9.5a2.5 2.5 0 0 1 0 5H8m2-2-2 2 2 2M2 12h3" />
                  </svg>
                </button>
              </div>
              <div class="diff-body font-mono" style={{ "--digits": `${Math.max(file.digits, 2)}ch` }}>
                <div class="diff-lines">
                  <For each={file.rows}>
                    {(row) => (
                      <Show when={row.kind !== "hunk" && row.kind !== "meta"} fallback={
                        row.text === "@@" ? <div class="diff-break" /> :
                          <div class="diff-line-hunk">{row.text}</div>
                      }>
                        <div class={`diff-row diff-line-${row.kind}`}>
                          <div class="diff-gutter select-none" aria-hidden="true">
                            <Show when={file.digits > 0}>
                              <span>{row.oldLine}</span><span>{row.newLine}</span>
                            </Show>
                            <span class="diff-sign">{row.kind === "add" ? "+" : row.kind === "del" ? "−" : ""}</span>
                          </div>
                          <span class="diff-code">{row.text || " "}</span>
                        </div>
                      </Show>
                    )}
                  </For>
                </div>
              </div>
            </section>
          )}
        </For>
      </div>
      <Show when={!showAll() && count() > limits[diffMode()]}>
        <button type="button" class="diff-more" onClick={() => setShowAll(true)}>
          {t("tool.diff.showMore", { count: count() - limits[diffMode()] })}
        </button>
      </Show>
    </div>
  );
}
