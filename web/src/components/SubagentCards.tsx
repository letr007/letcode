import { For, Show } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { MarkdownBlock } from "./MarkdownBlock";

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

export interface ReviewRequest {
  tool: string;
  class?: string;
  summary: string;
  goal?: string;
  canAllowAlways: boolean;
  preview?: string;
}

export interface ReviewDecision {
  decision: string;
  risk?: string;
  rationale: string;
}

const FACT_CATEGORY_KEYS: Record<string, I18nKey> = {
  project_rules: "subagents.historian.category.project_rules",
  architecture: "subagents.historian.category.architecture",
  constraints: "subagents.historian.category.constraints",
  config_values: "subagents.historian.category.config_values",
  naming: "subagents.historian.category.naming",
};

const DECISION_KEYS: Record<string, I18nKey> = {
  allow_once: "subagents.reviewer.allowOnce",
  allow_always: "subagents.reviewer.allowOnce",
  allow: "subagents.reviewer.allowOnce",
  once: "subagents.reviewer.allowOnce",
  ask_user: "subagents.reviewer.askUser",
  deny: "subagents.reviewer.deny",
  reject: "subagents.reviewer.deny",
};

const REVIEW_DECISIONS = new Set(Object.keys(DECISION_KEYS));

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

export function parseReviewRequest(text: string): ReviewRequest | null {
  const trimmed = text.trimStart();
  if (!trimmed.startsWith("Approve or deny this tool permission request.")) {
    return null;
  }
  const field = (label: string) =>
    text
      .split("\n")
      .find((line) => line.startsWith(label))
      ?.slice(label.length)
      .trim();
  const tool = field("Tool: ");
  if (!tool) return null;
  const preview = field("Preview: ");
  const goal = text.match(/User goal:\n([\s\S]*?)(?:\n\n|$)/)?.[1]?.trim();
  return {
    tool,
    class: field("Class: "),
    summary: field("Summary: ") ?? tool,
    goal: goal && goal !== "(not provided)" ? goal : undefined,
    canAllowAlways: field("can_allow_always: ")?.toLowerCase() === "true",
    preview: preview && preview !== "(none)" ? preview : undefined,
  };
}

export function parseReviewDecision(text: string): ReviewDecision | null {
  const value = parseJsonObject(text);
  if (!value || typeof value !== "object") return null;
  const raw = value as { decision?: string; risk?: string; rationale?: string };
  const decision = raw.decision?.trim().toLowerCase();
  if (!decision || !REVIEW_DECISIONS.has(decision)) return null;
  return {
    decision,
    risk: raw.risk?.trim() || undefined,
    rationale: raw.rationale?.trim() || t("subagents.reviewer.noRationale"),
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

export function ReviewRequestCard(props: { request: ReviewRequest }) {
  return (
    <div class="anim-fade-up space-y-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-3">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <span class="text-[12px] font-semibold text-[var(--text-primary)]">
          {t("subagents.reviewer.request")}
        </span>
        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
          {props.request.tool}
          <Show when={props.request.class}>{(cls) => <> · {cls()}</>}</Show>
        </span>
      </div>
      <div class="text-[12.5px] text-[var(--text-primary)]">{props.request.summary}</div>
      <Show when={props.request.goal}>
        {(goal) => (
          <div class="text-[11.5px] leading-relaxed text-[var(--text-muted)]">
            <span class="font-medium">{t("subagents.reviewer.goal")}: </span>
            {goal()}
          </div>
        )}
      </Show>
      <Show when={props.request.preview}>
        {(preview) => (
          <pre class="max-h-24 overflow-auto rounded-lg bg-[var(--bg-canvas)] px-2 py-1.5 font-mono text-[11px] leading-relaxed text-[var(--text-muted)]">
            {preview()}
          </pre>
        )}
      </Show>
      <div class="text-[11px] text-[var(--text-muted)]">
        {props.request.canAllowAlways
          ? t("subagents.reviewer.always")
          : t("subagents.reviewer.once")}
      </div>
    </div>
  );
}

export function ReviewDecisionCard(props: { decision: ReviewDecision }) {
  const label = () => {
    const key = DECISION_KEYS[props.decision.decision];
    return key ? t(key) : props.decision.decision;
  };
  const tone = () => {
    if (props.decision.decision === "deny" || props.decision.decision === "reject") {
      return "text-[var(--danger)]";
    }
    if (props.decision.decision === "ask_user") {
      return "text-[var(--warn)]";
    }
    return "text-[var(--text-primary)]";
  };

  return (
    <div class="anim-fade-up space-y-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-3">
      <div class="flex items-center justify-between gap-2">
        <span class="text-[12px] font-semibold text-[var(--text-primary)]">
          {t("subagents.reviewer.decision")}
        </span>
        <span class={`font-mono text-[11px] font-semibold ${tone()}`}>{label()}</span>
      </div>
      <Show when={props.decision.risk}>
        {(risk) => (
          <div class="text-[11.5px] text-[var(--text-muted)]">
            {t("subagents.reviewer.risk")}: {risk()}
          </div>
        )}
      </Show>
      <div class="text-[12.5px] leading-relaxed text-[var(--text-secondary)]">
        {props.decision.rationale}
      </div>
    </div>
  );
}
