import { For, Show, createEffect, createSignal } from "solid-js";
import { loadEarlierMessages, store } from "../store";
import type { HistoryMessageView } from "../types";
import { MarkdownBlock } from "./MarkdownBlock";
import { ToolCard } from "./ToolCard";

function ReasoningBlock(props: { text: string; streaming?: boolean }) {
  const [open, setOpen] = createSignal(false);

  return (
    <div class="rounded-md border border-[#1f2636] bg-[#10141d]">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        class="flex w-full items-center justify-between px-3 py-1.5 text-left text-xs text-[#8b949e] transition hover:text-[#cbd5e1]"
      >
        <span class="font-mono">
          {props.streaming ? "Reasoning..." : "Reasoning"}
        </span>
        <span class="font-mono text-[11px]">{open() ? "Hide" : "Show"}</span>
      </button>
      <Show when={open()}>
        <div class="border-t border-[#1c2230] px-3 py-2 text-xs text-[#9ca3af]">
          <pre class="whitespace-pre-wrap break-words font-mono text-[11px] leading-relaxed">
            {props.text}
          </pre>
        </div>
      </Show>
    </div>
  );
}

function MessageRow(props: { message: HistoryMessageView }) {
  return (
    <Show
      when={props.message.role !== "summary"}
      fallback={
        <div class="rounded-md border border-[#243044] bg-[#111722] px-3.5 py-2.5 text-xs text-[#9ca3af]">
          <div class="mb-1 font-mono text-[11px] uppercase tracking-wider text-[#6e7681]">
            Context Summary
          </div>
          <MarkdownBlock content={props.message.text} />
        </div>
      }
    >
      <Show
        when={props.message.role === "user"}
        fallback={
          <div class="space-y-2.5">
            <Show when={props.message.reasoning}>
              {(reasoning) => <ReasoningBlock text={reasoning()} />}
            </Show>
            <Show when={props.message.tools.length > 0}>
              <div class="space-y-1.5">
                <For each={props.message.tools}>
                  {(tool) => <ToolCard tool={tool} />}
                </For>
              </div>
            </Show>
            <Show when={props.message.text.trim().length > 0}>
              <div class="text-sm leading-relaxed text-[#e6edf3]">
                <MarkdownBlock content={props.message.text} />
              </div>
            </Show>
          </div>
        }
      >
        <div class="flex justify-end">
          <div class="max-w-[88%] rounded-lg border border-[#2a3448] bg-[#182030] px-3.5 py-2.5 text-sm text-[#e6edf3]">
            <Show when={props.message.attachments.length > 0}>
              <div class="mb-2 flex flex-wrap gap-1.5">
                <For each={props.message.attachments}>
                  {(att) => (
                    <span class="rounded border border-[#32405a] bg-[#111826] px-2 py-0.5 font-mono text-[11px] text-[#93c5fd]">
                      {att.label}
                    </span>
                  )}
                </For>
              </div>
            </Show>
            <div class="whitespace-pre-wrap break-words leading-relaxed">
              {props.message.text}
            </div>
          </div>
        </div>
      </Show>
    </Show>
  );
}

export function MessageList() {
  let containerRef: HTMLDivElement | undefined;
  const [pinnedToBottom, setPinnedToBottom] = createSignal(true);

  function handleScroll() {
    if (!containerRef) {
      return;
    }
    const distance =
      containerRef.scrollHeight - containerRef.scrollTop - containerRef.clientHeight;
    setPinnedToBottom(distance < 80);
  }

  createEffect(() => {
    const count = store.messages.length;
    const activeTextLen = store.snapshot?.active_turn?.assistant_text.length ?? 0;
    const activeToolsLen = store.snapshot?.active_turn?.tools.length ?? 0;
    const reasoningLen = store.snapshot?.active_turn?.reasoning.length ?? 0;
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

  return (
    <div
      ref={containerRef}
      onScroll={handleScroll}
      class="flex-1 overflow-y-auto px-3 py-4 sm:px-6"
    >
      <div class="mx-auto max-w-3xl space-y-5">
        <Show when={store.nextBefore !== null}>
          <div class="flex justify-center">
            <button
              type="button"
              disabled={store.loadingEarlier}
              onClick={() => void loadEarlierMessages()}
              class="rounded-md border border-[#232a3a] bg-[#141923] px-3 py-1.5 text-xs text-[#9ca3af] transition hover:border-[#344058] hover:text-[#e6edf3] disabled:opacity-50"
            >
              {store.loadingEarlier ? "Loading..." : "Load earlier messages"}
            </button>
          </div>
        </Show>

        <Show when={todos().length > 0}>
          <div class="rounded-md border border-[#232a3a] bg-[#121620] px-3 py-2 text-xs">
            <div class="mb-1.5 font-mono text-[11px] uppercase tracking-wider text-[#6e7681]">
              Todos
            </div>
            <div class="space-y-1">
              <For each={todos()}>
                {(item) => (
                  <div class="flex items-start gap-2 text-[#cbd5e1]">
                    <span class="mt-0.5 shrink-0 font-mono text-[11px] text-[#8b949e]">
                      [{item.status}]
                    </span>
                    <span class="break-words">{item.content}</span>
                  </div>
                )}
              </For>
            </div>
          </div>
        </Show>

        <Show
          when={store.messages.length > 0 || activeTurn() !== null}
          fallback={
            <div class="py-16 text-center text-sm text-[#6e7681]">
              Send a message to start this session.
            </div>
          }
        >
          <For each={store.messages}>
            {(message) => <MessageRow message={message} />}
          </For>
        </Show>

        <Show when={activeTurn()}>
          {(turn) => (
            <div class="space-y-2.5">
              <Show when={turn().reasoning.length > 0}>
                <ReasoningBlock
                  text={turn().reasoning}
                  streaming={!turn().reasoning_done}
                />
              </Show>
              <Show when={turn().tools.length > 0}>
                <div class="space-y-1.5">
                  <For each={turn().tools}>
                    {(tool) => <ToolCard tool={tool} />}
                  </For>
                </div>
              </Show>
              <Show when={turn().assistant_text.length > 0}>
                <div class="text-sm leading-relaxed text-[#e6edf3]">
                  <MarkdownBlock content={turn().assistant_text} streaming />
                </div>
              </Show>
              <Show
                when={
                  turn().assistant_text.length === 0 &&
                  turn().tools.length === 0 &&
                  turn().reasoning.length === 0
                }
              >
                <div class="flex items-center gap-2 text-xs text-[#8b949e]">
                  <span class="h-2 w-2 animate-pulse rounded-full bg-sky-400" />
                  <span class="font-mono">Running...</span>
                </div>
              </Show>
            </div>
          )}
        </Show>

        <Show when={store.compactionPreview}>
          {(preview) => (
            <div class="rounded-md border border-[#2a3347] bg-[#121722] px-3 py-2 text-xs text-[#9ca3af]">
              <div class="mb-1 font-mono text-[11px] text-sky-300">Compacting context...</div>
              <pre class="max-h-40 overflow-auto whitespace-pre-wrap break-words font-mono text-[11px]">
                {preview()}
              </pre>
            </div>
          )}
        </Show>
      </div>
    </div>
  );
}
