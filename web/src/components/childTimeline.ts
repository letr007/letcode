import type { ActiveTurnStepView, ActiveTurnView, HistoryMessageView, HistoryToolView } from "../types";

export interface ChildTimeline {
  messages: HistoryMessageView[];
  steps: (ActiveTurnStepView & { id: number })[];
}

export function childTimeline(
  messages: HistoryMessageView[],
  active: ActiveTurnView | null,
): ChildTimeline {
  const seenTools = new Set<string>();
  function uniqueTools<T extends HistoryToolView>(tools: T[]) {
    return tools.flatMap((tool) => {
      if (seenTools.has(tool.call_id)) return [];
      seenTools.add(tool.call_id);
      return [{ ...tool, id: tool.call_id }];
    });
  }

  return {
    messages: messages
      .map((message) => ({ ...message, tools: uniqueTools(message.tools ?? []) }))
      .filter((message) =>
        message.role === "user" || !!message.text || !!message.reasoning ||
        !!message.subagent_result || message.tools.length > 0,
      ),
    steps: (active?.steps ?? [])
      .map((step, id) => ({ ...step, id, tools: uniqueTools(step.tools) }))
      .filter((step) => !!(step.reasoning || step.assistant_text) || step.tools.length > 0),
  };
}
