import type {
  ChildFrame,
  ChildOutput,
  ConnectionStatus,
  ServerEventEnvelope,
  SessionListResponse,
  SessionStatusChange,
  SessionTarget,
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
  "queue_changed",
  "queued_prompt_accepted",
  "prompt_cancelled",
  "permission_requested",
  "permission_resolved",
  "question_requested",
  "question_resolved",
  "todo_snapshot",
  "tasks_snapshot",
  "token_usage",
  "output_token_rate",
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
  | { type: "session_list"; list: SessionListResponse }
  | { type: "session_status"; change: SessionStatusChange }
  | { type: "caught_up" }
  | { type: "resync_required" }
  | { type: "reconnect" };

interface ChildSelection {
  target: SessionTarget;
  id: string;
  receive: (output: ChildOutput) => void;
}

export class SessionStream {
  private child: ChildSelection | null = null;

  selectChild(next: ChildSelection | null): void {
    const previous = this.child;
    this.child = next;
    if (!this.source || !this.listener || !this.target) return;
    const matches = (child: ChildSelection | null) =>
      child && this.cursorFor(child.target) !== undefined ? child.id : undefined;
    if (matches(previous) !== matches(next)) {
      this.connect(this.target, this.seqValue, this.listener);
    }
  }

  private source: EventSource | null = null;
  private timer: number | null = null;
  private attempt = 0;
  private seqValue = 0;
  private target: SessionTarget | null = null;
  private listener: ((event: SessionStreamEvent) => void) | null = null;

  hasConnection(): boolean {
    return this.source !== null;
  }

  cursorFor(target: SessionTarget): number | undefined {
    return this.target?.session_id === target.session_id && this.target.instance_id === target.instance_id
      ? this.seqValue : undefined;
  }

  connect(
    target: SessionTarget | null,
    afterSeq: number,
    listener: (event: SessionStreamEvent) => void,
  ): void {
    this.reset(target, afterSeq);
    this.listener = listener;
    this.emit({
      type: "connection",
      status: this.attempt > 0 ? "reconnecting" : "connecting",
    });

    const params = target && new URLSearchParams({
      after_seq: String(this.seqValue),
      session_id: target.session_id,
      instance_id: target.instance_id,
    });
    const child = this.child && this.cursorFor(this.child.target) !== undefined ? this.child : null;
    if (child) params?.set("child_session_id", child.id);
    const es = new EventSource(scopedPath(params ? `/v1/events?${params}` : "/v1/events"), {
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

    es.onerror = (event) => {
      if (event instanceof MessageEvent || this.source !== es) return;
      this.reconnect();
    };

    es.addEventListener("session_list", (ev) => {
      if (this.source !== es) return;
      let list: SessionListResponse;
      try {
        list = JSON.parse((ev as MessageEvent<string>).data) as SessionListResponse;
      } catch {
        this.reconnect();
        return;
      }
      this.emit({ type: "session_list", list });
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
        this.reconnect();
        return;
      }
      this.emit({ type: "session_status", change });
    });

    if (!target) return;

    const resync = () => {
      if (this.source !== es) return;
      es.close();
      this.source = null;
      this.emit({ type: "resync_required" });
    };

    es.addEventListener("connected", (ev) => {
      if (this.source !== es) {
        return;
      }
      try {
        const data = JSON.parse((ev as MessageEvent<string>).data) as {
          latest_seq?: number;
          instance_id: string;
        };
        if (data.instance_id !== target.instance_id) {
          resync();
          return;
        }
        if (typeof data.latest_seq === "number") {
          this.advance(data.latest_seq);
        }
      } catch {
        resync();
        return;
      }
      this.resetBackoff();
      this.emit({ type: "connection", status: "connected" });
      this.emit({ type: "caught_up" });
    });

    es.addEventListener("resync_required", resync);

    if (child) {
      let instance: string | null = null;
      es.addEventListener("child_session_output", (ev) => {
        if (this.source !== es) return;
        let frame: ChildFrame;
        try {
          frame = JSON.parse((ev as MessageEvent<string>).data) as ChildFrame;
        } catch {
          this.reconnect();
          return;
        }
        if (frame.session_id !== target.session_id || frame.instance_id !== target.instance_id ||
          frame.child_session_id !== child.id) return;
        if (frame.output.kind === "snapshot" && frame.output.messages) {
          instance = frame.child_instance_id;
        } else if (instance !== frame.child_instance_id) {
          return;
        }
        if (frame.output.kind === "closed") instance = null;
        this.child?.receive(frame.output);
      });
    }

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
        if (envelope.session_id !== target.session_id) {
          if (envelope.type === "session_switched") this.emit({ type: "envelope", envelope });
          return;
        }
        if (envelope.instance_id !== target.instance_id) {
          resync();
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
  }

  reconnect(): void {
    if (!this.source) return;
    this.source.close();
    this.source = null;
    this.emit({ type: "connection", status: "reconnecting" });
    const delayMs = Math.min(15_000, 1000 * 2 ** Math.min(this.attempt, 4));
    this.attempt += 1;
    this.clearTimer();
    const handle = window.setTimeout(() => {
      if (this.timer !== handle) return;
      this.timer = null;
      this.emit({ type: "reconnect" });
    }, delayMs);
    this.timer = handle;
  }

  reset(target: SessionTarget | null, afterSeq: number): void {
    this.stop();
    this.target = target;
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
