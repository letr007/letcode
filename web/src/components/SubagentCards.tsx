import { For, Show, createMemo, createSignal } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";
import { MessageReasoning } from "./MessageReasoning";
import {
  type ReviewDecision,
  type ReviewDecisionKind,
  type ReviewRequest,
  parseReviewDecision,
  parseReviewRequest,
} from "./reviewerCards";
import { classifyTool, extractTitle, parseArgsObject, toolDisplayName } from "./ToolCard";
import { parseToolArgs } from "./toolFormat";

export { parseReviewDecision, parseReviewRequest, type ReviewDecision, type ReviewRequest };

interface HistorianCompartment {
  id?: string;
  title?: string;
  source_ids?: string[];
  importance?: number;
  detailed?: string;
  compact?: string;
  anchor?: string;
}

interface HistorianFact {
  id?: string;
  category?: string;
  text?: string;
}

interface HistorianReport {
  model?: string;
  elapsed_ms?: number;
  publication?: {
    source_ids?: string[];
    compartments?: HistorianCompartment[];
    facts?: HistorianFact[];
    withdrawn_fact_ids?: string[];
  };
}

const FACT_CATEGORY_KEYS: Record<string, I18nKey> = {
  project_rules: "subagents.historian.category.project_rules",
  architecture: "subagents.historian.category.architecture",
  constraints: "subagents.historian.category.constraints",
  config_values: "subagents.historian.category.config_values",
  naming: "subagents.historian.category.naming",
};

const DECISION_KEYS: Record<ReviewDecisionKind, I18nKey> = {
  allow_once: "subagents.reviewer.allowOnce",
  allow_always: "subagents.reviewer.allowAlways",
  ask_user: "subagents.reviewer.askUser",
  deny: "subagents.reviewer.deny",
};

const RISK_KEYS: Record<string, I18nKey> = {
  low: "subagents.reviewer.risk.low",
  medium: "subagents.reviewer.risk.medium",
  high: "subagents.reviewer.risk.high",
};

const PRIMARY_ARG_KEYS = new Set(["path", "file_path", "url", "target", "command", "cmd"]);
const LARGE_ARG_KEYS = new Set(["content", "patch", "diff", "new_str", "old_str", "body"]);

function parseJsonObject(text: string): unknown {
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start < 0 || end <= start) return null;
  try {
    return JSON.parse(text.slice(start, end + 1));
  } catch {
    return null;
  }
}

export function parseHistorianReport(text: string): HistorianReport | null {
  const value = parseJsonObject(text);
  if (!value || typeof value !== "object") return null;
  const report = value as HistorianReport;
  return report.publication ? report : null;
}

function decisionBadgeClass(decision: ReviewDecisionKind): string {
  if (decision === "deny") {
    return "border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger)]";
  }
  if (decision === "ask_user") {
    return "border-[var(--warn-border)] bg-[var(--warn-soft)] text-[var(--warn)]";
  }
  return "border-[var(--ok-border)] bg-[var(--ok-soft)] text-[var(--ok)]";
}

function riskLabel(risk?: string): string | null {
  if (!risk) return null;
  const key = RISK_KEYS[risk.toLowerCase()];
  return key ? t(key) : risk;
}

function riskToneClass(risk?: string): string {
  const lower = risk?.toLowerCase();
  if (lower === "high") return "text-[var(--danger)]";
  if (lower === "medium") return "text-[var(--warn)]";
  return "text-[var(--text-muted)]";
}

function stripToolPrefix(summary: string, toolName: string): string {
  const trimmed = summary.trim();
  if (trimmed === toolName) return "";
  if (trimmed.startsWith(`${toolName} `)) {
    return trimmed.slice(toolName.length + 1).trim();
  }
  return trimmed;
}

function formatRawArgs(raw?: string): string | null {
  const trimmed = raw?.trim();
  if (!trimmed) return null;
  try {
    return JSON.stringify(JSON.parse(trimmed), null, 2);
  } catch {
    return trimmed;
  }
}

interface ReviewRequestPresentation {
  headline: string;
  target: { prefix: string; code: string } | null;
  meta: string[];
  extraPreview: string | null;
  rawJson: string | null;
}

function presentReviewRequest(req: ReviewRequest): ReviewRequestPresentation {
  const argsObj = parseArgsObject(req.arguments);
  const parsed = parseToolArgs(req.tool, argsObj);
  const rawJson = formatRawArgs(req.arguments);
  const meta: string[] = [];
  let target: { prefix: string; code: string } | null = null;
  let showingRawDirectly = false;

  if (parsed?.kind === "command") {
    target = { prefix: "$", code: parsed.command };
    if (parsed.timeoutSecs !== null) meta.push(`${parsed.timeoutSecs}s`);
    if (parsed.background) meta.push(t("tool.command.background"));
  } else if (parsed?.kind === "git") {
    target = { prefix: "$", code: parsed.command };
    if (parsed.maxCount !== null) meta.push(`-n ${parsed.maxCount}`);
  } else if (parsed?.kind === "fields") {
    const primary = parsed.fields.find((field) => PRIMARY_ARG_KEYS.has(field.key));
    if (primary) {
      const category = classifyTool(req.tool);
      const prefix = category === "edit" ? "±" : req.tool === "web__fetch" ? "→" : "";
      target = { prefix, code: primary.value };
      for (const field of parsed.fields) {
        if (field === primary || LARGE_ARG_KEYS.has(field.key)) continue;
        if (field.value.includes("\n") || field.value.length > 32) continue;
        meta.push(`${field.key} ${field.value}`);
        if (meta.length >= 2) break;
      }
    } else {
      const compact = parsed.fields
        .filter((field) => !LARGE_ARG_KEYS.has(field.key))
        .slice(0, 3)
        .map((field) => {
          const single = field.value.replace(/\s+/g, " ").trim();
          const clipped = single.length > 48 ? `${single.slice(0, 48)}…` : single;
          return `${field.key}=${clipped}`;
        })
        .join("  ");
      if (compact) {
        target = { prefix: "", code: compact };
      }
    }
  }

  if (!target && req.preview) {
    target = { prefix: "", code: req.preview };
  } else if (!target && rawJson) {
    target = { prefix: "", code: rawJson };
    showingRawDirectly = true;
  }

  const strippedSummary = stripToolPrefix(req.summary, req.tool);
  const explicitTitle = extractTitle(argsObj);
  const headline =
    explicitTitle ||
    (strippedSummary && strippedSummary !== target?.code ? strippedSummary : "") ||
    toolDisplayName(req.tool);

  const extraPreview =
    req.preview && req.preview !== target?.code ? req.preview : null;

  return {
    headline,
    target,
    meta,
    extraPreview,
    rawJson: showingRawDirectly ? null : rawJson,
  };
}

function factCategoryLabel(category?: string): string {
  const key = category ? FACT_CATEGORY_KEYS[category] : undefined;
  return key ? t(key) : (category ?? "");
}

export function HistorianReportCard(props: { report: HistorianReport }) {
  const publication = () => props.report.publication ?? {};
  const compartments = () => publication().compartments ?? [];
  const facts = () => publication().facts ?? [];
  const withdrawn = () => publication().withdrawn_fact_ids ?? [];
  const body = (compartment: HistorianCompartment) =>
    compartment.compact?.trim() ||
    compartment.detailed?.trim() ||
    compartment.anchor?.trim() ||
    "";

  return (
    <div class="anim-fade-up space-y-3 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <span class="text-[12px] font-semibold text-[var(--text-primary)]">
          {t("subagents.historian.title")}
        </span>
        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
          {props.report.model}
          <Show when={props.report.elapsed_ms}>
            {(ms) => <> · {(ms() / 1000).toFixed(1)}s</>}
          </Show>
        </span>
      </div>

      <div class="text-[11.5px] text-[var(--text-muted)]">
        {t("subagents.historian.overview", {
          items: publication().source_ids?.length ?? 0,
          episodes: compartments().length,
          facts: facts().length,
          withdrawn: withdrawn().length,
        })}
      </div>

      <For each={compartments()}>
        {(compartment) => (
          <div class="space-y-1 border-t border-[var(--border-subtle)] pt-2.5">
            <div class="flex items-baseline justify-between gap-2">
              <span class="min-w-0 truncate text-[12px] font-medium text-[var(--text-primary)]">
                {compartment.title}
              </span>
              <span class="shrink-0 font-mono text-[10px] text-[var(--text-muted)]">
                {t("subagents.historian.episodeMeta", {
                  sources: compartment.source_ids?.length ?? 0,
                  importance: compartment.importance ?? 0,
                })}
              </span>
            </div>
            <Show
              when={body(compartment)}
              fallback={
                <div class="text-[11px] text-[var(--text-muted)]">
                  {t("subagents.historian.noBody")}
                </div>
              }
            >
              <div class="text-[12.5px] leading-relaxed text-[var(--text-secondary)]">
                <MarkdownBlock content={body(compartment)} />
              </div>
            </Show>
          </div>
        )}
      </For>

      <Show when={facts().length > 0 || withdrawn().length > 0}>
        <div class="space-y-1.5 border-t border-[var(--border-subtle)] pt-2.5">
          <div class="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
            {t("subagents.historian.facts")}
          </div>
          <For each={facts()}>
            {(fact) => (
              <div class="flex items-start gap-2 text-[12px]">
                <span class="shrink-0 rounded border border-[var(--border-subtle)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                  {factCategoryLabel(fact.category)}
                </span>
                <span class="min-w-0 text-[var(--text-secondary)]">{fact.text}</span>
              </div>
            )}
          </For>
          <Show when={withdrawn().length > 0}>
            <div class="text-[11px] text-[var(--text-muted)]">
              {t("subagents.historian.withdrawn", { count: withdrawn().length })}
            </div>
          </Show>
        </div>
      </Show>
    </div>
  );
}

export function ReviewExchangeCard(props: {
  index?: number;
  request: ReviewRequest;
  decision?: ReviewDecision | null;
  reasoning?: string;
  compactTitle?: string;
  pending?: boolean;
}) {
  const [rawOpen, setRawOpen] = createSignal(false);
  const view = createMemo(() => presentReviewRequest(props.request));
  const toolTitle = () => toolDisplayName(props.request.tool);
  const showHeadlineSeparately = () => view().headline !== toolTitle();

  return (
    <div class="anim-fade-up overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
      <div class="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] px-3.5 py-2">
        <div class="flex min-w-0 flex-wrap items-center gap-1.5">
          <Show when={props.index !== undefined}>
            <span class="shrink-0 font-mono text-[10.5px] text-[var(--text-muted)]">
              #{props.index}
            </span>
          </Show>
          <span class="shrink-0 text-[12px] font-semibold text-[var(--text-primary)]">
            {toolTitle()}
          </span>
          <Show when={showHeadlineSeparately()}>
            <span class="select-none text-[var(--border-strong)]" aria-hidden="true">
              ·
            </span>
            <span class="min-w-0 truncate text-[12px] text-[var(--text-secondary)]">
              {view().headline}
            </span>
          </Show>
        </div>

        <div class="flex shrink-0 items-center gap-1.5">
          <Show when={props.decision}>
            {(decision) => (
              <>
                <Show when={riskLabel(decision().risk)}>
                  {(risk) => (
                    <span class={`font-mono text-[10.5px] ${riskToneClass(decision().risk)}`}>
                      {risk()}
                    </span>
                  )}
                </Show>
                <span
                  class={`rounded-md border px-1.5 py-0.5 font-mono text-[10.5px] font-semibold ${decisionBadgeClass(
                    decision().decision,
                  )}`}
                >
                  {t(DECISION_KEYS[decision().decision])}
                </span>
              </>
            )}
          </Show>
          <Show when={!props.decision && props.pending}>
            <span class="inline-flex items-center gap-1 rounded-md border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-muted)]">
              <span class="h-2 w-2 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
              <span>{t("subagents.reviewer.pending")}</span>
            </span>
          </Show>
          <Show when={view().rawJson}>
            <button
              type="button"
              aria-expanded={rawOpen()}
              onClick={() => setRawOpen((v) => !v)}
              class="rounded-md px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              {rawOpen() ? t("interaction.hideRawArgs") : t("interaction.rawArgs")}
            </button>
          </Show>
        </div>
      </div>

      <div class="space-y-2.5 px-3.5 py-2.5">
        <Show when={view().target}>
          {(target) => (
            <div class="flex items-start gap-2 rounded-md bg-[var(--bg-sidebar)] px-2.5 py-1.5 font-mono text-[12px] leading-relaxed text-[var(--text-primary)]">
              <Show when={target().prefix}>
                {(prefix) => (
                  <span class="shrink-0 select-none text-[var(--text-muted)]">{prefix()}</span>
                )}
              </Show>
              <pre class="max-h-28 min-w-0 flex-1 overflow-auto whitespace-pre-wrap break-words font-mono text-[12px] leading-relaxed">
                {target().code}
              </pre>
              <Show when={view().meta.length > 0}>
                <span class="shrink-0 font-mono text-[10.5px] text-[var(--text-muted)]">
                  {view().meta.join(" · ")}
                </span>
              </Show>
            </div>
          )}
        </Show>

        <Show when={view().extraPreview}>
          {(preview) => (
            <pre class="max-h-24 overflow-auto whitespace-pre-wrap break-words rounded-md border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
              {preview()}
            </pre>
          )}
        </Show>

        <dl class="grid grid-cols-[auto_1fr] items-baseline gap-x-3 gap-y-1 text-[11.5px]">
          <dt class="text-[var(--text-muted)]">{t("subagents.reviewer.tool")}</dt>
          <dd class="min-w-0 font-mono text-[11px] text-[var(--text-secondary)]">
            {props.request.tool}
            <Show when={props.request.class}>
              {(cls) => <span class="text-[var(--text-muted)]"> · {cls()}</span>}
            </Show>
          </dd>

          <Show when={props.request.goal}>
            {(goal) => (
              <>
                <dt class="text-[var(--text-muted)]">{t("subagents.reviewer.goal")}</dt>
                <dd class="min-w-0 break-words text-[var(--text-primary)]">{goal()}</dd>
              </>
            )}
          </Show>

          <Show when={props.request.executorContext}>
            {(ctx) => (
              <>
                <dt class="text-[var(--text-muted)]">{t("subagents.reviewer.context")}</dt>
                <dd class="min-w-0 break-words text-[var(--text-secondary)]">{ctx()}</dd>
              </>
            )}
          </Show>

          <dt class="text-[var(--text-muted)]">{t("subagents.reviewer.scope")}</dt>
          <dd class="min-w-0 text-[var(--text-secondary)]">
            {props.request.canAllowAlways
              ? t("subagents.reviewer.always")
              : t("subagents.reviewer.once")}
          </dd>
        </dl>
      </div>

      <Show when={rawOpen() && view().rawJson}>
        {(raw) => (
          <pre class="max-h-44 overflow-auto border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-3.5 py-2.5 font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
            {raw()}
          </pre>
        )}
      </Show>

      <Show when={props.decision || props.reasoning}>
        <div class="space-y-2 border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-3.5 py-2.5">
          <Show when={props.reasoning}>
            <MessageReasoning text={props.reasoning} compactTitle={props.compactTitle} />
          </Show>
          <Show when={props.decision}>
            {(decision) => (
              <div class="text-[12px] leading-relaxed text-[var(--text-secondary)]">
                {decision().rationale || t("subagents.reviewer.noRationale")}
              </div>
            )}
          </Show>
        </div>
      </Show>
    </div>
  );
}

export function ReviewRequestCard(props: { request: ReviewRequest }) {
  return <ReviewExchangeCard request={props.request} />;
}

export function ReviewDecisionCard(props: { decision: ReviewDecision }) {
  return (
    <div class="anim-fade-up overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
      <div class="flex items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] px-3.5 py-2">
        <span class="text-[12px] font-semibold text-[var(--text-primary)]">
          {t("subagents.reviewer.decision")}
        </span>
        <div class="flex items-center gap-1.5">
          <Show when={riskLabel(props.decision.risk)}>
            {(risk) => (
              <span class={`font-mono text-[10.5px] ${riskToneClass(props.decision.risk)}`}>
                {risk()}
              </span>
            )}
          </Show>
          <span
            class={`rounded-md border px-1.5 py-0.5 font-mono text-[10.5px] font-semibold ${decisionBadgeClass(
              props.decision.decision,
            )}`}
          >
            {t(DECISION_KEYS[props.decision.decision])}
          </span>
        </div>
      </div>
      <div class="px-3.5 py-2.5 text-[12px] leading-relaxed text-[var(--text-secondary)]">
        {props.decision.rationale || t("subagents.reviewer.noRationale")}
      </div>
    </div>
  );
}
