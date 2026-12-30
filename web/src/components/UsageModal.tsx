import {
  For,
  Index,
  type JSX,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
} from "solid-js";
import { fetchUsageReport } from "../api";
import { type I18nKey, locale, t } from "../i18n";
import type { TokenUsage, UsageReport, UsageStats } from "../types";
import { createTabIndicator, prefersReducedMotion } from "./createTabIndicator";
import { useCommandGrow } from "./useCommandGrow";
import { useModalExit } from "./useModalExit";
import "./SettingsTabs.css";
import "./UsageModal.css";

interface UsageModalProps {
  open: boolean;
  onClose: () => void;
}

type Scope = "all" | "workspace";

const SCOPES: Scope[] = ["all", "workspace"];
const DAY_MS = 86_400_000;
const WEEKS = 53;
const CELL = 11;
const STEP = CELL + 3;
const MONTH_ROW = 16;
const HEAT_LEVELS = [40, 60, 80, 100];
const DAILY_BARS = 30;
const DAILY_HEIGHT = 96;
const DAILY_SLOT = 20;
const DAILY_BAR = 14;
const RANKED_ROWS = 6;
const COUNT_UP_MS = 700;

/** K/M/B in every locale, matching the TUI. */
const COMPACT = new Intl.NumberFormat("en-US", {
  notation: "compact",
  maximumFractionDigits: 1,
});
const GROUPED = new Intl.NumberFormat("en-US");

const totalTokens = (usage: TokenUsage) => usage.input_tokens + usage.output_tokens;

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

/** Eases from the shown value to each new target; reduced motion jumps. */
function createCountUp(target: () => number) {
  const [value, setValue] = createSignal(0);
  let raf = 0;
  createEffect(
    on(target, (to) => {
      cancelAnimationFrame(raf);
      if (prefersReducedMotion()) {
        setValue(to);
        return;
      }
      const from = value();
      const start = performance.now();
      const step = (now: number) => {
        const progress = Math.min(1, (now - start) / COUNT_UP_MS);
        setValue(from + (to - from) * (1 - Math.pow(1 - progress, 3)));
        if (progress < 1) raf = requestAnimationFrame(step);
      };
      raf = requestAnimationFrame(step);
    }),
  );
  onCleanup(() => cancelAnimationFrame(raf));
  return value;
}

interface Tip {
  x: number;
  y: number;
  /** Container width; the bubble stays inside it. */
  bound: number;
  text: string;
}

/** Places a tooltip above `target`, relative to `container`. */
function tipAbove(container: HTMLElement, target: Element, text: string): Tip {
  const outer = container.getBoundingClientRect();
  const inner = target.getBoundingClientRect();
  return {
    x: inner.left + inner.width / 2 - outer.left,
    y: inner.top - outer.top,
    bound: outer.width,
    text,
  };
}

function TipBubble(props: { tip: Tip | null }) {
  let bubble: HTMLDivElement | undefined;
  const [width, setWidth] = createSignal(0);
  createEffect(
    on(
      () => props.tip?.text,
      () => queueMicrotask(() => setWidth(bubble?.offsetWidth ?? 0)),
    ),
  );
  const left = (tip: Tip) =>
    Math.min(Math.max(tip.x, width() / 2), Math.max(width() / 2, tip.bound - width() / 2));
  return (
    <Show when={props.tip}>
      {(tip) => (
        <div
          ref={bubble}
          class="usage-tip w-max max-w-full rounded-md bg-[var(--text-primary)] px-2 py-1 text-meta text-[var(--bg-canvas)] [overflow-wrap:anywhere]"
          style={{ left: `${left(tip())}px`, top: `${tip().y}px` }}
        >
          {tip().text}
        </div>
      )}
    </Show>
  );
}

export function UsageModal(props: UsageModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [report, setReport] = createSignal<UsageReport | null>(null);
  const [error, setError] = createSignal<string | null>(null);
  const [scope, setScope] = createSignal<Scope>("all");

  let scopeGroup: HTMLDivElement | undefined;
  const scopeButtons: HTMLElement[] = [];
  const scopeIndicator = createTabIndicator({
    variant: "segment",
    activeIndex: () => SCOPES.indexOf(scope()),
    button: (index) => scopeButtons[index],
    container: () => scopeGroup,
  });
  createEffect(
    on(scope, () => queueMicrotask(() => scopeIndicator.sync()), { defer: true }),
  );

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
  const isEmpty = () => stats()?.total.requests === 0 && stats()?.turns === 0;

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-4`}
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
          <header class="grid shrink-0 grid-cols-[minmax(0,1fr)_auto] items-center gap-3 border-b border-[var(--border-subtle)] px-4 py-4 sm:grid-cols-[minmax(0,1fr)_auto_auto] sm:px-6">
            <div class="min-w-0">
              <h2 class="text-lg font-semibold">{t("usage.title")}</h2>
              <p class="mt-1 text-ui text-[var(--text-secondary)]">{t("usage.subtitle")}</p>
            </div>
            <Show when={report()?.workspace}>
              <div
                ref={(el) => {
                  scopeGroup = el;
                  onCleanup(scopeIndicator.reset);
                  queueMicrotask(() => {
                    if (el.isConnected) scopeIndicator.attach();
                  });
                }}
                class="anim-inline-in relative col-span-2 row-start-2 grid grid-cols-2 gap-1 rounded-lg bg-[var(--bg-surface)] text-ui outline-1 -outline-offset-1 outline-[var(--border-subtle)] sm:col-span-1 sm:col-start-2 sm:row-start-1"
              >
                <div
                  class="settings-tab-indicator"
                  data-variant="segment"
                  style={scopeIndicator.style()}
                />
                <For each={SCOPES}>
                  {(value, index) => (
                    <button
                      type="button"
                      ref={(el) => {
                        scopeButtons[index()] = el;
                      }}
                      onClick={() => setScope(value)}
                      aria-pressed={scope() === value}
                      class={`press-scale relative z-10 min-h-[var(--control-height)] rounded-md px-2 py-1 font-medium focus-visible:-outline-offset-2 ${
                        scope() === value
                          ? "text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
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
              class="press-scale col-start-2 row-start-1 -mr-2 grid size-[var(--control-height)] place-items-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] sm:col-start-3"
            >
              <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-5">
                <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
              </svg>
            </button>
          </header>

          <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-4 py-4 text-ui sm:px-6 sm:py-6">
            <Switch>
              <Match when={error()}>
                {(message) => (
                  <p class="anim-fade-up py-4 text-[var(--danger)] [overflow-wrap:anywhere]">
                    {t("usage.failed", { error: message() })}
                  </p>
                )}
              </Match>
              <Match when={!stats()}>
                <UsageSkeleton />
              </Match>
              <Match when={isEmpty()}>
                <p class="anim-fade-up py-8 text-center text-sm text-[var(--text-muted)]">{t("usage.empty")}</p>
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

/** Mirrors the final layout so the modal keeps its size when data arrives. */
function UsageSkeleton() {
  const bar = "rounded-md bg-[var(--bg-surface-hover)]";
  return (
    <div class="space-y-6" aria-busy="true">
      <p class="shimmer-text w-fit">{t("usage.loading")}</p>
      <div class="usage-skeleton grid grid-cols-2 gap-4 border-b border-[var(--border-subtle)] pb-6 sm:grid-cols-4">
        <For each={SUMMARY}>
          {() => (
            <div class="flex h-11 flex-col justify-center gap-2">
              <div class={`${bar} h-3 w-12`} />
              <div class={`${bar} h-4 w-16`} />
            </div>
          )}
        </For>
      </div>
      <div class="usage-skeleton overflow-x-auto">
        <svg
          viewBox={`0 0 ${WEEKS * STEP - (STEP - CELL)} ${MONTH_ROW + 7 * STEP - (STEP - CELL)}`}
          class="block h-auto w-full min-w-[560px]"
          aria-hidden="true"
        >
          <For each={Array.from({ length: WEEKS * 7 })}>
            {(_, index) => (
              <rect
                x={Math.floor(index() / 7) * STEP}
                y={MONTH_ROW + (index() % 7) * STEP}
                width={CELL}
                height={CELL}
                rx={2}
                style={{ fill: "var(--border-subtle)" }}
              />
            )}
          </For>
        </svg>
      </div>
      <div class={`usage-skeleton ${bar} h-24`} />
      <div class="usage-skeleton grid gap-6 sm:grid-cols-2">
        <For each={[0, 1]}>
          {() => (
            <div class="space-y-3">
              <For each={Array.from({ length: RANKED_ROWS })}>
                {(_, index) => (
                  <div class="space-y-2">
                    <div class={`${bar} h-3`} style={{ width: `${70 - index() * 9}%` }} />
                    <div class={`${bar} h-1`} />
                  </div>
                )}
              </For>
            </div>
          )}
        </For>
      </div>
    </div>
  );
}

const SUMMARY: { label: I18nKey; value: (stats: UsageStats) => number; grouped?: boolean }[] = [
  { label: "usage.tokens", value: (stats) => totalTokens(stats.total) },
  { label: "usage.input", value: (stats) => stats.total.input_tokens },
  { label: "usage.cached", value: (stats) => stats.total.cached_input_tokens },
  { label: "usage.output", value: (stats) => stats.total.output_tokens },
  { label: "usage.requests", value: (stats) => stats.total.requests, grouped: true },
  { label: "usage.turns", value: (stats) => stats.turns, grouped: true },
  { label: "usage.sessions", value: (stats) => stats.sessions, grouped: true },
  { label: "usage.activeDays", value: (stats) => stats.active_days, grouped: true },
];

function UsageBody(props: { stats: UsageStats; today: number }) {
  return (
    <div class="space-y-6">
      <dl
        class="usage-reveal grid grid-cols-2 gap-4 border-b border-[var(--border-subtle)] pb-6 sm:grid-cols-4"
        style={{ "--i": 0 }}
      >
        <For each={SUMMARY}>
          {(item) => {
            const shown = createCountUp(() => item.value(props.stats));
            return (
              <div class="min-w-0">
                <dt class="text-meta text-[var(--text-secondary)]">{t(item.label)}</dt>
                <dd class="mt-1 text-lg font-semibold tabular-nums [overflow-wrap:anywhere]">
                  {item.grouped
                    ? GROUPED.format(Math.round(shown()))
                    : compact(Math.round(shown()))}
                </dd>
              </div>
            );
          }}
        </For>
      </dl>

      <Section
        index={1}
        title={t("usage.heatmap")}
        aside={`${t("usage.streak")} ${t("usage.streakValue", {
          current: props.stats.current_streak_days,
          longest: props.stats.longest_streak_days,
        })}`}
      >
        <Heatmap stats={props.stats} today={props.today} />
        <div class="mt-2 flex flex-wrap items-center justify-between gap-2 text-meta text-[var(--text-muted)]">
          <span>
            <Show when={props.stats.total.unreported_requests > 0}>
              {t("usage.unreported", {
                count: GROUPED.format(props.stats.total.unreported_requests),
              })}
            </Show>
          </span>
          <span class="ml-auto flex items-center gap-1">
            {t("usage.less")}
            <For each={[0, ...HEAT_LEVELS]}>
              {(percent) => (
                <span
                  class="inline-block size-3 shrink-0 rounded-md"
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

      <Section index={2} title={t("usage.daily")}>
        <DailyBars stats={props.stats} today={props.today} />
      </Section>

      <div class="grid gap-6 sm:grid-cols-2">
        <Section index={3} title={t("usage.models")}>
          <RankedList
            rows={props.stats.models.map((model) => ({
              name: model.model,
              value: totalTokens(model.usage),
              failed: 0,
            }))}
          />
        </Section>
        <Section index={4} title={t("usage.tools")}>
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

function Section(props: {
  index: number;
  title: string;
  aside?: string;
  children: JSX.Element;
}) {
  return (
    <section class="usage-reveal min-w-0" style={{ "--i": props.index }}>
      <div class="mb-3 flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
        <h3 class="text-sm font-semibold">{props.title}</h3>
        <Show when={props.aside}>
          <span class="text-meta text-[var(--text-secondary)]">{props.aside}</span>
        </Show>
      </div>
      {props.children}
    </section>
  );
}

/**
 * Columns are Monday-first weeks; the last column is the current week.
 * Cells are index-keyed so a scope switch recolors them in place.
 */
function Heatmap(props: { stats: UsageStats; today: number }) {
  let container: HTMLDivElement | undefined;
  const [tip, setTip] = createSignal<Tip | null>(null);
  const [active, setActive] = createSignal(-1);

  const grid = createMemo(() => {
    const lastMonday = props.today - ((((props.today + 3) % 7) + 7) % 7);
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
      const startsMonth =
        (previousMonth !== -1 && month !== previousMonth) || date.getUTCDate() <= 7;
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
          week,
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
    <div ref={container} class="relative">
      <div class="overflow-x-auto">
        <svg
          viewBox={`0 0 ${width} ${height}`}
          class="block h-auto w-full min-w-[560px]"
          role="img"
          aria-label={t("usage.heatmap")}
          onPointerLeave={() => {
            setTip(null);
            setActive(-1);
          }}
        >
          <Index each={grid().months}>
            {(month) => (
              <text x={Math.min(month().x, width - 2 * STEP)} y={12} class="text-meta" style={{ fill: "var(--text-muted)" }}>
                {month().label}
              </text>
            )}
          </Index>
          <Index each={grid().cells}>
            {(cell, index) => (
              <rect
                class="usage-cell"
                data-active={active() === index ? "" : undefined}
                x={cell().x}
                y={cell().y}
                width={CELL}
                height={CELL}
                rx={2}
                aria-label={cell().title}
                style={{ fill: cell().color, "--w": cell().week }}
                onPointerEnter={(e) => {
                  setActive(index);
                  if (container) setTip(tipAbove(container, e.currentTarget, cell().title));
                }}
              />
            )}
          </Index>
        </svg>
      </div>
      <TipBubble tip={tip()} />
    </div>
  );
}

function DailyBars(props: { stats: UsageStats; today: number }) {
  let container: HTMLDivElement | undefined;
  const [tip, setTip] = createSignal<Tip | null>(null);
  const [active, setActive] = createSignal(-1);
  const segments = [
    { key: "cached", label: () => t("usage.cached"), color: accentMix(30) },
    { key: "uncached", label: () => t("usage.uncached"), color: accentMix(60) },
    { key: "unknown", label: () => t("usage.unknownCache"), color: accentMix(80) },
    { key: "output", label: () => t("usage.output"), color: accentMix(100) },
  ] as const;

  const days = createMemo(() => {
    const byDay = new Map(props.stats.days.map((daily) => [daily.day, daily]));
    const entries = Array.from({ length: DAILY_BARS }, (_, index) => {
      const day = props.today - (DAILY_BARS - 1 - index);
      const usage = byDay.get(day)?.usage;
      const cached = usage?.cached_input_tokens ?? 0;
      const unknown = usage?.unknown_cache_input_tokens ?? 0;
      const values = {
        cached,
        unknown,
        uncached: (usage?.input_tokens ?? 0) - cached - unknown,
        output: usage?.output_tokens ?? 0,
      };
      return { day, values, total: values.cached + values.uncached + values.unknown + values.output };
    });
    const max = Math.max(1, ...entries.map((entry) => entry.total));
    return entries.map((entry) => {
      let top = DAILY_HEIGHT;
      const stack = segments.map((segment) => {
        const scale = entry.values[segment.key] / max;
        top -= scale * DAILY_HEIGHT;
        return { top, scale };
      });
      return {
        ...entry,
        stack,
        title: `${formatDay(entry.day, { month: "short", day: "numeric" })} · ${segments
          .filter((segment) => segment.key !== "unknown" || entry.values.unknown > 0)
          .map((segment) => `${segment.label()} ${compact(entry.values[segment.key])}`)
          .join(" · ")}`,
      };
    });
  });

  return (
    <div ref={container} class="relative">
      <svg
        viewBox={`0 0 ${DAILY_BARS * DAILY_SLOT} ${DAILY_HEIGHT}`}
        class="usage-daily block h-24 w-full"
        data-hovering={active() >= 0 ? "" : undefined}
        preserveAspectRatio="none"
        role="img"
        aria-label={t("usage.daily")}
        onPointerLeave={() => {
          setTip(null);
          setActive(-1);
        }}
      >
        <Index each={days()}>
          {(entry, index) => (
            <g
              class="usage-day"
              data-active={active() === index ? "" : undefined}
              style={{ "--i": index }}
              aria-label={entry().title}
              onPointerEnter={(e) => {
                setActive(index);
                if (container) setTip(tipAbove(container, e.currentTarget, entry().title));
              }}
            >
              <rect
                x={index * DAILY_SLOT}
                y={0}
                width={DAILY_SLOT}
                height={DAILY_HEIGHT}
                style={{ fill: "transparent" }}
              />
              <Index each={segments}>
                {(segment, segmentIndex) => (
                  <rect
                    class="usage-segment"
                    x={index * DAILY_SLOT + (DAILY_SLOT - DAILY_BAR) / 2}
                    y={0}
                    width={DAILY_BAR}
                    height={DAILY_HEIGHT}
                    style={{
                      fill: segment().color,
                      transform: `translate(0px, ${entry().stack[segmentIndex].top}px) scale(1, ${entry().stack[segmentIndex].scale})`,
                    }}
                  />
                )}
              </Index>
            </g>
          )}
        </Index>
      </svg>
      <TipBubble tip={tip()} />
      <div class="mt-2 grid grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-x-3 gap-y-2 text-meta text-[var(--text-muted)]">
        <span>{formatDay(days()[0].day, { month: "short", day: "numeric" })}</span>
        <span class="col-span-3 row-start-2 flex flex-wrap items-center gap-x-3 gap-y-2 sm:col-span-1 sm:col-start-2 sm:row-start-1 sm:justify-center">
          <For each={segments.filter((segment) => segment.key !== "unknown" || props.stats.total.unknown_cache_input_tokens > 0)}>
            {(segment) => (
              <span class="flex items-center gap-1">
                <span
                  class="inline-block size-3 shrink-0 rounded-md"
                  style={{ background: segment.color }}
                />
                {segment.label()}
              </span>
            )}
          </For>
        </span>
        <span class="col-start-3 row-start-1">{formatDay(props.today, { month: "short", day: "numeric" })}</span>
      </div>
    </div>
  );
}

/** Index-keyed rows, so a scope switch slides bar widths instead of remounting. */
function RankedList(props: { rows: { name: string; value: number; failed: number }[] }) {
  const max = () => Math.max(1, ...props.rows.map((row) => row.value));
  return (
    <div class="space-y-2">
      <Index each={props.rows.slice(0, RANKED_ROWS)}>
        {(row, index) => (
          <div>
            <div class="flex items-baseline justify-between gap-3">
              <span class="truncate font-mono text-ui" title={row().name}>
                {row().name}
              </span>
              <span class="shrink-0 tabular-nums text-[var(--text-secondary)]">
                {compact(row().value)}
                <Show when={row().failed > 0}>
                  <span class="ml-2 text-meta text-[var(--danger)]">
                    {t("usage.failedCalls", { count: compact(row().failed) })}
                  </span>
                </Show>
              </span>
            </div>
            <div class="mt-1 h-1 overflow-hidden rounded-md bg-[var(--border-subtle)]">
              <div class="usage-rank-fill flex h-full" style={{ "--i": index }}>
                <div
                  class="h-full"
                  style={{
                    width: `${((row().value - row().failed) / max()) * 100}%`,
                    background: accentMix(80),
                  }}
                />
                <div
                  class="h-full"
                  style={{
                    width: `${(row().failed / max()) * 100}%`,
                    background: "var(--danger)",
                  }}
                />
              </div>
            </div>
          </div>
        )}
      </Index>
    </div>
  );
}
