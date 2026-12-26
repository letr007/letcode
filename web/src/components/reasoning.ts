import type { ActiveTurnStepView, HistoryMessageView } from "../types";
import type { ProcessDisplayMode } from "../preferences";
import { agentActivityKind } from "./agentActivity";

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

export function filterHistoryRows(
  messages: readonly HistoryMessageView[],
  mode: ProcessDisplayMode,
): { rows: HistoryMessageView[]; titles?: Map<HistoryMessageView, string> } {
  if (mode === "result") {
    const rows: HistoryMessageView[] = [];
    for (const message of messages) {
      if (agentActivityKind(message) === "message" || message.turn_row?.kind === "process") continue;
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
