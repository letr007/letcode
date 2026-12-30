import { createEffect } from "solid-js";
import { createStore, produce, reconcile, unwrap } from "solid-js/store";
import * as api from "./api";
import { ApiClientError } from "./api";
import { SessionSelection } from "./session/selection";
import { createSubmissions, type HistoryRetry, type UnsentMessage } from "./session/submissions";
import { SessionStream, type SessionStreamEvent } from "./session/stream";
import { WorkspaceSelection } from "./workspace/selection";
import { setWorkspaceScope } from "./workspace/scope";
import { composerDraftKey, composerDrafts, type ComposerAttachment } from "./composerDrafts";
import { lookup, t } from "./i18n";
import { ingestStreamText, resetStreamText } from "./components/streamText";
import { recordedReplies } from "./components/timelineRows";
import { agentActivityKind } from "./components/agentActivity";
import type {
  ActiveTurnStepView,
  ActiveTurnView,
  BannerState,
  ChildOutput,
  ChildSessionView,
  ConnectionStatus,
  HistoryAttachmentView,
  HistoryMessageView,
  HistorySkills,
  ModelFailureSummary,
  PendingPermissionView,
  PendingQuestionView,
  PermissionDecisionKind,
  QueuedPromptView,
  RunningTaskView,
  ServerEventEnvelope,
  ShellView,
  ServerSnapshot,
  SessionInitialSettings,
  SessionStatusChange,
  SessionSummaryView,
  SessionTarget,
  SessionTransition,
  RetryState,
  SettingsSnapshotView,
  TodoItemView,
  TokenUsageView,
  TurnEndView,
  TurnTiming,
  ConnectRemoteWorkspaceRequest,
  RemoteClientView,
  UpdateSettingsRequest,
  WorkspaceView,
  SetupRequest,
  WorkspacesResponse,
} from "./types";

export type AuthStatus = "checking" | "unauthenticated" | "authenticated";

interface AppStoreState {
  authStatus: AuthStatus;
  authError: string | null;
  authConnectionFailed: boolean;
  setupRequired: boolean;
  snapshot: ServerSnapshot | null;
  sessionTransition: SessionTransition | null;
  messageActionPending: string | null;
  messages: HistoryMessageView[];
  nextBefore: number | null;
  loadingEarlier: boolean;
  connectionStatus: ConnectionStatus;
  sessions: SessionSummaryView[];
  childSessions: ChildSessionView[];
  pushEnabled: boolean;
  pushSubscribed: boolean;
  pushBusy: boolean;
  settingsPending: string[];
  errorBanner: BannerState | null;
  noticeBanner: BannerState | null;
  retryBanner: RetryState | null;
  outputTokenRate: number | null;
  compactionPreview: string | null;
  attachedSkills: string[];
  workspaces: WorkspaceView[];
  remoteClients: RemoteClientView[];
  activeWorkspaceId: string | null;
  workspaceTransition: boolean;
  workspaceError: string | null;
}

const [store, setStore] = createStore<AppStoreState>({
  authStatus: "checking",
  authError: null,
  authConnectionFailed: false,
  setupRequired: false,
  snapshot: null,
  sessionTransition: null,
  messageActionPending: null,
  messages: [],
  nextBefore: null,
  loadingEarlier: false,
  connectionStatus: "disconnected",
  sessions: [],
  childSessions: [],
  pushEnabled: false,
  pushSubscribed: false,
  pushBusy: false,
  settingsPending: [],
  errorBanner: null,
  noticeBanner: null,
  retryBanner: null,
  outputTokenRate: null,
  compactionPreview: null,
  attachedSkills: [],
  workspaces: [],
  remoteClients: [],
  activeWorkspaceId: null,
  workspaceTransition: false,
  workspaceError: null,
});

export { store };

const selection = new SessionSelection();
const workspaceSelection = new WorkspaceSelection();
const stream = new SessionStream();
const submissions = createSubmissions({
  selected: ({ target, workspace }) => store.activeWorkspaceId === workspace && isCurrentTarget(target),
  disconnected: () => stream.reconnect(),
  rejected: ({ target }, error) => {
    if (error.code === "attachment_expired") {
      setError(t("composer.attachmentExpired"), error.code);
    } else {
      handleInstanceError(target, error);
    }
  },
});
let workspaceRevision = 0;
let childListRequest = 0;
const inFlightWorkspaceIds = new Set<string>();
let pendingDeepLink: WorkspaceLoadOptions | null = null;
let recovery: { generation: number; promise: Promise<void> } | null = null;
let reconnectingGeneration: number | null = null;
let deferredRecoveryGeneration: number | null = null;
let wakeLockSentinel: WakeLockSentinel | null = null;
let listenersBound = false;
let lastDraftSessionId: string | undefined;

function currentDraftId(): string | undefined {
  const id = currentSessionId();
  if (store.messages.length || store.snapshot?.shells.length || store.snapshot?.session.status !== "idle") return;
  return store.sessions.find((session) => session.id === id && session.is_empty_draft)?.id;
}

function currentSessionId(): string | undefined {
  return selection.id;
}

function snapshotTarget(snapshot: ServerSnapshot): SessionTarget {
  return { session_id: snapshot.session.id, instance_id: snapshot.instance_id };
}

function currentTarget(): SessionTarget | undefined {
  const snapshot = store.snapshot;
  if (snapshot && snapshot.session.id === currentSessionId()) return snapshotTarget(snapshot);
}

function isCurrentTarget(target: SessionTarget): boolean {
  return currentSessionId() === target.session_id && store.snapshot?.instance_id === target.instance_id;
}

function sessionSettingsToInherit(settings: SettingsSnapshotView): SessionInitialSettings {
  return {
    model_id: settings.model_id,
    reasoning_effort: settings.reasoning_effort ?? undefined,
    permission_mode: settings.permission_mode,
    fast_mode: settings.fast_mode ?? null,
    fake_client: settings.fake_client ?? null,
  };
}

const SESSION_CACHE_LIMIT = 8;

interface SessionCacheEntry {
  snapshot: ServerSnapshot;
  messages: HistoryMessageView[];
  nextBefore: number | null;
  childSessions: ChildSessionView[];
}

const sessionCache = new Map<string, SessionCacheEntry>();

function cacheSession(entry: SessionCacheEntry): void {
  const id = entry.snapshot.session.id;
  sessionCache.delete(id);
  sessionCache.set(id, entry);
  while (sessionCache.size > SESSION_CACHE_LIMIT) {
    const oldest = sessionCache.keys().next().value;
    if (oldest === undefined) break;
    sessionCache.delete(oldest);
  }
}

function cacheCurrentSession(): void {
  const snapshot = store.snapshot;
  if (!snapshot) return;
  cacheSession({
    snapshot: {
      ...snapshot,
      latest_seq: stream.cursorFor(snapshotTarget(snapshot)) ?? snapshot.latest_seq,
    },
    messages: [...store.messages],
    nextBefore: store.nextBefore,
    childSessions: [...store.childSessions],
  });
}

function currentDraftKey(): string | null {
  return composerDraftKey(
    store.activeWorkspaceId ?? store.snapshot?.workspace_dir,
    store.snapshot?.session.id,
  );
}

function installSnapshot(state: AppStoreState, snapshot: ServerSnapshot): void {
  if (state.snapshot?.session.id !== snapshot.session.id) {
    const key = composerDraftKey(state.activeWorkspaceId ?? snapshot.workspace_dir, snapshot.session.id);
    state.attachedSkills = composerDrafts.open(key).skills;
  }
  state.snapshot = snapshot;
}

function restoreCachedSession(sessionId: string): boolean {
  const entry = sessionCache.get(sessionId);
  if (!entry) return false;
  resetStreamText();
  clearPendingSessionRequests();
  selection.commit(sessionId, selection.generation);
  stream.reset(snapshotTarget(entry.snapshot), entry.snapshot.latest_seq);
  setStore(
    produce((s) => {
      installSnapshot(s, entry.snapshot);
      s.messages = entry.messages;
      s.nextBefore = entry.nextBefore;
      s.childSessions = entry.childSessions;
      s.retryBanner = null;
      s.compactionPreview = null;
    }),
  );
  return true;
}

let settingsQueue: Promise<unknown> = Promise.resolve();
const pendingSettingsRequests = new Set<string[]>();
const pendingQueueEdits = new Map<string, (prompt: QueuedPromptView) => void>();

function syncSettingsPending(): void {
  setStore("settingsPending", [...new Set([...pendingSettingsRequests].flat())]);
}

function clearPendingSessionRequests(): void {
  pendingQueueEdits.clear();
  pendingSettingsRequests.clear();
  settingsQueue = Promise.resolve();
  setStore("settingsPending", []);
  setStore("loadingEarlier", false);
}

function setError(message: string, code?: string): void {
  setStore("errorBanner", { message, code });
}

function modelErrorMessage(failure: ModelFailureSummary): string | undefined {
  let message = lookup(`modelError.${failure.reason}`);
  if (!message) return;
  if (failure.status != null) {
    message = t("modelError.status", { message, status: failure.status });
  }
  if (failure.retry_exhausted_attempts != null) {
    message += " " + t("modelError.exhausted", { attempts: failure.retry_exhausted_attempts });
  }
  return message;
}

function clearRetryAfterRecovery(state: { retryBanner: RetryState | null }): void {
  if (state.retryBanner?.phase === "started") {
    state.retryBanner = null;
  }
}

export function clearErrorBanner(): void {
  setStore("errorBanner", null);
}

export function clearNoticeBanner(): void {
  setStore("noticeBanner", null);
}

export function showNotice(message: string, code?: string): void {
  setStore("noticeBanner", { message, code });
}

function notifyIfHidden(title: string, body: string, tag: string): void {
  if (!document.hidden || !("Notification" in window)) {
    return;
  }
  if (Notification.permission === "granted") {
    try {
      new Notification(title, { body, tag, icon: "/pwa-192x192.png" });
    } catch {
      // Ignore notification construction failures on restricted browsers
    }
  }
}

function normalizeHistoryMessage(raw: HistoryMessageView): HistoryMessageView {
  return {
    id: raw.id,
    sequence: raw.sequence,
    turn_end: raw.turn_end,
    turn_row: raw.turn_row,
    turn_timing: raw.turn_timing,
    role: raw.role,
    text: raw.text ?? "",
    selected_skills: raw.selected_skills,
    reasoning: raw.reasoning ?? null,
    subagent_result: raw.subagent_result ?? null,
    attachments: Array.isArray(raw.attachments) ? raw.attachments : [],
    tools: Array.isArray(raw.tools) ? raw.tools : [],
  };
}

function ensureActiveTurn(s: AppStoreState): ActiveTurnView {
  if (!s.snapshot) {
    throw new Error("snapshot unavailable");
  }
  if (!s.snapshot.active_turn) {
    s.snapshot.active_turn = { steps: [] };
  }
  if (!Array.isArray(s.snapshot.active_turn.steps)) {
    s.snapshot.active_turn.steps = [];
  }
  return s.snapshot.active_turn;
}

function emptyTurnStep(eventSeq: number): ActiveTurnStepView {
  return {
    event_seq: eventSeq,
    message_id: null,
    stream_key: null,
    reasoning_item_id: null,
    reasoning: "",
    reasoning_done: false,
    assistant_text: "",
    tools: [],
  };
}

function findActiveTool(
  active: ActiveTurnView | null | undefined,
  callId: string,
) {
  const steps = active?.steps;
  if (!steps) return undefined;
  for (let i = steps.length - 1; i >= 0; i -= 1) {
    const found = steps[i].tools.find((t) => t.call_id === callId);
    if (found) return found;
  }
  return undefined;
}

function currentStepForTool(active: ActiveTurnView, eventSeq: number): ActiveTurnStepView {
  if (active.steps.length === 0) {
    active.steps.push(emptyTurnStep(eventSeq));
  }
  const step = active.steps[active.steps.length - 1];
  if (step.reasoning.length > 0) {
    step.reasoning_done = true;
  }
  return step;
}

let streamKeySeq = 0;

type TurnFinishedPayload = { outcome: TurnEndView["outcome"]; timing?: TurnTiming };

function commitActiveTurnToMessages(s: AppStoreState, fallbackId: string, finish?: TurnFinishedPayload): void {
  const active = s.snapshot?.active_turn;
  if (!active || !Array.isArray(active.steps)) {
    return;
  }
  const recorded = recordedReplies(s.messages, active.steps);
  const turn: HistoryMessageView[] = [];
  let answer: HistoryMessageView | undefined;
  let lastMessage: string | undefined;
  active.steps.forEach((step, idx) => {
    const hasContent =
      step.assistant_text.trim().length > 0 ||
      step.reasoning.trim().length > 0 ||
      step.tools.length > 0;
    if (!hasContent) {
      return;
    }
    const msgId = step.message_id ?? `${fallbackId}-${idx}`;
    const existing = recorded.get(step);
    const tools = step.tools.map((tool) => ({
      call_id: tool.call_id,
      name: tool.name,
      summary: tool.summary,
      arguments: tool.arguments ?? null,
      status: tool.status,
      output: tool.output.length > 0 ? tool.output : null,
      ...(tool.started_at_ms != null && { started_at_ms: tool.started_at_ms }),
      ...(tool.finished_at_ms != null && { finished_at_ms: tool.finished_at_ms }),
      ...(tool.duration_ms != null && { duration_ms: tool.duration_ms }),
    }));
    if (existing) {
      for (const tool of tools) {
        const prior = existing.tools.find((item) => item.call_id === tool.call_id);
        if (!prior) existing.tools.push(tool);
        else if (prior.status === "pending" || prior.status === "running") {
          Object.assign(prior, tool, { arguments: tool.arguments ?? prior.arguments });
        } else {
          prior.started_at_ms ??= tool.started_at_ms;
          prior.finished_at_ms ??= tool.finished_at_ms;
          prior.duration_ms ??= tool.duration_ms;
        }
      }
    }
    const message = existing ?? {
      id: msgId,
      event_seq: step.event_seq,
      role: "assistant",
      text: step.assistant_text,
      stream_key: step.stream_key ?? null,
      reasoning: step.reasoning.length > 0 ? step.reasoning : null,
      attachments: [],
      tools,
    };
    if (!existing) s.messages.push(message);
    turn.push(message);
    const otherTools = message.tools.filter(({ name }) => name !== "peer__send" && name !== "peer__discover");
    if (otherTools.length || message.text.trim()) {
      lastMessage = step.last_message ?? undefined;
      answer = otherTools.every((tool) => tool.name === "web_search") && (lastMessage ?? message.text).trim()
        ? message
        : undefined;
    }
  });
  if (!finish) return;
  const { outcome, timing } = finish;
  const end: TurnEndView = {
    id: turn[0]?.id ?? active.user_message_id ?? fallbackId,
    outcome,
    recovered: false,
  };
  for (const message of turn) {
    message.turn_end = end;
    message.turn_timing = timing;
    if (answer) message.turn_row = message === answer ? { kind: "answer", text: lastMessage } : { kind: "process" };
    if (outcome === "completed") continue;
    for (const tool of message.tools) {
      if (tool.status !== "running" && tool.status !== "pending") continue;
      tool.status = "cancelled";
      if (tool.started_at_ms != null) tool.finished_at_ms ??= timing?.finished_at_ms ?? undefined;
    }
  }
  if (active.user_message_id) {
    const user = s.messages.find((row) => row.role === "user" && row.id === active.user_message_id);
    const empty = !turn.length && outcome !== "completed";
    if (user && (empty || agentActivityKind(user) === "message")) {
      user.turn_end = end;
      user.turn_timing = timing;
    } else if (!user && s.sessionTransition) {
      s.sessionTransition.pendingUserTurn = { id: active.user_message_id, end, timing, empty };
    }
  }
}

let outputRateSamples: { at: number; chars: number }[] = [];
let outputRateDisplayed = 0;
let outputRateLastUpdate = 0;

function recordOutputDelta(delta: string): void {
  const now = performance.now();
  outputRateSamples.push({ at: now, chars: delta.length });
  const cutoff = now - 1000;
  outputRateSamples = outputRateSamples.filter((sample) => sample.at >= cutoff);
  if (now - outputRateLastUpdate < 250) {
    return;
  }
  outputRateLastUpdate = now;
  const chars = outputRateSamples.reduce((sum, sample) => sum + sample.chars, 0);
  const first = outputRateSamples[0];
  const span = first ? now - first.at : 0;
  if (chars === 0 || span < 200) {
    return;
  }
  const instant = chars / 3 / (span / 1000);
  outputRateDisplayed =
    outputRateDisplayed > 0
      ? outputRateDisplayed * 0.75 + instant * 0.25
      : instant;
  setStore("outputTokenRate", Math.max(1, Math.round(outputRateDisplayed)));
}

function resetOutputRate(): void {
  outputRateSamples = [];
  outputRateDisplayed = 0;
  outputRateLastUpdate = 0;
  setStore("outputTokenRate", null);
}

type InteractionTiming = { turn_timing?: TurnTiming };

function applyEnvelope(envelope: ServerEventEnvelope): void {
  switch (envelope.type) {
    case "turn_started": {
      const p = envelope.payload as { timing?: TurnTiming };
      resetOutputRate();
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          s.snapshot.session.status = "running";
          s.snapshot.active_turn = { steps: [], timing: p?.timing };
          s.retryBanner = null;
        }),
      );
      break;
    }

    case "user_message": {
      const p = envelope.payload as {
        message_id?: string | null;
        submission_id: string;
        text: string;
        selected_skills?: string[];
        attachments?: HistoryAttachmentView[];
        previous_turn_timing?: TurnTiming;
        next_turn_timing?: TurnTiming;
      };
      submissions.confirm(envelope, p.submission_id);
      pendingQueueEdits.delete(p.submission_id);
      const id = p.message_id || p.submission_id || `seq-${envelope.seq}`;
      setStore(
        produce((s) => {
          if (s.snapshot) {
            s.snapshot.queued_prompts = s.snapshot.queued_prompts.filter(
              (item) => item.submission_id !== p.submission_id,
            );
          }
          if (p.next_turn_timing && s.snapshot?.active_turn) {
            commitActiveTurnToMessages(s, `turn-${envelope.seq}`, {
              outcome: "completed",
              timing: p.previous_turn_timing,
            });
            s.snapshot.active_turn = { steps: [], timing: p.next_turn_timing };
          }
          const provisional = s.messages.findIndex((message) => message.id === p.submission_id);
          const recorded = id === p.submission_id ? undefined : s.messages.find((message) => message.id === id);
          const existing = recorded ?? s.messages[provisional];
          if (recorded && provisional >= 0) s.messages.splice(provisional, 1);
          if (existing) {
            existing.id = id;
            existing.text = p.text ?? "";
            existing.selected_skills = p.selected_skills;
            existing.attachments = p.attachments ?? [];
          } else {
            if (!p.next_turn_timing) {
              commitActiveTurnToMessages(s, `turn-${envelope.seq}`);
              if (s.snapshot?.active_turn) s.snapshot.active_turn.steps = [];
            }
            s.messages.push({
              id,
              event_seq: envelope.seq,
              role: "user",
              text: p.text ?? "",
              selected_skills: p.selected_skills,
              reasoning: null,
              attachments: p.attachments ?? [],
              tools: [],
            });
          }
          if (s.snapshot?.active_turn) s.snapshot.active_turn.user_message_id = id;
        }),
      );
      break;
    }

    case "user_shell_started": {
      const p = envelope.payload as {
        id: string;
        session_id: string;
        command: string;
        sequence?: number;
      };
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          const shells = (s.snapshot.shells ??= []);
          const index = shells.findIndex((shell) => shell.id === p.id);
          shells[index < 0 ? shells.length : index] = {
            id: p.id,
            session_id: p.session_id,
            command: p.command,
            sequence: p.sequence,
            event_seq: envelope.seq,
            status: "running",
            stdout: "",
            stderr: "",
            stdout_truncated: false,
            stderr_truncated: false,
            exit_code: null,
            cancelled: false,
            error: null,
          };
        }),
      );
      break;
    }

    case "user_shell_output": {
      const p = envelope.payload as {
        id: string;
        session_id: string;
        stream: "stdout" | "stderr";
        chunk: string;
      };
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          const shells = (s.snapshot.shells ??= []);
          let shell = shells.find((item) => item.id === p.id);
          if (!shell) {
            shell = {
              id: p.id,
              session_id: p.session_id,
              command: "",
              event_seq: envelope.seq,
              status: "running",
              stdout: "",
              stderr: "",
              stdout_truncated: false,
              stderr_truncated: false,
              exit_code: null,
              cancelled: false,
              error: null,
            };
            shells.push(shell);
          }
          if (p.stream === "stderr") {
            shell.stderr += p.chunk ?? "";
          } else {
            shell.stdout += p.chunk ?? "";
          }
        }),
      );
      break;
    }

    case "user_shell_finished": {
      const p = envelope.payload as Omit<ShellView, "command" | "sequence" | "event_seq">;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          const shells = (s.snapshot.shells ??= []);
          const existing = shells.find((shell) => shell.id === p.id);
          if (existing) {
            Object.assign(existing, p);
          } else {
            shells.push({ ...p, command: "", event_seq: envelope.seq });
          }
        }),
      );
      break;
    }

    case "user_shell_rejected": {
      const p = envelope.payload as {
        id: string;
        session_id: string;
        command?: string;
        error: string;
      };
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          const shells = (s.snapshot.shells ??= []);
          if (shells.some((shell) => shell.id === p.id)) return;
          shells.push({
            id: p.id,
            session_id: p.session_id,
            command: p.command ?? "",
            event_seq: envelope.seq,
            status: "error",
            stdout: "",
            stderr: "",
            stdout_truncated: false,
            stderr_truncated: false,
            exit_code: null,
            cancelled: false,
            error: p.error,
          });
        }),
      );
      break;
    }

    case "reasoning_delta": {
      const p = envelope.payload as { item_id?: string | null; delta: string };
      if (!p.delta) {
        break;
      }
      recordOutputDelta(p.delta);
      const itemId = p.item_id ?? null;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          clearRetryAfterRecovery(s);
          const active = ensureActiveTurn(s);
          const last = active.steps[active.steps.length - 1];
          const reuse =
            last !== undefined &&
            !last.reasoning_done &&
            last.tools.length === 0 &&
            last.assistant_text.length === 0 &&
            (!itemId || !last.reasoning_item_id || last.reasoning_item_id === itemId);
          const step = reuse ? last : emptyTurnStep(envelope.seq);
          if (!reuse) {
            active.steps.push(step);
          }
          if (itemId) {
            step.reasoning_item_id = itemId;
          }
          step.reasoning += p.delta ?? "";
        }),
      );
      break;
    }

    case "reasoning_done": {
      const p = envelope.payload as { item_id?: string | null; text: string };
      const itemId = p.item_id ?? null;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          const active = ensureActiveTurn(s);
          let target: ActiveTurnStepView | undefined;
          if (itemId) {
            for (let i = active.steps.length - 1; i >= 0; i -= 1) {
              if (active.steps[i].reasoning_item_id === itemId) {
                target = active.steps[i];
                break;
              }
            }
          }
          if (!target) {
            const last = active.steps[active.steps.length - 1];
            if (
              last &&
              !last.reasoning_done &&
              last.tools.length === 0 &&
              last.assistant_text.length === 0
            ) {
              target = last;
            }
          }
          if (!target) {
            target = emptyTurnStep(envelope.seq);
            active.steps.push(target);
          }
          if (itemId) {
            target.reasoning_item_id = itemId;
          }
          if (p.text) {
            target.reasoning = p.text;
          }
          target.reasoning_done = true;
        }),
      );
      break;
    }

    case "assistant_delta": {
      const p = envelope.payload as { message_id?: string | null; delta: string };
      if (!p.delta) {
        break;
      }
      recordOutputDelta(p.delta);
      const messageId = p.message_id ?? null;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          clearRetryAfterRecovery(s);
          const active = ensureActiveTurn(s);
          const last = active.steps[active.steps.length - 1];
          const reuse =
            last !== undefined &&
            last.tools.length === 0 &&
            (!last.message_id || last.message_id === messageId);
          const step = reuse ? last : emptyTurnStep(envelope.seq);
          if (!reuse) {
            active.steps.push(step);
          }
          if (step.reasoning.length > 0) {
            step.reasoning_done = true;
          }
          if (messageId) {
            step.message_id = messageId;
          }
          if (!step.stream_key) {
            step.stream_key = `stream-${++streamKeySeq}`;
          }
          const previousLength = step.assistant_text.length;
          step.assistant_text += p.delta ?? "";
          ingestStreamText(step.stream_key, step.assistant_text, previousLength);
        }),
      );
      break;
    }

    case "assistant_persisted":
    case "assistant_done": {
      const p = envelope.payload as { message_id?: string | null; last_message?: string | null };
      setStore(
        produce((s) => {
          clearRetryAfterRecovery(s);
          const steps = s.snapshot?.active_turn?.steps;
          if (!steps || steps.length === 0) return;
          if (envelope.type === "assistant_persisted") {
            steps[steps.length - 1].last_message = p.last_message;
          }
          if (p.message_id) {
            steps[steps.length - 1].message_id = p.message_id;
          }
        }),
      );
      break;
    }

    case "tool_pending": {
      const p = envelope.payload as { call_id: string; name: string };
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          clearRetryAfterRecovery(s);
          const active = ensureActiveTurn(s);
          if (!findActiveTool(active, p.call_id)) {
            if (active.steps.at(-1)?.message_id?.startsWith("seq-")) {
              active.steps.push(emptyTurnStep(envelope.seq));
            }
            const step = currentStepForTool(active, envelope.seq);
            step.tools.push({
              call_id: p.call_id,
              name: p.name,
              summary: p.name,
              arguments: null,
              status: "pending",
              output: "",
              live: true,
            });
          }
        }),
      );
      break;
    }

    case "tool_started": {
      const p = envelope.payload as {
        call_id: string;
        name: string;
        summary: string;
        arguments?: string | null;
        started_at_ms?: number;
      };
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          clearRetryAfterRecovery(s);
          const active = ensureActiveTurn(s);
          const existing = findActiveTool(active, p.call_id);
          if (existing) {
            existing.name = p.name;
            existing.summary = p.summary;
            existing.arguments = p.arguments ?? null;
            existing.status = "running";
            if (p.started_at_ms != null) existing.started_at_ms = p.started_at_ms;
          } else {
            const step = currentStepForTool(active, envelope.seq);
            step.tools.push({
              call_id: p.call_id,
              name: p.name,
              summary: p.summary,
              arguments: p.arguments ?? null,
              started_at_ms: p.started_at_ms,
              status: "running",
              output: "",
              live: true,
            });
          }
        }),
      );
      break;
    }

    case "tool_output_delta": {
      const p = envelope.payload as { call_id: string; stream: string; chunk: string };
      setStore(
        produce((s) => {
          const tool = findActiveTool(s.snapshot?.active_turn, p.call_id);
          if (tool) {
            tool.output += p.chunk ?? "";
          }
        }),
      );
      break;
    }

    case "tool_finished": {
      const p = envelope.payload as {
        call_id: string;
        name: string;
        summary: string;
        outcome: string;
        output?: string | null;
        finished_at_ms?: number;
        duration_ms?: number | null;
      };
      setStore(
        produce((s) => {
          const tool = findActiveTool(s.snapshot?.active_turn, p.call_id);
          if (tool) {
            tool.summary = p.summary;
            tool.status = p.outcome;
            if (p.finished_at_ms != null) tool.finished_at_ms = p.finished_at_ms;
            if (p.duration_ms != null) tool.duration_ms = p.duration_ms;
            if (p.output && tool.output.length === 0) {
              tool.output = p.output;
            }
          }
        }),
      );
      break;
    }

    case "tool_cancelled": {
      const p = envelope.payload as { call_id: string; name: string; finished_at_ms?: number };
      setStore(
        produce((s) => {
          const tool = findActiveTool(s.snapshot?.active_turn, p.call_id);
          if (tool) {
            tool.status = "cancelled";
            if (p.finished_at_ms != null) tool.finished_at_ms = p.finished_at_ms;
          }
        }),
      );
      break;
    }

    case "queue_changed": {
      const p = envelope.payload as Pick<ServerSnapshot, "pending_queue">;
      if (store.snapshot) setStore("snapshot", "pending_queue", p.pending_queue);
      break;
    }

    case "queued_prompt_accepted": {
      const p = envelope.payload as QueuedPromptView;
      submissions.confirm(envelope, p.submission_id);
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          if (
            !s.snapshot.queued_prompts.some(
              (item) => item.submission_id === p.submission_id,
            )
          ) {
            s.snapshot.queued_prompts.push(p);
          }
        }),
      );
      break;
    }

    case "prompt_cancelled": {
      const p = envelope.payload as { submission_id: string };
      submissions.confirm(envelope, p.submission_id);
      const edit = pendingQueueEdits.get(p.submission_id);
      pendingQueueEdits.delete(p.submission_id);
      const prompt = store.snapshot?.queued_prompts.find((item) => item.submission_id === p.submission_id);
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          s.snapshot.queued_prompts = s.snapshot.queued_prompts.filter(
            (item) => item.submission_id !== p.submission_id,
          );
        }),
      );
      if (prompt && edit) edit(unwrap(prompt));
      break;
    }

    case "permission_requested": {
      const { turn_timing, ...p } = envelope.payload as PendingPermissionView & InteractionTiming;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          if (turn_timing && s.snapshot.active_turn) s.snapshot.active_turn.timing = turn_timing;
          if (
            !s.snapshot.pending_permissions.some(
              (item) => item.request_id === p.request_id,
            )
          ) {
            s.snapshot.pending_permissions.push(p);
          }
        }),
      );
      const workspace = store.snapshot?.workspace_name ?? "workspace";
      const body = p.agent_name
        ? t("store.notifyAgentPermission", { agent: p.agent_name, tool: p.tool_name })
        : t("store.notifyPermission", { tool: p.tool_name });
      notifyIfHidden(`letcode · ${workspace}`, body, p.request_id);
      break;
    }

    case "permission_resolved": {
      const p = envelope.payload as { request_id: string } & InteractionTiming;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          if (p.turn_timing && s.snapshot.active_turn) s.snapshot.active_turn.timing = p.turn_timing;
          s.snapshot.pending_permissions = s.snapshot.pending_permissions.filter(
            (item) => item.request_id !== p.request_id,
          );
        }),
      );
      break;
    }

    case "question_requested": {
      const { turn_timing, ...p } = envelope.payload as PendingQuestionView & InteractionTiming;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          if (turn_timing && s.snapshot.active_turn) s.snapshot.active_turn.timing = turn_timing;
          if (
            !s.snapshot.pending_questions.some(
              (item) => item.request_id === p.request_id,
            )
          ) {
            s.snapshot.pending_questions.push(p);
          }
        }),
      );
      const workspace = store.snapshot?.workspace_name ?? "workspace";
      const firstQ = p.questions[0]?.question ?? t("store.notifyQuestion");
      notifyIfHidden(`letcode · ${workspace}`, firstQ, p.request_id);
      break;
    }

    case "question_resolved": {
      const p = envelope.payload as { request_id: string } & InteractionTiming;
      setStore(
        produce((s) => {
          if (!s.snapshot) return;
          if (p.turn_timing && s.snapshot.active_turn) s.snapshot.active_turn.timing = p.turn_timing;
          s.snapshot.pending_questions = s.snapshot.pending_questions.filter(
            (item) => item.request_id !== p.request_id,
          );
        }),
      );
      break;
    }

    case "tasks_snapshot": {
      const p = envelope.payload as { tasks: RunningTaskView[] };
      setStore("snapshot", "tasks", p.tasks);
      break;
    }

    case "todo_snapshot": {
      const p = envelope.payload as { items: TodoItemView[] };
      setStore("snapshot", "todos", p.items ?? []);
      break;
    }

    case "token_usage": {
      const p = envelope.payload as TokenUsageView;
      setStore("snapshot", "token_usage", p);
      break;
    }

    case "retry_lifecycle": {
      const p = envelope.payload as {
        phase: "scheduled" | "started";
        attempt: number;
        max_attempts: number;
        delay_secs: number;
        model_failure?: ModelFailureSummary;
      };
      setStore("retryBanner", {
        reason: p.model_failure && modelErrorMessage(p.model_failure),
        phase: p.phase,
        attempt: p.attempt,
        maxAttempts: p.max_attempts,
        deadline: Date.now() + p.delay_secs * 1000,
      });
      break;
    }

    case "compaction_state": {
      const p = envelope.payload as {
        phase: string;
        delta?: string;
        summary?: string;
        blockers?: string[];
      };
      if (p.phase === "started") {
        setStore(
          produce((s) => {
            if (s.snapshot) {
              s.snapshot.session.status = "compacting";
            }
            s.compactionPreview = "";
          }),
        );
      } else if (p.phase === "preview_delta") {
        setStore("compactionPreview", (prev) => (prev ?? "") + (p.delta ?? ""));
      } else if (p.phase === "committed" || p.phase === "no_progress" || p.phase === "failed" || p.phase === "cancelled") {
        setStore(
          produce((s) => {
            if (s.snapshot?.session.status === "compacting") {
              s.snapshot.session.status = s.snapshot.active_turn ? "running" : "idle";
            }
            s.compactionPreview = null;
            if (p.phase === "committed" && p.summary) {
              s.messages.push({
                id: `compact-${envelope.seq}`,
                event_seq: envelope.seq,
                role: "summary",
                text: p.summary,
                reasoning: null,
                attachments: [],
                tools: [],
              });
            } else if (p.phase === "no_progress") {
              const reasons = p.blockers?.map((key) => lookup(`compaction.${key}`) ?? key);
              s.noticeBanner = { message: reasons?.join(" ") || t("store.compactionNoProgress") };
            }
          }),
        );
      }
      break;
    }

    case "settings_changed": {
      const settings = envelope.payload as SettingsSnapshotView;
      setStore(produce((s) => {
        if (s.snapshot) s.snapshot.settings = settings;
      }));
      break;
    }

    case "session_title_updated": {
      const p = envelope.payload as { session_id: string; title: string };
      setStore(
        produce((s) => {
          if (s.snapshot && s.snapshot.session.id === p.session_id) {
            s.snapshot.session.title = p.title;
          }
          const found = s.sessions.find((item) => item.id === p.session_id);
          if (found) {
            found.title = p.title;
          }
        }),
      );
      break;
    }

    case "child_session_activity": {
      void refreshChildSessions();
      break;
    }

    case "child_session_summary": {
      const p = envelope.payload as {
        run_id?: string;
        child_session_id?: string;
        agent_name?: string | null;
        status: string;
        summary: string;
        structured_result?: Record<string, unknown> | null;
      };
      void refreshChildSessions();
      if (p.agent_name === "historian") break;
      if (p.run_id && p.child_session_id) {
        const result = {
          run_id: p.run_id,
          child_session_id: p.child_session_id,
          agent_name: p.agent_name ?? "",
          status: p.status,
          summary: p.summary,
          structured_result: p.structured_result ?? null,
        };
        setStore(
          produce((s) => {
            const id = `subagent-result-${result.run_id}`;
            const existing = s.messages.find((message) => message.id === id);
            if (existing) {
              existing.text = result.summary;
              existing.subagent_result = result;
            } else {
              s.messages.push({
                id,
                event_seq: envelope.seq,
                role: "activity",
                text: result.summary,
                subagent_result: result,
                attachments: [],
                tools: [],
              });
            }
          }),
        );
      }
      if (p.status === "completed") break;
      const label = p.agent_name ? `${p.agent_name}` : "subagent";
      setStore("noticeBanner", {
        message: `${label} (${p.status}): ${p.summary}`,
        code: "child_session_summary",
      });
      break;
    }

    case "notice": {
      const p = envelope.payload as { message: string; kind?: string; message_id?: string; args?: [string, string][] };
      const message = p.message_id && lookup(p.message_id, Object.fromEntries(p.args ?? []));
      setStore("noticeBanner", { message: message ?? p.message, code: p.kind });
      break;
    }

    case "error": {
      const p = envelope.payload as {
        message: string;
        code?: string;
        message_id?: string;
        args?: [string, string][];
        model_failure?: ModelFailureSummary;
      };
      const message = p.model_failure
        ? modelErrorMessage(p.model_failure)
        : p.message_id
          ? lookup(p.message_id, Object.fromEntries(p.args ?? []))
          : p.code === "setting_change_failed" ? t("error.setting_change_failed") : undefined;
      setStore("errorBanner", { message: message ?? p.message, code: p.code });
      setStore("retryBanner", null);
      setStore("messageActionPending", null);
      break;
    }

    case "interrupted": {
      setStore(
        produce((s) => {
          if (s.snapshot) {
            s.snapshot.session.status = "idle";
          }
          s.retryBanner = null;
        }),
      );
      break;
    }

    case "turn_finished": {
      resetOutputRate();
      const p = envelope.payload as TurnFinishedPayload;
      setStore(
        produce((s) => {
          commitActiveTurnToMessages(s, `turn-${envelope.seq}`, p);
          if (s.snapshot) {
            s.snapshot.session.status = "idle";
            s.snapshot.active_turn = null;
          }
          s.retryBanner = null;
        }),
      );
      const workspace = store.snapshot?.workspace_name ?? "workspace";
      const outcomeLabel: Record<string, string> = {
        completed: t("store.outcome.completed"),
        failed: t("store.outcome.failed"),
        interrupted: t("store.outcome.interrupted"),
        aborted: t("store.outcome.aborted"),
      };
      notifyIfHidden(
        `letcode · ${workspace}`,
        outcomeLabel[p.outcome] ?? t("store.outcome.generic", { outcome: p.outcome }),
        `turn-${envelope.seq}`,
      );
      break;
    }
  }
}

interface SessionSwitchedPayload {
  session_id: string;
  kind: string;
  snapshot?: ServerSnapshot;
  messages?: HistoryMessageView[];
  next_before?: number | null;
}

function handleSessionSwitched(payload: SessionSwitchedPayload): void {
  resetOutputRate();
  const transition = store.sessionTransition;
  const { snapshot, messages } = payload;
  if (payload.session_id === currentSessionId() && snapshot && messages && isCurrentTarget(snapshotTarget(snapshot))) {
    const awaitingCreation = transition?.kind === "create" && !transition.sessionId;
    if (!awaitingCreation) {
      selection.begin();
      deferredRecoveryGeneration = null;
    }
    clearPendingSessionRequests();
    resetStreamText();
    setStore(produce((s) => {
      installSnapshot(s, snapshot);
      s.messages = messages.map(normalizeHistoryMessage);
      s.nextBefore = payload.next_before ?? null;
      if (!awaitingCreation) s.sessionTransition = null;
      s.messageActionPending = null;
      s.retryBanner = null;
      s.compactionPreview = null;
      s.childSessions = [];
    }));
    cacheCurrentSession();
    void refreshChildSessions();
    return;
  }
  const localSwitch =
    transition?.kind === "create" ||
    (transition?.kind === "switch" && transition.sessionId === payload.session_id);
  if (localSwitch) return;
  setStore("messageActionPending", null);
  selection.commit(payload.session_id, selection.begin());
  deferredRecoveryGeneration = null;
  setStore("sessionTransition", null);
  stream.stop();
  clearPendingSessionRequests();
  setStore(
    produce((s) => {
      if (s.snapshot?.session.id !== payload.session_id) {
        s.snapshot = null;
        s.childSessions = [];
      }
      s.messages = [];
      s.nextBefore = null;
      s.retryBanner = null;
      s.compactionPreview = null;
    }),
  );
  void verifyAuthAndReconnect();
}

export function deselectSession(): void {
  if (!currentTarget() || store.sessionTransition) return;
  lastDraftSessionId = currentDraftId() ?? lastDraftSessionId;
  cacheCurrentSession();
  showSessionList();
}

function showSessionList(): void {
  selection.commit(null, selection.begin());
  deferredRecoveryGeneration = null;
  resetStreamText();
  resetOutputRate();
  clearPendingSessionRequests();
  setStore(produce((s) => {
    s.snapshot = null;
    s.attachedSkills = [];
    s.messages = [];
    s.nextBefore = null;
    s.childSessions = [];
    s.sessionTransition = null;
    s.messageActionPending = null;
    s.retryBanner = null;
    s.compactionPreview = null;
  }));
  openEventStream(null);
}

function sessionEnded(id: string, deleted: boolean): void {
  const workspace = store.activeWorkspaceId;
  if (workspace) {
    if (deleted) {
      submissions.clear(workspace, id);
      composerDrafts.clearSession(workspace, id);
    } else {
      submissions.close(workspace, id);
    }
  }
  sessionCache.delete(id);
  if (lastDraftSessionId === id) lastDraftSessionId = undefined;
  setStore(produce((s) => {
    const row = s.sessions.find((entry) => entry.id === id);
    if (!row) return;
    if (deleted || row.is_empty_draft) {
      s.sessions = s.sessions.filter((entry) => entry.id !== id);
    } else {
      row.active = false;
      row.status = "idle";
      row.pending_permissions_count = 0;
      row.pending_questions_count = 0;
    }
  }));
  if (currentSessionId() === id) showSessionList();
}

function applySessionStatusChange(change: SessionStatusChange): void {
  if (change.deleted || change.active === false) {
    sessionEnded(change.session_id, change.deleted);
    return;
  }
  setStore(produce((s) => {
    const row = s.sessions.find((entry) => entry.id === change.session_id);
    if (!row) {
      if (change.session) s.sessions.unshift(change.session);
      return;
    }
    if (change.session) Object.assign(row, change.session);
    row.status = change.status;
    row.pending_permissions_count = change.pending_permissions_count;
    row.pending_questions_count = change.pending_questions_count;
    row.active = true;
    if (change.title) row.title = change.title;
  }));
}

function openEventStream(
  target: SessionTarget | null,
  afterSeq = 0,
  resuming = false,
  view: ServerSnapshot | null = store.snapshot,
): void {
  if (store.authStatus !== "authenticated") return;
  const synced = !!view;
  if (store.activeWorkspaceId && view) submissions.sync(store.activeWorkspaceId, view);
  stream.connect(target, afterSeq, (event: SessionStreamEvent) => {
    switch (event.type) {
      case "connection":
        if (event.status !== "connecting" || store.connectionStatus !== "connected") {
          setStore("connectionStatus", event.status);
        }
        break;
      case "session_list":
        setStore("sessions", reconcile(event.list.sessions, { key: "id" }));
        break;
      case "session_status":
        applySessionStatusChange(event.change);
        break;
      case "envelope":
        if (!target || !isCurrentTarget(target)) return;
        setStore("connectionStatus", "connected");
        if (event.envelope.type === "session_switched") {
          handleSessionSwitched(event.envelope.payload as SessionSwitchedPayload);
        } else {
          applyEnvelope(event.envelope);
        }
        break;
      case "caught_up":
        if (!target) return;
        if (synced) void submissions.retryUnknown(target);
        else if (submissions.unknown(target).length) stream.reconnect();
        if (resuming) void refreshChildSessions();
        break;
      case "resync_required":
        void verifyAuthAndReconnect();
        break;
      case "reconnect":
        void reconnectSelectedStream();
        break;
    }
  });
}

function canReconnect(): boolean {
  return store.authStatus === "authenticated"
    && store.workspaces.some((item) => item.id === store.activeWorkspaceId && item.status === "running");
}

export function reconnectNow(): void {
  void reconnectSelectedStream();
}

async function reconnectSelectedStream(): Promise<void> {
  const generation = selection.generation;
  if (!canReconnect() || stream.hasConnection() || recovery?.generation === generation
    || reconnectingGeneration === generation || store.sessionTransition) return;

  if (!currentSessionId()) {
    reconnectingGeneration = generation;
    try {
      await api.fetchSessions();
    } catch (err) {
      if (selection.isCurrent(generation) && err instanceof ApiClientError && err.status === 401) {
        handleUnauthorized();
        return;
      }
    } finally {
      if (reconnectingGeneration === generation) reconnectingGeneration = null;
    }
    if (selection.isCurrent(generation) && canReconnect()) openEventStream(null);
    return;
  }
  const target = currentTarget();
  const cursor = target && stream.cursorFor(target);
  if (!target || cursor === undefined) {
    await verifyAuthAndReconnect();
    return;
  }

  reconnectingGeneration = generation;
  const isCurrent = () => selection.isCurrent(generation) && isCurrentTarget(target)
    && canReconnect() && !stream.hasConnection() && recovery?.generation !== generation;
  try {
    // The state request exposes HTTP errors that EventSource does not report.
    const probe = await api.fetchState(target.session_id).then(
      (snapshot) => ({ snapshot }),
      (error: unknown) => ({ error }),
    );
    if (!isCurrent()) return;
    const current = stream.cursorFor(target);
    if (current === undefined) return;
    if (current !== cursor) {
      openEventStream(target, current, true);
    } else if ("snapshot" in probe) {
      const { snapshot } = probe;
      if (!isCurrentTarget(snapshotTarget(snapshot)) || snapshot.latest_seq < cursor) {
        await verifyAuthAndReconnect(snapshot);
      } else {
        openEventStream(target, cursor, true, snapshot);
      }
    } else if (probe.error instanceof ApiClientError && probe.error.status === 401) {
      handleUnauthorized();
    } else if (probe.error instanceof ApiClientError && probe.error.status === 404) {
      sessionEnded(target.session_id, false);
    } else {
      openEventStream(target, cursor, true, null);
    }
  } finally {
    if (reconnectingGeneration === generation) reconnectingGeneration = null;
  }
}

async function verifyAuthAndReconnect(snapshot?: ServerSnapshot): Promise<void> {
  if (!canReconnect()) return;
  const generation = selection.generation;
  if (store.sessionTransition) {
    deferredRecoveryGeneration = generation;
    return;
  }
  try {
    await recoverSelectedSession(snapshot);
  } catch (err) {
    if (!selection.isCurrent(generation)) return;
    setStore("connectionStatus", "disconnected");
    handleActionError(err);
  }
}

function finishSessionTransition(generation: number): void {
  if (!selection.isCurrent(generation)) return;
  setStore("sessionTransition", null);
  if (deferredRecoveryGeneration === generation) {
    deferredRecoveryGeneration = null;
    void verifyAuthAndReconnect();
  } else if (store.connectionStatus === "reconnecting" && !stream.hasConnection()) {
    void reconnectSelectedStream();
  }
}

async function activateSessionSnapshot(
  snapshot: ServerSnapshot,
  generation: number,
): Promise<void> {
  const sid = snapshot.session.id;
  const replaced = !isCurrentTarget(snapshotTarget(snapshot));
  if (!selection.commit(sid, generation)) return;
  resetStreamText();
  stream.stop();
  clearPendingSessionRequests();
  setStore(
    produce((s) => {
      if (replaced) {
        s.messages = [];
        s.nextBefore = null;
        s.childSessions = [];
      }
      if (s.sessionTransition?.kind === "create") s.sessionTransition.sessionId = sid;
      installSnapshot(s, snapshot);
      s.messageActionPending = null;
      s.retryBanner = null;
      s.compactionPreview = null;
    }),
  );
  const cachedTurns = new Map(store.messages.map((message) => [message.id, message.turn_end]));
  openEventStream(snapshotTarget(snapshot), snapshot.latest_seq);

  try {
    const [history] = await Promise.all([api.fetchSessionMessages(sid), refreshChildSessions()]);
    if (generation !== selection.generation) {
      return;
    }
    setStore(
      produce((s) => {
        const messages = new Map(
          (history.messages ?? []).map((row) => [row.id, normalizeHistoryMessage(row)]),
        );
        for (const live of s.messages) {
          if (!cachedTurns.has(live.id) || (live.turn_end && !cachedTurns.get(live.id))) {
            messages.set(live.id, live);
          }
        }
        const pending = s.sessionTransition?.pendingUserTurn;
        if (pending) {
          const user = messages.get(pending.id);
          if (user?.role === "user" && (pending.empty || agentActivityKind(user) === "message")) {
            user.turn_end = pending.end;
            user.turn_timing = pending.timing;
          }
        }
        s.messages = [...messages.values()];
        s.nextBefore = history.next_before ?? null;
      }),
    );
    cacheCurrentSession();
  } catch (err) {
    if (generation === selection.generation) {
      handleActionError(err);
    }
  }
}

function recoverSelectedSession(view?: ServerSnapshot): Promise<void> {
  const generation = selection.generation;
  if (recovery?.generation === generation) return recovery.promise;
  stream.reset(null, 0);
  const promise = (async () => {
    const snapshot = view ?? await selection.resolve(generation);
    if (snapshot === undefined) return;
    if (!snapshot) {
      const id = currentSessionId();
      if (id) sessionEnded(id, false);
      else showSessionList();
      return;
    }
    const sid = snapshot.session.id;
    const request = ++childListRequest;
    const [history, childrenResp] = await Promise.all([
      api.fetchSessionMessages(sid),
      api.fetchSessionChildren(sid).catch(() => ({ session_id: sid, children: [] })),
    ]);
    if (!selection.isCurrent(generation)) return;
    const changedInstance = !isCurrentTarget(snapshotTarget(snapshot));
    const installed = store.snapshot;
    if (!changedInstance && installed && installed.latest_seq > snapshot.latest_seq) {
      openEventStream(snapshotTarget(installed), installed.latest_seq, true);
      return;
    }
    selection.commit(sid, changedInstance ? selection.begin() : generation);
    resetStreamText();
    if (changedInstance) {
      clearPendingSessionRequests();
      resetOutputRate();
    }
    setStore(
      produce((s) => {
        if (changedInstance) {
          s.retryBanner = null;
          s.compactionPreview = null;
        }
        installSnapshot(s, snapshot);
        s.messageActionPending = null;
        s.messages = (history.messages ?? []).map(normalizeHistoryMessage);
        s.nextBefore = history.next_before ?? null;
        if (request === childListRequest) s.childSessions = childrenResp.children ?? [];
      }),
    );
    cacheCurrentSession();
    openEventStream(snapshotTarget(snapshot), snapshot.latest_seq);
  })();
  const pending = { generation, promise };
  recovery = pending;
  return promise.finally(() => {
    if (recovery === pending) recovery = null;
  });
}

async function reloadCurrentSessionData(): Promise<void> {
  const generation = selection.generation;
  const target = currentTarget();
  try {
    if (!target) return;
    const snapshot = await api.fetchState(target.session_id);
    if (!selection.isCurrent(generation) || !isCurrentTarget(target)) return;
    if (!isCurrentTarget(snapshotTarget(snapshot))) {
      await verifyAuthAndReconnect(snapshot);
      return;
    }
    const sid = snapshot.session.id;
    const request = ++childListRequest;
    const [history, childrenResp] = await Promise.all([
      api.fetchSessionMessages(sid),
      api.fetchSessionChildren(sid).catch(() => ({ session_id: sid, children: [] })),
    ]);
    if (!selection.isCurrent(generation) || !isCurrentTarget(target)) {
      return;
    }
    const cursor = stream.cursorFor(target) ?? store.snapshot?.latest_seq;
    if (cursor !== undefined && cursor > snapshot.latest_seq) return;
    resetStreamText();
    stream.advance(snapshot.latest_seq);
    setStore(
      produce((s) => {
        installSnapshot(s, snapshot);
        s.messageActionPending = null;
        s.messages = (history.messages ?? []).map(normalizeHistoryMessage);
        s.nextBefore = history.next_before ?? null;
        if (request === childListRequest) s.childSessions = childrenResp.children ?? [];
      }),
    );
    cacheCurrentSession();
  } catch (err) {
    if (generation === selection.generation) {
      if (err instanceof ApiClientError && err.status === 404) {
        await verifyAuthAndReconnect();
      } else {
        handleActionError(err);
      }
    }
  }
}

export function selectChildStream(id: string | undefined, receive: (output: ChildOutput) => void): boolean {
  const target = currentTarget();
  stream.selectChild(id && target ? { target, id, receive } : null);
  return !!target && stream.hasConnection() && stream.cursorFor(target) !== undefined;
}

export async function refreshChildSessions(): Promise<void> {
  if (store.authStatus !== "authenticated") return;
  const generation = selection.generation;
  const target = currentTarget();
  if (!target) return;
  try {
    const request = ++childListRequest;
    const resp = await api.fetchSessionChildren(target.session_id);
    if (request === childListRequest && selection.isCurrent(generation) && isCurrentTarget(target)) {
      setStore("childSessions", resp.children ?? []);
    }
  } catch {
    // Ignore transient child list errors
  }
}

function handleUnauthorized(): void {
  resetStreamText();
  stream.stop();
  releaseWakeLock();
  setWorkspaceScope(null);
  workspaceRevision += 1;
  inFlightWorkspaceIds.clear();
  selection.begin();
  deferredRecoveryGeneration = null;
  clearPendingSessionRequests();
  sessionCache.clear();
  lastDraftSessionId = undefined;
  setStore(
    produce((s) => {
      s.authStatus = "unauthenticated";
      s.connectionStatus = "disconnected";
      s.snapshot = null;
      s.attachedSkills = [];
      s.sessionTransition = null;
      s.messageActionPending = null;
      s.messages = [];
      s.nextBefore = null;
      s.sessions = [];
      s.loadingEarlier = false;
      s.retryBanner = null;
      s.workspaces = [];
      s.remoteClients = [];
      s.activeWorkspaceId = null;
      s.workspaceTransition = false;
      s.workspaceError = null;
    }),
  );
}

function handleInstanceError(target: SessionTarget, err: unknown): void {
  if (!isCurrentTarget(target)) return;
  if (err instanceof ApiClientError && err.code === "instance_changed") {
    void verifyAuthAndReconnect();
    return;
  }
  handleActionError(err);
}

function handleActionError(err: unknown): void {
  if (err instanceof ApiClientError) {
    if (err.status === 401) {
      handleUnauthorized();
      return;
    }
    setError(err.message, err.code);
    return;
  }
  setError(err instanceof Error ? err.message : t("store.unexpectedError"));
}

async function syncPushStatus(): Promise<void> {
  try {
    const vapid = await api.fetchVapidPublicKey();
    setStore("pushEnabled", vapid.enabled);
    if (!vapid.enabled || !("serviceWorker" in navigator) || !("PushManager" in window)) {
      setStore("pushSubscribed", false);
      return;
    }
    const reg = await navigator.serviceWorker.ready;
    const sub = await reg.pushManager.getSubscription();
    setStore("pushSubscribed", sub !== null);
  } catch {
    setStore("pushEnabled", false);
    setStore("pushSubscribed", false);
  }
}

function errorMessage(err: unknown): string {
  return err instanceof Error ? err.message : t("store.unexpectedError");
}

function applyWorkspaceScope(workspaceId: string): void {
  if (store.activeWorkspaceId !== workspaceId) lastDraftSessionId = undefined;
  const workspace = store.workspaces.find((item) => item.id === workspaceId);
  setWorkspaceScope(workspaceId, !!workspace?.remote_url);
  selection.useWorkspace(workspaceId);
  workspaceSelection.set(workspaceId);
}

function updateWorkspace(view: WorkspaceView): void {
  setStore(
    produce((s) => {
      const index = s.workspaces.findIndex((item) => item.id === view.id);
      if (index >= 0) s.workspaces[index] = view;
      else {
        s.workspaces.push(view);
        s.workspaces.sort((a, b) => a.path.localeCompare(b.path));
      }
    }),
  );
}

export function clearWorkspaceError(): void {
  setStore("workspaceError", null);
}

export async function refreshWorkspaces(): Promise<void> {
  if (store.authStatus !== "authenticated") return;
  const revision = workspaceRevision;
  try {
    const list = await api.fetchWorkspaces();
    if (revision !== workspaceRevision) return;
    setStore("remoteClients", reconcile(list.remote_clients ?? [], { key: "id" }));
    const previous = new Map(unwrap(store.workspaces).map((item) => [item.id, item]));
    setStore(
      "workspaces",
      reconcile(
        list.workspaces.map((item) =>
          inFlightWorkspaceIds.has(item.id) ? (previous.get(item.id) ?? item) : item,
        ),
        { key: "id" },
      ),
    );
  } catch {
    // Ignore background refresh failures
  }
}

function clearWorkspaceSessionSelection(workspaceId: string): void {
  try {
    window.sessionStorage.removeItem(`letcode.activeSessionId:${workspaceId}`);
  } catch {}
}

function pickWorkspace(
  list: WorkspacesResponse,
  preferred?: string | null,
): string | null {
  const exists = (id: string | null | undefined) =>
    !!id && list.workspaces.some((item) => item.id === id);
  if (exists(preferred)) return preferred ?? null;
  const stored = workspaceSelection.id;
  if (exists(stored)) return stored ?? null;
  if (exists(list.default_workspace_id)) return list.default_workspace_id;
  return list.workspaces[0]?.id ?? null;
}

interface WorkspaceLoadOptions {
  workspaceId?: string | null;
  sessionId?: string | null;
}

interface WorkspaceActivationOptions {
  sessionId?: string | null;
  workspace?: WorkspaceView;
}

async function activateWorkspace(
  workspaceId: string,
  revision: number,
  options: WorkspaceActivationOptions = {},
): Promise<boolean> {
  if (options.workspace) updateWorkspace(options.workspace);
  applyWorkspaceScope(workspaceId);
  setStore(
    produce((s) => {
      s.activeWorkspaceId = workspaceId;
      s.workspaceError = null;
    }),
  );

  let view = store.workspaces.find((item) => item.id === workspaceId);
  if (!view) {
    const message = t("workspace.missing");
    setStore("workspaceError", message);
    setError(message);
    return false;
  }

  if (view.status !== "running") {
    inFlightWorkspaceIds.add(workspaceId);
    updateWorkspace({ ...view, status: "starting", error: null });
    try {
      view = await api.startWorkspace(workspaceId);
    } catch (err) {
      inFlightWorkspaceIds.delete(workspaceId);
      if (revision !== workspaceRevision) return false;
      const message = errorMessage(err);
      updateWorkspace({
        ...(store.workspaces.find((item) => item.id === workspaceId) ?? view),
        status: "failed",
        error: message,
      });
      setStore("workspaceError", message);
      setError(message);
      return false;
    }
    inFlightWorkspaceIds.delete(workspaceId);
    if (revision !== workspaceRevision) return false;
    updateWorkspace(view);
    if (view.status === "failed") {
      const message = view.error || t("workspace.startFailed");
      setStore("workspaceError", message);
      setError(message);
      return false;
    }
  }

  const generation = selection.begin();
  const snapshot = await selection.resolve(generation, options.sessionId ?? undefined);
  if (revision !== workspaceRevision || !selection.isCurrent(generation)) return false;
  if (!snapshot) {
    const id = options.sessionId ?? currentSessionId();
    if (id) submissions.close(workspaceId, id);
    showSessionList();
    return true;
  }

  const sid = snapshot.session.id;
  const [history, childrenResp] = await Promise.all([
    api.fetchSessionMessages(sid),
    api.fetchSessionChildren(sid).catch(() => ({ session_id: sid, children: [] })),
  ]);
  if (revision !== workspaceRevision || !selection.isCurrent(generation)) return false;
  if (!selection.commit(sid, generation)) return false;

  setStore(
    produce((s) => {
      installSnapshot(s, snapshot);
      s.messageActionPending = null;
      s.messages = (history.messages ?? []).map(normalizeHistoryMessage);
      s.nextBefore = history.next_before ?? null;
      s.childSessions = childrenResp.children ?? [];
      s.retryBanner = null;
      s.compactionPreview = null;
    }),
  );
  cacheCurrentSession();
  openEventStream(snapshotTarget(snapshot), snapshot.latest_seq);
  return true;
}

async function loadAuthenticatedWorkspace(
  options: WorkspaceLoadOptions = {},
): Promise<void> {
  resetStreamText();
  const revision = ++workspaceRevision;
  const list = await api.fetchWorkspaces();
  if (revision !== workspaceRevision) return;
  setStore(
    produce((s) => {
      s.authStatus = "authenticated";
      s.authError = null;
      s.setupRequired = !!list.setup_required;
      s.workspaces = list.workspaces;
      s.remoteClients = list.remote_clients ?? [];
    }),
  );
  if (list.setup_required) return;

  const deepLink = options.workspaceId || options.sessionId ? options : pendingDeepLink;
  pendingDeepLink = null;
  if (deepLink?.workspaceId && !list.workspaces.some((item) => item.id === deepLink.workspaceId)) {
    setError(t("workspace.missing"));
  }
  const workspaceId = pickWorkspace(list, deepLink?.workspaceId);
  if (!workspaceId) {
    setStore("workspaceError", t("workspace.empty"));
    return;
  }

  setStore("workspaceTransition", true);
  try {
    await activateWorkspace(workspaceId, revision, {
      sessionId: deepLink?.sessionId,
      workspace: list.workspaces.find((item) => item.id === workspaceId),
    });
  } catch (err) {
    if (revision !== workspaceRevision) return;
    if (err instanceof ApiClientError && err.status === 401) throw err;
    setStore("workspaceError", errorMessage(err));
  } finally {
    if (revision === workspaceRevision) {
      setStore("workspaceTransition", false);
    }
  }
  void syncPushStatus();
}

async function acquireWakeLock(): Promise<void> {
  if (
    wakeLockSentinel ||
    document.hidden ||
    !("wakeLock" in navigator) ||
    store.snapshot?.session.status !== "running"
  ) {
    return;
  }
  try {
    const sentinel = await navigator.wakeLock.request("screen");
    wakeLockSentinel = sentinel;
    sentinel.addEventListener("release", () => {
      if (wakeLockSentinel === sentinel) {
        wakeLockSentinel = null;
      }
    });
  } catch {
    // Ignore unsupported or low-power wake lock rejection
  }
}

function releaseWakeLock(): void {
  if (wakeLockSentinel) {
    const sentinel = wakeLockSentinel;
    wakeLockSentinel = null;
    void sentinel.release().catch(() => undefined);
  }
}

function bindGlobalListeners(): void {
  if (listenersBound) {
    return;
  }
  listenersBound = true;

  createEffect(() => {
    const running =
      store.authStatus === "authenticated" &&
      store.snapshot?.session.status === "running";
    if (running) {
      void acquireWakeLock();
    } else {
      releaseWakeLock();
    }
  });

  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && store.authStatus === "authenticated") {
      if (store.snapshot?.session.status === "running") {
        void acquireWakeLock();
      }
      if (!stream.hasConnection()) {
        stream.resetBackoff();
        void reconnectSelectedStream();
      }
    } else if (document.hidden) {
      releaseWakeLock();
    }
  });

  window.addEventListener("online", () => {
    if (!stream.hasConnection()) {
      stream.resetBackoff();
      void reconnectSelectedStream();
    }
  });
}

export async function initApp(): Promise<void> {
  bindGlobalListeners();
  const url = new URL(window.location.href);
  const pairCode = url.pathname === "/pair" ? url.searchParams.get("code") : null;
  const workspaceParam = url.searchParams.get("workspace_id");
  const sessionParam = url.searchParams.get("session_id");
  const deepLinkOptions = {
    workspaceId: workspaceParam,
    sessionId: sessionParam,
  };
  if (workspaceParam || sessionParam) {
    pendingDeepLink = deepLinkOptions;
  }

  if (url.pathname === "/pair") {
    window.history.replaceState({}, "", "/");
  } else if (workspaceParam || sessionParam) {
    url.searchParams.delete("workspace_id");
    url.searchParams.delete("session_id");
    window.history.replaceState(
      {},
      "",
      `${url.pathname}${url.search}${url.hash}`,
    );
  }

  if (pairCode) {
    try {
      await api.pairWithCode(pairCode);
      await loadAuthenticatedWorkspace(deepLinkOptions);
      return;
    } catch (err) {
      setStore(
        produce((s) => {
          s.authStatus = "unauthenticated";
          s.authError =
            err instanceof ApiClientError
              ? err.message
              : t("store.pairFailed");
        }),
      );
      return;
    }
  }

  try {
    setStore("authConnectionFailed", false);
    await loadAuthenticatedWorkspace(deepLinkOptions);
  } catch (err) {
    if (err instanceof ApiClientError && err.status === 401) {
      setStore(
        produce((s) => {
          s.authStatus = "unauthenticated";
          s.authConnectionFailed = false;
        }),
      );
    } else {
      setStore(
        produce((s) => {
          s.authStatus = "unauthenticated";
          s.authConnectionFailed = true;
          s.authError =
            err instanceof Error ? err.message : t("store.connectFailed");
        }),
      );
    }
  }
}

export function clearAuthError(): void {
  setStore("authError", null);
}

export async function retryInitConnection(): Promise<void> {
  setStore(
    produce((s) => {
      s.authStatus = "checking";
      s.authError = null;
      s.authConnectionFailed = false;
    }),
  );
  await initApp();
}

export async function login(token: string): Promise<boolean> {
  setStore(
    produce((s) => {
      s.authError = null;
      s.authConnectionFailed = false;
    }),
  );
  try {
    await api.loginWithToken(token.trim());
    await loadAuthenticatedWorkspace();
    return true;
  } catch (err) {
    setStore(
      "authError",
      err instanceof ApiClientError ? err.message : t("store.authFailed"),
    );
    return false;
  }
}

export async function completeSetup(input: SetupRequest): Promise<string | null> {
  try {
    await api.completeSetup(input);
    await loadAuthenticatedWorkspace();
    return null;
  } catch (err) {
    if (err instanceof ApiClientError && err.status === 401) handleUnauthorized();
    return errorMessage(err);
  }
}

export async function logout(): Promise<void> {
  try {
    await api.logout();
  } catch {
    // Proceed with local cleanup even if request fails
  }
  submissions.clear();
  composerDrafts.clearAll();
  handleUnauthorized();
}

export async function switchWorkspace(workspaceId: string): Promise<void> {
  if (workspaceId === store.activeWorkspaceId) return;
  if (!store.workspaces.some((item) => item.id === workspaceId)) return;

  const revision = ++workspaceRevision;
  resetStreamText();
  stream.stop();
  clearPendingSessionRequests();
  sessionCache.clear();
  applyWorkspaceScope(workspaceId);
  setStore(
    produce((s) => {
      s.activeWorkspaceId = workspaceId;
      s.workspaceTransition = true;
      s.workspaceError = null;
      s.snapshot = null;
      s.attachedSkills = [];
      s.messages = [];
      s.nextBefore = null;
      s.sessions = [];
      s.childSessions = [];
      s.sessionTransition = null;
      s.messageActionPending = null;
      s.retryBanner = null;
      s.compactionPreview = null;
      s.loadingEarlier = false;
      s.connectionStatus = "disconnected";
    }),
  );

  try {
    await activateWorkspace(workspaceId, revision);
  } catch (err) {
    if (revision !== workspaceRevision) return;
    if (err instanceof ApiClientError && err.status === 401) {
      handleUnauthorized();
      return;
    }
    setStore("workspaceError", errorMessage(err));
    setError(errorMessage(err));
  } finally {
    if (revision === workspaceRevision) {
      setStore("workspaceTransition", false);
    }
  }
}

export async function startActiveWorkspace(): Promise<void> {
  const workspaceId = store.activeWorkspaceId;
  if (!workspaceId) return;

  const revision = ++workspaceRevision;
  resetStreamText();
  stream.stop();
  clearPendingSessionRequests();
  setStore(
    produce((s) => {
      s.workspaceTransition = true;
      s.workspaceError = null;
      s.attachedSkills = [];
    }),
  );

  try {
    await activateWorkspace(workspaceId, revision);
  } catch (err) {
    if (revision !== workspaceRevision) return;
    if (err instanceof ApiClientError && err.status === 401) {
      handleUnauthorized();
      return;
    }
    setStore("workspaceError", errorMessage(err));
    setError(errorMessage(err));
  } finally {
    if (revision === workspaceRevision) {
      setStore("workspaceTransition", false);
    }
  }
}

export async function stopWorkspace(workspaceId: string): Promise<boolean> {
  const view = store.workspaces.find((item) => item.id === workspaceId);
  if (!view || inFlightWorkspaceIds.has(workspaceId)) return false;
  const previousStatus = view.status;
  const previousError = view.error ?? null;
  inFlightWorkspaceIds.add(workspaceId);
  updateWorkspace({ ...view, status: "stopping", error: null });
  try {
    await api.stopWorkspace(workspaceId, !!view.remote_workspace_id);
  } catch (err) {
    inFlightWorkspaceIds.delete(workspaceId);
    updateWorkspace({ ...view, status: previousStatus, error: previousError });
    setStore("workspaceError", errorMessage(err));
    handleActionError(err);
    return false;
  }
  inFlightWorkspaceIds.delete(workspaceId);

  submissions.stop(workspaceId);
  composerDrafts.clearWorkspaceAttachments(workspaceId);
  updateWorkspace({ ...view, status: "stopped", error: null });
  if (store.activeWorkspaceId === workspaceId) {
    workspaceRevision += 1;
    selection.begin();
    deferredRecoveryGeneration = null;
    resetStreamText();
    stream.stop();
    clearPendingSessionRequests();
    sessionCache.clear();
    setStore(
      produce((s) => {
        s.snapshot = null;
        s.attachedSkills = [];
        s.messages = [];
        s.nextBefore = null;
        s.sessions = [];
        s.childSessions = [];
        s.sessionTransition = null;
        s.messageActionPending = null;
        s.retryBanner = null;
        s.compactionPreview = null;
        s.loadingEarlier = false;
        s.connectionStatus = "disconnected";
      }),
    );
  }
  return true;
}

export async function restartWorkspace(workspaceId: string): Promise<boolean> {
  const stopped = await stopWorkspace(workspaceId);
  if (!stopped) return false;
  if (store.activeWorkspaceId === workspaceId) {
    await startActiveWorkspace();
    return store.workspaces.find((item) => item.id === workspaceId)?.status === "running";
  }
  const view = store.workspaces.find((item) => item.id === workspaceId);
  if (!view) return false;
  inFlightWorkspaceIds.add(workspaceId);
  updateWorkspace({ ...view, status: "starting", error: null });
  try {
    const started = await api.startWorkspace(workspaceId);
    inFlightWorkspaceIds.delete(workspaceId);
    updateWorkspace(started);
    if (started.status === "failed") {
      const message = started.error || t("workspace.startFailed");
      setError(message);
      return false;
    }
    return started.status === "running";
  } catch (err) {
    inFlightWorkspaceIds.delete(workspaceId);
    const message = errorMessage(err);
    updateWorkspace({ ...view, status: "failed", error: message });
    setError(message);
    return false;
  }
}

export async function removeWorkspace(workspaceId: string): Promise<boolean> {
  const view = store.workspaces.find((item) => item.id === workspaceId);
  if (!view) return false;
  try {
    await api.removeWorkspace(workspaceId, !!view.remote_workspace_id);
  } catch (err) {
    setStore("workspaceError", errorMessage(err));
    handleActionError(err);
    return false;
  }

  return replaceWorkspaces(store.workspaces.filter((item) => item.id !== workspaceId));
}

async function replaceWorkspaces(remaining: WorkspaceView[]): Promise<boolean> {
  const ids = new Set(remaining.map((item) => item.id));
  for (const item of store.workspaces) {
    if (!ids.has(item.id)) {
      clearWorkspaceSessionSelection(item.id);
      submissions.clear(item.id);
      composerDrafts.clearWorkspace(item.id);
    }
  }
  if (!store.activeWorkspaceId || ids.has(store.activeWorkspaceId)) {
    setStore("workspaces", reconcile(remaining, { key: "id" }));
    return true;
  }

  workspaceRevision += 1;
  selection.begin();
  deferredRecoveryGeneration = null;
  resetStreamText();
  stream.stop();
  clearPendingSessionRequests();
  sessionCache.clear();
  setWorkspaceScope(null);
  selection.useWorkspace(null);
  workspaceSelection.set(null);

  const nextRunning = remaining.find((item) => item.status === "running");
  setStore(
    produce((s) => {
      s.workspaces = remaining;
      s.activeWorkspaceId = null;
      s.workspaceTransition = false;
      s.workspaceError = null;
      s.snapshot = null;
      s.attachedSkills = [];
      s.messages = [];
      s.nextBefore = null;
      s.sessions = [];
      s.childSessions = [];
      s.sessionTransition = null;
      s.messageActionPending = null;
      s.retryBanner = null;
      s.compactionPreview = null;
      s.loadingEarlier = false;
      s.connectionStatus = "disconnected";
    }),
  );

  if (nextRunning) await switchWorkspace(nextRunning.id);
  return true;
}

export async function openWorkspace(path: string, clientId?: string): Promise<boolean> {
  const target = path.trim();
  if (!target) return false;
  setStore("workspaceError", null);
  try {
    const view = await api.registerWorkspace(target, clientId);
    updateWorkspace(view);
    if (view.id === store.activeWorkspaceId) await startActiveWorkspace();
    else await switchWorkspace(view.id);
    return true;
  } catch (err) {
    setStore("workspaceError", errorMessage(err));
    return false;
  }
}

export async function openRemoteWorkspace(
  payload: ConnectRemoteWorkspaceRequest,
): Promise<boolean> {
  return updateRemoteClient(() => api.connectRemoteClient(payload));
}

export function syncRemoteClient(id: string): Promise<boolean> {
  return updateRemoteClient(() => api.syncRemoteClient(id));
}

export function disconnectRemoteClient(id: string): Promise<boolean> {
  return updateRemoteClient(() => api.disconnectRemoteClient(id));
}

async function updateRemoteClient(
  action: () => Promise<unknown>,
): Promise<boolean> {
  setStore("workspaceError", null);
  try {
    await action();
    const list = await api.fetchWorkspaces();
    setStore("remoteClients", reconcile(list.remote_clients ?? [], { key: "id" }));
    return await replaceWorkspaces(list.workspaces);
  } catch (err) {
    setStore("workspaceError", errorMessage(err));
    return false;
  }
}

export async function loadEarlierMessages(): Promise<void> {
  const before = store.nextBefore;
  if (before === null || store.loadingEarlier) {
    return;
  }
  const generation = selection.generation;
  const target = currentTarget();
  if (!target) return;
  setStore("loadingEarlier", true);
  try {
    const resp = await api.fetchSessionMessages(target.session_id, before);
    if (!selection.isCurrent(generation) || !isCurrentTarget(target)) return;
    setStore(
      produce((s) => {
        const existingIds = new Set(s.messages.map((m) => m.id));
        const older = (resp.messages ?? [])
          .map(normalizeHistoryMessage)
          .filter((m) => !existingIds.has(m.id));
        s.messages = [...older, ...s.messages];
        s.nextBefore = resp.next_before ?? null;
      }),
    );
    cacheCurrentSession();
  } catch (err) {
    if (isCurrentTarget(target)) handleActionError(err);
  } finally {
    if (isCurrentTarget(target)) setStore("loadingEarlier", false);
  }
}

function generateSubmissionId(): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
    crypto.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i++) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  bytes[6] = (bytes[6] & 0x0f) | 0x40;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

export function setAttachedSkills(skills: string[], historySkills?: HistorySkills | null): void {
  setStore("attachedSkills", skills);
  composerDrafts.patch(currentDraftKey(), historySkills === undefined
    ? { skills }
    : { skills, historySkills: historySkills ?? undefined });
}

export function attachSkill(name: string): boolean {
  const trimmed = name.trim();
  if (!trimmed || store.attachedSkills.includes(trimmed)) {
    return false;
  }
  setAttachedSkills([...store.attachedSkills, trimmed]);
  return true;
}

export function detachSkill(name: string): void {
  setAttachedSkills(store.attachedSkills.filter((item) => item !== name));
}

export function clearAttachedSkills(): void {
  setAttachedSkills([]);
}

export function unsentMessages(): UnsentMessage[] {
  return submissions.unsent().filter(({ target, workspace }) =>
    workspace === store.activeWorkspaceId && target.session_id === store.snapshot?.session.id);
}

export const discardUnsent = submissions.discard;

export function takeUnsent(item: UnsentMessage) {
  if (item.message.kind !== "prompt" || !unsentMessages().includes(item)) return;
  if (submissions.take(item)) return item.message;
}

export function sendPrompt(
  text: string,
  attachments: ComposerAttachment[],
  selectedSkills: string[] = [],
  historySkills?: HistorySkills,
  restore?: () => boolean,
): Promise<boolean> {
  const target = currentTarget();
  const workspace = store.activeWorkspaceId;
  if (!target || !workspace) return Promise.resolve(false);
  const generation = selection.generation;
  return submissions.submit({
    id: generateSubmissionId(),
    target,
    workspace,
    message: {
      kind: "prompt",
      text,
      attachments: attachments.map((item) => ({ ...item })),
      skills: [...selectedSkills],
      historySkills: historySkills && { entry_id: historySkills.entry_id, names: [...historySkills.names] },
    },
  }, () => {
    if (!selection.isCurrent(generation) || store.sessionTransition || !restore) return false;
    const key = currentDraftKey();
    const draft = composerDrafts.get(key);
    if (draft.text || draft.skills.length || draft.shellMode || composerDrafts.getAttachments(key).length) return false;
    return restore();
  });
}

export async function runShell(command: string): Promise<boolean> {
  const target = currentTarget();
  if (!target) return false;
  try {
    await api.runShell(`shell-${generateSubmissionId()}`, command, target);
    return isCurrentTarget(target);
  } catch (err) {
    handleInstanceError(target, err);
    return false;
  }
}

async function sendControl(action: (target: SessionTarget) => Promise<void>): Promise<void> {
  const target = currentTarget();
  if (!target) return;
  try {
    await action(target);
  } catch (err) {
    handleInstanceError(target, err);
  }
}

export function cancelShell(id: string): Promise<void> {
  return sendControl((target) => api.cancelShell(id, target));
}

export function canActOnMessage(messageId: string): boolean {
  return store.authStatus === "authenticated"
    && store.snapshot?.session.status === "idle"
    && !store.sessionTransition
    && !store.messageActionPending
    && /^seq-\d+$/.test(messageId)
    && store.messages.some((message) => message.id === messageId && message.role === "user");
}

async function submitHistory(message: HistoryRetry): Promise<boolean> {
  const target = currentTarget();
  const workspace = store.activeWorkspaceId;
  if (!target || !workspace) return false;
  const id = generateSubmissionId();
  setStore("messageActionPending", id);
  const accepted = await submissions.submit({ id, target, workspace, message });
  if (!accepted && store.messageActionPending === id) setStore("messageActionPending", null);
  return accepted && isCurrentTarget(target);
}

export async function retryMessage(messageId: string, text?: string): Promise<boolean> {
  if (!canActOnMessage(messageId)) return false;
  const original = store.messages.find((message) => message.id === messageId)!.text;
  return submitHistory({ kind: "retry", messageId, text, original });
}

export async function retryUnsent(item: UnsentMessage): Promise<boolean> {
  if (item.message.kind !== "retry" || !unsentMessages().includes(item)
    || store.snapshot?.session.status !== "idle" || store.sessionTransition || store.messageActionPending) return false;
  if (!submissions.take(item)) return false;
  return submitHistory(item.message);
}

export async function selectHistoryEntry(sessionId: string, entryId: string) {
  const target = currentTarget();
  if (target?.session_id !== sessionId || store.sessionTransition) return null;
  try {
    const result = await api.selectHistoryEntry(target, entryId);
    if (!isCurrentTarget(target) || store.sessionTransition || result.session_id !== sessionId) return null;
    return result.draft ? { ...result.draft, entry_id: entryId } : null;
  } catch (err) {
    if (!isCurrentTarget(target)) return null;
    if (err instanceof ApiClientError && err.code === "instance_changed") void verifyAuthAndReconnect();
    throw err;
  }
}

export async function continueFromMessage(messageId: string): Promise<boolean> {
  const target = currentTarget();
  if (!target || !canActOnMessage(messageId)) return false;
  const requestId = generateSubmissionId();
  setStore("messageActionPending", requestId);
  try {
    await api.navigateHistory(target, messageId.replace(/^seq-/, "entry-"));
    return isCurrentTarget(target);
  } catch (err) {
    if (store.messageActionPending === requestId) setStore("messageActionPending", null);
    handleInstanceError(target, err);
    return false;
  }
}

export async function cancelPrompt(
  submissionId: string,
  onEdit?: (prompt: QueuedPromptView) => void,
): Promise<boolean> {
  const target = currentTarget();
  if (!target) return false;
  const generation = selection.generation;
  if (onEdit) {
    pendingQueueEdits.set(submissionId, (prompt) => {
      if (selection.isCurrent(generation) && isCurrentTarget(target)) onEdit(prompt);
    });
  }
  try {
    await api.cancelQueuedPrompt(submissionId, target);
    return isCurrentTarget(target);
  } catch (err) {
    if (selection.isCurrent(generation) && isCurrentTarget(target)) {
      pendingQueueEdits.delete(submissionId);
      handleInstanceError(target, err);
    }
    return false;
  }
}

export function interrupt(): Promise<void> {
  return sendControl(api.interruptTurn);
}

export function resolvePermission(
  requestId: string,
  decision: PermissionDecisionKind,
): Promise<void> {
  return sendControl(() => api.respondPermission(requestId, decision));
}

export function submitQuestion(requestId: string, answers: string[][]): Promise<void> {
  return sendControl(() => api.answerQuestion(requestId, answers));
}

export function dismissQuestion(requestId: string, reason?: string): Promise<void> {
  return sendControl(() => api.cancelQuestion(requestId, reason));
}

export async function startNewSession(): Promise<void> {
  if (store.sessionTransition || store.workspaceTransition || !canReconnect()) return;
  const generation = selection.begin();
  setStore("messageActionPending", null);
  setStore("sessionTransition", { kind: "create" });
  try {
    const draftId = currentDraftId() ?? lastDraftSessionId;
    if (draftId) {
      const list = await api.fetchSessions(draftId);
      if (generation !== selection.generation) return;
      if (list.sessions.some((item) => item.id === draftId && item.is_empty_draft)) {
        if (draftId === currentSessionId()) return;
        const resumed = await api.resumeSession(draftId);
        if (generation === selection.generation && resumed?.snapshot) {
          await activateSessionSnapshot(resumed.snapshot, generation);
        }
        return;
      }
    }
    const settings = store.snapshot ? sessionSettingsToInherit(store.snapshot.settings) : undefined;
    const activated = await api.createSession(settings);
    if (generation !== selection.generation) return;
    if (activated?.snapshot) {
      lastDraftSessionId = activated.session_id;
      await activateSessionSnapshot(activated.snapshot, generation);
    }
  } catch (err) {
    if (generation === selection.generation) {
      handleActionError(err);
    }
  } finally {
    finishSessionTransition(generation);
  }
}

export async function switchSession(sessionId: string): Promise<void> {
  if (sessionId === currentSessionId()) {
    return;
  }
  lastDraftSessionId = currentDraftId() ?? lastDraftSessionId;
  if (!store.sessionTransition && store.snapshot && sessionCache.has(store.snapshot.session.id)) {
    cacheCurrentSession();
  }
  const generation = selection.begin();
  setStore("messageActionPending", null);
  setStore("sessionTransition", { kind: "switch", sessionId });
  stream.stop();
  if (!restoreCachedSession(sessionId)) {
    stream.reset(null, 0);
    setStore(
      produce((s) => {
        s.messages = [];
        s.nextBefore = null;
        s.childSessions = [];
        if (s.snapshot) {
          s.snapshot.active_turn = null;
        }
      }),
    );
  }
  try {
    const activated = await api.resumeSession(sessionId);
    if (selection.isCurrent(generation) && activated?.snapshot) {
      await activateSessionSnapshot(activated.snapshot, generation);
    }
  } catch (err) {
    if (!selection.isCurrent(generation)) return;
    handleActionError(err);
    if (!canReconnect()) return;
    if (err instanceof ApiClientError && err.status === 404) {
      sessionEnded(sessionId, false);
      if (selection.isCurrent(generation)) showSessionList();
    } else if (!currentSessionId()) {
      openEventStream(null);
    } else {
      setStore("connectionStatus", "reconnecting");
    }
  } finally {
    finishSessionTransition(generation);
  }
}

export async function renameSession(
  sessionId: string,
  title: string,
): Promise<boolean> {
  const target = currentTarget();
  if (target?.session_id !== sessionId) return false;
  try {
    await api.renameSession(target, title);
    if (!isCurrentTarget(target)) return false;
    setStore(
      produce((s) => {
        const target = s.sessions.find((item) => item.id === sessionId);
        if (target) {
          target.title = title;
        }
        if (s.snapshot?.session.id === sessionId) {
          s.snapshot.session.title = title;
        }
      }),
    );
    return true;
  } catch (err) {
    handleInstanceError(target, err);
    return false;
  }
}

export async function closeSession(): Promise<void> {
  const target = currentTarget();
  if (!target || store.sessionTransition) return;
  const generation = selection.begin();
  setStore("sessionTransition", { kind: "close", sessionId: target.session_id });
  try {
    await api.closeSession(target);
    if (selection.isCurrent(generation) && isCurrentTarget(target)) sessionEnded(target.session_id, false);
  } catch (err) {
    if (!selection.isCurrent(generation)) return;
    if (err instanceof ApiClientError && err.status === 404) sessionEnded(target.session_id, false);
    else handleInstanceError(target, err);
  } finally {
    finishSessionTransition(generation);
  }
}

export async function removeSession(sessionId: string): Promise<boolean> {
  const workspaceId = store.activeWorkspaceId;
  try {
    await api.deleteSession(sessionId);
    if (workspaceId !== store.activeWorkspaceId) {
      if (workspaceId) submissions.clear(workspaceId, sessionId);
      composerDrafts.clearSession(workspaceId, sessionId);
    } else {
      sessionEnded(sessionId, true);
      showNotice(t("sidebar.deletedNotice"));
    }
    return true;
  } catch (err) {
    if (workspaceId === store.activeWorkspaceId) handleActionError(err);
    return false;
  }
}

async function navigateTurn(action: (target: SessionTarget) => Promise<void>): Promise<void> {
  const generation = selection.generation;
  await sendControl(async (target) => {
    await action(target);
    if (selection.isCurrent(generation) && isCurrentTarget(target)) await reloadCurrentSessionData();
  });
}

export function undo(): Promise<void> {
  return navigateTurn(api.undoTurn);
}

export function redo(): Promise<void> {
  return navigateTurn(api.redoTurn);
}

export function compact(): Promise<void> {
  return sendControl(api.compactSession);
}

export async function patchSettings(patch: UpdateSettingsRequest): Promise<boolean> {
  const target = currentTarget();
  if (!target || !store.snapshot) return false;
  const keys = Object.keys(patch)
    .filter((key) => key !== "session_id")
    .map((key) => key === "toggle_mcp_server" ? `mcp:${patch.toggle_mcp_server}` : key);
  pendingSettingsRequests.add(keys);
  syncSettingsPending();

  const run = async (): Promise<boolean> => {
    try {
      if (!isCurrentTarget(target)) return false;
      await api.updateSettings(patch, target);
      return isCurrentTarget(target);
    } catch (err) {
      handleInstanceError(target, err);
      return false;
    } finally {
      pendingSettingsRequests.delete(keys);
      syncSettingsPending();
    }
  };

  const result = settingsQueue.then(run);
  settingsQueue = result.then(() => undefined);
  return result;
}

export async function toggleRedact(): Promise<boolean> {
  const next = !(store.snapshot?.settings.redact_enabled ?? false);
  const ok = await patchSettings({ redact_enabled: next });
  if (ok) {
    showNotice(t("settings.redactSavedNotice"));
  }
  return ok;
}

export async function setFakeClient(client: string | null): Promise<boolean> {
  const ok = await patchSettings({ fake_client: client });
  if (ok) {
    showNotice(
      client
        ? t("settings.fakeSetNotice", { client })
        : t("settings.fakeOffNotice"),
    );
  }
  return ok;
}

export async function toggleMcpServer(name: string): Promise<boolean> {
  return patchSettings({ toggle_mcp_server: name });
}

function urlBase64ToUint8Array(base64String: string): Uint8Array<ArrayBuffer> {
  const padding = "=".repeat((4 - (base64String.length % 4)) % 4);
  const base64 = (base64String + padding).replaceAll("-", "+").replaceAll("_", "/");
  const raw = window.atob(base64);
  const buffer = new ArrayBuffer(raw.length);
  const out = new Uint8Array(buffer);
  for (let i = 0; i < raw.length; i++) {
    out[i] = raw.charCodeAt(i);
  }
  return out;
}

function arrayBufferToBase64Url(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return window
    .btoa(binary)
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");
}

export async function togglePushSubscription(): Promise<void> {
  if (!("serviceWorker" in navigator) || !("PushManager" in window)) {
    setError(t("store.pushUnsupported"));
    return;
  }
  setStore("pushBusy", true);
  try {
    const reg = await navigator.serviceWorker.ready;
    const existing = await reg.pushManager.getSubscription();
    if (existing) {
      await api.unsubscribePush(existing.endpoint);
      await existing.unsubscribe();
      setStore("pushSubscribed", false);
      return;
    }

    const vapid = await api.fetchVapidPublicKey();
    if (!vapid.enabled || !vapid.public_key) {
      setError(t("store.pushServerDisabled"));
      return;
    }

    if ("Notification" in window && Notification.permission === "default") {
      const perm = await Notification.requestPermission();
      if (perm !== "granted") {
        setError(t("store.pushDenied"));
        return;
      }
    } else if ("Notification" in window && Notification.permission === "denied") {
      setError(t("store.pushBlocked"));
      return;
    }

    const sub = await reg.pushManager.subscribe({
      userVisibleOnly: true,
      applicationServerKey: urlBase64ToUint8Array(vapid.public_key),
    });
    const p256dh = sub.getKey("p256dh");
    const auth = sub.getKey("auth");
    if (!p256dh || !auth) {
      throw new Error(t("store.pushMissingKeys"));
    }
    await api.subscribePush({
      endpoint: sub.endpoint,
      keys: {
        p256dh: arrayBufferToBase64Url(p256dh),
        auth: arrayBufferToBase64Url(auth),
      },
    });
    setStore("pushSubscribed", true);
  } catch (err) {
    handleActionError(err);
  } finally {
    setStore("pushBusy", false);
  }
}
