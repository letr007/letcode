import type { ActiveTurnStepView, HistoryMessageView, TurnEndView, TurnTiming } from "../types";
import type { ProcessDisplayMode } from "../preferences";
import { SHORT_MS } from "./timing";

export function cleanReasoningLine(raw: string): string {
  let text = raw.trim();
  while (text.startsWith("#")) {
    text = text.slice(1).trimStart();
  }
  for (const marker of ["**", "__", "`"]) {
    text = text.split(marker).join("");
  }
  return text;
}

export function splitReasoning(text: string): { title: string; body: string } {
  const lines = text.split("\n");
  for (let index = 0; index < lines.length; index += 1) {
    const title = cleanReasoningLine(lines[index]);
    if (!title) continue;
    return {
      title: title.slice(0, 80),
      body: lines.slice(index + 1).join("\n").trim(),
    };
  }
  return { title: "", body: "" };
}

export function compactReasoningRows<T extends HistoryMessageView | ActiveTurnStepView>(
  items: readonly T[],
) {
  const rows: T[] = [];
  const titles = new Map<T, string>();
  let first: T | undefined;

  for (const item of items) {
    const isMessage = "role" in item;
    const canShowReasoning = !isMessage || (item.role === "assistant" && !item.subagent_result);
    const hasContent =
      !canShowReasoning ||
      (isMessage && item.turn_end && !item.reasoning) ||
      !!item.tools?.length ||
      (isMessage ? (item.text ?? "").trim().length > 0 : item.assistant_text.length > 0);

    if (canShowReasoning && item.reasoning?.trim()) {
      first ??= item;
      const { title } = splitReasoning(item.reasoning);
      if (title || !titles.has(first)) titles.set(first, title);
    }
    if (hasContent || first === item) rows.push(item);
    if (hasContent) first = undefined;
  }

  return { rows, titles };
}

export interface TurnSummary {
  key: string;
  outcome: TurnEndView["outcome"];
  expanded: boolean;
  timing?: TurnTiming;
  process: HistoryMessageView[];
  quiet: boolean;
}

function answerProcess(message: HistoryMessageView): HistoryMessageView | undefined {
  if (message.turn_row?.kind !== "answer") return;
  const final = message.turn_row.text ?? message.text;
  const text = message.text.endsWith(final) ? message.text.slice(0, message.text.length - final.length) : message.text;
  if (!text.trim() && !message.reasoning?.trim() && !message.tools.length) return;
  return { ...message, text, stream_key: null };
}

function turnAnchors(rows: readonly HistoryMessageView[]) {
  const anchors = new Map<string, HistoryMessageView>();
  for (const row of rows) {
    const end = row.turn_end;
    if (end && anchors.get(end.id)?.turn_row?.kind !== "answer") anchors.set(end.id, row);
  }
  return anchors;
}

function canFold(anchor: HistoryMessageView) {
  return anchor.turn_row?.kind === "answer" ||
    (anchor.turn_end?.outcome !== "completed" && (anchor.role === "assistant" || anchor.role === "summary"));
}

function turnSummaries(
  messages: readonly HistoryMessageView[],
  rows: readonly HistoryMessageView[],
  mode: ProcessDisplayMode,
) {
  const anchors = turnAnchors(rows);
  const summaries = new Map<HistoryMessageView, TurnSummary>();
  for (const message of messages) {
    const end = message.turn_end;
    if (!end) continue;
    const anchor = anchors.get(end.id);
    if (!anchor) continue;
    let summary = summaries.get(anchor);
    if (!summary) {
      const timing = message.turn_timing;
      const quiet = end.outcome === "completed" && timing?.finished_at_ms != null &&
        timing.finished_at_ms - timing.started_at_ms < SHORT_MS && !timing.waiting_ms;
      const expanded = end.recovered || end.outcome === "failed" || end.outcome === "aborted";
      summary = { key: end.id, outcome: end.outcome, expanded, timing, process: [], quiet };
      summaries.set(anchor, summary);
    }
    const process = message.turn_row?.kind === "answer" ? answerProcess(message) : message;
    if (process && (canFold(anchor) || message.tools?.length || message.reasoning?.trim())) summary.quiet = false;
    if (mode === "result" && canFold(anchor) && process) summary.process.push(process);
  }
  for (const { process } of summaries.values()) {
    if (process.some((row) => row.subagent_result && row.event_seq !== undefined)) {
      process.sort((a, b) => (a.event_seq ?? -1) - (b.event_seq ?? -1));
    }
  }
  return summaries;
}

export function filterHistoryRows(
  messages: readonly HistoryMessageView[],
  mode: ProcessDisplayMode,
) {
  const filtered = visibleHistoryRows(messages, mode);
  return { ...filtered, summaries: turnSummaries(messages, filtered.rows, mode) };
}

function visibleHistoryRows(
  messages: readonly HistoryMessageView[],
  mode: ProcessDisplayMode,
): { rows: HistoryMessageView[]; titles?: Map<HistoryMessageView, string> } {
  if (mode === "result") {
    const anchors = turnAnchors(messages);
    const rows: HistoryMessageView[] = [];
    for (const message of messages) {
      const anchor = message.turn_end && anchors.get(message.turn_end.id);
      if (anchor && canFold(anchor)) {
        if (anchor !== message) continue;
        if (anchor.turn_row?.kind !== "answer") {
          // An interrupted turn without a reply still needs a place for its disclosure.
          rows.push({ ...message, role: "assistant", text: "", stream_key: null, reasoning: null, tools: [] });
          continue;
        }
      }
      if (message.turn_row?.kind === "process") continue;
      if (message.turn_row?.kind === "answer" && (message.reasoning || message.tools.length || message.turn_row.text != null)) {
        rows.push({
          ...message,
          text: message.turn_row.text ?? message.text,
          stream_key: message.turn_row.text == null ? message.stream_key : null,
          reasoning: null,
          tools: [],
        });
      } else {
        rows.push(message);
      }
    }
    return compactReasoningRows(rows);
  }
  return mode === "compact" ? compactReasoningRows(messages) : { rows: [...messages] };
}

export function filterActiveSteps(
  steps: readonly ActiveTurnStepView[],
  mode: ProcessDisplayMode,
): { rows: ActiveTurnStepView[]; titles?: Map<ActiveTurnStepView, string> } {
  return mode === "result" || mode === "compact" ? compactReasoningRows(steps) : { rows: [...steps] };
}
