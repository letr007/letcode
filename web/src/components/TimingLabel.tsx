import { For, Show, createEffect, createMemo, createSignal, createUniqueId, onCleanup, type JSX } from "solid-js";
import { Portal } from "solid-js/web";
import { locale, t } from "../i18n";
import type { HistoryMessageView, HistoryToolView, TurnTiming } from "../types";
import { splitReasoning, type TurnSummary } from "./reasoning";
import { afterDisclosure } from "./heightMotion";
import { SHORT_MS, formatDuration, toolRange, turnDurations, useTimingEnd, type TimeRange, type waitingKind } from "./timing";

function Duration(props: { range: TimeRange; tool?: boolean; failed?: boolean; measured?: number }) {
  const end = useTimingEnd(() => props.range);
  const elapsed = () => props.measured ?? end() - props.range.started_at_ms;
  return (
    <span
      class="shrink-0 whitespace-nowrap text-meta tabular-nums text-[var(--text-muted)]"
      classList={{ "short-tool-time": props.tool && !props.failed && elapsed() < SHORT_MS }}
    >
      {formatDuration(elapsed(), props.range.finished_at_ms == null)}
    </span>
  );
}

export function ToolTime(props: { tools: HistoryToolView[] }) {
  const range = createMemo(() => toolRange(props.tools));
  return (
    <Show when={range()}>
      {(value) => (
        <Duration
          range={value()}
          tool
          measured={props.tools.length === 1 ? props.tools[0].duration_ms : undefined}
          failed={props.tools.some((tool) => tool.status === "failure")}
        />
      )}
    </Show>
  );
}

export function TaskTime(props: { start?: number }) {
  return (
    <Show when={props.start != null}>
      <Duration range={{ started_at_ms: props.start! }} />
    </Show>
  );
}

function localTime(ms: number) {
  return new Date(ms).toLocaleString(locale(), {
    year: "numeric", month: "2-digit", day: "2-digit",
    hour: "2-digit", minute: "2-digit", second: "2-digit", hourCycle: "h23",
  });
}

const turnLabelClass = "turn-time inline-flex max-w-full flex-wrap items-center self-start text-meta tabular-nums text-[var(--text-muted)]";

function ProcessToggle(props: {
  label: string;
  expanded?: boolean;
  describedBy?: string;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      class="turn-process-toggle"
      aria-expanded={props.expanded}
      aria-describedby={props.describedBy}
      onClick={props.onToggle}
    >
      <svg viewBox="0 0 16 16" fill="currentColor" class="size-4" aria-hidden="true">
        <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
      </svg>
      {props.label}
      <span class="sr-only">{t(props.expanded ? "timing.collapse" : "timing.expand")}</span>
    </button>
  );
}

export function TurnTime(props: {
  timing: TurnTiming;
  waitKind?: ReturnType<typeof waitingKind>;
  quiet?: boolean;
  expanded?: boolean;
  onToggle?: () => void;
}) {
  const end = useTimingEnd(() => props.timing);
  const durations = createMemo(() => turnDurations(props.timing, end()));
  const running = () => props.timing.finished_at_ms == null;
  const total = () => formatDuration(durations().total, running());
  const label = () => t(`timing.${running() ? "running" : props.timing.outcome ?? "completed"}`, { duration: total() });
  const id = createUniqueId();
  const [anchor, setAnchor] = createSignal<DOMRect>();
  let trigger!: HTMLSpanElement;
  let pinned = false;
  function show() {
    setAnchor(trigger.getBoundingClientRect());
  }
  function hide() {
    pinned = false;
    setAnchor(undefined);
  }
  createEffect(() => {
    if (!anchor()) return;
    function dismiss(event: Event) {
      if (!trigger.contains(event.target as Node)) hide();
    }
    function escape(event: KeyboardEvent) {
      if (event.key !== "Escape") return;
      event.stopPropagation();
      hide();
    }
    document.addEventListener("pointerdown", dismiss, true);
    document.addEventListener("keydown", escape, true);
    document.addEventListener("scroll", hide, true);
    window.addEventListener("resize", hide);
    onCleanup(() => {
      document.removeEventListener("pointerdown", dismiss, true);
      document.removeEventListener("keydown", escape, true);
      document.removeEventListener("scroll", hide, true);
      window.removeEventListener("resize", hide);
    });
  });

  return (
    <span
      ref={trigger}
      class={turnLabelClass}
      onPointerEnter={(event) => { if (event.pointerType !== "touch") show(); }}
      onPointerLeave={() => { if (!pinned) hide(); }}
      onFocusIn={(event) => { if (event.target.matches(":focus-visible")) show(); }}
      onFocusOut={(event) => { if (!trigger.contains(event.relatedTarget as Node | null)) hide(); }}
    >
      <Show when={props.onToggle}>
        <ProcessToggle
          label={label()}
          expanded={props.expanded}
          describedBy={anchor() ? id : undefined}
          onToggle={() => { hide(); props.onToggle?.(); }}
        />
      </Show>
      <button
        type="button"
        class="turn-time-details"
        onPointerEnter={(event) => { if (!anchor() && event.pointerType !== "touch") show(); }}
        aria-label={props.onToggle || props.quiet ? t("timing.details") : undefined}
        aria-expanded={!!anchor()}
        aria-describedby={anchor() ? id : undefined}
        onClick={() => {
          if (pinned) hide();
          else { pinned = true; show(); }
        }}
      >
        <Show when={props.onToggle || props.quiet} fallback={label()}>
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="size-4" aria-hidden="true">
            <circle cx="8" cy="8" r="6" />
            <path stroke-linecap="round" stroke-linejoin="round" d="M8 4.5V8l2.5 1.5" />
          </svg>
        </Show>
        <Show when={durations().waiting != null}>
          <span>· {t(`timing.${props.waitKind ?? "waiting"}`, { duration: formatDuration(durations().waiting!, true) })}</span>
        </Show>
      </button>
      <Show when={anchor()}>
        {(rect) => (
          <Portal>
            <dl
              id={id}
              role="tooltip"
              class="turn-time-tooltip text-meta tabular-nums"
              style={{
                "--time-left": `${rect().left}px`,
                ...(rect().top > window.innerHeight / 2
                  ? { bottom: `${window.innerHeight - rect().top + 4}px` }
                  : { top: `${rect().bottom + 4}px` }),
              }}
            >
              <dt>{t("timing.started")}</dt><dd>{localTime(props.timing.started_at_ms)}</dd>
              <Show when={!running()}>
                <dt>{t("timing.finished")}</dt><dd>{localTime(end())}</dd>
              </Show>
              <dt>{t("timing.total")}</dt><dd>{total()}</dd>
              <Show when={durations().cumulative > 0}>
                <dt>{t("timing.waited")}</dt><dd>{formatDuration(durations().cumulative)}</dd>
              </Show>
            </dl>
          </Portal>
        )}
      </Show>
    </span>
  );
}

export function HistoryTime(props: {
  summary: TurnSummary;
  expanded: Map<string, boolean>;
  children: (message: HistoryMessageView, title?: string) => JSX.Element;
}) {
  const outcome = () => t(`store.outcome.${props.summary.outcome}`);
  const [open, setOpen] = createSignal(props.expanded.get(props.summary.key) ?? props.summary.expanded);
  const [mounted, setMounted] = createSignal(open());
  let panel!: HTMLDivElement;

  function toggle() {
    const next = !open();
    props.expanded.set(props.summary.key, next);
    if (next) setMounted(true);
    setOpen(next);
    panel.dispatchEvent(new CustomEvent("toolcard:layout", { bubbles: true }));
    if (!next) {
      afterDisclosure(panel, () => {
        if (!open()) setMounted(false);
      });
    }
  }

  return (
    <Show when={props.summary.process.length > 0} fallback={
      <Show when={props.summary.timing} fallback={<span class={turnLabelClass}>{outcome()}</span>}>
        {(timing) => <TurnTime timing={timing()} quiet={props.summary.quiet} />}
      </Show>
    }>
      <div class="turn-history min-w-0">
        <Show when={props.summary.timing} fallback={
          <span class={turnLabelClass}>
            <ProcessToggle label={outcome()} expanded={open()} onToggle={toggle} />
          </span>
        }>
          {(timing) => <TurnTime timing={timing()} expanded={open()} onToggle={toggle} />}
        </Show>
        <div ref={panel} class="accordion-grid tool-disclosure" data-open={open()} inert={!open()}>
          <div class="accordion-inner min-w-0">
            <Show when={mounted()}>
              <div class="turn-process flex min-w-0 flex-col gap-2 pt-2">
                <For each={props.summary.process}>
                  {(row) => props.children(row, row.reasoning ? splitReasoning(row.reasoning).title : undefined)}
                </For>
              </div>
            </Show>
          </div>
        </div>
      </div>
    </Show>
  );
}
