import { For, Show, createEffect, createSignal } from "solid-js";
import { t } from "../i18n";
import { loadEarlierMessages, store } from "../store";
import type { HistoryMessageView } from "../types";
import { MarkdownBlock } from "./MarkdownBlock";
import { ToolCard } from "./ToolCard";

function ReasoningBlock(props: { text: string; streaming?: boolean }) {
  const [open, setOpen] = createSignal(false);

  return (
    <div class="border-l-2 border-[var(--border-strong)] pl-3">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        class="group inline-flex items-center gap-1.5 py-1 text-left text-xs text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
      >
        <svg
          viewBox="0 0 16 16"
          fill="currentColor"
          class={`h-3.5 w-3.5 transition-transform duration-200 ${
            open() ? "rotate-90 text-[var(--text-secondary)]" : ""
          }`}
        >
          <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
        </svg>
        <span
          class={`font-medium ${
            props.streaming ? "shimmer-text" : "text-[var(--text-secondary)]"
          }`}
        >
          {props.streaming
            ? t("messages.reasoningStreaming")
            : t("messages.reasoning")}
        </span>
      </button>

      <div class="accordion-grid" data-open={open() ? "true" : "false"}>
        <div class="accordion-inner">
          <pre class="max-h-72 overflow-auto pb-1.5 pt-1 whitespace-pre-wrap break-words font-mono text-[11.5px] leading-relaxed text-[var(--text-muted)]">
            {props.text}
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
    void navigator.clipboard?.writeText(props.text).then(() => {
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

function TodoStatusIcon(props: { status: string }) {
  switch (props.status) {
    case "completed":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.9" class="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--ok)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      );
    case "in_progress":
      return (
        <span class="mt-1 h-2.5 w-2.5 shrink-0 animate-pulse rounded-full bg-[var(--accent)]" />
      );
    case "blocked":
      return (
        <span class="mt-1 h-2.5 w-2.5 shrink-0 rounded-full bg-[var(--danger)]" />
      );
    case "cancelled":
      return (
        <span class="mt-1.5 h-0.5 w-2.5 shrink-0 rounded-full bg-[var(--text-muted)]" />
      );
    default:
      return (
        <span class="mt-1 h-2.5 w-2.5 shrink-0 rounded-full border border-[var(--border-strong)]" />
      );
  }
}

function todoStatusLabel(status: string): string {
  switch (status) {
    case "completed":
      return t("todo.completed");
    case "in_progress":
      return t("todo.in_progress");
    case "blocked":
      return t("todo.blocked");
    case "cancelled":
      return t("todo.cancelled");
    default:
      return t("todo.pending");
  }
}

function MessageRow(props: { message: HistoryMessageView }) {
  const tools = () => props.message.tools ?? [];
  const attachments = () => props.message.attachments ?? [];

  return (
    <Show
      when={props.message.role !== "summary"}
      fallback={
        <div class="anim-fade-up rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3 text-xs text-[var(--text-secondary)]">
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
          <div class="anim-fade-up group space-y-3">
            <Show when={props.message.reasoning}>
              {(reasoning) => <ReasoningBlock text={reasoning()} />}
            </Show>
            <Show when={tools().length > 0}>
              <div class="space-y-1.5">
                <For each={tools()}>
                  {(tool) => <ToolCard tool={tool} />}
                </For>
              </div>
            </Show>
            <Show when={(props.message.text ?? "").trim().length > 0}>
              <div class="text-[15px] leading-relaxed text-[var(--text-primary)]">
                <MarkdownBlock content={props.message.text ?? ""} />
              </div>
              <div class="flex items-center gap-1 opacity-0 transition-opacity duration-150 group-hover:opacity-100 focus-within:opacity-100">
                <CopyButton text={props.message.text ?? ""} />
              </div>
            </Show>
          </div>
        }
      >
        <div class="anim-fade-up group flex flex-col items-end gap-1">
          <div class="max-w-[86%] rounded-2xl rounded-br-sm border border-[var(--border-user-bubble)] bg-[var(--bg-user-bubble)] px-4 py-2.5 text-[14.5px] leading-relaxed text-[var(--text-primary)] sm:max-w-[78%]">
            <Show when={attachments().length > 0}>
              <div class="mb-2 flex flex-wrap gap-1.5">
                <For each={attachments()}>
                  {(att) => (
                    <span class="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 py-0.5 font-mono text-[11px] text-[var(--text-secondary)]">
                      <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3 text-[var(--accent)]">
                        <path d="M2.5 3A1.5 1.5 0 0 0 1 4.5v7A1.5 1.5 0 0 0 2.5 13h11a1.5 1.5 0 0 0 1.5-1.5v-7A1.5 1.5 0 0 0 13.5 3h-11Zm1.75 7.5 2.15-2.15a.5.5 0 0 1 .7 0l1.4 1.4 1.9-1.9a.5.5 0 0 1 .7 0l2.15 2.15v.5a.5.5 0 0 1-.5.5h-8a.5.5 0 0 1-.5-.5v-.5Z" />
                      </svg>
                      <span>{att.label}</span>
                    </span>
                  )}
                </For>
              </div>
            </Show>
            <div class="whitespace-pre-wrap break-words">{props.message.text ?? ""}</div>
          </div>
          <Show when={(props.message.text ?? "").trim().length > 0}>
            <div class="opacity-0 transition-opacity duration-150 group-hover:opacity-100 focus-within:opacity-100">
              <CopyButton text={props.message.text ?? ""} />
            </div>
          </Show>
        </div>
      </Show>
    </Show>
  );
}

export function MessageList() {
  let containerRef: HTMLDivElement | undefined;
  const [pinnedToBottom, setPinnedToBottom] = createSignal(true);
  const [todosOpen, setTodosOpen] = createSignal(true);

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
    containerRef.scrollTo({ top: containerRef.scrollHeight, behavior: "smooth" });
  }

  createEffect(() => {
    const count = store.messages.length;
    const activeTextLen = store.snapshot?.active_turn?.assistant_text?.length ?? 0;
    const activeToolsLen = store.snapshot?.active_turn?.tools?.length ?? 0;
    const reasoningLen = store.snapshot?.active_turn?.reasoning?.length ?? 0;
    void count;
    void activeTextLen;
    void activeToolsLen;
    void reasoningLen;
    if (pinnedToBottom() && containerRef) {
      requestAnimationFrame(() => {
        if (containerRef) {
          containerRef.scrollTop = containerRef.scrollHeight;
        }
      });
    }
  });

  const activeTurn = () => store.snapshot?.active_turn ?? null;
  const todos = () => store.snapshot?.todos ?? [];
  const completedTodos = () =>
    todos().filter((item) => item.status === "completed").length;
  const hasMessages = () => store.messages.length > 0 || activeTurn() !== null;

  return (
    <div class="relative flex-1 overflow-hidden">
      <div
        ref={containerRef}
        onScroll={handleScroll}
        class="h-full overflow-y-auto px-4 py-6 sm:px-6"
      >
        <div class="mx-auto flex min-h-full max-w-[780px] flex-col">
          <div
            class={`flex flex-1 flex-col space-y-6 ${
              !hasMessages() ? "justify-center" : ""
            }`}
          >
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

            <Show when={todos().length > 0}>
              <div class="anim-fade-up overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
                <button
                  type="button"
                  onClick={() => setTodosOpen((v) => !v)}
                  class="flex w-full items-center justify-between gap-3 px-4 py-2.5 text-left transition hover:bg-[var(--bg-surface-hover)]/60"
                >
                  <div class="flex items-center gap-2.5">
                    <span class="text-[12px] font-semibold text-[var(--text-primary)]">
                      {t("messages.todos")}
                    </span>
                    <div class="h-1.5 w-20 overflow-hidden rounded-full bg-[var(--border-subtle)]">
                      <div
                        class="h-full rounded-full bg-[var(--ok)] transition-all duration-300"
                        style={{
                          width: `${Math.round((completedTodos() / todos().length) * 100)}%`,
                        }}
                      />
                    </div>
                    <span class="font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
                      {completedTodos()}/{todos().length}
                    </span>
                  </div>
                  <svg
                    viewBox="0 0 16 16"
                    fill="currentColor"
                    class={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform duration-200 ${
                      todosOpen() ? "rotate-90" : ""
                    }`}
                  >
                    <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                  </svg>
                </button>

                <div class="accordion-grid" data-open={todosOpen() ? "true" : "false"}>
                  <div class="accordion-inner">
                    <div class="space-y-1.5 border-t border-[var(--border-subtle)] px-4 py-2.5">
                      <For each={todos()}>
                        {(item) => (
                          <div class="flex items-start gap-2.5 text-[12.5px] leading-snug">
                            <TodoStatusIcon status={item.status} />
                            <span
                              class={`flex-1 break-words ${
                                item.status === "completed" ||
                                item.status === "cancelled"
                                  ? "text-[var(--text-muted)] line-through"
                                  : "text-[var(--text-primary)]"
                              }`}
                            >
                              {item.content}
                            </span>
                            <span class="shrink-0 text-[11px] text-[var(--text-muted)]">
                              {todoStatusLabel(item.status)}
                            </span>
                          </div>
                        )}
                      </For>
                    </div>
                  </div>
                </div>
              </div>
            </Show>

            <Show
              when={hasMessages()}
              fallback={
                <div class="anim-fade-up flex flex-col items-center justify-center py-12 text-center">
                  <img
                    src="/icon.svg"
                    alt="letcode"
                    class="mb-5 h-11 w-11 rounded-2xl border border-[var(--border-subtle)]"
                  />
                  <h2 class="text-[20px] font-semibold tracking-[-0.025em] text-[var(--text-primary)]">
                    {t("messages.emptyTitle")}
                  </h2>
                  <p class="mt-2 max-w-md text-[13.5px] leading-relaxed text-[var(--text-secondary)]">
                    {t("messages.emptySubtitle", {
                      workspace: store.snapshot?.workspace_name ?? "letcode",
                    })}
                  </p>
                  <div class="mt-7 flex flex-wrap items-center justify-center gap-2 text-[11.5px] text-[var(--text-muted)]">
                    <span class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1">
                      {t("messages.hintEnter")}
                    </span>
                    <span class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1">
                      {t("messages.hintNewline")}
                    </span>
                    <span class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1">
                      {t("messages.hintSlash")}
                    </span>
                    <span class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1">
                      {t("messages.hintPaste")}
                    </span>
                  </div>
                </div>
              }
            >
              <For each={store.messages}>
                {(message) => <MessageRow message={message} />}
              </For>
            </Show>

            <Show when={activeTurn()}>
              {(turn) => (
                <div class="anim-fade-up space-y-3">
                  <Show when={(turn().reasoning ?? "").length > 0}>
                    <ReasoningBlock
                      text={turn().reasoning}
                      streaming={!turn().reasoning_done}
                    />
                  </Show>
                  <Show when={(turn().tools ?? []).length > 0}>
                    <div class="space-y-1.5">
                      <For each={turn().tools ?? []}>
                        {(tool) => <ToolCard tool={tool} />}
                      </For>
                    </div>
                  </Show>
                  <Show when={(turn().assistant_text ?? "").length > 0}>
                    <div class="text-[15px] leading-relaxed text-[var(--text-primary)]">
                      <MarkdownBlock content={turn().assistant_text} streaming />
                    </div>
                  </Show>
                  <Show
                    when={
                      (turn().assistant_text ?? "").length === 0 &&
                      (turn().tools ?? []).length === 0 &&
                      (turn().reasoning ?? "").length === 0
                    }
                  >
                    <div class="inline-flex items-center gap-2 py-1 text-xs">
                      <span class="h-2 w-2 animate-pulse rounded-full bg-[var(--accent)]" />
                      <span class="shimmer-text font-medium">
                        {t("messages.running")}
                      </span>
                    </div>
                  </Show>
                </div>
              )}
            </Show>

            <Show when={store.compactionPreview !== null}>
              <div class="anim-fade-up rounded-2xl border border-[var(--accent-border)] bg-[var(--bg-surface)] px-4 py-3 text-xs">
                <div class="mb-1.5 flex items-center gap-2 font-medium text-[var(--accent)]">
                  <span class="h-1.5 w-1.5 animate-pulse rounded-full bg-[var(--accent)]" />
                  <span class="shimmer-text">{t("messages.compacting")}</span>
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
      </div>

      <Show when={!pinnedToBottom() && hasMessages()}>
        <button
          type="button"
          onClick={scrollToBottom}
          aria-label={t("messages.scrollBottom")}
          class="anim-popover press-scale absolute bottom-4 right-5 flex h-9 w-9 items-center justify-center rounded-full border border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] shadow-[var(--shadow-popover)] hover:border-[var(--accent-border)] hover:text-[var(--text-primary)]"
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
