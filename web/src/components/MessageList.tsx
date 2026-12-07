import { For, Show, createEffect, createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { t } from "../i18n";
import { copyText } from "../clipboard";
import { useModalExit } from "./useModalExit";
import { thoughtsMode } from "../preferences";
import { loadEarlierMessages, store } from "../store";
import { scopedPath } from "../workspace/scope";
import type { HistoryAttachmentView, HistoryMessageView } from "../types";
import { AgentActivityCard } from "./AgentActivityCard";
import { agentActivityKind } from "./agentActivity";
import { QuestionPanels } from "./InteractionCards";
import { LIST_EXIT_MS } from "./useLeavingList";
import { MarkdownBlock } from "./MarkdownBlock";
import { compactReasoningRows, splitReasoning } from "./reasoning";
import { ShellBlock } from "./ShellBlock";
import { ToolList } from "./ToolCard";
import { streamRevision } from "./streamText";
import { useStreamText } from "./useStreamText";
import { UserMessageActions } from "./UserMessageActions";

function MessageReasoning(props: { text?: string | null; compactTitle?: string; streaming?: boolean }) {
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

function CopyButton(props: { text: string }) {
  const [copied, setCopied] = createSignal(false);

  function copy() {
    if (!props.text) {
      return;
    }
    void copyText(props.text).then((copied) => {
      if (!copied) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    });
  }

  return (
    <button
      type="button"
      onClick={copy}
      title={t("messages.copyMessage")}
      class={`press-scale inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-[11px] transition ${
        copied()
          ? "text-[var(--ok)]"
          : "text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
      }`}
    >
      <Show
        when={copied()}
        fallback={
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
            <rect x="5.2" y="5.2" width="8.3" height="8.3" rx="1.6" />
            <path stroke-linecap="round" d="M3.5 10.8H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6.3A1.5 1.5 0 0 1 10.8 3v.5" />
          </svg>
        }
      >
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3.5 w-3.5">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      </Show>
      <span>{copied() ? t("messages.copied") : t("messages.copy")}</span>
    </button>
  );
}

function MessageRow(props: {
  message: HistoryMessageView;
  compactTitle?: string;
  onInspectSubagent?: (id: string) => void;
}) {
  const tools = () => props.message.tools ?? [];
  const attachments = () => props.message.attachments ?? [];
  const [preview, setPreview] = createSignal<string | null>(null);
  const stream = useStreamText(
    () => props.message.stream_key ?? null,
    () => props.message.text ?? "",
  );

  function attachmentUrl(att: HistoryAttachmentView): string {
    const sessionId = store.snapshot?.session.id;
    if (!sessionId) return "";
    return scopedPath(
      `/v1/sessions/${encodeURIComponent(sessionId)}/attachments/${encodeURIComponent(att.id)}`,
    );
  }

  return (
    <Show
      when={agentActivityKind(props.message)}
      fallback={
        <Show
          when={props.message.role !== "summary"}
          fallback={
        <div
          data-tool-flip
          class="anim-fade-up rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3 text-xs text-[var(--text-secondary)]"
        >
          <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
            {t("messages.contextSummary")}
          </div>
          <MarkdownBlock content={props.message.text ?? ""} />
        </div>
      }
    >
      <Show
        when={props.message.role === "user"}
        fallback={
          <div data-tool-flip class="anim-fade-up group space-y-3">
            <MessageReasoning text={props.message.reasoning} compactTitle={props.compactTitle} />
            <Show when={stream.text().trim().length > 0}>
              <div class="text-[15px] leading-relaxed text-[var(--text-primary)]">
                <MarkdownBlock content={stream.text()} streaming={stream.pending()} />
              </div>
              <div class="flex items-center gap-1 opacity-0 transition-opacity duration-150 group-hover:opacity-100 focus-within:opacity-100">
                <CopyButton text={props.message.text ?? ""} />
              </div>
            </Show>
            <Show when={tools().length > 0}>
              <ToolList tools={tools()} />
            </Show>
          </div>
        }
      >
        <div data-tool-flip class="anim-fade-up group flex flex-col items-stretch gap-1">
          <UserMessageActions
            message={props.message}
            accessory={
              <Show when={(props.message.text ?? "").trim().length > 0}>
                <CopyButton text={props.message.text ?? ""} />
              </Show>
            }
          >
            {(content) => (
              <div class="grid w-full grid-cols-[auto_minmax(0,1fr)] items-start gap-2.5 rounded-xl border border-[var(--border-user-bubble)] bg-[var(--bg-user-bubble)] px-3.5 py-2.5 text-[14.5px] leading-relaxed text-[var(--text-primary)] focus-within:border-[var(--accent-border)]">
                <span class="select-none pt-px font-mono text-[12px] font-bold leading-[inherit] text-[var(--accent)]" aria-hidden="true">
                  $
                </span>
                <div class="min-w-0">
                  <Show when={attachments().length > 0}>
                    <div class="mb-2 flex flex-wrap gap-1.5">
                      <For each={attachments()}>
                        {(att) => (
                          <Show
                            when={att.mime.startsWith("image/") && attachmentUrl(att).length > 0}
                            fallback={
                              <span class="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-0.5 font-mono text-[11px] text-[var(--text-secondary)]">
                                <Show
                                  when={att.mime.startsWith("audio/")}
                                  fallback={
                                    <Show
                                      when={att.mime.startsWith("video/")}
                                      fallback={
                                        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 text-[var(--accent)]">
                                          <path stroke-linecap="round" stroke-linejoin="round" d="M4 2.5h5.2L12.5 5.8V13.5H4V2.5Z" />
                                          <path stroke-linecap="round" stroke-linejoin="round" d="M9 2.5V6h3.5" />
                                        </svg>
                                      }
                                    >
                                      <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 text-[var(--accent)]">
                                        <rect x="2" y="3.5" width="8.5" height="9" rx="1.5" />
                                        <path stroke-linecap="round" stroke-linejoin="round" d="m10.5 6.5 3.5-2v7l-3.5-2" />
                                      </svg>
                                    </Show>
                                  }
                                >
                                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 text-[var(--accent)]">
                                    <path stroke-linecap="round" d="M3 7v2M5.5 4.8v6.4M8 3.2v9.6M10.5 5.2v5.6M13 7v2" />
                                  </svg>
                                </Show>
                                <span>{att.label}</span>
                              </span>
                            }
                          >
                            <button
                              type="button"
                              onClick={() => setPreview(attachmentUrl(att))}
                              title={att.label}
                              aria-label={att.label}
                              class="press-scale h-14 w-14 shrink-0 overflow-hidden rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)]"
                            >
                              <img
                                src={attachmentUrl(att)}
                                alt={att.label}
                                loading="lazy"
                                class="h-full w-full object-cover"
                              />
                            </button>
                          </Show>
                        )}
                      </For>
                    </div>
                  </Show>
                  {content}
                </div>
              </div>
            )}
          </UserMessageActions>
          <Show when={preview()}>
            {(url) => (
              <Portal>
                <div
                  class="fixed inset-0 z-[60] flex items-center justify-center bg-black/75 p-4"
                  onClick={() => setPreview(null)}
                >
                  <img
                    src={url()}
                    alt=""
                    class="max-h-full max-w-full rounded-lg object-contain shadow-2xl"
                    onClick={(event) => event.stopPropagation()}
                  />
                </div>
              </Portal>
            )}
          </Show>
        </div>
      </Show>
        </Show>
      }
    >
      <AgentActivityCard
        message={props.message}
        onInspectSubagent={props.onInspectSubagent}
      />
    </Show>
  );
}

export function MessageList(props: { onInspectSubagent?: (id: string) => void }) {
  let containerRef: HTMLDivElement | undefined;
  let lastSessionId: string | undefined;
  const [pinnedToBottom, setPinnedToBottom] = createSignal(true);
  const [showSkeleton, setShowSkeleton] = createSignal(false);

  createEffect(() => {
    const sessionId = store.snapshot?.session.id;
    if (!sessionId || sessionId === lastSessionId) {
      return;
    }
    lastSessionId = sessionId;
    setPinnedToBottom(true);
    requestAnimationFrame(() => {
      if (containerRef) {
        containerRef.scrollTop = containerRef.scrollHeight;
      }
    });
  });

  createEffect(() => {
    const loading =
      Boolean(store.sessionTransition) &&
      store.messages.length === 0 &&
      !store.snapshot?.active_turn;
    if (!loading) {
      setShowSkeleton(false);
      return;
    }
    const timer = window.setTimeout(() => setShowSkeleton(true), 200);
    onCleanup(() => window.clearTimeout(timer));
  });

  function handleScroll() {
    if (!containerRef) {
      return;
    }
    const distance =
      containerRef.scrollHeight - containerRef.scrollTop - containerRef.clientHeight;
    setPinnedToBottom(distance < 80);
  }

  function scrollToBottom() {
    if (!containerRef) {
      return;
    }
    setPinnedToBottom(true);
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    containerRef.scrollTo({ top: containerRef.scrollHeight, behavior: reduced ? "auto" : "smooth" });
  }

  function handleToolLayout() {
    if (pinnedToBottom() && containerRef) {
      containerRef.scrollTop = containerRef.scrollHeight;
    }
  }

  onMount(() => {
    const node = containerRef;
    if (!node) {
      return;
    }
    node.addEventListener("toolcard:layout", handleToolLayout);
    onCleanup(() => node.removeEventListener("toolcard:layout", handleToolLayout));
  });

  createEffect(() => {
    streamRevision();
    if (!pinnedToBottom() || !containerRef) return;
    containerRef.scrollTop = containerRef.scrollHeight;
  });

  createEffect(() => {
    const count = store.messages.length;
    const steps = store.snapshot?.active_turn?.steps ?? [];
    const pendingQuestions = store.snapshot?.pending_questions.length ?? 0;
    let progress = 0;
    for (const step of steps) {
      progress +=
        step.assistant_text.length + step.reasoning.length + step.tools.length * 16;
      for (const tool of step.tools) {
        progress += tool.output.length;
      }
    }
    void count;
    void progress;
    void pendingQuestions;
    if (pinnedToBottom() && containerRef) {
      requestAnimationFrame(() => {
        if (containerRef) {
          containerRef.scrollTop = containerRef.scrollHeight;
        }
      });
    }
  });

  const activeTurn = () => store.snapshot?.active_turn ?? null;
  const activeSteps = () => activeTurn()?.steps ?? [];
  const compactHistory = createMemo(() =>
    thoughtsMode() === "compact" ? compactReasoningRows(store.messages) : undefined,
  );
  const compactActive = createMemo(() =>
    thoughtsMode() === "compact" ? compactReasoningRows(activeSteps()) : undefined,
  );
  const hasMessages = () => store.messages.length > 0 || activeTurn() !== null;
  const scrollButton = useModalExit(() => !pinnedToBottom() && hasMessages(), LIST_EXIT_MS);
  const showWaitingIndicator = () => {
    const turn = activeTurn();
    if (!turn || (store.snapshot?.pending_questions.length ?? 0) > 0) return false;
    const steps = turn.steps ?? [];
    if (steps.length === 0) return true;
    const last = steps[steps.length - 1];
    if (last.reasoning.length > 0 && !last.reasoning_done) return false;
    if (last.assistant_text.length > 0 && last.tools.length === 0) return false;
    if (last.tools.some((tool) => tool.status === "running" || tool.status === "pending")) {
      return false;
    }
    return true;
  };

  return (
    <div class="relative flex-1 overflow-hidden">
      <div
        ref={containerRef}
        onScroll={handleScroll}
        class="h-full overflow-y-auto overscroll-y-contain px-4 py-6 sm:px-6"
      >
        <div class="mx-auto max-w-[780px] space-y-6" data-tool-flip-scope>
          <Show when={showSkeleton()}>
            <div class="space-y-5" aria-hidden="true">
              <div class="h-10 w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]" />
              <div class="space-y-2.5">
                <div class="h-3 w-11/12 rounded bg-[var(--bg-surface)]" />
                <div class="h-3 w-4/5 rounded bg-[var(--bg-surface)]" />
                <div class="h-3 w-2/3 rounded bg-[var(--bg-surface)]" />
              </div>
            </div>
          </Show>

          <Show when={store.nextBefore !== null}>
            <div class="flex justify-center">
              <button
                type="button"
                disabled={store.loadingEarlier}
                onClick={() => void loadEarlierMessages()}
                class="press-scale rounded-full border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                {store.loadingEarlier
                  ? t("messages.loading")
                  : t("messages.loadEarlier")}
              </button>
            </div>
          </Show>

          <For each={compactHistory()?.rows ?? store.messages}>
            {(message) => (
              <MessageRow
                message={message}
                compactTitle={compactHistory()?.titles.get(message)}
                onInspectSubagent={props.onInspectSubagent}
              />
            )}
          </For>

          <Show when={(store.snapshot?.shells ?? []).length > 0}>
            <div class="space-y-4">
              <For each={store.snapshot?.shells ?? []}>{(shell) => <ShellBlock shell={shell} />}</For>
            </div>
          </Show>

          <Show when={activeTurn()}>
            <div class="space-y-5">
              <For each={compactActive()?.rows ?? activeSteps()}>
                {(step) => {
                  const isLastStep = () => step === activeSteps().at(-1);
                  const stream = useStreamText(
                    () => step.stream_key ?? null,
                    () => step.assistant_text ?? "",
                  );
                  return (
                    <div data-tool-flip class="anim-fade-up space-y-3">
                      <MessageReasoning
                        text={step.reasoning}
                        compactTitle={compactActive()?.titles.get(step)}
                        streaming={!step.reasoning_done}
                      />
                      <Show when={stream.text().length > 0}>
                        <div class="text-[15px] leading-relaxed text-[var(--text-primary)]">
                          <MarkdownBlock content={stream.text()} streaming={stream.pending() || (isLastStep() && (step.tools ?? []).length === 0)} />
                          <Show when={isLastStep() && (step.tools ?? []).length === 0}>
                            <span class="stream-caret" aria-hidden="true" />
                          </Show>
                        </div>
                      </Show>
                      <Show when={(step.tools ?? []).length > 0}>
                        <ToolList tools={step.tools ?? []} />
                      </Show>
                    </div>
                  );
                }}
              </For>

              <Show when={showWaitingIndicator()}>
                <div class="inline-flex items-center gap-2.5 py-1 text-xs">
                  <span class="tui-scanner inline-flex items-center gap-[2px]" aria-hidden="true">
                    <span class="tui-scanner-cell" style={{ "--i": "0" }} />
                    <span class="tui-scanner-cell" style={{ "--i": "1" }} />
                    <span class="tui-scanner-cell" style={{ "--i": "2" }} />
                    <span class="tui-scanner-cell" style={{ "--i": "3" }} />
                  </span>
                  <span class="font-mono text-[11.5px] text-[var(--text-muted)]">
                    {t("messages.running")}
                  </span>
                </div>
              </Show>
            </div>
          </Show>

          <QuestionPanels />

          <Show when={store.compactionPreview !== null}>
            <div class="anim-fade-up rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] px-4 py-3 text-xs">
              <div class="mb-1.5 flex items-center gap-2 font-mono text-[11.5px] text-[var(--text-secondary)]">
                <span class="tui-scanner inline-flex items-center gap-[2px]" aria-hidden="true">
                  <span class="tui-scanner-cell" style={{ "--i": "0" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "1" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "2" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "3" }} />
                </span>
                <span>{t("messages.compacting")}</span>
              </div>
              <Show when={store.compactionPreview}>
                {(preview) => (
                  <pre class="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px] text-[var(--text-secondary)]">
                    {preview()}
                  </pre>
                )}
              </Show>
            </div>
          </Show>
        </div>
      </div>

      <Show when={scrollButton.mounted()}>
        <button
          type="button"
          onClick={scrollToBottom}
          aria-label={t("messages.scrollBottom")}
          class={`${scrollButton.closing() ? "list-item-leaving" : "anim-popover"} press-scale absolute bottom-4 right-5 flex h-9 w-9 items-center justify-center rounded-full border border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] shadow-[var(--shadow-popover)] hover:border-[var(--accent-border)] hover:text-[var(--text-primary)]`}
        >
          <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
            <path
              fill-rule="evenodd"
              d="M10 3.25a.75.75 0 0 1 .75.75v10.19l3.72-3.72a.75.75 0 1 1 1.06 1.06l-5 5a.75.75 0 0 1-1.06 0l-5-5a.75.75 0 1 1 1.06-1.06l3.72 3.72V4a.75.75 0 0 1 .75-.75Z"
              clip-rule="evenodd"
            />
          </svg>
        </button>
      </Show>
    </div>
  );
}
