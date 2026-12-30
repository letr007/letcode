import { For, Show, createEffect, createMemo, createSignal, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { t } from "../i18n";
import { copyText } from "../clipboard";
import { useModalExit } from "./useModalExit";
import { afterDisclosure } from "./heightMotion";
import { processMode } from "../preferences";
import { loadEarlierMessages, store } from "../store";
import { scopedPath } from "../workspace/scope";
import type { ActiveTurnStepView, HistoryAttachmentView, HistoryMessageView } from "../types";
import { AgentActivityCard } from "./AgentActivityCard";
import { agentActivityKind } from "./agentActivity";
import { LIST_EXIT_MS } from "./useLeavingList";
import { MarkdownBlock, followMarkdownImages } from "./MarkdownBlock";
import { MessageReasoning } from "./MessageReasoning";
import { filterActiveSteps, filterHistoryRows, type TurnSummary } from "./reasoning";
import { HistoryTime, TurnTime } from "./TimingLabel";
import { waitingKind } from "./timing";
import { ShellBlock } from "./ShellBlock";
import { ToolList } from "./ToolCard";
import { streamRevision } from "./streamText";
import { timelineRows } from "./timelineRows";
import { useStreamText } from "./useStreamText";
import { UserMessageActions } from "./UserMessageActions";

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
      aria-label={copied() ? t("messages.copied") : t("messages.copyMessage")}
      class={`press-scale inline-flex items-center justify-center rounded-md p-1 text-meta transition ${
        copied()
          ? "text-[var(--ok)]"
          : "text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
      }`}
    >
      <Show
        when={copied()}
        fallback={
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="size-4">
            <rect x="5.2" y="5.2" width="8.3" height="8.3" rx="1.6" />
            <path stroke-linecap="round" d="M3.5 10.8H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6.3A1.5 1.5 0 0 1 10.8 3v.5" />
          </svg>
        }
      >
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="size-4">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      </Show>
    </button>
  );
}

const seenStreamKeys = new Set<string>();

function markStreamKeySeen(key?: string | null) {
  if (!key) return;
  seenStreamKeys.add(key);
  if (seenStreamKeys.size > 400) {
    const first = seenStreamKeys.values().next().value;
    if (first !== undefined) seenStreamKeys.delete(first);
  }
}

function AssistantHeading() {
  return (
    <div class="assistant-heading">
      <img src="/icon.svg" alt="" width="20" height="20" />
      letcode
    </div>
  );
}

function MessageRow(props: {
  message: HistoryMessageView;
  compactTitle?: string;
  summary?: TurnSummary;
  expandedTurns: Map<string, boolean>;
  onInspectSubagent?: (id: string) => void;
}) {
  const alreadyAnimated = Boolean(
    props.message.stream_key && seenStreamKeys.has(props.message.stream_key),
  );
  const tools = () => props.message.tools ?? [];
  const attachments = () => props.message.attachments ?? [];
  const [preview, setPreview] = createSignal<string | null>(null);
  const stream = useStreamText(
    () => props.message.stream_key ?? null,
    () => props.message.text ?? "",
  );

  function RowTime() {
    return (
      <Show when={props.summary}>
        {(summary) => (
          <HistoryTime summary={summary()} expanded={props.expandedTurns}>
            {(message, title) => (
              <MessageRow
                message={message}
                compactTitle={title}
                expandedTurns={props.expandedTurns}
                onInspectSubagent={props.onInspectSubagent}
              />
            )}
          </HistoryTime>
        )}
      </Show>
    );
  }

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
          class="anim-fade-up border-y border-[var(--border-subtle)] py-3 text-meta text-[var(--text-secondary)]"
        >
          <div class="mb-2 text-meta font-medium text-[var(--text-muted)]">
            {t("messages.contextSummary")}
          </div>
          <MarkdownBlock content={props.message.text ?? ""} />
          <RowTime />
        </div>
      }
    >
      <Show
        when={props.message.role === "user"}
        fallback={
          <div class={`${alreadyAnimated ? "" : "anim-fade-up "}assistant-row group flex flex-col gap-2`}>
            <AssistantHeading />
            <Show when={!props.summary?.quiet}>
              <RowTime />
            </Show>
            <MessageReasoning
              text={props.message.reasoning}
              compactTitle={props.compactTitle}
              cacheKey={props.message.stream_key ?? props.message.id}
            />
            <Show when={stream.text().trim().length > 0}>
              <div class="text-body text-[var(--text-prose)]">
                <MarkdownBlock content={stream.text()} streaming={stream.pending()} />
              </div>
              <div class="user-message-actions flex items-center gap-1">
                <CopyButton text={props.message.text ?? ""} />
                <Show when={props.summary?.quiet}>
                  <RowTime />
                </Show>
              </div>
            </Show>
            <Show when={tools().length > 0}>
              <ToolList tools={tools()} onInspectSubagent={props.onInspectSubagent} />
            </Show>
          </div>
        }
      >
        <div class="user-row anim-fade-up group flex flex-col items-stretch gap-1">
          <UserMessageActions
            message={props.message}
            accessory={
              <Show when={(props.message.text ?? "").trim().length > 0}>
                <CopyButton text={props.message.text ?? ""} />
              </Show>
            }
          >
            {(content) => (
              <div class="user-bubble text-body text-[var(--text-primary)]">
                <div class="min-w-0 space-y-2">
                  <Show when={props.message.selected_skills?.length}>
                    <div class="flex flex-wrap gap-2">
                      <For each={props.message.selected_skills}>
                        {(name) => (
                          <span class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1 font-mono text-meta text-[var(--text-secondary)]">
                            [Skill: {name}]
                          </span>
                        )}
                      </For>
                    </div>
                  </Show>
                  <Show when={attachments().length > 0}>
                    <div class="flex flex-wrap gap-2">
                      <For each={attachments()}>
                        {(att) => (
                          <Show
                            when={att.mime.startsWith("image/") && attachmentUrl(att).length > 0}
                            fallback={
                              <span class="inline-flex items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-1 font-mono text-meta text-[var(--text-secondary)]">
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
          <RowTime />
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
                    class="max-h-full max-w-full rounded-lg object-contain shadow-[var(--shadow-elevated)]"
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
      <Show when={!props.message.subagent_result} fallback={
        <AgentActivityCard message={props.message} onInspectSubagent={props.onInspectSubagent} />
      }>
        <div class="assistant-row anim-fade-up flex flex-col gap-2">
          <AssistantHeading />
          <AgentActivityCard message={props.message} />
          <RowTime />
        </div>
      </Show>
    </Show>
  );
}

function ActiveStepRow(props: {
  step: ActiveTurnStepView;
  last: boolean;
  compactTitle?: string;
  onInspectSubagent?: (id: string) => void;
}) {
  markStreamKeySeen(props.step.stream_key);
  const stream = useStreamText(() => props.step.stream_key ?? null, () => props.step.assistant_text);
  const showCaret = () => props.last && props.step.tools.length === 0;
  return (
    <div class="assistant-row anim-fade-up flex flex-col gap-2">
      <AssistantHeading />
      <MessageReasoning
        text={props.step.reasoning}
        compactTitle={props.compactTitle}
        streaming={!props.step.reasoning_done}
        hasTurnTiming={!!store.snapshot?.active_turn?.timing}
        cacheKey={props.step.stream_key ?? undefined}
      />
      <Show when={stream.text().length > 0}>
        <div class="text-body text-[var(--text-prose)]">
          <MarkdownBlock content={stream.text()} streaming={stream.pending()} />
          <Show when={showCaret()}>
            <span class="stream-caret" aria-hidden="true" />
          </Show>
        </div>
      </Show>
      <Show when={props.step.tools.length > 0}>
        <ToolList tools={props.step.tools} onInspectSubagent={props.onInspectSubagent} />
      </Show>
    </div>
  );
}

export function MessageList(props: { onInspectSubagent?: (id: string) => void }) {
  let containerRef: HTMLDivElement | undefined;
  let lastSessionId: string | undefined;
  let lastTailUserId: string | undefined;
  let scrollingToBottom = false;
  let lastScrollTop = 0;
  let scrollUnlockTimer: number | undefined;
  const [pinnedToBottom, setPinnedToBottom] = createSignal(true);
  const [showSkeleton, setShowSkeleton] = createSignal(false);
  const expandedTurns = new Map<string, boolean>();

  function stopProgrammaticScroll() {
    scrollingToBottom = false;
    if (scrollUnlockTimer !== undefined) {
      window.clearTimeout(scrollUnlockTimer);
      scrollUnlockTimer = undefined;
    }
  }

  onCleanup(stopProgrammaticScroll);

  createEffect(() => {
    const sessionId = store.snapshot?.session.id;
    if (!sessionId || sessionId === lastSessionId) {
      return;
    }
    lastSessionId = sessionId;
    lastScrollTop = 0;
    expandedTurns.clear();
    lastTailUserId = undefined;
    stopProgrammaticScroll();
    setPinnedToBottom(true);
    requestAnimationFrame(() => {
      if (containerRef) {
        containerRef.scrollTop = containerRef.scrollHeight;
      }
    });
  });

  createEffect(() => {
    const msgs = store.messages;
    const tail = msgs[msgs.length - 1];
    if (!tail) return;
    if (tail.role === "user" && tail.id !== lastTailUserId) {
      const hadPrevious = lastTailUserId !== undefined;
      lastTailUserId = tail.id;
      if (hadPrevious && !pinnedToBottom()) {
        stopProgrammaticScroll();
        setPinnedToBottom(true);
        requestAnimationFrame(() => {
          if (containerRef) {
            containerRef.scrollTop = containerRef.scrollHeight;
          }
        });
      }
    } else if (lastTailUserId === undefined) {
      const lastUser = [...msgs].reverse().find((m) => m.role === "user");
      if (lastUser) lastTailUserId = lastUser.id;
    }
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
    const top = containerRef.scrollTop;
    const movedUp = top < lastScrollTop;
    lastScrollTop = top;
    const distance = containerRef.scrollHeight - top - containerRef.clientHeight;
    if (scrollingToBottom) {
      if (distance < 80) {
        stopProgrammaticScroll();
        setPinnedToBottom(true);
      }
      return;
    }
    // Scroll anchoring can move the viewport down before image load events fire.
    if (distance < 80 || movedUp) setPinnedToBottom(distance < 80);
  }

  function scrollToBottom() {
    if (!containerRef) {
      return;
    }
    stopProgrammaticScroll();
    setPinnedToBottom(true);
    const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (!reduced) {
      scrollingToBottom = true;
      scrollUnlockTimer = window.setTimeout(() => {
        scrollingToBottom = false;
        scrollUnlockTimer = undefined;
        if (containerRef && pinnedToBottom()) containerRef.scrollTop = containerRef.scrollHeight;
      }, 700);
    }
    containerRef.scrollTo({ top: containerRef.scrollHeight, behavior: reduced ? "auto" : "smooth" });
  }

  async function handleLoadEarlier() {
    const el = containerRef;
    const prevHeight = el?.scrollHeight ?? 0;
    const prevTop = el?.scrollTop ?? 0;
    await loadEarlierMessages();
    if (!el) return;
    requestAnimationFrame(() => {
      const delta = el.scrollHeight - prevHeight;
      if (delta > 0) {
        el.scrollTop = prevTop + delta;
      }
    });
  }

  function handleToolLayout(event: Event) {
    const detail = event.target as HTMLElement;
    stopProgrammaticScroll();
    setPinnedToBottom(false);
    afterDisclosure(detail, handleScroll);
  }

  onMount(() => {
    const node = containerRef;
    if (!node) {
      return;
    }
    followMarkdownImages(node, () => pinnedToBottom() && !scrollingToBottom);
    node.addEventListener("toolcard:layout", handleToolLayout);
    onCleanup(() => node.removeEventListener("toolcard:layout", handleToolLayout));
  });

  createEffect(() => {
    streamRevision();
    if (!pinnedToBottom() || scrollingToBottom || !containerRef) return;
    containerRef.scrollTop = containerRef.scrollHeight;
  });

  createEffect(() => {
    const count = store.messages.length;
    const steps = store.snapshot?.active_turn?.steps ?? [];
    let progress = 0;
    for (const step of steps) {
      progress +=
        step.assistant_text.length + step.reasoning.length + step.tools.length * 16;
      for (const tool of step.tools) {
        progress += tool.output.length;
      }
    }
    for (const shell of shells()) {
      progress += shell.stdout.length + shell.stderr.length;
    }
    void count;
    void progress;
    if (pinnedToBottom() && !scrollingToBottom && containerRef) {
      requestAnimationFrame(() => {
        if (containerRef && pinnedToBottom() && !scrollingToBottom) {
          containerRef.scrollTop = containerRef.scrollHeight;
        }
      });
    }
  });

  const activeTurn = () => store.snapshot?.active_turn ?? null;
  const activeSteps = () => activeTurn()?.steps ?? [];
  const filteredHistory = createMemo(() => filterHistoryRows(store.messages, processMode()));
  const filteredActive = createMemo(() => filterActiveSteps(activeSteps(), processMode()));
  const shells = () => store.snapshot?.shells ?? [];
  const rows = createMemo(() =>
    timelineRows(filteredHistory().rows, filteredActive().rows, shells()),
  );
  const scrollButton = useModalExit(
    () => !pinnedToBottom() && (rows().length > 0 || activeTurn() !== null),
    LIST_EXIT_MS,
  );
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
        onWheel={stopProgrammaticScroll}
        onTouchStart={stopProgrammaticScroll}
        class="h-full overflow-y-auto overscroll-y-contain px-4 pb-4 pt-6 sm:px-6 sm:pt-8"
      >
        <div class="thread mx-auto max-w-thread" data-process-mode={processMode()}>
          <Show when={showSkeleton()}>
            <div class="space-y-4" aria-hidden="true">
              <div class="h-10 w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]" />
              <div class="space-y-3">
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
                onClick={() => void handleLoadEarlier()}
                class="press-scale min-h-[var(--control-height)] rounded-lg px-3 py-2 text-meta font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                {store.loadingEarlier
                  ? t("messages.loading")
                  : t("messages.loadEarlier")}
              </button>
            </div>
          </Show>

          <For each={rows()}>
            {(row) => {
              if ("command" in row) return <ShellBlock shell={row} />;
              if ("role" in row) {
                return (
                  <MessageRow
                    message={row}
                    summary={filteredHistory().summaries.get(row)}
                    expandedTurns={expandedTurns}
                    compactTitle={filteredHistory().titles?.get(row)}
                    onInspectSubagent={props.onInspectSubagent}
                  />
                );
              }
              return (
                <ActiveStepRow
                  step={row}
                  last={row === activeSteps().at(-1)}
                  compactTitle={filteredActive().titles?.get(row)}
                  onInspectSubagent={props.onInspectSubagent}
                />
              );
            }}
          </For>

          <Show when={activeTurn()?.timing || showWaitingIndicator()}>
            <div class="flex items-center gap-2 py-1 text-meta">
              <Show when={showWaitingIndicator() && activeTurn()?.timing?.waiting_since_ms == null}>
                <span class="tui-scanner inline-flex items-center gap-1" aria-hidden="true">
                  <span class="tui-scanner-cell" style={{ "--i": "0" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "1" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "2" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "3" }} />
                </span>
              </Show>
              <Show
                when={activeTurn()?.timing}
                fallback={<span class="font-mono text-meta text-[var(--text-muted)]">{t("messages.running")}</span>}
              >
                {(timing) => <TurnTime timing={timing()} waitKind={waitingKind(store.snapshot)} />}
              </Show>
            </div>
          </Show>

          <Show when={store.compactionPreview !== null}>
            <div class="anim-fade-up rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] px-4 py-3 text-meta">
              <div class="mb-2 flex items-center gap-2 font-mono text-meta text-[var(--text-secondary)]">
                <span class="tui-scanner inline-flex items-center gap-1" aria-hidden="true">
                  <span class="tui-scanner-cell" style={{ "--i": "0" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "1" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "2" }} />
                  <span class="tui-scanner-cell" style={{ "--i": "3" }} />
                </span>
                <span>{t("messages.compacting")}</span>
              </div>
              <Show when={store.compactionPreview}>
                {(preview) => (
                  <pre class="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-meta text-[var(--text-secondary)]">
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
          class={`${scrollButton.closing() ? "list-item-leaving" : "anim-popover"} press-scale absolute bottom-4 right-4 flex size-[var(--control-height)] items-center justify-center rounded-full border border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] shadow-[var(--shadow-popover)] hover:border-[var(--accent-border)] hover:text-[var(--text-primary)]`}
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
