import type { ChatGptAccount } from "../api";
import type { ConfigSnapshotResponse, ModelCapabilitySetting } from "../types";

export function providerDisplayName(key: string): string {
  return key.replace(/^chatgpt(?=$|-(?:[2-9]|[1-9]\d+)$)/, "ChatGPT");
}

export function chatGptStatus(id: string | undefined, accounts: ChatGptAccount[] | null | undefined) {
  if (!id) return;
  if (accounts === undefined) return { key: "messages.loading" } as const;
  if (accounts === null) return { key: "chatgpt.status_unknown" } as const;
  const account = accounts.find((a) => a.id === id);
  if (!account?.signed_in) return { key: "chatgpt.signed_out" } as const;
  return { key: "chatgpt.signed_in", label: account.label } as const;
}

export type TriState = "auto" | "true" | "false";

export interface ReasoningDraft {
  supportsReasoning: TriState;
  reasoningEffort: string;
  reasoningEfforts: string;
}

export interface ReasoningOriginal {
  supports_reasoning?: ModelCapabilitySetting;
  reasoning_effort?: string | null;
  reasoning_efforts?: string[] | null;
}

export interface ReasoningFields {
  reasoning_effort: string | null;
  reasoning_efforts: string[] | null;
}

export interface ReasoningPatch extends Partial<ReasoningFields> {
  changed: boolean;
}

export function autoChoice(
  value: boolean | "auto" | null | undefined,
): TriState {
  return value == null || value === "auto" ? "auto" : value ? "true" : "false";
}

export function parseEfforts(raw: string): string[] {
  return raw
    .split(",")
    .map((item) => item.trim())
    .filter((item) => item !== "");
}

export function sameList(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((item, index) => item === b[index]);
}

export function createReasoningFields(draft: ReasoningDraft): ReasoningFields {
  if (draft.supportsReasoning === "false") {
    return { reasoning_effort: "omit", reasoning_efforts: [] };
  }
  const efforts = parseEfforts(draft.reasoningEfforts);
  return {
    reasoning_effort: draft.reasoningEffort.trim() || null,
    reasoning_efforts: efforts.length ? efforts : null,
  };
}

export function editReasoningFields(
  original: ReasoningOriginal,
  draft: ReasoningDraft,
): ReasoningPatch {
  const nowDisabled = draft.supportsReasoning === "false";
  const wasDisabled = autoChoice(original.supports_reasoning) === "false";

  if (nowDisabled) {
    if (wasDisabled) return { changed: false };
    return {
      changed: true,
      reasoning_effort: "omit",
      reasoning_efforts: [],
    };
  }

  const effort = draft.reasoningEffort.trim();
  const efforts = parseEfforts(draft.reasoningEfforts);
  const originalEffort = original.reasoning_effort ?? "";
  const originalEfforts = original.reasoning_efforts ?? [];
  const patch: ReasoningPatch = { changed: false };

  if (effort !== originalEffort) {
    patch.reasoning_effort = effort || null;
    patch.changed = true;
  }
  if (!sameList(efforts, originalEfforts) || (wasDisabled && original.reasoning_efforts?.length === 0)) {
    patch.reasoning_efforts = efforts.length ? efforts : null;
    patch.changed = true;
  }
  return patch;
}

export function hasConfiguredModel(
  config: ConfigSnapshotResponse | null | undefined,
  providerName: string,
  modelId: string,
): boolean {
  const provider = config?.providers.find((item) => item.name === providerName);
  return provider?.models.some((item) => item.id === modelId) ?? false;
}
