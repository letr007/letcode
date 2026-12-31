import { For, Show, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { t } from "../i18n";
import { copyText } from "../clipboard";
import { store } from "../store";
import type { TokenUsageView } from "../types";
import type { SettingsTab } from "./SettingsModal";
import "./StatusLine.css";

interface StatusLineProps {
  onOpenSettings?: (tab?: SettingsTab) => void;
  onToggleTodos?: () => void;
  onOpenHelp?: () => void;
}

function formatCompact(n: number): string {
  if (n >= 1_000_000) {
    return `${(n / 1_000_000).toFixed(1)}M`;
  }
  if (n >= 1_000) {
    return `${(n / 1_000).toFixed(1)}K`;
  }
  return String(n);
}

const RING_SIZE = 16;
const RING_STROKE = 2.5;

function ContextUsageRing(props: { percent: number }) {
  const radius = (RING_SIZE - RING_STROKE) / 2;
  const circumference = 2 * Math.PI * radius;
  const clamped = () => Math.min(100, Math.max(0, props.percent));
  const dash = () => (clamped() / 100) * circumference;
  const color = () => {
    const pct = clamped();
    if (pct >= 95) return "var(--danger)";
    if (pct >= 80) return "var(--warn)";
    return "var(--text-secondary)";
  };

  return (
    <svg
      viewBox={`0 0 ${RING_SIZE} ${RING_SIZE}`}
      class="h-4 w-4 shrink-0"
      aria-hidden="true"
    >
      <circle
        cx={RING_SIZE / 2}
        cy={RING_SIZE / 2}
        r={radius}
        fill="none"
        stroke="var(--border-strong)"
        stroke-width={RING_STROKE}
      />
      <Show when={clamped() > 0}>
        <circle
          cx={RING_SIZE / 2}
          cy={RING_SIZE / 2}
          r={radius}
          fill="none"
          stroke={color()}
          stroke-width={RING_STROKE}
          stroke-linecap="round"
          stroke-dasharray={`${dash()} ${circumference - dash()}`}
          transform={`rotate(-90 ${RING_SIZE / 2} ${RING_SIZE / 2})`}
          class="transition-[stroke-dasharray] duration-300 motion-reduce:transition-none"
        />
      </Show>
    </svg>
  );
}

function ContextUsageBar(props: {
  cachePct: number;
  inputPct: number;
  outputPct: number;
  class?: string;
}) {
  return (
    <span
      class={`overflow-hidden rounded-full bg-[var(--border-subtle)] ${props.class ?? ""}`}
    >
      <Show when={props.cachePct > 0}>
        <span
          class="h-full bg-[var(--text-muted)] transition-all duration-300 motion-reduce:transition-none"
          style={{ width: `${props.cachePct}%` }}
        />
      </Show>
      <Show when={props.inputPct > 0}>
        <span
          class="h-full bg-[var(--accent)] transition-all duration-300 motion-reduce:transition-none"
          style={{ width: `${props.inputPct}%` }}
        />
      </Show>
      <Show when={props.outputPct > 0}>
        <span
          class="h-full bg-[var(--text-secondary)] transition-all duration-300 motion-reduce:transition-none"
          style={{ width: `${props.outputPct}%` }}
        />
      </Show>
    </span>
  );
}

interface CompositionSegment {
  key: string;
  label: string;
  tokens: number;
  color: string;
}

const COMPOSITION_ORDER = ["system", "tools", "skills", "messages", "other"];

const COMPOSITION_COLORS: Record<string, string> = {
  system: "var(--accent)",
  tools: "color-mix(in srgb, var(--text-primary) 50%, var(--text-secondary))",
  skills: "color-mix(in srgb, var(--text-muted) 50%, var(--border-strong))",
  messages: "var(--text-secondary)",
  other: "var(--text-muted)",
};

function compositionCategory(category: string): string {
  if (
    category === "tools" ||
    category === "tool_definitions" ||
    category.startsWith("tools_")
  ) {
    return "tools";
  }
  if (category === "skills" || category.startsWith("SkillMaterial:")) {
    return "skills";
  }
  if (
    category === "system" ||
    category.startsWith("SystemPrelude:") ||
    category.startsWith("DeveloperPrelude:")
  ) {
    return "system";
  }
  if (
    category === "messages" ||
    category.startsWith("TranscriptFrame:") ||
    category.startsWith("CurrentTurn:")
  ) {
    return "messages";
  }
  return "other";
}

function compositionLabel(key: string): string {
  switch (key) {
    case "system":
      return t("status.contextSystem");
    case "tools":
      return t("status.contextTools");
    case "skills":
      return t("status.contextSkills");
    case "messages":
      return t("status.contextMessages");
    default:
      return t("status.contextOther");
  }
}

function ContextCompositionBar(props: {
  segments: CompositionSegment[];
  total: number;
  class?: string;
}) {
  const sum = () =>
    props.segments.reduce((total, segment) => total + segment.tokens, 0);
  const widthOf = (tokens: number) => {
    if (props.total > 0) {
      return `${(tokens / props.total) * 100}%`;
    }
    const total = sum();
    return total > 0 ? `${(tokens / total) * 100}%` : "0%";
  };
  return (
    <span
      class={`flex overflow-hidden rounded-full bg-[var(--border-subtle)] ${props.class ?? ""}`}
    >
      <For each={props.segments}>
        {(segment) => (
          <span
            class="h-full transition-all duration-300 motion-reduce:transition-none"
            style={{ background: segment.color, width: widthOf(segment.tokens) }}
          />
        )}
      </For>
    </span>
  );
}

const SCANNER_WIDTH = 8;
const SCANNER_TRAIL = 6;
const SCANNER_CYCLE = SCANNER_WIDTH + 9 + (SCANNER_WIDTH - 1) + 30;
const SCANNER_STEP_MS = 33;
const SCANNER_INDICES = Array.from(
  { length: SCANNER_WIDTH },
  (_, index) => index,
);
const SCANNER_OPACITY = [1, 0.8, 0.6, 0.45, 0.3, 0.18];
const SCANNER_REST_OPACITY = 0;

function scannerCellOpacity(index: number, frame: number): number {
  const position = frame % SCANNER_CYCLE;
  const forwardEnd = SCANNER_WIDTH;
  const holdEnd = forwardEnd + 9;
  const reverseEnd = holdEnd + SCANNER_WIDTH - 1;
  let head: number;
  let forward: boolean;
  let holdProgress: number;
  if (position < forwardEnd) {
    head = position;
    forward = true;
    holdProgress = 0;
  } else if (position < holdEnd) {
    head = SCANNER_WIDTH - 1;
    forward = true;
    holdProgress = position - forwardEnd;
  } else if (position < reverseEnd) {
    head = SCANNER_WIDTH - 2 - (position - holdEnd);
    forward = false;
    holdProgress = 0;
  } else {
    head = 0;
    forward = false;
    holdProgress = position - reverseEnd;
  }
  const distance = forward
    ? index <= head
      ? head - index
      : SCANNER_TRAIL
    : index >= head
      ? index - head
      : SCANNER_TRAIL;
  const total = distance + holdProgress;
  return total < SCANNER_TRAIL
    ? SCANNER_OPACITY[Math.min(total, SCANNER_OPACITY.length - 1)]
    : SCANNER_REST_OPACITY;
}

function TuiScannerBar(props: { mode: "running" | "compacting" }) {
  const [frame, setFrame] = createSignal(0);

  onMount(() => {
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
    let raf = 0;
    let last = performance.now();
    const tick = (now: number) => {
      const elapsed = now - last;
      if (elapsed >= SCANNER_STEP_MS) {
        const steps = Math.floor(elapsed / SCANNER_STEP_MS);
        last += steps * SCANNER_STEP_MS;
        setFrame((value) => value + steps);
      }
      raf = requestAnimationFrame(tick);
    };
    const syncMotion = () => {
      cancelAnimationFrame(raf);
      if (reduced.matches) {
        setFrame(0);
      } else {
        last = performance.now();
        raf = requestAnimationFrame(tick);
      }
    };
    syncMotion();
    reduced.addEventListener("change", syncMotion);
    onCleanup(() => {
      cancelAnimationFrame(raf);
      reduced.removeEventListener("change", syncMotion);
    });
  });

  return (
    <span
      class="footer-scanner inline-flex shrink-0 items-center gap-0"
      role="img"
      aria-label={props.mode === "compacting" ? t("app.status.compacting") : t("app.status.running")}
    >
      <For each={SCANNER_INDICES}>
        {(index) => (
          <span
            class="footer-scanner-cell"
            style={{ opacity: scannerCellOpacity(index, frame()) }}
          />
        )}
      </For>
    </span>
  );
}

export function StatusLine(props: StatusLineProps) {
  const [copiedId, setCopiedId] = createSignal(false);
  const [ctxOpen, setCtxOpen] = createSignal(false);
  const [ctxClosing, setCtxClosing] = createSignal(false);
  const [ctxPosition, setCtxPosition] = createSignal({ left: 0, bottom: 0 });
  let ctxTimer: number | undefined;

  function closeCtx() {
    if (!ctxOpen() || ctxClosing()) return;
    setCtxClosing(true);
    ctxTimer = window.setTimeout(() => {
      setCtxOpen(false);
      setCtxClosing(false);
    }, 160);
  }
  let ctxAnchor: HTMLDivElement | undefined;
  let ctxPopup: HTMLDivElement | undefined;
  let contextPctRef: HTMLSpanElement | undefined;
  let tokenTotalRef: HTMLSpanElement | undefined;
  let lineRef: HTMLDivElement | undefined;
  let leftRef: HTMLDivElement | undefined;
  let rightRef: HTMLDivElement | undefined;

  onMount(() => {
    const line = lineRef!;
    const groups = [leftRef!, rightRef!];
    let frame = 0;
    let disposed = false;
    const fit = () => {
      frame = 0;
      const style = getComputedStyle(line);
      const available = line.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const gap = parseFloat(style.columnGap) || 0;
      const optional = Array.from(line.querySelectorAll<HTMLElement>("[data-status-priority]"))
        .sort((a, b) => Number(a.dataset.statusPriority) - Number(b.dataset.statusPriority));
      for (const item of optional) item.style.display = "none";
      for (const group of groups) {
        group.style.flex = "none";
        group.style.width = "max-content";
      }
      for (const item of optional) {
        item.style.removeProperty("display");
        if (groups.reduce((width, group) => width + group.getBoundingClientRect().width, gap) > available) {
          item.style.display = "none";
        }
      }
      for (const group of groups) {
        group.style.removeProperty("flex");
        group.style.removeProperty("width");
      }
      if (ctxOpen()) updateCtxPosition();
    };
    const schedule = () => {
      if (!disposed && !frame) frame = requestAnimationFrame(fit);
    };
    const resize = new ResizeObserver(schedule);
    resize.observe(line);
    const content = new MutationObserver(schedule);
    content.observe(line, { subtree: true, childList: true, characterData: true });
    void document.fonts.ready.then(schedule);
    document.fonts.addEventListener("loadingdone", schedule);
    schedule();
    onCleanup(() => {
      disposed = true;
      cancelAnimationFrame(frame);
      resize.disconnect();
      content.disconnect();
      document.fonts.removeEventListener("loadingdone", schedule);
    });
  });

  function updateCtxPosition() {
    const anchor = ctxAnchor;
    if (!anchor) return;
    const rect = anchor.getBoundingClientRect();
    const width = Math.min(272, window.innerWidth - 24);
    const left = Math.min(
      Math.max(8, rect.left),
      window.innerWidth - width - 8,
    );
    const bottom = Math.max(8, window.innerHeight - rect.top + 8);
    setCtxPosition({ left, bottom });
  }

  createEffect(() => {
    if (!ctxOpen()) return;
    updateCtxPosition();
    const onResize = () => updateCtxPosition();
    window.addEventListener("resize", onResize);
    window.visualViewport?.addEventListener("resize", onResize);
    onCleanup(() => {
      window.removeEventListener("resize", onResize);
      window.visualViewport?.removeEventListener("resize", onResize);
    });
  });

  onMount(() => {
    const onPointerDown = (event: PointerEvent) => {
      if (!ctxOpen()) return;
      const target = event.target as Node | null;
      if (
        target &&
        (ctxAnchor?.contains(target) || ctxPopup?.contains(target))
      ) {
        return;
      }
      closeCtx();
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || !ctxOpen()) return;
      if (ctxPopup?.contains(document.activeElement)) {
        ctxAnchor?.querySelector("button")?.focus({ preventScroll: true });
      }
      closeCtx();
    };
    document.addEventListener("pointerdown", onPointerDown);
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => {
      window.clearTimeout(ctxTimer);
      document.removeEventListener("pointerdown", onPointerDown);
      document.removeEventListener("keydown", onKeyDown);
    });
  });

  const snapshot = () => store.snapshot;
  const usage = () => snapshot()?.token_usage ?? null;
  const status = () => snapshot()?.session.status ?? "idle";
  const pendingLabel = () => {
    if (snapshot()?.pending_permissions.length) return t("interaction.permission");
    if (snapshot()?.pending_questions.length) return t("interaction.question");
  };

  const tokenSegments = () => {
    const u = usage();
    if (!u || u.context_window_tokens <= 0) {
      return { cachePct: 0, inputPct: 0, outputPct: 0, usedPct: 0, cacheHitPct: null as number | null };
    }
    const win = u.context_window_tokens;
    const cached = Math.min(u.cached_tokens, u.input_tokens);
    const uncachedInput = Math.max(0, u.input_tokens - cached);
    const output = u.output_tokens;
    const totalTracked = Math.max(win, cached + uncachedInput + output);
    const cachePct = (cached / totalTracked) * 100;
    const inputPct = (uncachedInput / totalTracked) * 100;
    const outputPct = (output / totalTracked) * 100;
    const usedPct = Math.min(100, Math.round((u.used_tokens / win) * 100));
    const cacheHitPct =
      u.input_tokens > 0 && cached > 0
        ? (cached / u.input_tokens) * 100
        : null;
    return { cachePct, inputPct, outputPct, usedPct, cacheHitPct };
  };

  createEffect(() => {
    const pct = tokenSegments().usedPct;
    void pct;
    if (!contextPctRef || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    contextPctRef.animate([{ opacity: 0.45 }, { opacity: 1 }], {
      duration: 150,
      easing: "ease-out",
    });
  });

  createEffect(() => {
    const used = usage()?.used_tokens;
    void used;
    if (!tokenTotalRef || matchMedia("(prefers-reduced-motion: reduce)").matches) return;
    tokenTotalRef.animate([{ opacity: 0.45 }, { opacity: 1 }], {
      duration: 150,
      easing: "ease-out",
    });
  });

  const compositionSegments = (u: TokenUsageView): CompositionSegment[] => {
    const entries = u.prompt_composition ?? [];
    if (entries.length === 0) return [];
    const estimatedTotal = entries.reduce(
      (total, entry) => total + entry.estimated_tokens,
      0,
    );
    const actualTotal = u.input_tokens > 0 ? u.input_tokens : u.used_tokens;
    const scaled = estimatedTotal > 0 && actualTotal > 0;
    const merged = new Map<string, CompositionSegment>();
    for (const entry of entries) {
      const key = compositionCategory(entry.category);
      const tokens = scaled
        ? Math.round((entry.estimated_tokens * actualTotal) / estimatedTotal)
        : entry.estimated_tokens;
      const existing = merged.get(key);
      if (existing) {
        existing.tokens += tokens;
      } else {
        merged.set(key, {
          key,
          label: compositionLabel(key),
          tokens,
          color: COMPOSITION_COLORS[key] ?? "var(--text-muted)",
        });
      }
    }
    return COMPOSITION_ORDER.flatMap((key) => {
      const segment = merged.get(key);
      return segment ? [segment] : [];
    });
  };

  function copySessionId() {
    const id = snapshot()?.session.id;
    if (!id) return;
    void copyText(id).then((copied) => {
      if (!copied) return;
      setCopiedId(true);
      window.setTimeout(() => setCopiedId(false), 1400);
    });
  }

  const shortSessionId = () => {
    const id = snapshot()?.session.id ?? "";
    return id.length > 10 ? id.slice(-8) : id;
  };

  const redactLabel = () => {
    const st = snapshot()?.settings.redact_status;
    if (!st) return t("status.redact");
    if (st.startsWith("downloading:")) {
      return t("status.redactDownloading", { pct: st.slice("downloading:".length) });
    }
    return t("status.redactLoading");
  };

  const todos = () => snapshot()?.todos ?? [];
  const doneTodos = () =>
    todos().filter((item) => item.status === "completed").length;

  return (
    <div class="status-footer shrink-0 px-4 sm:px-6">
      <div ref={lineRef} class="status-line mx-auto flex min-h-6 max-w-thread flex-nowrap items-center justify-between gap-x-1 whitespace-nowrap text-meta tabular-nums text-[var(--text-muted)] sm:gap-x-3">
      <div ref={leftRef} class="flex min-w-0 flex-1 items-center gap-1 sm:gap-2">
        <Show
          when={status() === "running" || status() === "compacting"}
          fallback={
            <Show when={pendingLabel()}>
              {(label) => (
                <span class="inline-flex text-[var(--text-secondary)]" title={label()} role="img" aria-label={label()}>
                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4" aria-hidden="true">
                    <path stroke-linecap="round" stroke-linejoin="round" d="M3 2h10v9H8l-4 3v-3H3zM8 4.5v2m0 2v.1" />
                  </svg>
                </span>
              )}
            </Show>
          }
        >
          <TuiScannerBar mode={status() === "compacting" ? "compacting" : "running"} />
        </Show>

        <Show when={snapshot()?.git_branch}>
          {(branch) => (
            <span
              data-status-priority="6"
              style={{ display: "none" }}
              class="inline-flex shrink-0 items-center gap-1 font-mono text-[var(--text-secondary)]"
              title={`git: ${branch()}`}
            >
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 shrink-0 text-[var(--text-muted)]">
                <circle cx="5" cy="3.8" r="1.5" />
                <circle cx="5" cy="12.2" r="1.5" />
                <circle cx="11.5" cy="6" r="1.5" />
                <path stroke-linecap="round" d="M5 5.3v5.4M5 10.5c0-2.4 6.5-1.3 6.5-3" />
              </svg>
              <span class="max-w-36 truncate">{branch()}</span>
            </span>
          )}
        </Show>

        <Show when={snapshot()?.context_branch}>
          {(ctx) => (
            <span data-status-priority="8" style={{ display: "none" }} class="inline-flex shrink-0 items-center gap-1 font-mono text-[var(--text-muted)]">
              <span class="opacity-45">·</span>
              <span class="max-w-24 truncate">{ctx()}</span>
            </span>
          )}
        </Show>

        <Show when={snapshot()?.settings.fast_mode}>
          {(fast) => (
            <button
              type="button"
              onClick={() => props.onOpenSettings?.("model")}
              data-status-priority="3"
              style={{ display: "none" }}
              aria-label={`${t("settings.fastMode")}: ${fast()}`}
              class="inline-flex shrink-0 items-center gap-1 px-1 font-medium text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            >
              <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
                <path stroke-linecap="round" stroke-linejoin="round" d="M9 1.5 3 9h4l-.5 5.5L13 7H9z" />
              </svg>
              <span>{fast()}</span>
            </button>
          )}
        </Show>

        <Show when={snapshot()?.settings.redact_enabled}>
          <button
            type="button"
            onClick={() => props.onOpenSettings?.("safety")}
            data-status-priority="4"
            style={{ display: "none" }}
            class="inline-flex shrink-0 items-center gap-1 px-1 text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
          >
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 shrink-0 text-[var(--text-muted)]">
              <path stroke-linecap="round" stroke-linejoin="round" d="M8 2 3 4v3.8c0 3.1 2.1 5.6 5 6.4 2.9-.8 5-3.3 5-6.4V4L8 2Z" />
            </svg>
            <span>{redactLabel()}</span>
          </button>
        </Show>

        <Show when={snapshot()?.settings.fake_client}>
          {(fake) => (
            <button
              type="button"
              onClick={() => props.onOpenSettings?.("safety")}
              title={t("status.fake", { client: fake() })}
              data-status-priority="5"
              style={{ display: "none" }}
              class="inline-flex shrink-0 items-center gap-1 px-1 text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 shrink-0 text-[var(--text-muted)]">
                <path
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  d="M2.2 6.2C3.8 5 6 5.2 8 6.4 10 5.2 12.2 5 13.8 6.2c.3 2.5-.7 4.4-2.8 4.6-1.3.1-2.2-.5-3-1.4-.8.9-1.7 1.5-3 1.4-2.1-.2-3.1-2.1-2.8-4.6Z"
                />
                <circle cx="5.4" cy="7.9" r="0.8" fill="currentColor" stroke="none" />
                <circle cx="10.6" cy="7.9" r="0.8" fill="currentColor" stroke="none" />
              </svg>
              <span>{fake()}</span>
            </button>
          )}
        </Show>

        <Show when={todos().length > 0}>
          <button
            type="button"
            onClick={() => props.onToggleTodos?.()}
            title={t("status.tasks", { done: doneTodos(), total: todos().length })}
            aria-label={t("todo.toggle")}
            class="hidden shrink-0 items-center gap-1 px-1 text-[var(--text-secondary)] hover:text-[var(--text-primary)] sm:inline-flex"
          >
            <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
              <path stroke-linecap="round" stroke-linejoin="round" d="m2 5 1.5 1.5L6 3.5M8 5h6M2 11l1.5 1.5L6 9.5M8 11h6" />
            </svg>
            {t("messages.todos")}
          </button>
        </Show>

        <Show when={shortSessionId()}>
          <button
            type="button"
            onClick={copySessionId}
            title={snapshot()?.session.id}
            data-status-priority="9"
            style={{ display: "none" }}
            class="inline-flex shrink-0 items-center px-1 font-mono hover:text-[var(--text-primary)]"
          >
            {copiedId() ? t("messages.copied") : `#${shortSessionId()}`}
          </button>
        </Show>
      </div>

      <div ref={rightRef} class="flex shrink-0 items-center gap-1 font-mono sm:gap-2">
        <Show
          when={status() !== "compacting"}
          fallback={
            <span class="font-sans font-medium text-[var(--text-secondary)]">
              {t("messages.compacting")}
            </span>
          }
        >
          <Show when={snapshot()?.output_token_rate != null}>
            <span data-status-priority="2" style={{ display: "none" }} class="shrink-0 text-[var(--text-secondary)]">
              {snapshot()?.output_token_rate} tok/s
            </span>
          </Show>
          <Show when={usage()}>
            {(u) => {
              const seg = tokenSegments;
              const composition = () => compositionSegments(u());
              const compositionTotal = () =>
                composition().reduce((total, segment) => total + segment.tokens, 0);
              return (
                <div class="relative" ref={ctxAnchor}>
                  <button
                    type="button"
                    onClick={(event) => {
                      if (ctxOpen() && !ctxClosing()) {
                        closeCtx();
                        return;
                      }
                      window.clearTimeout(ctxTimer);
                      setCtxClosing(false);
                      updateCtxPosition();
                      setCtxOpen(true);
                      if (event.detail === 0) queueMicrotask(() => ctxPopup?.focus({ preventScroll: true }));
                    }}
                    aria-expanded={ctxOpen() && !ctxClosing()}
                    aria-haspopup="dialog"
                    aria-label={t("status.contextShow")}
                    title={t("app.tokensTooltip", {
                      used: formatCompact(u().used_tokens),
                      window: formatCompact(u().context_window_tokens),
                      pct: seg().usedPct,
                    })}
                    class="flex items-center gap-2 px-1 hover:text-[var(--text-primary)]"
                  >
                    <span data-status-priority="1" style={{ display: "none" }} class="inline-flex items-center gap-2">
                      <span class="text-[var(--text-secondary)]" title={t("status.contextInput")}>
                        ↑{formatCompact(u().input_tokens)}
                      </span>
                      <span class="text-[var(--text-secondary)]" title={t("status.contextOutput")}>
                        ↓{formatCompact(u().output_tokens)}
                      </span>
                    </span>

                    <Show when={seg().cacheHitPct !== null}>
                      <span
                        data-status-priority="7"
                        style={{ display: "none" }}
                        class="inline-flex shrink-0 items-center gap-1 text-[var(--text-secondary)]"
                        title={t("status.contextCacheHit")}
                      >
                        <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="size-3.5">
                          <ellipse cx="8" cy="3.5" rx="5.5" ry="2" />
                          <path d="M2.5 3.5v9a5.5 2 0 0 0 11 0v-9M2.5 8a5.5 2 0 0 0 11 0" />
                        </svg>
                        {seg().cacheHitPct!.toFixed(1)}%
                      </span>
                    </Show>
                    <Show when={u().context_window_tokens > 0}>
                      <ContextUsageRing percent={seg().usedPct} />
                      <span
                        ref={contextPctRef}
                        class={
                          seg().usedPct >= 95
                            ? "font-medium text-[var(--danger)]"
                            : "font-medium text-[var(--text-secondary)]"
                        }
                      >
                        {seg().usedPct}%
                      </span>
                    </Show>
                  </button>

                  <Show when={ctxOpen()}>
                    <Portal>
                      <div
                        ref={ctxPopup}
                        role="dialog"
                        tabIndex={-1}
                        aria-label={t("status.contextUsage")}
                        inert={ctxClosing()}
                        class={`fixed z-50 w-[min(17rem,calc(100vw-1.5rem))] origin-bottom-left overflow-y-auto overscroll-contain rounded-xl border border-[var(--border-strong)] bg-[var(--bg-elevated)] p-3 text-left shadow-[var(--shadow-popover)] ${ctxClosing() ? "anim-popover-out" : "ctx-popover"}`}
                        style={{
                          left: `${ctxPosition().left}px`,
                          bottom: `${ctxPosition().bottom}px`,
                          "max-height": `${Math.max(0, window.innerHeight - ctxPosition().bottom - 8)}px`,
                        }}
                      >
                      <div class="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1">
                        <span class="font-sans text-ui font-semibold text-[var(--text-primary)]">
                          {t("status.contextUsage")}
                        </span>
                        <span
                          ref={tokenTotalRef}
                          class="font-mono text-meta text-[var(--text-secondary)]"
                        >
                          {formatCompact(u().used_tokens)}
                          {u().context_window_tokens > 0
                            ? ` / ${formatCompact(u().context_window_tokens)} · ${seg().usedPct}%`
                            : ""}
                        </span>
                      </div>

                      <Show when={u().context_window_tokens > 0}>
                        <Show
                          when={composition().length > 0}
                          fallback={
                            <ContextUsageBar
                              class="mt-2 flex h-1.5 w-full"
                              cachePct={seg().cachePct}
                              inputPct={seg().inputPct}
                              outputPct={seg().outputPct}
                            />
                          }
                        >
                          <ContextCompositionBar
                            class="mt-2 flex h-1.5 w-full"
                            segments={composition()}
                            total={u().context_window_tokens}
                          />
                        </Show>
                      </Show>

                      <div class="mt-3 space-y-2 border-t border-[var(--border-subtle)] pt-2 font-sans text-meta">
                        <Show when={seg().cacheHitPct !== null}>
                          <div class="flex justify-between gap-3 text-[var(--text-muted)]">
                            <span>{t("status.contextCacheHit")}</span>
                            <span class="font-mono tabular-nums">{seg().cacheHitPct!.toFixed(1)}%</span>
                          </div>
                        </Show>
                        <For each={composition()}>
                          {(segment, index) => (
                            <div
                              class="ctx-detail-row flex items-center justify-between gap-3"
                              style={{ "animation-delay": `${index() * 18}ms` }}
                            >
                              <span class="inline-flex items-center gap-2 text-[var(--text-muted)]">
                                <span
                                  class="h-1.5 w-1.5 shrink-0 rounded-full"
                                  style={{ background: segment.color }}
                                />
                                {segment.label}
                              </span>
                              <span class="font-mono tabular-nums text-[var(--text-secondary)]">
                                {formatCompact(segment.tokens)}
                              </span>
                            </div>
                          )}
                        </For>
                        <Show when={u().context_window_tokens > 0}>
                          <div
                            class="ctx-detail-row flex items-center justify-between gap-3"
                            style={{ "animation-delay": `${composition().length * 18}ms` }}
                          >
                            <span class="inline-flex items-center gap-2 text-[var(--text-muted)]">
                              <span class="h-1.5 w-1.5 shrink-0 rounded-full bg-[var(--border-strong)]" />
                              {t("status.contextRemaining")}
                            </span>
                            <span class="font-mono tabular-nums text-[var(--text-secondary)]">
                              {formatCompact(
                                Math.max(
                                  0,
                                  u().context_window_tokens - compositionTotal(),
                                ),
                              )}
                            </span>
                          </div>
                        </Show>
                      </div>
                      </div>
                    </Portal>
                  </Show>
                </div>
              );
            }}
          </Show>
        </Show>

        <span data-status-priority="10" style={{ display: "none" }} class="inline-flex items-center gap-2">
          <span class="opacity-35">·</span>
          <button
            type="button"
            onClick={() => props.onOpenHelp?.()}
            class="px-1 font-sans hover:text-[var(--text-primary)]"
          >
            {t("help.commands")}
          </button>
        </span>
      </div>
      </div>
    </div>
  );
}
