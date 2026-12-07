import type { ActiveTurnStepView, HistoryMessageView } from "../types";

function cleanReasoningLine(raw: string): string {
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

export function compactReasoningRows<T extends HistoryMessageView | ActiveTurnStepView>(items: readonly T[]) {
  const rows: T[] = [];
  const titles = new Map<T, string>();
  let first: T | undefined;

  for (const item of items) {
    const isMessage = "role" in item;
    const canShowReasoning = !isMessage || (item.role === "assistant" && !item.subagent_result);
    const hasContent = !canShowReasoning || !!item.tools?.length ||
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
