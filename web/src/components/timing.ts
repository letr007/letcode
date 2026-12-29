import { createEffect, createSignal, onCleanup } from "solid-js";
import type { HistoryToolView, ServerSnapshot, TurnTiming } from "../types";

export const SHORT_MS = 3000;

export type TimeRange = Pick<TurnTiming, "started_at_ms" | "finished_at_ms">;

const [now, setNow] = createSignal(Date.now());
let readers = 0;
let timer: number;

export function useTimingEnd(range: () => TimeRange) {
  createEffect(() => {
    if (range().finished_at_ms != null) return;
    if (++readers === 1) {
      setNow(Date.now());
      timer = window.setInterval(() => setNow(Date.now()), 1000);
    }
    onCleanup(() => {
      if (--readers === 0) window.clearInterval(timer);
    });
  });
  return () => range().finished_at_ms ?? now();
}

export function formatDuration(ms: number, running = false): string {
  if (!running && ms < 1000) return "<1s";
  const seconds = Math.floor(Math.max(0, ms) / 1000);
  if (seconds < 60) return `${seconds}s`;
  const pad = (value: number) => String(value).padStart(2, "0");
  const minutes = Math.floor(seconds / 60);
  const prefix = minutes < 60 ? `${minutes}m` : `${Math.floor(minutes / 60)}h ${pad(minutes % 60)}m`;
  return `${prefix} ${pad(seconds % 60)}s`;
}

export function turnDurations(timing: TurnTiming, end: number) {
  const total = Math.max(0, end - timing.started_at_ms);
  const waiting = timing.finished_at_ms == null && timing.waiting_since_ms != null
    ? Math.min(total, Math.max(0, end - timing.waiting_since_ms))
    : undefined;
  return { total, waiting, cumulative: Math.min(total, timing.waiting_ms + (waiting ?? 0)) };
}

export function waitingKind(
  snapshot: Pick<ServerSnapshot, "pending_permissions" | "pending_questions"> | null,
  childId?: string,
) {
  const matches = (item: { child_session_id?: string | null }) => (item.child_session_id ?? undefined) === childId;
  if (snapshot?.pending_permissions.some(matches)) return "approval";
  if (snapshot?.pending_questions.some(matches)) return "answer";
  return "waiting";
}

export function toolRange(tools: readonly HistoryToolView[]): TimeRange | undefined {
  let start = Infinity;
  let finish = 0;
  let running = false;
  for (const tool of tools) {
    if (tool.started_at_ms == null) return;
    start = Math.min(start, tool.started_at_ms);
    if (tool.finished_at_ms != null) finish = Math.max(finish, tool.finished_at_ms);
    else if (tool.status === "running") running = true;
    else return;
  }
  if (tools.length) return { started_at_ms: start, finished_at_ms: running ? undefined : finish };
}
