import { Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { t } from "../i18n";
import { thoughtsMode } from "../preferences";
import { splitReasoning } from "./reasoning";

export function MessageReasoning(props: { text?: string | null; compactTitle?: string; streaming?: boolean }) {
  return (
    <Show
      when={thoughtsMode() === "compact"}
      fallback={
        <Show when={props.text}>
          {(text) => <ReasoningBlock text={text()} streaming={props.streaming} />}
        </Show>
      }
    >
      <Show when={props.compactTitle !== undefined}>
        <div class="flex min-w-0 items-center gap-1.5 border-l-2 border-[var(--border-strong)] py-1 pl-3 text-xs">
          <span
            class={`shrink-0 font-medium ${
              props.streaming ? "shimmer-text" : "text-[var(--text-secondary)]"
            }`}
          >
            {props.streaming
              ? t("messages.reasoningStreaming")
              : t("messages.reasoning")}
          </span>
          <Show when={props.compactTitle}>
            <span class="min-w-0 truncate font-mono text-[11px] text-[var(--text-muted)]">
              · {props.compactTitle}
            </span>
          </Show>
        </div>
      </Show>
    </Show>
  );
}

function ReasoningBlock(props: { text: string; streaming?: boolean }) {
  const [open, setOpen] = createSignal(thoughtsMode() === "full");
  const [elapsedSec, setElapsedSec] = createSignal(0);
  let peekRef: HTMLPreElement | undefined;
  const parsed = createMemo(() => splitReasoning(props.text));

  createEffect(() => {
    setOpen(thoughtsMode() === "full");
  });

  createEffect(() => {
    if (!props.streaming) {
      return;
    }
    const started = Date.now();
    const timer = window.setInterval(() => {
      setElapsedSec((Date.now() - started) / 1000);
    }, 100);
    onCleanup(() => window.clearInterval(timer));
  });

  createEffect(() => {
    const len = props.text.length;
    void len;
    if (props.streaming && !open() && peekRef) {
      peekRef.scrollTop = peekRef.scrollHeight;
    }
  });

  const formattedDuration = () =>
    elapsedSec() >= 0.2 ? ` · ${elapsedSec().toFixed(1)}s` : "";

  const peekText = () => {
    if (open()) return "";
    const lines = parsed().body.split("\n").filter((line) => line.trim().length > 0);
    switch (thoughtsMode()) {
      case "titles":
        return lines.slice(0, 1).join("\n");
      case "scroll":
        return lines.slice(-3).join("\n");
      default:
        return "";
    }
  };

  return (
    <div class="border-l-2 border-[var(--border-strong)] pl-3">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        class="group flex w-full min-w-0 items-center gap-1.5 py-1 text-left text-xs text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
      >
        <svg
          viewBox="0 0 16 16"
          fill="currentColor"
          class={`h-3.5 w-3.5 shrink-0 transition-transform duration-200 ${
            open() ? "rotate-90 text-[var(--text-secondary)]" : ""
          }`}
        >
          <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
        </svg>
        <span
          class={`shrink-0 font-medium ${
            props.streaming ? "shimmer-text" : "text-[var(--text-secondary)]"
          }`}
        >
          {props.streaming
            ? t("messages.reasoningStreaming")
            : t("messages.reasoning")}
        </span>
        <Show when={parsed().title}>
          <span class="min-w-0 truncate font-mono text-[11px] text-[var(--text-muted)]">
            · {parsed().title}
          </span>
        </Show>
        <Show when={formattedDuration()}>
          <span class="shrink-0 font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
            {formattedDuration()}
          </span>
        </Show>
      </button>

      <Show when={!open() && peekText()}>
        <pre
          ref={peekRef}
          class="reasoning-peek max-h-20 overflow-hidden whitespace-pre-wrap break-words py-1 font-mono text-[11.5px] leading-relaxed text-[var(--text-muted)]"
        >
          {peekText()}
        </pre>
      </Show>

      <div class="accordion-grid" data-open={open() ? "true" : "false"}>
        <div class="accordion-inner">
          <pre class="max-h-72 overflow-auto pb-1.5 pt-1 whitespace-pre-wrap break-words font-mono text-[11.5px] leading-relaxed text-[var(--text-muted)]">
            {parsed().body || props.text}
          </pre>
        </div>
      </div>
    </div>
  );
}
