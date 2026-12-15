import type { ActiveTurnStepView, HistoryMessageView, ShellView } from "../types";

type TimelineRow = HistoryMessageView | ActiveTurnStepView | ShellView;

export function recordedReplies(
  messages: readonly HistoryMessageView[],
  steps: readonly ActiveTurnStepView[],
): Map<ActiveTurnStepView, HistoryMessageView> {
  const activeById = new Map<string, ActiveTurnStepView>();
  const pendingCalls = new Map<string, ActiveTurnStepView>();
  for (const step of steps) {
    if (step.message_id) activeById.set(step.message_id, step);
    // History can see a tool batch before the stream delivers its journal ID.
    if (!step.message_id?.startsWith("seq-")) {
      for (const tool of step.tools ?? []) pendingCalls.set(tool.call_id, step);
    }
  }
  const recorded = new Map<ActiveTurnStepView, HistoryMessageView>();
  if (!activeById.size && !pendingCalls.size) return recorded;
  for (const message of messages) {
    if (message.role !== "assistant") continue;
    const step = activeById.get(message.id);
    if (step) {
      recorded.set(step, message);
    } else if (pendingCalls.size) {
      for (const tool of message.tools) {
        const pending = pendingCalls.get(tool.call_id);
        if (pending) recorded.set(pending, message);
      }
    }
  }
  return recorded;
}

export function timelineRows(
  messages: readonly HistoryMessageView[],
  steps: readonly ActiveTurnStepView[],
  shells: readonly ShellView[],
): TimelineRow[] {
  const recorded = recordedReplies(messages, steps);
  const overlays = new Map<HistoryMessageView, ActiveTurnStepView>();
  const history: (HistoryMessageView | ShellView)[] = [];
  const live: TimelineRow[] = [];
  for (const step of steps) {
    const message = recorded.get(step);
    if (message) overlays.set(message, step);
    else live.push(step);
  }
  let lastSequence = 0;
  for (const message of messages) {
    if (message.event_seq !== undefined) {
      live.push(message);
    } else {
      history.push(message);
      lastSequence = Math.max(lastSequence, message.sequence ?? 0);
    }
  }
  // Journal order applies to restored rows; the event stream orders cards first seen live.
  for (const shell of shells) {
    if (shell.event_seq === undefined || (shell.sequence !== undefined && shell.sequence <= lastSequence)) {
      history.push(shell);
    } else {
      live.push(shell);
    }
  }
  history.sort((a, b) => (a.sequence ?? Infinity) - (b.sequence ?? Infinity));
  live.sort((a, b) => (a.event_seq ?? Infinity) - (b.event_seq ?? Infinity));
  const rows = [...history, ...live];
  // Keep the journal position, but render the step that still receives tool updates.
  return overlays.size ? rows.map((row) => ("role" in row ? overlays.get(row) ?? row : row)) : rows;
}
