import type { HistoryMessageView } from "../types";

export interface AgentMessageActivity {
  kind: "swarm" | "peer";
  from: string;
  instance_id?: string;
  to: string;
  body: string;
}

const SWARM_PREFIX = "[Swarm message from session_id=";
const PEER_PREFIX = "[Peer message from ";
const PEER_SUFFIX = ". The source is routing metadata.]\n";

export function parseAgentMessage(text: string): AgentMessageActivity | null {
  if (text.startsWith(SWARM_PREFIX)) {
    const headerEnd = text.indexOf("]\n\n");
    if (headerEnd < 0) return null;
    const header = text.slice(SWARM_PREFIX.length, headerEnd);
    const match = header.match(/^([^\]\n]+) to session_id=([^\]\n]+)$/);
    if (!match) return null;
    return {
      kind: "swarm",
      from: match[1],
      to: match[2],
      body: text.slice(headerEnd + 3),
    };
  }

  if (text.startsWith(PEER_PREFIX)) {
    const suffixAt = text.indexOf(PEER_SUFFIX);
    if (suffixAt < 0) return null;
    let address: unknown;
    try {
      address = JSON.parse(text.slice(PEER_PREFIX.length, suffixAt));
    } catch {
      return null;
    }
    if (!address || typeof address !== "object") return null;
    const record = address as Record<string, unknown>;
    const sessionId = typeof record.session_id === "string" ? record.session_id.trim() : "";
    const instanceId =
      typeof record.instance_id === "string" ? record.instance_id.trim() : "";
    const from = sessionId || instanceId;
    if (!from) return null;
    return {
      kind: "peer",
      from,
      instance_id: instanceId || undefined,
      to: "",
      body: text.slice(suffixAt + PEER_SUFFIX.length),
    };
  }

  return null;
}

export function agentActivityKind(
  message: HistoryMessageView,
): "message" | "result" | null {
  if (message.subagent_result) return "result";
  if (message.role !== "user") return null;
  return parseAgentMessage(message.text ?? "") ? "message" : null;
}
