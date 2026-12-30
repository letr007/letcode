import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import { animateParentHeight } from "./heightMotion";
import { useLeavingList } from "./useLeavingList";
import {
  buildQuestionAnswers,
  createQuestionDraft,
  selectQuestionOption,
  updateQuestionCustomText,
} from "./questionDraft";
import { DiffPreview } from "./DiffPreview";
import { diffStats } from "./diff";
import {
  buildFileDiff,
  classifyTool,
  extractTitle,
  parseArgsObject,
  toolDisplayName,
} from "./ToolCard";
import { parseToolArgs } from "./toolFormat";
import { t } from "../i18n";
import { dismissQuestion, resolvePermission, store, submitQuestion } from "../store";
import type { PendingPermissionView, PendingQuestionView } from "../types";

interface PermissionDetailPreview {
  kind: "diff" | "text";
  text: string;
  lines: number;
  added: number;
  removed: number;
}

interface PermissionPresentation {
  headline: string;
  preview: { prefix: string; code: string } | null;
  detailPreview: PermissionDetailPreview | null;
  meta: string[];
  rawJson: string | null;
}

const PRIMARY_FIELD_KEYS = new Set(["path", "file_path", "url", "target", "command", "cmd"]);
const LARGE_FIELD_KEYS = new Set(["content", "patch", "input", "edits", "diff", "new_str", "old_str", "body"]);

function formatRawArgs(raw?: string | null): string | null {
  const trimmed = raw?.trim();
  if (!trimmed) return null;
  try {
    return JSON.stringify(JSON.parse(trimmed), null, 2);
  } catch {
    return trimmed;
  }
}

function stripToolPrefix(summary: string, toolName: string): string {
  const trimmed = summary.trim();
  if (trimmed === toolName) return "";
  if (trimmed.startsWith(`${toolName} `)) {
    return trimmed.slice(toolName.length + 1).trim();
  }
  return trimmed;
}

function extractDetailPreview(
  toolName: string,
  argsObj: Record<string, unknown> | null,
): PermissionDetailPreview | null {
  if (!argsObj) return null;
  const diff = buildFileDiff({ name: toolName }, argsObj);
  if (diff) {
    const stats = diffStats(diff);
    return {
      kind: "diff",
      text: diff,
      lines: stats.lines,
      added: stats.added,
      removed: stats.removed,
    };
  }
  for (const key of ["content", "body"]) {
    const val = argsObj[key];
    if (typeof val === "string" && val.trim()) {
      return {
        kind: "text",
        text: val,
        lines: val.split("\n").length,
        added: 0,
        removed: 0,
      };
    }
  }
  return null;
}

function describePermission(perm: PendingPermissionView): PermissionPresentation {
  const argsObj = parseArgsObject(perm.arguments);
  const parsed = parseToolArgs(perm.tool_name, argsObj);
  const rawJson = formatRawArgs(perm.arguments);
  const meta: string[] = [];
  let preview: { prefix: string; code: string } | null = null;
  let showingRawDirectly = false;

  if (parsed?.kind === "command") {
    preview = { prefix: "$", code: parsed.command };
    if (parsed.timeoutSecs !== null) {
      meta.push(`${parsed.timeoutSecs}s`);
    }
    if (parsed.background) {
      meta.push(t("tool.command.background"));
    }
  } else if (parsed?.kind === "git") {
    preview = { prefix: "$", code: parsed.command };
    if (parsed.maxCount !== null) {
      meta.push(`-n ${parsed.maxCount}`);
    }
  } else if (parsed?.kind === "fields") {
    const primary = parsed.fields.find((field) => PRIMARY_FIELD_KEYS.has(field.key));
    if (primary) {
      const category = classifyTool(perm.tool_name);
      const prefix =
        category === "edit" ? "±" : perm.tool_name === "web__fetch" ? "→" : "";
      preview = { prefix, code: primary.value };
      for (const field of parsed.fields) {
        if (field === primary || LARGE_FIELD_KEYS.has(field.key)) continue;
        if (field.value.includes("\n") || field.value.length > 32) continue;
        meta.push(`${field.key} ${field.value}`);
        if (meta.length >= 2) break;
      }
    } else {
      const summaryLine = parsed.fields
        .filter((field) => !LARGE_FIELD_KEYS.has(field.key))
        .slice(0, 3)
        .map((field) => {
          const singleLine = field.value.replace(/\s+/g, " ").trim();
          const clipped = singleLine.length > 48 ? `${singleLine.slice(0, 48)}…` : singleLine;
          return `${field.key}=${clipped}`;
        })
        .join("  ");
      if (summaryLine) {
        preview = { prefix: "", code: summaryLine };
      }
    }
  }

  const detailPreview = extractDetailPreview(perm.tool_name, argsObj);

  if (!preview && detailPreview?.kind === "diff") {
    const paths: string[] = [];
    if (Array.isArray(argsObj?.edits)) {
      for (const item of argsObj.edits) {
        if (item && typeof item === "object" && typeof (item as { path?: unknown }).path === "string") {
          const p = (item as { path: string }).path.trim();
          if (p && !paths.includes(p)) paths.push(p);
        }
      }
    }
    if (paths.length === 0) {
      for (const line of detailPreview.text.split("\n")) {
        const match = line.match(/^\+\+\+\s+(?:b\/)?(.+)$/);
        const p = match?.[1]?.trim();
        if (p && p !== "/dev/null" && !paths.includes(p)) paths.push(p);
      }
    }
    if (paths.length > 0) {
      preview = { prefix: "±", code: paths.join(", ") };
    }
  }

  if (!preview && !detailPreview && rawJson) {
    preview = { prefix: "", code: rawJson };
    showingRawDirectly = true;
  }

  const strippedSummary = stripToolPrefix(perm.summary, perm.tool_name);
  const explicitTitle = extractTitle(argsObj);
  const headline =
    explicitTitle ||
    (strippedSummary && strippedSummary !== preview?.code ? strippedSummary : "") ||
    toolDisplayName(perm.tool_name);

  return {
    headline,
    preview,
    detailPreview: showingRawDirectly ? null : detailPreview,
    meta,
    rawJson: showingRawDirectly ? null : rawJson,
  };
}

function PermissionCard(props: { perm: PendingPermissionView }) {
  const [busy, setBusy] = createSignal(false);
  const [rawOpen, setRawOpen] = createSignal(false);
  const view = createMemo(() => describePermission(props.perm));
  const [detailOpen, setDetailOpen] = createSignal(
    view().detailPreview?.kind === "diff" ||
      ((view().detailPreview?.lines ?? 0) > 0 && (view().detailPreview?.lines ?? 0) <= 12),
  );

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

  const customRationale = () => {
    const raw = props.perm.rationale?.trim();
    if (!raw || /permission requires approval$/i.test(raw)) return null;
    return raw;
  };

  return (
    <div aria-busy={busy()} class="anim-fade-up bg-[var(--bg-elevated)] text-meta [overflow-wrap:anywhere]">
      <div class="space-y-2 px-4 py-3">
        <div class="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
          <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
            <span class="inline-flex shrink-0 items-center gap-1 font-medium text-[var(--text-secondary)]">
              <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 text-[var(--warn)]">
                <path stroke-linecap="round" stroke-linejoin="round" d="M8 1.5 13.5 3.5V7c0 3.5-2.2 6-5.5 7.5C4.7 13 2.5 10.5 2.5 7V3.5L8 1.5ZM8 5v3m0 2.5v.1" />
              </svg>
              {t("interaction.permissionShort")}
            </span>
            <span
              class="min-w-0 text-sm font-semibold text-[var(--text-primary)]"
              title={props.perm.tool_name}
            >
              {view().headline}
            </span>
            <Show when={props.perm.agent_name}>
              {(agent) => (
                <span class="min-w-0 font-mono text-meta text-[var(--text-secondary)]">
                  {agent()}
                </span>
              )}
            </Show>
          </div>

          <div class="ml-auto flex min-w-0 items-center gap-2 font-mono text-meta text-[var(--text-muted)]">
            <Show when={view().meta.length > 0}>
              <span>{view().meta.join(" · ")}</span>
            </Show>
            <Show when={view().rawJson}>
              <button
                type="button"
                aria-expanded={rawOpen()}
                onClick={() => setRawOpen((v) => !v)}
                class="min-h-8 shrink-0 rounded-lg px-2 py-1 font-mono text-meta text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] aria-expanded:bg-[var(--accent-soft)]"
              >
                {rawOpen() ? t("interaction.hideRawArgs") : t("interaction.rawArgs")}
              </button>
            </Show>
          </div>
        </div>

        <Show when={view().preview}>
          {(preview) => (
            <div class="flex items-start gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-3 py-2 font-mono text-ui text-[var(--text-primary)]">
              <Show when={preview().prefix}>
                {(prefix) => (
                  <span class="shrink-0 select-none text-[var(--text-muted)]">
                    {prefix()}
                  </span>
                )}
              </Show>
              <pre tabIndex={0} class="max-h-28 min-w-0 flex-1 overflow-auto font-mono text-ui whitespace-pre-wrap">
                {preview().code}
              </pre>
            </div>
          )}
        </Show>

        <Show when={view().detailPreview}>
          {(detail) => (
            <div>
              <button
                type="button"
                aria-expanded={detailOpen()}
                onClick={() => setDetailOpen((v) => !v)}
                class="press-scale inline-flex min-h-8 max-w-full flex-wrap items-center gap-2 rounded-lg px-2 py-1 text-meta font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <svg
                  viewBox="0 0 16 16"
                  aria-hidden="true"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.5"
                  class={`h-4 w-4 shrink-0 transition-transform duration-200 motion-reduce:transition-none ${detailOpen() ? "rotate-90" : ""}`}
                >
                  <path stroke-linecap="round" stroke-linejoin="round" d="m6 4 4 4-4 4" />
                </svg>
                <span>
                  {detailOpen()
                    ? t("interaction.hideChanges")
                    : t("interaction.showChanges", { lines: detail().lines })}
                </span>
                <Show when={detail().kind === "diff" && (detail().added > 0 || detail().removed > 0)}>
                  <span class="inline-flex items-center gap-1 font-mono text-meta tabular-nums">
                    <Show when={detail().added > 0}>
                      <span class="text-[var(--ok)]">+{detail().added}</span>
                    </Show>
                    <Show when={detail().removed > 0}>
                      <span class="text-[var(--danger)]">-{detail().removed}</span>
                    </Show>
                  </span>
                </Show>
              </button>
              <div
                class="accordion-grid"
                data-open={detailOpen() ? "true" : "false"}
                inert={!detailOpen() ? true : undefined}
              >
                <div class="accordion-inner">
                  <div class="min-w-0 pt-1">
                    <Show
                      when={detail().kind === "diff"}
                      fallback={
                        <pre tabIndex={0} class="max-h-56 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-3 py-2 font-mono text-meta whitespace-pre-wrap text-[var(--text-secondary)]">
                          {detail().text}
                        </pre>
                      }
                    >
                      <DiffPreview text={detail().text} maxHeightClass="max-h-56" />
                    </Show>
                  </div>
                </div>
              </div>
            </div>
          )}
        </Show>
      </div>

      <Show when={view().rawJson}>
        {(raw) => (
          <div
            class="accordion-grid"
            data-open={rawOpen() ? "true" : "false"}
            inert={!rawOpen() ? true : undefined}
          >
            <div class="accordion-inner">
              <pre tabIndex={0} class="max-h-44 overflow-auto border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-4 py-2 font-mono text-meta text-[var(--text-secondary)]">
                {raw()}
              </pre>
            </div>
          </div>
        )}
      </Show>

      <div class="flex flex-wrap items-center justify-between gap-2 border-t border-[var(--border-subtle)] px-4 py-2">
        <Show
          when={props.perm.can_allow_always && props.perm.grant_summary}
          fallback={
            <Show when={customRationale()}>
              {(rationale) => (
                <div class="min-w-0 grow basis-48 text-meta text-[var(--text-secondary)]">{rationale()}</div>
              )}
            </Show>
          }
        >
          {(scope) => (
            <div class="flex min-w-0 grow basis-48 flex-wrap items-baseline gap-x-2 gap-y-1 text-meta text-[var(--text-secondary)]">
              <span>{t("interaction.sessionScope")}</span>
              <code class="min-w-0 font-mono text-meta text-[var(--text-primary)]">
                {scope()}
              </code>
            </div>
          )}
        </Show>

        <div class="ml-auto flex max-w-full flex-wrap items-center justify-end gap-2">
          <button
            type="button"
            disabled={busy()}
            onClick={() => void decide("deny")}
            class="press-scale min-h-[var(--control-height)] rounded-lg px-2 py-1 text-ui font-medium text-[var(--text-secondary)] enabled:hover:bg-[var(--danger-soft)] enabled:hover:text-[var(--danger)] disabled:opacity-50"
          >
            {t("interaction.deny")}
          </button>
          <Show when={props.perm.can_allow_always}>
            <button
              type="button"
              disabled={busy()}
              onClick={() => void decide("allow_always")}
              class="press-scale min-h-[var(--control-height)] rounded-lg border border-[var(--border-strong)] px-2 py-1 text-ui font-medium text-[var(--text-primary)] enabled:hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
            >
              {t("interaction.allowAlways")}
            </button>
          </Show>
          <button
            type="button"
            disabled={busy()}
            onClick={() => void decide("allow_once")}
            class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--btn-primary-bg)] px-3 py-1 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:opacity-90 disabled:opacity-50"
          >
            {t("interaction.allowOnce")}
          </button>
        </div>
      </div>
    </div>
  );
}

function QuestionCard(props: {
  question: PendingQuestionView;
}) {
  const specs = () => props.question.questions ?? [];
  const [draft, setDraft] = createSignal(createQuestionDraft(specs().length));
  const [currentIndex, setCurrentIndex] = createSignal(0);
  const [busy, setBusy] = createSignal(false);
  const answered = (index: number) =>
    (draft().selected[index] ?? []).length > 0 ||
    (draft().customText[index] ?? "").trim().length > 0;
  const allAnswered = () => specs().every((_, index) => answered(index));

  function toggleOption(qIndex: number, label: string, multiple: boolean) {
    setDraft((prev) => selectQuestionOption(prev, qIndex, label, multiple));
  }

  function updateCustom(qIndex: number, value: string, multiple: boolean) {
    setDraft((prev) => updateQuestionCustomText(prev, qIndex, value, multiple));
  }

  const nextStepIndex = () => {
    const total = specs().length;
    if (total <= 1) return null;
    if (currentIndex() < total - 1) return currentIndex() + 1;
    if (!allAnswered() && answered(currentIndex())) {
      const missing = specs().findIndex((_, i) => !answered(i));
      return missing >= 0 ? missing : null;
    }
    return null;
  };

  async function handleSubmit(e: Event) {
    e.preventDefault();
    if (busy()) {
      return;
    }
    const next = nextStepIndex();
    if (next !== null) {
      setCurrentIndex(next);
      return;
    }
    if (!allAnswered()) {
      return;
    }
    const answers = buildQuestionAnswers(specs(), draft());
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
      aria-busy={busy()}
      class="anim-fade-up @container space-y-3 bg-[var(--bg-elevated)] px-4 py-3 text-ui [overflow-wrap:anywhere]"
    >
      <div class="flex flex-wrap items-center gap-2">
        <span class="text-meta font-medium text-[var(--text-secondary)]">
          {t("interaction.question")}
        </span>
        <Show when={props.question.child_session_id}>
          <span class="font-mono text-meta text-[var(--text-muted)]">
            {t("interaction.subagent")}
          </span>
        </Show>
        <Show when={specs().length > 1}>
          <div class="flex min-w-0 grow basis-48 gap-1 overflow-x-auto" role="tablist" aria-label={t("interaction.question")}>
            <For each={specs()}>
              {(spec, index) => (
                <button
                  type="button"
                  role="tab"
                  aria-selected={index() === currentIndex()}
                  disabled={busy()}
                  onClick={() => setCurrentIndex(index())}
                  class={`press-scale flex min-h-8 max-w-full shrink-0 items-center gap-2 rounded-lg px-2 py-1 text-meta font-medium disabled:opacity-50 ${
                    index() === currentIndex()
                      ? "bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)]"
                  }`}
                >
                  <Show when={answered(index())}>
                    <svg aria-hidden="true" viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 shrink-0">
                      <path stroke-linecap="round" stroke-linejoin="round" d="m2 6 2.5 2.5L10 3" />
                    </svg>
                  </Show>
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
            <div class="question-page space-y-2" role="tabpanel" aria-label={spec.header || spec.question}
              data-side={Math.sign(index() - currentIndex())} inert={index() !== currentIndex()}>
              <div class="text-sm font-semibold text-[var(--text-primary)]">
                {spec.question}
              </div>
              <div class="grid min-w-0 grid-cols-1 gap-2 @lg:grid-cols-2">
                <For each={spec.options ?? []}>
                  {(opt) => {
                    const isPicked = () => (draft().selected[index()] ?? []).includes(opt.label);
                    return (
                      <button
                        type="button"
                        disabled={busy()}
                        onClick={() => toggleOption(index(), opt.label, spec.multiple)}
                        aria-pressed={isPicked()}
                        class={`press-scale flex min-w-0 items-start gap-2 rounded-lg border px-3 py-2 text-left disabled:opacity-50 ${
                          isPicked()
                            ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--text-primary)]"
                            : "border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-secondary)] enabled:hover:border-[var(--border-strong)] enabled:hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <span
                          aria-hidden="true"
                          class={`grid h-4 w-4 shrink-0 place-items-center self-start border ${
                            spec.multiple ? "rounded-md" : "rounded-full"
                          } ${
                            isPicked()
                              ? "border-[var(--accent)] bg-[var(--accent)] text-[var(--accent-ink)]"
                              : "border-[var(--border-strong)]"
                          }`}
                        >
                          <Show when={isPicked()}>
                            <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" class="anim-check-in h-3 w-3 motion-reduce:animate-none">
                              <path stroke-linecap="round" stroke-linejoin="round" d="m2.5 6.2 2.2 2.3 4.8-5" />
                            </svg>
                          </Show>
                        </span>
                        <div class="min-w-0">
                          <div class="text-ui font-medium text-[var(--text-primary)]">
                            {opt.label}
                          </div>
                          <Show when={opt.description}>
                            <div class="mt-1 text-meta text-[var(--text-secondary)]">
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
                value={draft().customText[index()] ?? ""}
                disabled={busy()}
                onInput={(e) => updateCustom(index(), e.currentTarget.value, spec.multiple)}
                aria-label={t("interaction.customPlaceholder")}
                placeholder={t("interaction.customPlaceholder")}
                class="w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 py-2 text-ui text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none disabled:opacity-50"
              />
            </div>
          )}
        </For>
      </div>

      <div class="flex flex-wrap items-center justify-between gap-2">
        <span class="font-mono text-meta tabular-nums text-[var(--text-muted)]">
          {currentIndex() + 1}/{specs().length}
        </span>
        <div class="ml-auto flex max-w-full flex-wrap items-center justify-end gap-2">
          <button
            type="button"
            disabled={busy()}
            onClick={() => void handleCancel()}
            class="press-scale min-h-[var(--control-height)] rounded-lg px-2 py-1 text-ui font-medium text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)] disabled:opacity-50"
          >
            {t("interaction.cancel")}
          </button>
          <Show when={specs().length > 1 && currentIndex() > 0}>
            <button
              type="button"
              disabled={busy()}
              onClick={() => setCurrentIndex((i) => Math.max(0, i - 1))}
              class="anim-inline-in press-scale min-h-[var(--control-height)] rounded-lg border border-[var(--border-strong)] px-2 py-1 text-ui font-medium text-[var(--text-primary)] enabled:hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
            >
              {t("interaction.prevQuestion")}
            </button>
          </Show>
          <Show
            when={nextStepIndex() === null}
            fallback={
              <button
                type="button"
                disabled={busy()}
                onClick={() => {
                  const next = nextStepIndex();
                  if (next !== null) setCurrentIndex(next);
                }}
                class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--btn-primary-bg)] px-3 py-1 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:opacity-90 disabled:opacity-50"
              >
                {t("interaction.nextQuestion")}
              </button>
            }
          >
            <button
              type="submit"
              disabled={busy() || !allAnswered()}
              class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--btn-primary-bg)] px-3 py-1 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:opacity-90 disabled:opacity-40"
            >
              {t("interaction.submit")}
            </button>
          </Show>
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

  function panelLabel(question: PendingQuestionView, index: number): string {
    const child = question.child_session_id
      ? store.childSessions.find((item) => item.child_session_id === question.child_session_id)
      : undefined;
    const first = question.questions?.[0];
    const topic = first?.header?.trim() || first?.question?.trim();
    const prefix = child?.agent_name || (question.child_session_id ? t("interaction.subagent") : "");
    if (prefix && topic) {
      const short = topic.length > 24 ? `${topic.slice(0, 24)}…` : topic;
      return `${prefix} · ${short}`;
    }
    if (topic) {
      return topic.length > 28 ? `${topic.slice(0, 28)}…` : topic;
    }
    if (prefix) return `${prefix} ${index + 1}`;
    return `${t("interaction.question")} ${index + 1}`;
  }

  return (
    <Show when={rendered().length > 0}>
      <div class="bg-[var(--bg-sidebar)]">
        <Show when={questions().length > 1}>
          <div class="flex flex-wrap items-center gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] px-4 py-2">
            <For each={questions()}>
              {(question, index) => (
                <button
                  type="button"
                  aria-pressed={activeId() === question.request_id}
                  onClick={() => setActiveId(question.request_id)}
                  aria-label={panelLabel(question, index())}
                  class={`press-scale min-h-8 max-w-full truncate rounded-lg border px-2 py-1 text-meta font-medium sm:max-w-56 ${
                    activeId() === question.request_id
                      ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                      : "border-[var(--border-subtle)] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                  }`}
                >
                  {panelLabel(question, index())}
                </button>
              )}
            </For>
          </div>
        </Show>
        <div class="relative overflow-hidden">
          <div ref={animateParentHeight}>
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
      <div class="bg-[var(--bg-sidebar)]">
        <div class="divide-y divide-[var(--border-subtle)]">
          <For each={rendered()}>
            {(perm) => (
              <div inert={rendered.isLeaving(perm)} class={rendered.isLeaving(perm) ? "list-item-leaving" : undefined}>
                <PermissionCard perm={perm} />
              </div>
            )}
          </For>
        </div>
      </div>
    </Show>
  );
}
