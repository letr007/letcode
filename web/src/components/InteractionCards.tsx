import { For, Show, createSignal } from "solid-js";
import { t } from "../i18n";
import {
  cancelPrompt,
  dismissQuestion,
  resolvePermission,
  store,
  submitQuestion,
} from "../store";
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
    <div class="anim-fade-up rounded-2xl border border-[var(--warn-border)] bg-[var(--bg-surface)] p-4 text-xs shadow-[var(--shadow-composer)]">
      <div class="mb-2 flex flex-wrap items-center gap-2">
        <span class="inline-flex items-center gap-1.5 rounded-md bg-[var(--warn-soft)] px-2 py-0.5 text-[11px] font-semibold text-[var(--warn)]">
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" class="h-3.5 w-3.5">
            <path stroke-linecap="round" stroke-linejoin="round" d="M8 2.2 13 4v4c0 2.9-2 4.9-5 5.8-3-.9-5-2.9-5-5.8V4l5-1.8Z" />
          </svg>
          <span>{t("interaction.permission")}</span>
        </span>
        <Show when={props.perm.agent_name}>
          {(agent) => (
            <span class="rounded-md bg-[var(--accent-soft)] px-2 py-0.5 font-mono text-[11px] text-[var(--accent)]">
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

      <div class="flex flex-wrap gap-2">
        <button
          type="button"
          disabled={busy()}
          onClick={() => void decide("allow_once")}
          class="press-scale rounded-lg bg-[var(--ok)] px-3.5 py-1.5 text-xs font-semibold text-[#06150f] hover:opacity-90 disabled:opacity-50"
        >
          {t("interaction.allowOnce")}
        </button>
        <Show when={props.perm.can_allow_always}>
          <button
            type="button"
            disabled={busy()}
            onClick={() => void decide("allow_always")}
            class="press-scale rounded-lg border border-[var(--ok-border)] bg-[var(--ok-soft)] px-3.5 py-1.5 text-xs font-medium text-[var(--ok)] hover:opacity-90 disabled:opacity-50"
          >
            {props.perm.grant_summary ?? t("interaction.allowAlways")}
          </button>
        </Show>
        <button
          type="button"
          disabled={busy()}
          onClick={() => void decide("deny")}
          class="press-scale rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-1.5 text-xs font-medium text-[var(--danger)] hover:opacity-90 disabled:opacity-50"
        >
          {t("interaction.deny")}
        </button>
      </div>
    </div>
  );
}

function QuestionCard(props: { question: PendingQuestionView }) {
  const [selected, setSelected] = createSignal<string[][]>(
    (props.question.questions ?? []).map(() => []),
  );
  const [customText, setCustomText] = createSignal<string[]>(
    (props.question.questions ?? []).map(() => ""),
  );
  const [busy, setBusy] = createSignal(false);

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
    if (busy()) {
      return;
    }
    const answers = (props.question.questions ?? []).map((_, index) => {
      const picks = [...(selected()[index] ?? [])];
      const extra = (customText()[index] ?? "").trim();
      if (extra) {
        picks.push(extra);
      }
      return picks;
    });
    if (answers.some((arr) => arr.length === 0)) {
      return;
    }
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
      class="anim-fade-up rounded-2xl border border-[var(--accent-border)] bg-[var(--bg-surface)] p-4 text-xs shadow-[var(--shadow-composer)]"
    >
      <div class="mb-3 flex items-center gap-2">
        <span class="rounded-md bg-[var(--accent-soft)] px-2 py-0.5 text-[11px] font-semibold text-[var(--accent)]">
          {t("interaction.question")}
        </span>
        <Show when={props.question.child_session_id}>
          <span class="font-mono text-[11px] text-[var(--text-muted)]">
            {t("interaction.subagent")}
          </span>
        </Show>
      </div>

      <div class="space-y-4">
        <For each={props.question.questions ?? []}>
          {(spec, index) => (
            <div class="space-y-2">
              <div class="text-[13px] font-medium text-[var(--text-primary)]">
                <span class="mr-1.5 font-mono text-[11.5px] text-[var(--accent)]">
                  [{spec.header}]
                </span>
                {spec.question}
              </div>
              <div class="grid gap-1.5">
                <For each={spec.options ?? []}>
                  {(opt) => {
                    const isPicked = () =>
                      (selected()[index()] ?? []).includes(opt.label);
                    return (
                      <button
                        type="button"
                        onClick={() => toggleOption(index(), opt.label, spec.multiple)}
                        class={`press-scale flex items-start gap-2.5 rounded-xl border px-3 py-2 text-left transition ${
                          isPicked()
                            ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--text-primary)]"
                            : "border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <span
                          class={`mt-0.5 flex h-4 w-4 shrink-0 items-center justify-center border transition-colors ${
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
                          <div class="text-[12.5px] font-medium text-[var(--text-primary)]">
                            {opt.label}
                          </div>
                          <Show when={opt.description}>
                            <div class="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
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
                onInput={(e) => updateCustom(index(), e.currentTarget.value)}
                placeholder={t("interaction.customPlaceholder")}
                class="w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-2 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none"
              />
            </div>
          )}
        </For>
      </div>

      <div class="mt-4 flex gap-2">
        <button
          type="submit"
          disabled={busy()}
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
    </form>
  );
}

export function InteractionCards() {
  const permissions = () => store.snapshot?.pending_permissions ?? [];
  const questions = () => store.snapshot?.pending_questions ?? [];
  const queued = () => store.snapshot?.queued_prompts ?? [];

  const hasAny = () =>
    permissions().length > 0 || questions().length > 0 || queued().length > 0;

  return (
    <Show when={hasAny()}>
      <div class="px-3.5 pb-2 pt-1 sm:px-6">
        <div class="mx-auto max-w-[780px] space-y-2.5">
          <For each={permissions()}>
            {(perm) => <PermissionCard perm={perm} />}
          </For>
          <For each={questions()}>
            {(question) => <QuestionCard question={question} />}
          </For>
          <Show when={queued().length > 0}>
            <div class="flex flex-wrap gap-1.5">
              <For each={queued()}>
                {(item) => (
                  <div class="anim-fade-up inline-flex items-center gap-2 rounded-full border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-1 text-xs text-[var(--text-secondary)]">
                    <span class="text-[10.5px] font-medium text-[var(--accent)]">
                      {t("interaction.queued")}
                    </span>
                    <span class="max-w-[220px] truncate text-[var(--text-primary)]">
                      {item.text}
                    </span>
                    <button
                      type="button"
                      onClick={() => void cancelPrompt(item.submission_id)}
                      class="rounded-full p-0.5 text-[var(--text-muted)] transition hover:text-[var(--danger)]"
                      title={t("interaction.cancelQueued")}
                      aria-label={t("interaction.cancelQueued")}
                    >
                      <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                        <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                      </svg>
                    </button>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
