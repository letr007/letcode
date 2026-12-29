import type { ActiveTurnStepView, ActiveTurnView, ChildOutput, HistoryMessageView, HistoryToolView } from "../types";

export interface ChildTimeline {
  timing?: ActiveTurnView["timing"];
  messages: HistoryMessageView[];
  steps: (ActiveTurnStepView & { id: number })[];
}

export function childTimeline(
  messages: HistoryMessageView[],
  active: ActiveTurnView | null,
): ChildTimeline {
  const live = new Map(active?.steps.flatMap((step) => step.tools.map((tool) => [tool.call_id, tool] as const)));
  const seenTools = new Set<string>();
  function uniqueTools<T extends HistoryToolView>(tools: T[]) {
    return tools.flatMap((tool) => {
      if (seenTools.has(tool.call_id)) return [];
      seenTools.add(tool.call_id);
      const activeTool = tool.status === "pending" || tool.status === "running" ? live.get(tool.call_id) : undefined;
      return [{ ...tool, ...activeTool, id: tool.call_id }];
    });
  }

  return {
    timing: active?.timing,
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


export function appendChildDelta(
  active: ActiveTurnView,
  delta: Exclude<ChildOutput, { kind: "snapshot" | "closed" }>,
): void {
  if (delta.kind === "tool_output_delta") {
    for (let index = active.steps.length - 1; index >= 0; index--) {
      const tool = active.steps[index].tools.find((item) => item.call_id === delta.call_id);
      if (tool) {
        tool.output += delta.chunk;
        return;
      }
    }
    return;
  }
  const last = active.steps.at(-1);
  const reuse = last && last.tools.length === 0 && (delta.kind === "assistant_delta"
    ? !last.message_id || last.message_id === delta.message_id
    : !last.reasoning_done && !last.assistant_text &&
      (!delta.item_id || !last.reasoning_item_id || last.reasoning_item_id === delta.item_id));
  const step: ActiveTurnStepView = reuse ? last : {
    reasoning: "", reasoning_done: false, assistant_text: "", tools: [],
  };
  if (!reuse) active.steps.push(step);
  if (delta.kind === "assistant_delta") {
    if (delta.message_id) step.message_id = delta.message_id;
    if (step.reasoning) step.reasoning_done = true;
    step.assistant_text += delta.delta;
  } else {
    if (delta.item_id) step.reasoning_item_id = delta.item_id;
    step.reasoning += delta.delta;
  }
}
