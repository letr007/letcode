import type {
  ConnectionStatus,
  ServerEventEnvelope,
  SessionStatusChange,
} from "../types";
import { scopedPath } from "../workspace/scope";

const SSE_ENVELOPE_EVENTS = [
  "turn_started",
  "user_message",
  "reasoning_delta",
  "reasoning_done",
  "assistant_delta",
  "assistant_persisted",
  "assistant_done",
  "tool_pending",
  "tool_started",
  "tool_output_delta",
  "tool_finished",
  "tool_cancelled",
  "user_shell_started",
  "user_shell_output",
  "user_shell_finished",
  "user_shell_rejected",
  "queued_prompt_accepted",
  "prompt_cancelled",
  "permission_requested",
  "permission_resolved",
  "question_requested",
  "question_resolved",
  "todo_snapshot",
  "tasks_snapshot",
  "token_usage",
  "retry_lifecycle",
  "compaction_state",
  "settings_changed",
  "session_switched",
  "session_title_updated",
  "child_session_activity",
  "child_session_summary",
  "notice",
  "error",
  "interrupted",
  "turn_finished",
] as const;

export type SessionStreamEvent =
  | { type: "connection"; status: ConnectionStatus }
  | { type: "envelope"; envelope: ServerEventEnvelope }
  | { type: "session_status"; change: SessionStatusChange }
  | { type: "caught_up" }
  | { type: "resync_required" }
  | { type: "reconnect" };

export class SessionStream {
  private source: EventSource | null = null;
  private timer: number | null = null;
  private attempt = 0;
  private seqValue = 0;
  private sessionId = "";
  private listener: ((event: SessionStreamEvent) => void) | null = null;

  hasConnection(): boolean {
    return this.source !== null;
  }

  cursorFor(sessionId: string): number | undefined {
    return this.sessionId === sessionId ? this.seqValue : undefined;
  }

  connect(
    sessionId: string,
    afterSeq: number,
    listener: (event: SessionStreamEvent) => void,
  ): void {
    this.reset(sessionId, afterSeq);
    this.listener = listener;
    this.emit({
      type: "connection",
      status: this.attempt > 0 ? "reconnecting" : "connecting",
    });

    const params = new URLSearchParams();
    params.set("after_seq", String(this.seqValue));
    if (sessionId) {
      params.set("session_id", sessionId);
    }
    const es = new EventSource(scopedPath(`/v1/events?${params.toString()}`), {
      withCredentials: true,
    });
    this.source = es;

    es.onopen = () => {
      if (this.source !== es) {
        return;
      }
      this.resetBackoff();
      this.emit({ type: "connection", status: "connected" });
    };

    es.addEventListener("connected", (ev) => {
      if (this.source !== es) {
        return;
      }
      try {
        const data = JSON.parse((ev as MessageEvent<string>).data) as {
          latest_seq?: number;
        };
        if (typeof data.latest_seq === "number") {
          this.advance(data.latest_seq);
        }
      } catch {}
      this.resetBackoff();
      this.emit({ type: "connection", status: "connected" });
      this.emit({ type: "caught_up" });
    });

    es.addEventListener("resync_required", () => {
      if (this.source !== es) {
        return;
      }
      this.emit({ type: "resync_required" });
    });

    es.addEventListener("session_status_changed", (ev) => {
      if (this.source !== es) {
        return;
      }
      let change: SessionStatusChange;
      try {
        change = JSON.parse(
          (ev as MessageEvent<string>).data,
        ) as SessionStatusChange;
      } catch {
        return;
      }
      this.emit({ type: "session_status", change });
    });

    for (const eventName of SSE_ENVELOPE_EVENTS) {
      es.addEventListener(eventName, (ev) => {
        if (this.source !== es) {
          return;
        }
        let envelope: ServerEventEnvelope;
        try {
          envelope = JSON.parse(
            (ev as MessageEvent<string>).data,
          ) as ServerEventEnvelope;
        } catch {
          return;
        }
        if (
          this.sessionId &&
          envelope.session_id &&
          envelope.session_id !== this.sessionId &&
          envelope.type !== "session_switched"
        ) {
          return;
        }
        this.resetBackoff();
        if (envelope.seq <= this.seqValue) {
          return;
        }
        this.advance(envelope.seq);
        this.emit({ type: "envelope", envelope });
      });
    }

    es.onerror = (event) => {
      if (event instanceof MessageEvent || this.source !== es) {
        return;
      }
      es.close();
      this.source = null;
      this.emit({ type: "connection", status: "reconnecting" });
      const delayMs = Math.min(15_000, 1000 * 2 ** Math.min(this.attempt, 4));
      this.attempt += 1;
      this.clearTimer();
      const handle = window.setTimeout(() => {
        if (this.timer !== handle) {
          return;
        }
        this.timer = null;
        this.emit({ type: "reconnect" });
      }, delayMs);
      this.timer = handle;
    };
  }

  reset(sessionId: string, afterSeq: number): void {
    this.stop();
    this.sessionId = sessionId;
    this.seqValue = afterSeq;
  }

  stop(): void {
    this.clearTimer();
    if (this.source) {
      this.source.close();
      this.source = null;
    }
    this.listener = null;
  }

  advance(seq: number): void {
    if (seq > this.seqValue) {
      this.seqValue = seq;
    }
  }

  resetBackoff(): void {
    this.attempt = 0;
  }

  private emit(event: SessionStreamEvent): void {
    this.listener?.(event);
  }

  private clearTimer(): void {
    if (this.timer !== null) {
      window.clearTimeout(this.timer);
      this.timer = null;
    }
  }
}
