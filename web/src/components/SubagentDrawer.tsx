import { For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { useModalExit } from "./useModalExit";
import { useCommandGrow } from "./useCommandGrow";
import { animatePanelSwitch, prefersReducedMotion, useNavIndicator } from "./useNavIndicator";
import * as api from "../api";
import { t } from "../i18n";
import { refreshChildSessions, store } from "../store";
import type { ActiveTurnView, ChildSessionView, HistoryMessageView } from "../types";
import { MarkdownBlock } from "./MarkdownBlock";
import {
  HistorianReportCard,
  ReviewDecisionCard,
  ReviewRequestCard,
  parseHistorianReport,
  parseReviewDecision,
  parseReviewRequest,
} from "./SubagentCards";
import { ToolCard } from "./ToolCard";

interface SubagentDrawerProps {
  open: boolean;
  initialChildId?: string | null;
  onClose: () => void;
}

function statusBadgeStyle(status: string): string {
  const lower = status.toLowerCase();
  if (lower === "running" || lower === "in_progress") {
    return "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]";
  }
  if (lower === "completed" || lower === "done" || lower === "success") {
    return "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)]";
  }
  if (lower === "failed" || lower === "error") {
    return "border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger)]";
  }
  return "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-muted)]";
}

function isRunningStatus(status: string): boolean {
  const lower = status.toLowerCase();
  return lower === "running" || lower === "in_progress";
}

function ChildMessageItem(props: { message: HistoryMessageView; agentName?: string }) {
  const [promptExpanded, setPromptExpanded] = createSignal(false);
  const [reasoningOpen, setReasoningOpen] = createSignal(false);
  let promptBodyRef: HTMLDivElement | undefined;
  let promptAnimation: Animation | undefined;

  function togglePrompt() {
    const el = promptBodyRef;
    if (!el || prefersReducedMotion()) {
      setPromptExpanded((v) => !v);
      return;
    }
    const fromHeight = el.getBoundingClientRect().height;
    setPromptExpanded((v) => !v);
    const toHeight = el.getBoundingClientRect().height;
    if (Math.abs(toHeight - fromHeight) < 1) return;
    promptAnimation?.cancel();
    promptAnimation = el.animate(
      [
        { height: `${fromHeight}px`, overflow: "hidden" },
        { height: `${toHeight}px`, overflow: "hidden" },
      ],
      { duration: 190, easing: "cubic-bezier(0.2, 0, 0, 1)" },
    );
  }

  const isUser = () => props.message.role === "user";
  const agent = () => (props.agentName ?? "").toLowerCase();
  const historian = createMemo(() =>
    agent() === "historian" && !isUser()
      ? parseHistorianReport(props.message.text)
      : null,
  );
  const reviewDecision = createMemo(() =>
    agent() === "reviewer" && !isUser()
      ? parseReviewDecision(props.message.text)
      : null,
  );
  const reviewRequest = createMemo(() =>
    agent() === "reviewer" && isUser()
      ? parseReviewRequest(props.message.text)
      : null,
  );

  return (
    <Show
      when={isUser()}
      fallback={
        <div class="space-y-2.5">
          <Show when={props.message.reasoning}>
            {(reasoning) => (
              <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)]/70">
                <button
                  type="button"
                  aria-expanded={reasoningOpen()}
                  onClick={() => setReasoningOpen((v) => !v)}
                  class="flex w-full items-center justify-between gap-2 px-3 py-1.5 text-left text-[11.5px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
                >
                  <span class="font-mono">{t("messages.reasoning")}</span>
                  <svg
                    viewBox="0 0 16 16"
                    fill="currentColor"
                    class={`h-3 w-3 transition-transform duration-200 ${reasoningOpen() ? "rotate-90" : ""}`}
                  >
                    <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                  </svg>
                </button>
                <div
                  class="accordion-grid"
                  data-open={reasoningOpen() ? "true" : "false"}
                  inert={!reasoningOpen() ? true : undefined}
                >
                  <div class="accordion-inner">
                    <div class="max-h-60 overflow-y-auto whitespace-pre-wrap border-t border-[var(--border-subtle)] px-3 py-2 font-mono text-[11.5px] leading-relaxed text-[var(--text-muted)]">
                      {reasoning()}
                    </div>
                  </div>
                </div>
              </div>
            )}
          </Show>

          <Show
            when={historian()}
            fallback={
              <Show
                when={reviewDecision()}
                fallback={
                  <Show when={props.message.text.trim().length > 0}>
                    <div class="text-[13.5px] leading-relaxed text-[var(--text-primary)]">
                      <MarkdownBlock content={props.message.text} />
                    </div>
                  </Show>
                }
              >
                {(decision) => <ReviewDecisionCard decision={decision()} />}
              </Show>
            }
          >
            {(report) => <HistorianReportCard report={report()} />}
          </Show>

          <Show when={(props.message.tools ?? []).length > 0}>
            <div class="space-y-1.5">
              <For each={props.message.tools}>{(tool) => <ToolCard tool={tool} />}</For>
            </div>
          </Show>
        </div>
      }
    >
      <Show when={reviewRequest()}>
        {(request) => <ReviewRequestCard request={request()} />}
      </Show>
      <Show when={!reviewRequest()}>
      <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-2">
        <button
          type="button"
          aria-expanded={promptExpanded()}
          onClick={togglePrompt}
          class="flex w-full items-center justify-between gap-2 text-left text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:text-[var(--text-primary)]"
        >
          <span class="font-mono uppercase tracking-wider text-[10.5px] text-[var(--text-muted)]">
            {t("subagents.prompt")}
          </span>
          <span class="inline-flex items-center gap-1 text-[11px] text-[var(--text-muted)]">
            <span>{promptExpanded() ? t("subagents.collapse") : t("subagents.expand")}</span>
            <svg
              viewBox="0 0 16 16"
              fill="currentColor"
              class={`h-3 w-3 transition-transform duration-200 ${promptExpanded() ? "rotate-90" : ""}`}
            >
              <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
            </svg>
          </span>
        </button>
        <div
          ref={promptBodyRef}
          class={`mt-1.5 whitespace-pre-wrap break-words font-mono text-[12px] leading-relaxed text-[var(--text-secondary)] ${
            promptExpanded() ? "" : "line-clamp-3"
          }`}
        >
          {props.message.text}
        </div>
      </div>
      </Show>
    </Show>
  );
}

export function SubagentDrawer(props: SubagentDrawerProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  let navRef: HTMLElement | undefined;
  let contentRef: HTMLDivElement | undefined;
  let panelAnimation: Animation | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [selectedId, setSelectedId] = createSignal<string | null>(null);
  const [messages, setMessages] = createSignal<HistoryMessageView[]>([]);
  const [activeTurn, setActiveTurn] = createSignal<ActiveTurnView | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);

  const children = () => store.childSessions;

  const selectedChild = createMemo<ChildSessionView | null>(() => {
    const id = selectedId();
    if (!id) return children()[0] ?? null;
    return children().find((c) => c.child_session_id === id) ?? children()[0] ?? null;
  });

  const navIndicator = useNavIndicator({
    open: () => props.open,
    activeKey: () => selectedChild()?.child_session_id ?? null,
    container: () => navRef,
    itemCount: () => children().length,
  });

  createEffect(
    on(
      () => selectedChild()?.child_session_id ?? null,
      (nextId, prevId) => {
        if (!props.open || !nextId || !prevId || nextId === prevId) return;
        const list = children();
        const prevIndex = list.findIndex((c) => c.child_session_id === prevId);
        const nextIndex = list.findIndex((c) => c.child_session_id === nextId);
        const direction = prevIndex >= 0 && nextIndex >= 0 && nextIndex < prevIndex ? -1 : 1;
        panelAnimation = animatePanelSwitch(contentRef, direction, panelAnimation);
      },
      { defer: true },
    ),
  );

  onCleanup(() => panelAnimation?.cancel());

  async function loadChild(childId: string, silent = false) {
    if (!silent) {
      setLoading(true);
    }
    setError(null);
    try {
      const sessionId = store.snapshot?.session.id ?? "current";
      const resp = await api.fetchChildSessionMessages(sessionId, childId);
      if (selectedChild()?.child_session_id === childId || selectedId() === childId) {
        setMessages(resp.messages ?? []);
        setActiveTurn(resp.active_turn ?? null);
      }
    } catch (err) {
      if (!silent) {
        setError(err instanceof Error ? err.message : t("store.unexpectedError"));
      }
    } finally {
      if (!silent) {
        setLoading(false);
      }
    }
  }

  createEffect(() => {
    if (!props.open) return;
    void refreshChildSessions();
    if (props.initialChildId) {
      setSelectedId(props.initialChildId);
    }
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        props.onClose();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown));
  });

  createEffect(() => {
    if (!props.open) return;
    const current = selectedChild();
    if (!current) {
      setMessages([]);
      setActiveTurn(null);
      return;
    }
    void loadChild(current.child_session_id, false);
  });

  createEffect(() => {
    const version = store.childActivityVersion;
    void version;
    if (!props.open) return;
    const current = selectedChild();
    if (!current) return;
    void loadChild(current.child_session_id, true);
  });

  createEffect(() => {
    if (!props.open) return;
    const current = selectedChild();
    if (!current || current.status.toLowerCase() !== "running") return;
    const timer = window.setInterval(() => {
      void loadChild(current.child_session_id, true);
    }, 1500);
    onCleanup(() => window.clearInterval(timer));
  });

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/60 backdrop-blur-[2px] sm:items-center sm:p-4`}
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            props.onClose();
          }
        }}
      >
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t("subagents.title")}
          ref={modalRef}
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex h-[86dvh] w-full max-w-4xl flex-col overflow-hidden rounded-t-xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] shadow-[var(--shadow-elevated)] sm:h-[80dvh] sm:rounded-xl`}
        >
          <div class="flex items-center justify-between gap-3 border-b border-[var(--border-subtle)] px-5 py-3.5">
            <div class="flex min-w-0 items-center gap-2.5">
              <h2 class="text-[14.5px] font-semibold text-[var(--text-primary)]">
                {t("subagents.title")}
              </h2>
              <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[11px] text-[var(--text-muted)]">
                {children().length}
              </span>
            </div>
            <div class="flex items-center gap-1.5">
              <Show when={selectedChild()}>
                {(child) => (
                  <button
                    type="button"
                    onClick={() => void loadChild(child().child_session_id, false)}
                    class="press-scale inline-flex items-center gap-1.5 rounded-lg px-2 py-1 text-[11.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                  >
                    <svg
                      viewBox="0 0 16 16"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.6"
                      class={`h-3 w-3 ${loading() ? "animate-spin" : ""}`}
                    >
                      <path stroke-linecap="round" stroke-linejoin="round" d="M13 8a5 5 0 1 1-1.35-3.42M13 3.2v2.4h-2.4" />
                    </svg>
                    <span>{t("subagents.refresh")}</span>
                  </button>
                )}
              </Show>
              <button
                type="button"
                onClick={() => props.onClose()}
                aria-label={t("settings.close")}
                class="press-scale flex h-7 w-7 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" class="h-4 w-4">
                  <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
                </svg>
              </button>
            </div>
          </div>

          <Show
            when={children().length > 0}
            fallback={
              <div class="flex flex-1 items-center justify-center p-8 text-center text-[13px] text-[var(--text-muted)]">
                {t("subagents.empty")}
              </div>
            }
          >
            <div class="flex min-h-0 flex-1 flex-col sm:flex-row">
              <nav
                ref={navRef}
                class="relative flex shrink-0 gap-1 overflow-x-auto border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] p-2 sm:w-[230px] sm:flex-col sm:overflow-y-auto sm:border-b-0 sm:border-r"
              >
                <span
                  aria-hidden="true"
                  class="nav-pill-indicator"
                  data-instant={navIndicator.instant() ? "true" : undefined}
                  style={navIndicator.style()}
                />
                <For each={children()}>
                  {(child) => {
                    const active = () =>
                      selectedChild()?.child_session_id === child.child_session_id;
                    return (
                      <button
                        type="button"
                        data-nav-key={child.child_session_id}
                        onClick={() => setSelectedId(child.child_session_id)}
                        class={`press-scale relative z-10 shrink-0 rounded-lg border px-2.5 py-2 text-left transition sm:w-full ${
                          active()
                            ? "border-transparent text-[var(--text-primary)]"
                            : "border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <div class="flex items-center justify-between gap-2">
                          <span class="truncate font-mono text-[12px] font-medium">
                            {child.agent_name}
                            <Show when={child.pool_ordinal > 0}>
                              <span class="text-[var(--text-muted)]">#{child.pool_ordinal}</span>
                            </Show>
                          </span>
                          <span
                            class={`inline-flex shrink-0 items-center gap-1 rounded border px-1.5 py-0.5 font-mono text-[9.5px] uppercase transition-colors ${statusBadgeStyle(
                              child.status,
                            )}`}
                          >
                            <Show when={isRunningStatus(child.status)}>
                              <span class="h-2 w-2 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
                            </Show>
                            <span>{child.status}</span>
                          </span>
                        </div>
                        <Show when={child.summary}>
                          <div class="mt-1 line-clamp-2 text-[11px] leading-snug text-[var(--text-muted)]">
                            {child.summary}
                          </div>
                        </Show>
                      </button>
                    );
                  }}
                </For>
              </nav>

              <div ref={contentRef} class="min-h-0 flex-1 overflow-y-auto px-5 py-4">
                <Show when={error()}>
                  {(err) => (
                    <div class="anim-inline-in mb-3 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-xs text-[var(--danger)]">
                      {err()}
                    </div>
                  )}
                </Show>

                <Show
                  when={!loading() || messages().length > 0 || activeTurn()}
                  fallback={
                    <div class="py-10 text-center text-xs text-[var(--text-muted)]">
                      {t("messages.loading")}
                    </div>
                  }
                >
                  <div class="space-y-4">
                    <For each={messages()}>
                      {(msg) => (
                        <div class="anim-fade-up">
                          <ChildMessageItem
                            message={msg}
                            agentName={selectedChild()?.agent_name}
                          />
                        </div>
                      )}
                    </For>

                    <Show when={activeTurn()}>
                      {(turn) => (
                        <div class="space-y-3 border-t border-[var(--border-subtle)] pt-3">
                          <For each={turn().steps}>
                            {(step) => (
                              <div class="anim-fade-up space-y-2">
                                <Show when={step.reasoning.trim().length > 0}>
                                  <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)]/70 px-3 py-2 font-mono text-[11.5px] whitespace-pre-wrap text-[var(--text-muted)]">
                                    {step.reasoning}
                                  </div>
                                </Show>
                                <Show when={step.assistant_text.trim().length > 0}>
                                  <div class="text-[13.5px] leading-relaxed text-[var(--text-primary)]">
                                    <MarkdownBlock content={step.assistant_text} streaming />
                                  </div>
                                </Show>
                                <Show when={step.tools.length > 0}>
                                  <div class="space-y-1.5">
                                    <For each={step.tools}>
                                      {(tool) => <ToolCard tool={tool} />}
                                    </For>
                                  </div>
                                </Show>
                              </div>
                            )}
                          </For>
                        </div>
                      )}
                    </Show>

                    <Show when={!loading() && messages().length === 0 && !activeTurn()}>
                      <div class="py-10 text-center text-xs text-[var(--text-muted)]">
                        {t("subagents.noActivity")}
                      </div>
                    </Show>
                  </div>
                </Show>
              </div>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
