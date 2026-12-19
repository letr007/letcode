import { Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { t } from "../i18n";
import { processMode } from "../preferences";
import { splitReasoning } from "./reasoning";

const reasoningOpenCache = new Map<string, boolean>();

function rememberReasoningOpen(key: string | undefined, open: boolean) {
  if (!key) return;
  reasoningOpenCache.set(key, open);
  if (reasoningOpenCache.size > 400) {
    const first = reasoningOpenCache.keys().next().value;
    if (first !== undefined) reasoningOpenCache.delete(first);
  }
}

export function MessageReasoning(props: {
  text?: string | null;
  compactTitle?: string;
  streaming?: boolean;
  cacheKey?: string;
}) {
  return (
    <Show when={processMode() !== "result"}>
      <Show
        when={processMode() === "compact"}
        fallback={
          <Show when={props.text}>
            {(text) => (
              <ReasoningBlock
                text={text()}
                streaming={props.streaming}
                cacheKey={props.cacheKey}
              />
            )}
          </Show>
        }
      >
        <Show when={props.compactTitle !== undefined}>
          <Show
            when={props.text}
            fallback={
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
            }
          >
            {(text) => (
              <ReasoningBlock
                text={text()}
                streaming={props.streaming}
                cacheKey={props.cacheKey}
                titleOverride={props.compactTitle}
              />
            )}
          </Show>
        </Show>
      </Show>
    </Show>
  );
}

function ReasoningBlock(props: {
  text: string;
  streaming?: boolean;
  cacheKey?: string;
  titleOverride?: string;
}) {
  const initialOpen = () => {
    const cached = props.cacheKey ? reasoningOpenCache.get(props.cacheKey) : undefined;
    return cached !== undefined ? cached : processMode() === "full";
  };
  const [open, setOpen] = createSignal(initialOpen());
  const [elapsedSec, setElapsedSec] = createSignal(0);
  let peekRef: HTMLPreElement | undefined;
  const parsed = createMemo(() => splitReasoning(props.text));
  const displayTitle = () => props.titleOverride || parsed().title;

  createEffect(
    on(
      processMode,
      (mode) => {
        if (props.cacheKey) reasoningOpenCache.delete(props.cacheKey);
        setOpen(mode === "full");
      },
      { defer: true },
    ),
  );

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
    if (open() || !props.streaming || processMode() !== "standard") return "";
    const lines = parsed().body.split("\n").filter((line) => line.trim().length > 0);
    return lines.slice(-3).join("\n");
  };

  return (
    <div class="border-l-2 border-[var(--border-strong)] pl-3">
      <button
        type="button"
        onClick={() => {
          const next = !open();
          setOpen(next);
          rememberReasoningOpen(props.cacheKey, next);
        }}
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
        <Show when={displayTitle()}>
          <span class="min-w-0 truncate font-mono text-[11px] text-[var(--text-muted)]">
            · {displayTitle()}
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
            {props.text.trim() || props.text}
          </pre>
        </div>
      </div>
    </div>
  );
}
