import {
  For,
  type JSX,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
} from "solid-js";
import { fetchUsageReport } from "../api";
import { locale, t } from "../i18n";
import type { TokenUsage, UsageReport, UsageStats } from "../types";
import { useCommandGrow } from "./useCommandGrow";
import { useModalExit } from "./useModalExit";

interface UsageModalProps {
  open: boolean;
  onClose: () => void;
}

type Scope = "all" | "workspace";

const DAY_MS = 86_400_000;
const WEEKS = 53;
const CELL = 11;
const STEP = CELL + 3;
const MONTH_ROW = 16;
const HEAT_LEVELS = [40, 60, 80, 100];
const DAILY_BARS = 30;
const DAILY_HEIGHT = 96;
const RANKED_ROWS = 6;

const totalTokens = (usage: TokenUsage) => usage.input_tokens + usage.output_tokens;

/** K/M/B in every locale, matching the TUI. */
const COMPACT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});
const GROUPED = new Intl.NumberFormat("en-US");

function compact(value: number): string {
  return COMPACT.format(value);
}

/** Report days are local calendar days, so they format as UTC dates. */
function formatDay(day: number, options: Intl.DateTimeFormatOptions): string {
  return new Intl.DateTimeFormat(locale(), { ...options, timeZone: "UTC" }).format(
    new Date(day * DAY_MS),
  );
}

/** Square-root scaling keeps a few heavy days from flattening the rest. */
function heatColor(value: number, max: number): string {
  if (value === 0 || max === 0) return "var(--border-subtle)";
  const level = Math.min(
    HEAT_LEVELS.length,
    Math.max(1, Math.ceil(Math.sqrt(value / max) * HEAT_LEVELS.length)),
  );
  return accentMix(HEAT_LEVELS[level - 1]);
}

function accentMix(percent: number): string {
  return `color-mix(in srgb, var(--accent) ${percent}%, var(--bg-surface))`;
}

export function UsageModal(props: UsageModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [report, setReport] = createSignal<UsageReport | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [scope, setScope] = createSignal<Scope>("all");

  createEffect(() => {
    if (!props.open) return;
    let cancelled = false;
    setReport(null);
    setError(null);
    fetchUsageReport(-new Date().getTimezoneOffset())
      .then((next) => {
        if (!cancelled) setReport(next);
      })
      .catch((err: unknown) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err));
      });
    onCleanup(() => {
      cancelled = true;
    });
  });

  createEffect(() => {
    if (!props.open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        props.onClose();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown));
  });

  const stats = createMemo(() => {
    const current = report();
    if (!current) return null;
    return scope() === "workspace" && current.workspace ? current.workspace : current.all;
  });

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-5`}
        onClick={(e) => {
          if (e.target === e.currentTarget) props.onClose();
        }}
      >
        <div
          ref={modalRef}
          role="dialog"
          aria-modal="true"
          aria-label={t("usage.title")}
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex max-h-[90dvh] w-full max-w-[800px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:rounded-2xl`}
        >
          <header class="flex items-start justify-between gap-4 border-b border-[var(--border-subtle)] px-5 py-4">
            <div class="min-w-0">
              <h2 class="text-[15px] font-semibold tracking-[-0.015em]">{t("usage.title")}</h2>
              <p class="mt-0.5 text-xs text-[var(--text-muted)]">{t("usage.subtitle")}</p>
            </div>
            <div class="flex shrink-0 items-center gap-2">
              <Show when={report()?.workspace}>
                <div class="flex rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-0.5 text-xs">
                  <For each={["all", "workspace"] as const}>
                    {(value) => (
                      <button
                        type="button"
                        onClick={() => setScope(value)}
                        aria-pressed={scope() === value}
                        class={`rounded-md px-2.5 py-1 transition ${
                          scope() === value
                            ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                            : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        {t(value === "all" ? "usage.scopeAll" : "usage.scopeWorkspace")}
                      </button>
                    )}
                  </For>
                </div>
              </Show>
              <button
                type="button"
                onClick={() => props.onClose()}
                aria-label={t("settings.close")}
                class="press-scale flex h-7 w-7 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                  <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
                </svg>
              </button>
            </div>
          </header>

          <div class="flex-1 overflow-y-auto px-5 py-4 text-xs">
            <Switch>
              <Match when={error()}>
                {(message) => (
                  <p class="text-[var(--danger)]">{t("usage.failed", { error: message() })}</p>
                )}
              </Match>
              <Match when={!stats()}>
                <p class="text-[var(--text-muted)]">{t("usage.loading")}</p>
              </Match>
              <Match when={stats()?.total.requests === 0 && stats()?.turns === 0}>
                <p class="text-[var(--text-muted)]">{t("usage.empty")}</p>
              </Match>
              <Match when={stats()}>
                {(current) => <UsageBody stats={current()} today={report()!.today} />}
              </Match>
            </Switch>
          </div>
        </div>
      </div>
    </Show>
  );
}

function UsageBody(props: { stats: UsageStats; today: number }) {
  const summary = () => {
    const total = props.stats.total;
    return [
      { label: t("usage.tokens"), value: compact(totalTokens(total)) },
      { label: t("usage.input"), value: compact(total.input_tokens) },
      { label: t("usage.cached"), value: compact(total.cached_input_tokens) },
      { label: t("usage.output"), value: compact(total.output_tokens) },
      { label: t("usage.requests"), value: GROUPED.format(total.requests) },
      { label: t("usage.turns"), value: GROUPED.format(props.stats.turns) },
      { label: t("usage.sessions"), value: GROUPED.format(props.stats.sessions) },
      { label: t("usage.activeDays"), value: GROUPED.format(props.stats.active_days) },
    ];
  };

  return (
    <div class="space-y-5">
      <div class="grid grid-cols-2 gap-px overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--border-subtle)] sm:grid-cols-4">
        <For each={summary()}>
          {(item) => (
            <div class="bg-[var(--bg-surface)] px-3.5 py-2.5">
              <div class="text-[11px] text-[var(--text-muted)]">{item.label}</div>
              <div class="mt-0.5 text-[15px] font-semibold tabular-nums">{item.value}</div>
            </div>
          )}
        </For>
      </div>

      <Section
        title={t("usage.heatmap")}
        aside={`${t("usage.streak")} ${t("usage.streakValue", {
          current: props.stats.current_streak_days,
          longest: props.stats.longest_streak_days,
        })}`}
      >
        <Heatmap stats={props.stats} today={props.today} />
        <div class="mt-2 flex items-center justify-between gap-3 text-[11px] text-[var(--text-muted)]">
          <span>
            <Show when={props.stats.total.unreported_requests > 0}>
              {t("usage.unreported", { count: props.stats.total.unreported_requests })}
            </Show>
          </span>
          <span class="flex items-center gap-1">
            {t("usage.less")}
            <For each={[0, ...HEAT_LEVELS]}>
              {(percent) => (
                <span
                  class="inline-block h-2.5 w-2.5 rounded-[2px]"
                  style={{
                    background: percent === 0 ? "var(--border-subtle)" : accentMix(percent),
                  }}
                />
              )}
            </For>
            {t("usage.more")}
          </span>
        </div>
      </Section>

      <Section title={t("usage.daily")}>
        <DailyBars stats={props.stats} today={props.today} />
      </Section>

      <div class="grid gap-5 sm:grid-cols-2">
        <Section title={t("usage.models")}>
          <RankedList
            rows={props.stats.models.map((model) => ({
              name: model.model,
              value: totalTokens(model.usage),
              failed: 0,
            }))}
          />
        </Section>
        <Section title={t("usage.tools")}>
          <RankedList
            rows={props.stats.tools.map((tool) => ({
              name: tool.name,
              value: tool.calls,
              failed: tool.failed,
            }))}
          />
        </Section>
      </div>
    </div>
  );
}

function Section(props: { title: string; aside?: string; children: JSX.Element }) {
  return (
    <section>
      <div class="mb-2 flex items-baseline justify-between gap-3">
        <span class="text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
          {props.title}
        </span>
        <Show when={props.aside}>
          <span class="text-[11px] text-[var(--text-muted)]">{props.aside}</span>
        </Show>
      </div>
      {props.children}
    </section>
  );
}

/** Columns are Monday-first weeks; the last column is the current week. */
function Heatmap(props: { stats: UsageStats; today: number }) {
  const grid = createMemo(() => {
    const lastMonday = props.today - (((props.today + 3) % 7) + 7) % 7;
    const firstMonday = lastMonday - 7 * (WEEKS - 1);
    const byDay = new Map(props.stats.days.map((daily) => [daily.day, daily]));
    const max = Math.max(
      0,
      ...props.stats.days
        .filter((daily) => daily.day >= firstMonday)
        .map((daily) => totalTokens(daily.usage)),
    );
    const cells = [];
    const months = [];
    let previousMonth = -1;
    let nextFree = 0;
    for (let week = 0; week < WEEKS; week++) {
      const monday = firstMonday + week * 7;
      const date = new Date(monday * DAY_MS);
      const month = date.getUTCMonth();
      const startsMonth = (previousMonth !== -1 && month !== previousMonth) || date.getUTCDate() <= 7;
      if (startsMonth && week >= nextFree) {
        months.push({ x: week * STEP, label: formatDay(monday, { month: "short" }) });
        nextFree = week + 3;
      }
      previousMonth = month;
      for (let weekday = 0; weekday < 7; weekday++) {
        const day = monday + weekday;
        if (day > props.today) break;
        const daily = byDay.get(day);
        const tokens = daily ? totalTokens(daily.usage) : 0;
        cells.push({
          x: week * STEP,
          y: MONTH_ROW + weekday * STEP,
          color: heatColor(tokens, max),
          title: t("usage.dayTooltip", {
            date: formatDay(day, { year: "numeric", month: "short", day: "numeric" }),
            tokens: compact(tokens),
            turns: daily?.turns ?? 0,
          }),
        });
      }
    }
    return { cells, months };
  });

  const width = WEEKS * STEP - (STEP - CELL);
  const height = MONTH_ROW + 7 * STEP - (STEP - CELL);
  return (
    <div class="overflow-x-auto">
      <svg
        viewBox={`0 0 ${width} ${height}`}
        class="block h-auto w-full min-w-[560px]"
        role="img"
        aria-label={t("usage.heatmap")}
      >
        <For each={grid().months}>
          {(month) => (
            <text x={month.x} y={10} font-size="10" style={{ fill: "var(--text-muted)" }}>
              {month.label}
            </text>
          )}
        </For>
        <For each={grid().cells}>
          {(cell) => (
            <rect
              x={cell.x}
              y={cell.y}
              width={CELL}
              height={CELL}
              rx={2}
              style={{ fill: cell.color }}
            >
              <title>{cell.title}</title>
            </rect>
          )}
        </For>
      </svg>
    </div>
  );
}

/** Stacked daily bars: cache reads, uncached input, then output on top. */
function DailyBars(props: { stats: UsageStats; today: number }) {
  const bars = createMemo(() => {
    const byDay = new Map(props.stats.days.map((daily) => [daily.day, daily]));
    const days = Array.from({ length: DAILY_BARS }, (_, index) => {
      const day = props.today - (DAILY_BARS - 1 - index);
      const usage = byDay.get(day)?.usage;
      const cached = usage?.cached_input_tokens ?? 0;
      const uncached = (usage?.input_tokens ?? 0) - cached;
      const output = usage?.output_tokens ?? 0;
      return { day, cached, uncached, output, total: cached + uncached + output };
    });
    const max = Math.max(1, ...days.map((entry) => entry.total));
    return { days, max };
  });
  const slot = 20;
  const barWidth = 14;
  const scale = (value: number) => (value / bars().max) * DAILY_HEIGHT;
  const segments = [
    { key: "cached", label: () => t("usage.cached"), color: accentMix(30) },
    { key: "uncached", label: () => t("usage.uncached"), color: accentMix(60) },
    { key: "output", label: () => t("usage.output"), color: accentMix(100) },
  ] as const;

  return (
    <div>
      <svg
        viewBox={`0 0 ${DAILY_BARS * slot} ${DAILY_HEIGHT}`}
        class="block h-24 w-full"
        preserveAspectRatio="none"
        role="img"
        aria-label={t("usage.daily")}
      >
        <For each={bars().days}>
          {(entry, index) => {
            let offset = DAILY_HEIGHT;
            return (
              <g>
                <title>
                  {`${formatDay(entry.day, { month: "short", day: "numeric" })} · ${segments
                    .map((segment) => `${segment.label()} ${compact(entry[segment.key])}`)
                    .join(" · ")}`}
                </title>
                <rect
                  x={index() * slot}
                  y={0}
                  width={slot}
                  height={DAILY_HEIGHT}
                  style={{ fill: "transparent" }}
                />
                <For each={segments}>
                  {(segment) => {
                    const height = scale(entry[segment.key]);
                    offset -= height;
                    return (
                      <rect
                        x={index() * slot + (slot - barWidth) / 2}
                        y={offset}
                        width={barWidth}
                        height={height}
                        style={{ fill: segment.color }}
                      />
                    );
                  }}
                </For>
              </g>
            );
          }}
        </For>
      </svg>
      <div class="mt-1.5 flex items-center justify-between gap-3 text-[11px] text-[var(--text-muted)]">
        <span>{formatDay(bars().days[0].day, { month: "short", day: "numeric" })}</span>
        <span class="flex flex-wrap items-center gap-3">
          <For each={segments}>
            {(segment) => (
              <span class="flex items-center gap-1">
                <span
                  class="inline-block h-2.5 w-2.5 rounded-[2px]"
                  style={{ background: segment.color }}
                />
                {segment.label()}
              </span>
            )}
          </For>
        </span>
        <span>{formatDay(props.today, { month: "short", day: "numeric" })}</span>
      </div>
    </div>
  );
}

function RankedList(props: { rows: { name: string; value: number; failed: number }[] }) {
  const max = () => Math.max(1, ...props.rows.map((row) => row.value));
  return (
    <div class="space-y-2">
      <For each={props.rows.slice(0, RANKED_ROWS)}>
        {(row) => (
          <div>
            <div class="flex items-baseline justify-between gap-3">
              <span class="truncate font-mono text-[11.5px]" title={row.name}>
                {row.name}
              </span>
              <span class="shrink-0 tabular-nums text-[var(--text-secondary)]">
                {compact(row.value)}
                <Show when={row.failed > 0}>
                  <span class="ml-1.5 text-[var(--danger)]">
                    {t("usage.failedCalls", { count: compact(row.failed) })}
                  </span>
                </Show>
              </span>
            </div>
            <div class="mt-1 flex h-1.5 overflow-hidden rounded-full bg-[var(--bg-surface)]">
              <div
                class="h-full"
                style={{
                  width: `${((row.value - row.failed) / max()) * 100}%`,
                  background: accentMix(80),
                }}
              />
              <div
                class="h-full"
                style={{
                  width: `${(row.failed / max()) * 100}%`,
                  background: "var(--danger)",
                }}
              />
            </div>
          </div>
        )}
      </For>
    </div>
  );
}
