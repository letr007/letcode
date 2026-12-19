import type { ActiveTurnStepView, HistoryMessageView } from "../types";
import type { ProcessDisplayMode } from "../preferences";
import { agentActivityKind } from "./agentActivity";

export type LiveActivityItem =
  | { kind: "idle" }
  | { kind: "thought"; title: string }
  | {
      kind: "tool";
      callId: string;
      name: string;
      summary: string;
      arguments?: string | null;
      status: string;
    };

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
    return {
      rows: messages.filter((message) => {
        if (message.role === "user" && agentActivityKind(message) === "message") {
          return false;
        }
        return (
          message.role !== "assistant" ||
          Boolean(message.subagent_result) ||
          (message.text ?? "").trim().length > 0
        );
      }),
    };
  }
  if (mode === "compact") {
    return compactReasoningRows(messages);
  }
  return { rows: [...messages] };
}

export function filterActiveSteps(
  steps: readonly ActiveTurnStepView[],
  mode: ProcessDisplayMode,
): { rows: ActiveTurnStepView[]; titles?: Map<ActiveTurnStepView, string> } {
  if (mode === "result") {
    return {
      rows: steps.filter((step) => step.assistant_text.trim().length > 0),
    };
  }
  if (mode === "compact") {
    return compactReasoningRows(steps);
  }
  return { rows: [...steps] };
}

export function latestLiveActivity(
  steps: readonly ActiveTurnStepView[],
): LiveActivityItem | null {
  if (steps.length === 0) {
    return { kind: "idle" };
  }
  const last = steps[steps.length - 1];
  const streamingFinalAnswer =
    last.assistant_text.trim().length > 0 &&
    last.tools.length === 0 &&
    (last.reasoning_done || !last.reasoning.trim());
  if (streamingFinalAnswer) {
    return null;
  }

  let latest: LiveActivityItem = { kind: "idle" };
  for (const step of steps) {
    if (step.reasoning.trim()) {
      latest = {
        kind: "thought",
        title: splitReasoning(step.reasoning).title,
      };
    }
    if (step.tools.length > 0) {
      let chosen = step.tools[step.tools.length - 1];
      for (let i = step.tools.length - 1; i >= 0; i -= 1) {
        const candidate = step.tools[i];
        if (candidate.status === "running" || candidate.status === "pending") {
          chosen = candidate;
          break;
        }
      }
      latest = {
        kind: "tool",
        callId: chosen.call_id,
        name: chosen.name,
        summary: chosen.summary,
        arguments: chosen.arguments,
        status: chosen.status,
      };
    }
  }

  return latest;
}
