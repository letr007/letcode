import type { HistoryMessageView } from "../types";

export interface ReviewRequest {
  tool: string;
  class?: string;
  summary: string;
  goal?: string;
  executorContext?: string;
  canAllowAlways: boolean;
  preview?: string;
  arguments?: string;
}

export type ReviewDecisionKind = "allow_once" | "allow_always" | "ask_user" | "deny";

export interface ReviewDecision {
  decision: ReviewDecisionKind;
  risk?: string;
  rationale?: string;
}

export type ReviewerTimelineEntry =
  | {
      kind: "review";
      index: number;
      request: ReviewRequest;
      decision: ReviewDecision | null;
      reasoning?: string;
      compactTitle?: string;
      message: HistoryMessageView;
    }
  | {
      kind: "message";
      message: HistoryMessageView;
      compactTitle?: string;
    };

const REVIEW_DECISION_MAP: Record<string, ReviewDecisionKind> = {
  execute: "allow_once",
  run: "allow_once",
  allow_once: "allow_once",
  allow: "allow_once",
  once: "allow_once",
  allow_always: "allow_always",
  always: "allow_always",
  ask_user: "ask_user",
  ask: "ask_user",
  refuse: "deny",
  deny: "deny",
  reject: "deny",
};

function parseJsonObject(text: string): unknown {
  const start = text.indexOf("{");
  const end = text.lastIndexOf("}");
  if (start < 0 || end <= start) return null;
  try {
    return JSON.parse(text.slice(start, end + 1));
  } catch {
    return null;
  }
}

function sectionBetween(text: string, startMarker: string, endMarkers: string[]): string | undefined {
  const startIndex = text.indexOf(startMarker);
  if (startIndex < 0) return undefined;
  const from = startIndex + startMarker.length;
  let endIndex = text.length;
  for (const marker of endMarkers) {
    const found = text.indexOf(marker, from);
    if (found >= 0 && found < endIndex) {
      endIndex = found;
    }
  }
  const value = text.slice(from, endIndex).trim();
  return value || undefined;
}

function lineField(text: string, prefix: string): string | undefined {
  for (const line of text.split("\n")) {
    if (line.startsWith(prefix)) {
      const value = line.slice(prefix.length).trim();
      return value || undefined;
    }
  }
  return undefined;
}

export function parseReviewRequest(text: string): ReviewRequest | null {
  const trimmed = text.trimStart();
  if (!trimmed.startsWith("Approve or deny this tool permission request.")) {
    return null;
  }
  const tool = lineField(text, "Tool: ");
  if (!tool) return null;

  const goal = sectionBetween(text, "User goal:\n", [
    "\n\nRequester's most recent visible message:\n",
    "\n\nTool: ",
    "\nTool: ",
  ]);
  const executorContext = sectionBetween(text, "Requester's most recent visible message:\n", [
    "\n\nTool: ",
    "\nTool: ",
  ]);
  const preview = sectionBetween(text, "\nPreview: ", ["\ncan_allow_always: "]);
  const args = sectionBetween(text, "\nArguments:\n", [
    "\n\nReply with ONLY JSON:",
    "\nReply with ONLY JSON:",
  ]);

  return {
    tool,
    class: lineField(text, "Class: "),
    summary: lineField(text, "Summary: ") ?? tool,
    goal: goal && goal !== "(not provided)" ? goal : undefined,
    executorContext,
    canAllowAlways: lineField(text, "can_allow_always: ")?.toLowerCase() === "true",
    preview: preview && preview !== "(none)" ? preview : undefined,
    arguments: args,
  };
}

export function parseReviewDecision(text: string): ReviewDecision | null {
  const value = parseJsonObject(text);
  if (!value || typeof value !== "object") return null;
  const raw = value as { decision?: unknown; risk?: unknown; rationale?: unknown };
  if (typeof raw.decision !== "string") return null;
  const normalized = REVIEW_DECISION_MAP[raw.decision.trim().toLowerCase()];
  if (!normalized) return null;
  const risk =
    typeof raw.risk === "string" && raw.risk.trim() ? raw.risk.trim().toLowerCase() : undefined;
  const rationale =
    typeof raw.rationale === "string" && raw.rationale.trim() ? raw.rationale.trim() : undefined;
  return {
    decision: normalized,
    risk,
    rationale,
  };
}

export function groupReviewerTimeline(
  messages: HistoryMessageView[],
  compactTitles?: Map<HistoryMessageView, string>,
): ReviewerTimelineEntry[] {
  const entries: ReviewerTimelineEntry[] = [];
  let reviewIndex = 0;

  for (let i = 0; i < messages.length; i += 1) {
    const message = messages[i];
    if (message.role === "user") {
      const request = parseReviewRequest(message.text);
      if (request) {
        reviewIndex += 1;
        const next = messages[i + 1];
        const nextDecision =
          next && next.role !== "user" && next.tools.length === 0
            ? parseReviewDecision(next.text)
            : null;
        if (next && nextDecision) {
          entries.push({
            kind: "review",
            index: reviewIndex,
            request,
            decision: nextDecision,
            reasoning: next.reasoning ?? undefined,
            compactTitle: compactTitles?.get(next),
            message,
          });
          i += 1;
        } else {
          entries.push({
            kind: "review",
            index: reviewIndex,
            request,
            decision: null,
            message,
          });
        }
        continue;
      }
    }

    entries.push({
      kind: "message",
      message,
      compactTitle: compactTitles?.get(message),
    });
  }

  return entries;
}
