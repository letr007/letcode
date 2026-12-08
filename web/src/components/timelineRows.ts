import type { ActiveTurnStepView, HistoryMessageView, ShellView } from "../types";

type TimelineRow = HistoryMessageView | ActiveTurnStepView | ShellView;

export function timelineRows(
  messages: readonly HistoryMessageView[],
  steps: readonly ActiveTurnStepView[],
  shells: readonly ShellView[],
): TimelineRow[] {
  const history: (HistoryMessageView | ShellView)[] = [];
  const live: TimelineRow[] = [...steps];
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
  return [...history, ...live];
}
