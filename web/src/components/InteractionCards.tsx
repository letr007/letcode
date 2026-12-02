import { For, Show, createEffect, createSignal } from "solid-js";
import { useLeavingList } from "./useLeavingList";
import { t } from "../i18n";
import { dismissQuestion, resolvePermission, store, submitQuestion } from "../store";
import type { PendingPermissionView, PendingQuestionView } from "../types";

function PermissionCard(props: { perm: PendingPermissionView }) {
  const [busy, setBusy] = createSignal(false);

  async function decide(decision: "allow_once" | "allow_always" | "deny") {
    if (busy()) {
      return;
    }
    setBusy(true);
    try {
      await resolvePermission(props.perm.request_id, decision);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="anim-fade-up rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] p-4 text-xs shadow-[var(--shadow-composer)]">
      <div class="mb-2 flex flex-wrap items-center gap-2">
        <span class="inline-flex items-center gap-1.5 rounded-md border border-[var(--warn-border)] px-2 py-0.5 text-[11px] font-semibold text-[var(--warn)]">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" class="h-3.5 w-3.5">
            <path stroke-linecap="round" stroke-linejoin="round" d="M8 2.2 13 4v4c0 2.9-2 4.9-5 5.8-3-.9-5-2.9-5-5.8V4l5-1.8Z" />
          </svg>
          <span>{t("interaction.permission")}</span>
        </span>
        <Show when={props.perm.agent_name}>
          {(agent) => (
            <span class="rounded-md border border-[var(--border-subtle)] px-2 py-0.5 font-mono text-[11px] text-[var(--text-muted)]">
              {agent()}
            </span>
          )}
        </Show>
        <span class="font-mono text-[12px] font-semibold text-[var(--text-primary)]">
          {props.perm.tool_name}
        </span>
      </div>

      <div class="mb-1.5 break-words text-[13px] text-[var(--text-primary)]">
        {props.perm.summary}
      </div>

      <Show when={props.perm.rationale}>
        {(rationale) => (
          <div class="mb-2 text-[12px] text-[var(--text-secondary)]">
            {rationale()}
          </div>
        )}
      </Show>

      <Show when={props.perm.arguments}>
        {(args) => (
          <pre class="mb-3 max-h-32 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
            {args()}
          </pre>
        )}
      </Show>

      <div class="flex flex-wrap items-start gap-2">
        <button
          type="button"
          disabled={busy()}
          onClick={() => void decide("allow_once")}
          class="press-scale rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-1.5 text-xs font-semibold text-[var(--btn-primary-fg)] hover:opacity-90 disabled:opacity-50"
        >
          {t("interaction.allowOnce")}
        </button>
        <Show when={props.perm.can_allow_always}>
          <div class="flex min-w-0 flex-col items-start gap-1">
            <button
              type="button"
              disabled={busy()}
              onClick={() => void decide("allow_always")}
              class="press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-canvas)] px-3.5 py-1.5 text-xs font-medium text-[var(--text-primary)] hover:border-[var(--text-muted)] disabled:opacity-50"
            >
              {t("interaction.allowAlways")}
            </button>
            <Show when={props.perm.grant_summary}>
              {(scope) => (
                <span class="max-w-[280px] text-[10.5px] leading-snug text-[var(--text-muted)]">
                  {t("interaction.allowAlwaysScope", { scope: scope() })}
                </span>
              )}
            </Show>
          </div>
        </Show>
        <button
          type="button"
          disabled={busy()}
          onClick={() => void decide("deny")}
          class="press-scale rounded-lg border border-[var(--danger-border)] px-3.5 py-1.5 text-xs font-medium text-[var(--danger)] hover:bg-[var(--danger-soft)] disabled:opacity-50"
        >
          {t("interaction.deny")}
        </button>
      </div>
    </div>
  );
}

function QuestionCard(props: {
  question: PendingQuestionView;
}) {
  const specs = () => props.question.questions ?? [];
  const [selected, setSelected] = createSignal<string[][]>(
    specs().map(() => []),
  );
  const [customText, setCustomText] = createSignal<string[]>(
    specs().map(() => ""),
  );
  const [currentIndex, setCurrentIndex] = createSignal(0);
  const [busy, setBusy] = createSignal(false);
  const answered = (index: number) =>
    (selected()[index] ?? []).length > 0 || (customText()[index] ?? "").trim().length > 0;
  const allAnswered = () => specs().every((_, index) => answered(index));

  function toggleOption(qIndex: number, label: string, multiple: boolean) {
    setSelected((prev) => {
      const next = prev.map((arr) => [...arr]);
      const current = next[qIndex] ?? [];
      if (multiple) {
        if (current.includes(label)) {
          next[qIndex] = current.filter((item) => item !== label);
        } else {
          next[qIndex] = [...current, label];
        }
      } else {
        next[qIndex] = [label];
      }
      return next;
    });
  }

  function updateCustom(qIndex: number, value: string) {
    setCustomText((prev) => {
      const next = [...prev];
      next[qIndex] = value;
      return next;
    });
  }

  async function handleSubmit(e: Event) {
    e.preventDefault();
    if (busy() || !allAnswered()) {
      return;
    }
    const answers = specs().map((_, index) => {
      const picks = [...(selected()[index] ?? [])];
      const extra = (customText()[index] ?? "").trim();
      if (extra) {
        picks.push(extra);
      }
      return picks;
    });
    setBusy(true);
    try {
      await submitQuestion(props.question.request_id, answers);
    } finally {
      setBusy(false);
    }
  }

  async function handleCancel() {
    if (busy()) {
      return;
    }
    setBusy(true);
    try {
      await dismissQuestion(props.question.request_id);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      onSubmit={(e) => void handleSubmit(e)}
      class="space-y-3 rounded-2xl border border-[var(--accent-border)] bg-[var(--bg-surface)] p-3.5 text-xs shadow-[var(--shadow-composer)]"
    >
      <div class="flex flex-wrap items-center gap-2">
        <span class="rounded-md bg-[var(--accent-soft)] px-2 py-0.5 text-[11px] font-semibold text-[var(--accent)]">
          {t("interaction.question")}
        </span>
        <Show when={props.question.child_session_id}>
          <span class="font-mono text-[11px] text-[var(--text-muted)]">
            {t("interaction.subagent")}
          </span>
        </Show>
        <Show when={specs().length > 1}>
          <div class="flex min-w-0 flex-1 gap-1 overflow-x-auto" role="tablist">
            <For each={specs()}>
              {(spec, index) => (
                <button
                  type="button"
                  role="tab"
                  aria-selected={index() === currentIndex()}
                  disabled={busy()}
                  onClick={() => setCurrentIndex(index())}
                  class={`press-scale flex shrink-0 items-center gap-1.5 rounded-lg px-2.5 py-1 text-[11px] font-medium transition disabled:opacity-50 ${
                    index() === currentIndex()
                      ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  <span
                    class={`h-1.5 w-1.5 rounded-full ${
                      answered(index()) ? "bg-[var(--ok)]" : "bg-[var(--border-strong)]"
                    }`}
                  />
                  {spec.header || index() + 1}
                </button>
              )}
            </For>
          </div>
        </Show>
      </div>

      <div class="relative">
        <For each={specs()}>
          {(spec, index) => (
            <div class="question-page space-y-2.5" role="tabpanel" aria-label={spec.header || spec.question}
              data-side={Math.sign(index() - currentIndex())} inert={index() !== currentIndex()}>
              <div class="text-[13px] font-medium leading-snug text-[var(--text-primary)]">
                {spec.question}
              </div>
              <div class="grid gap-1.5 sm:grid-cols-2">
                <For each={spec.options ?? []}>
                  {(opt) => {
                    const isPicked = () => (selected()[index()] ?? []).includes(opt.label);
                    return (
                      <button
                        type="button"
                        disabled={busy()}
                        onClick={() => toggleOption(index(), opt.label, spec.multiple)}
                        class={`press-scale flex items-start gap-2 rounded-xl border px-2.5 py-1.5 text-left transition disabled:opacity-50 ${
                          isPicked()
                            ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--text-primary)]"
                            : "border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <span
                          class={`mt-0.5 flex h-3.5 w-3.5 shrink-0 items-center justify-center border transition-colors ${
                            spec.multiple ? "rounded" : "rounded-full"
                          } ${
                            isPicked()
                              ? "border-[var(--accent)] bg-[var(--accent)] text-[var(--accent-ink)]"
                              : "border-[var(--border-strong)]"
                          }`}
                        >
                          <Show when={isPicked()}>
                            <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="2" class="h-2.5 w-2.5">
                              <path stroke-linecap="round" stroke-linejoin="round" d="m2.5 6.2 2.2 2.3 4.8-5" />
                            </svg>
                          </Show>
                        </span>
                        <div class="min-w-0">
                          <div class="text-[12px] font-medium text-[var(--text-primary)]">
                            {opt.label}
                          </div>
                          <Show when={opt.description}>
                            <div class="mt-0.5 text-[11px] leading-snug text-[var(--text-muted)]">
                              {opt.description}
                            </div>
                          </Show>
                        </div>
                      </button>
                    );
                  }}
                </For>
              </div>
              <input
                type="text"
                value={customText()[index()] ?? ""}
                disabled={busy()}
                onInput={(e) => updateCustom(index(), e.currentTarget.value)}
                placeholder={t("interaction.customPlaceholder")}
                class="w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-1.5 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none disabled:opacity-50"
              />
            </div>
          )}
        </For>
      </div>

      <div class="flex items-center justify-between gap-2">
        <span class="font-mono text-[11px] tabular-nums text-[var(--text-muted)]">
          {currentIndex() + 1}/{specs().length}
        </span>
        <div class="flex gap-2">
          <button
            type="submit"
            disabled={busy() || !allAnswered()}
            class="press-scale rounded-lg bg-[var(--accent)] px-3.5 py-1.5 text-xs font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)] disabled:opacity-50"
          >
            {t("interaction.submit")}
          </button>
          <button
            type="button"
            disabled={busy()}
            onClick={() => void handleCancel()}
            class="press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)] disabled:opacity-50"
          >
            {t("interaction.cancel")}
          </button>
        </div>
      </div>
    </form>
  );
}

export function QuestionPanels() {
  const questions = () => store.snapshot?.pending_questions ?? [];
  const rendered = useLeavingList(questions, (question) => question.request_id);
  const [activeId, setActiveId] = createSignal<string>();

  createEffect(() => {
    const items = questions();
    if (items.length && !items.some((item) => item.request_id === activeId())) {
      setActiveId(items[0]?.request_id);
    }
  });

  return (
    <Show when={rendered().length > 0}>
      <div class="space-y-2">
        <Show when={questions().length > 1}>
          <div class="flex flex-wrap items-center gap-1.5">
            <For each={questions()}>
              {(question, index) => (
                <button
                  type="button"
                  aria-pressed={activeId() === question.request_id}
                  onClick={() => setActiveId(question.request_id)}
                  aria-label={`${t("interaction.question")} ${index() + 1}`}
                  class={`press-scale rounded-full border px-2.5 py-1 text-[11px] font-medium transition ${
                    activeId() === question.request_id
                      ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "border-[var(--border-subtle)] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  {t("interaction.question")} {index() + 1}
                </button>
              )}
            </For>
          </div>
        </Show>
        <div class="relative">
          <For each={rendered()}>
            {(question, index) => (
              <div class="question-page" inert={activeId() !== question.request_id || rendered.isLeaving(question)}
                data-side={activeId() === question.request_id ? 0 : index() < questions().findIndex(q => q.request_id === activeId()) ? -1 : 1}>
                <div class={rendered.isLeaving(question) ? "list-item-leaving" : undefined}>
                  <QuestionCard question={question} />
                </div>
              </div>
            )}
          </For>
        </div>
      </div>
    </Show>
  );
}

export function InteractionCards() {
  const permissions = () => store.snapshot?.pending_permissions ?? [];
  const rendered = useLeavingList(permissions, (perm) => perm.request_id);
  const hasAny = () => rendered().length > 0;

  return (
    <Show when={hasAny()}>
      <div class="px-3.5 pb-2 pt-1 sm:px-6">
        <div class="mx-auto max-w-[780px] space-y-2.5">
          <For each={rendered()}>
            {(perm) => (
              <div class={rendered.isLeaving(perm) ? "list-item-leaving" : undefined}>
                <PermissionCard perm={perm} />
              </div>
            )}
          </For>
        </div>
      </div>
    </Show>
  );
}
