import assert from "node:assert/strict";
import { beforeEach, afterEach, test } from "node:test";
import { createRoot } from "solid-js";
import { timelineRows } from "../src/components/timelineRows.ts";
import { filterHistoryRows } from "../src/components/reasoning.ts";
import { queueRows } from "../src/session/queue.ts";
import { ComposerDraftStore, composerDraftKey, composerDrafts } from "../src/composerDrafts.ts";
import { hasComposerInput, historyDraftSnapshot } from "../src/components/composerEdit.ts";

const saved = new Map([["letcode.activeSessionId:ws1", "A"]]);
const windowListeners = new Map();
const documentListeners = new Map();
const storage = {
  get length() { return saved.size; },
  key: (index) => [...saved.keys()][index] ?? null,
  getItem: (key) => saved.get(key) ?? null,
  setItem: (key, value) => saved.set(key, value),
  removeItem: (key) => saved.delete(key),
};

globalThis.window = {
  sessionStorage: storage,
  localStorage: storage,
  location: { href: "http://localhost/" },
  history: { replaceState() {} },
  addEventListener(name, listener) { windowListeners.set(name, listener); },
  matchMedia: () => ({ matches: true }),
  setTimeout,
  clearTimeout,
};
globalThis.document = {
  hidden: false,
  addEventListener(name, listener) { documentListeners.set(name, listener); },
};

class FakeEventSource {
  static all = [];
  listeners = new Map();
  closed = false;
  constructor(url) {
    this.url = new URL(url, "http://localhost");
    FakeEventSource.all.push(this);
    queueMicrotask(() => {
      this.emit("session_list", {
        sessions: [...snapshots.keys()].map((id) => ({ id, active: true, is_empty_draft: true })),
      });
    });
  }
  addEventListener(name, listener) { this.listeners.set(name, listener); }
  close() { this.closed = true; }
  emit(name, payload) {
    const instance_id = this.url.searchParams.get("instance_id");
    const data = name === "session_list" || name === "session_status_changed"
      ? payload : { instance_id, ...payload };
    this.listeners.get(name)?.({ data: JSON.stringify(data) });
  }
}
globalThis.EventSource = FakeEventSource;

let override;
let calls;
let snapshots;
let defaultId;
const makeSnapshot = (id, seq, settings = {}, instance_id = `run-${id}`) => ({
  instance_id,
  latest_seq: seq,
  session: { id, title: id, status: "idle" },
  settings: {
    model_id: "openai/gpt-5",
    model_label: "GPT-5",
    reasoning_effort: "medium",
    permission_mode: "default",
    fast_mode: null,
    fake_client: null,
    redact_enabled: false,
    mcp_servers: [],
    models: [],
    ...settings,
  },
  active_turn: null,
  pending_queue: [],
  queued_prompts: [],
  shells: [],
  pending_permissions: [],
  pending_questions: [],
  tasks: [],
  todos: [],
  token_usage: null,
});
const missing = () => Response.json({ error: { message: "missing" } }, { status: 404 });

globalThis.fetch = async (path, init) => {
  const rawUrl = new URL(path, "http://localhost");
  calls?.push(path);
  const url = new URL(rawUrl);
  const workspacePrefix = /^\/w\/(?:ws1|ws2)(?=\/)/.exec(url.pathname)?.[0];
  if (workspacePrefix) {
    url.pathname = url.pathname.slice(workspacePrefix.length);
  }
  const custom = override?.(url, init);
  if (custom !== undefined) return custom;
  if (url.pathname === "/v1/workspaces") {
    return Response.json({
      default_workspace_id: "ws1",
      workspaces: [
        { id: "ws1", name: "ws1", path: "/tmp/ws1", status: "running" },
        { id: "ws2", name: "ws2", path: "/tmp/ws2", status: "stopped" },
      ],
    });
  }
  if (url.pathname.startsWith("/v1/auth/")) return new Response(null, { status: 204 });
  if (url.pathname.startsWith("/v1/workspaces/") && init?.method === "DELETE") {
    return new Response(null, { status: 204 });
  }
  if (url.pathname === "/v1/state") {
    const id = url.searchParams.get("session_id") ?? defaultId;
    return snapshots.has(id) ? Response.json(snapshots.get(id)) : missing();
  }
  if (url.pathname.endsWith("/resume")) {
    const id = url.pathname.split("/")[3];
    return snapshots.has(id) ? Response.json({ session_id: id, instance_id: snapshots.get(id).instance_id, snapshot: snapshots.get(id) }) : missing();
  }
  if (url.pathname.endsWith("/messages")) return Response.json({ messages: [], next_before: null });
  if (url.pathname.endsWith("/children")) return Response.json({ children: [] });
  if (url.pathname === "/v1/shells") {
    return init?.method === "POST"
      ? new Response(null, { status: 202 })
      : Response.json({ session_id: "A", shells: [] });
  }
  if (url.pathname.startsWith("/v1/shells/") && init?.method === "DELETE") {
    return new Response(null, { status: 202 });
  }
  if (url.pathname === "/v1/sessions") {
    return Response.json({ sessions: [...snapshots.keys()].map((id) => ({ id, is_empty_draft: true })) });
  }
  throw new Error(`Unexpected request ${path}`);
};

let app;
let dispose;
let instance = 0;
const latestSource = () => FakeEventSource.all.at(-1);
const tick = () => new Promise((resolve) => setImmediate(resolve));
async function until(predicate) {
  for (let i = 0; i < 50; i += 1) {
    if (predicate()) return;
    await tick();
  }
  assert.ok(predicate(), "expected asynchronous state transition");
}
function deferred() {
  let resolve;
  const promise = new Promise((done) => { resolve = done; });
  return { promise, resolve };
}

beforeEach(async () => {
  override = undefined;
  calls = [];
  snapshots = new Map([
    ["A", makeSnapshot("A", 100, { mcp_servers: [{ name: "docs", enabled: true }] })],
    ["B", makeSnapshot("B", 5)],
  ]);
  defaultId = "A";
  saved.clear();
  composerDrafts.clearAll();
  saved.set("letcode.activeSessionId:ws1", "A");
  windowListeners.clear();
  documentListeners.clear();
  document.hidden = false;
  FakeEventSource.all.length = 0;
  app = await import(`../src/store.ts?instance=${++instance}`);
  await createRoot((cleanup) => {
    dispose = cleanup;
    return app.initApp();
  });
  calls.length = 0;
});
afterEach(async () => {
  override = undefined;
  try {
    await app.logout();
  } finally {
    dispose();
  }
});

test("title events update the selected heading and session rows without replacing the rows", () => {
  const source = latestSource();
  const row = app.store.sessions.find((session) => session.id === "A");
  for (const [seq, title] of [[101, "First user message"], [102, "Generated title"]]) {
    source.emit("session_title_updated", {
      seq, session_id: "A", type: "session_title_updated", payload: { session_id: "A", title },
    });
    assert.equal(app.store.snapshot.session.title, title);
    assert.equal(row.title, title);
    assert.equal(app.store.sessions.find((session) => session.id === "A"), row);
  }
  source.emit("session_status_changed", {
    session_id: "B", title: "Background title", status: "idle",
    pending_permissions_count: 0, pending_questions_count: 0,
  });
  assert.equal(app.store.sessions.find((session) => session.id === "B").title, "Background title");
  assert.equal(app.store.snapshot.session.title, "Generated title");
});

test("returning to the foreground resumes a lost stream without replacing the timeline", async () => {
  const source = latestSource();
  const emit = (stream, seq, type, payload) => stream.emit(type, { seq, session_id: "A", type, payload });
  emit(source, 101, "user_message", { submission_id: "original", text: "Original prompt" });
  const original = app.store.messages[0];
  const visibility = documentListeners.get("visibilitychange");
  document.hidden = true;
  visibility();
  document.hidden = false;
  visibility();
  assert.equal(latestSource(), source);
  assert.equal(source.closed, false);
  assert.deepEqual(calls, []);

  document.hidden = true;
  visibility();
  source.onerror();
  snapshots.set("A", makeSnapshot("A", 102));
  document.hidden = false;
  visibility();
  windowListeners.get("online")();
  await until(() => latestSource() !== source);
  const resumed = latestSource();
  assert.equal(resumed.url.searchParams.get("after_seq"), "101");
  emit(resumed, 101, "user_message", { submission_id: "original", text: "Duplicate replay" });
  emit(resumed, 102, "user_message", { submission_id: "next", text: "Replayed prompt" });
  resumed.emit("connected", { latest_seq: 102 });
  await tick();
  assert.equal(app.store.messages[0], original);
  assert.deepEqual(app.store.messages.map((message) => message.text), ["Original prompt", "Replayed prompt"]);
  assert.equal(app.store.connectionStatus, "connected");
  assert.equal(FakeEventSource.all.length, 2);
  assert.equal(calls.filter((path) => path.includes("/v1/state")).length, 1);
  assert.equal(calls.some((path) => path.split("?")[0].endsWith("/messages")), false);
  assert.deepEqual(app.store.sessions.map((row) => row.id), ["A", "B"]);
  assert.ok(calls.some((path) => path.endsWith("/children")));

  snapshots.set("A", makeSnapshot("A", 150));
  resumed.emit("resync_required", { reason: "cursor_evicted_from_buffer" });
  await until(() => latestSource() !== resumed);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "150");
  assert.ok(calls.some((path) => path.split("?")[0].endsWith("/messages")));
});

test("a lost stream with expired authentication does not reconnect", async () => {
  override = (url) => url.pathname === "/v1/state"
    ? Response.json({ error: { message: "expired" } }, { status: 401 }) : undefined;
  const source = latestSource();
  source.onerror();
  documentListeners.get("visibilitychange")();
  await until(() => app.store.authStatus === "unauthenticated");
  assert.equal(latestSource(), source);
  assert.equal(source.closed, true);
});

test("model errors distinguish quota from temporary rate limits in the active locale", async () => {
  const { locale, setLocale } = await import("../src/i18n.ts");
  const previous = locale();
  try {
    let seq = 100;
    for (const [language, reason, text] of [
      ["zh-CN", "quota_exceeded", "额度不足"],
      ["en", "rate_limited", "limiting requests"],
    ]) {
      setLocale(language);
      latestSource().emit("error", {
        seq: ++seq, session_id: "A", type: "error",
        payload: { code: "session_error", message: "diagnostic", model_failure: { reason, status: 429 } },
      });
      assert.ok(app.store.errorBanner.message.includes(text));
      assert.match(app.store.errorBanner.message, /HTTP 429/);
    }
  } finally {
    setLocale(previous);
  }
});

test("compaction returns to the current turn or idle state", () => {
  let seq = 100;
  const emit = (type, payload = {}) =>
    latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  emit("compaction_state", { phase: "started" });
  emit("compaction_state", { phase: "cancelled" });
  assert.equal(app.store.snapshot.session.status, "idle");
  emit("turn_started");
  emit("compaction_state", { phase: "started" });
  assert.equal(app.store.snapshot.session.status, "compacting");
  emit("compaction_state", { phase: "committed", summary: "summary" });
  assert.equal(app.store.snapshot.session.status, "running");
  assert.equal(app.store.messages.at(-1).text, "summary");
});

test("interaction events replace turn timing without changing pending requests", () => {
  let seq = 100;
  const emit = (type, payload) => latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  const timing = { started_at_ms: 1000, waiting_ms: 0 };
  const active = () => app.store.snapshot.active_turn;
  const permission = { request_id: "p", call_id: "read", tool_name: "fs__read" };
  const question = { request_id: "q", questions: [] };
  emit("turn_started", { timing });
  emit("user_message", { submission_id: "u", text: "inspect" });
  assert.deepEqual(active().timing, timing);
  const waiting = { ...timing, waiting_since_ms: 1200 };
  emit("permission_requested", { ...permission, turn_timing: waiting });
  assert.deepEqual(active().timing, waiting);
  assert.deepEqual(app.store.snapshot.pending_permissions, [permission]);
  const resumed = { ...timing, waiting_ms: 300, waiting_since_ms: null };
  emit("permission_resolved", { request_id: "p", turn_timing: resumed });
  assert.deepEqual(active().timing, resumed);
  const asking = { ...resumed, waiting_since_ms: 1600 };
  emit("question_requested", { ...question, turn_timing: asking });
  assert.deepEqual(active().timing, asking);
  assert.deepEqual(app.store.snapshot.pending_questions, [question]);
  const answered = { ...timing, waiting_ms: 500 };
  emit("question_resolved", { request_id: "q", turn_timing: answered });
  assert.deepEqual(active().timing, answered);
  emit("turn_finished", { outcome: "interrupted" });
  assert.equal(app.store.messages[0].turn_timing, undefined);
});

test("turn finish stamps only the current assistant rows and preserves tool boundaries", () => {
  let seq = 100;
  const emit = (type, payload) => latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  const timing = { started_at_ms: 100, waiting_ms: 0 };
  const read = { call_id: "r", name: "fs__read", summary: "read" };
  const list = { call_id: "l", name: "fs__list", summary: "list" };
  emit("turn_started", { timing });
  emit("tool_pending", read);
  emit("tool_started", { ...read, started_at_ms: 110 });
  emit("tool_started", { ...list, started_at_ms: 120 });
  emit("tool_cancelled", { ...list, finished_at_ms: 130 });
  emit("tool_finished", { ...read, outcome: "success", finished_at_ms: 140, duration_ms: 12 });
  const times = (row) => row.tools.map((tool) => [tool.started_at_ms, tool.finished_at_ms]);
  assert.deepEqual(times(app.store.snapshot.active_turn.steps[0]), [[110, 140], [120, 130]]);
  emit("assistant_delta", { delta: "done" });
  const final = { ...timing, finished_at_ms: 160, outcome: "completed" };
  emit("turn_finished", { outcome: "completed", timing: final });
  assert.deepEqual(times(app.store.messages[0]), [[110, 140], [120, 130]]);
  assert.equal(app.store.messages[0].tools[0].duration_ms, 12);
  assert.deepEqual(app.store.messages.map((row) => row.turn_timing), [final, final]);
  emit("turn_started", { timing: { ...timing, started_at_ms: 200 } });
  emit("user_message", { submission_id: "next", text: "more" });
  emit("assistant_delta", { delta: "partial" });
  emit("tool_started", { ...read, call_id: "cancelled-read", started_at_ms: 202 });
  const interrupted = { started_at_ms: 200, waiting_ms: 5, finished_at_ms: 210, outcome: "interrupted" };
  emit("turn_finished", { outcome: "interrupted", timing: interrupted });
  assert.deepEqual(app.store.messages.map((row) => row.turn_timing), [final, final, undefined, interrupted]);
  assert.equal(app.store.messages.at(-1).tools[0].status, "cancelled");
  assert.deepEqual(times(app.store.messages.at(-1)), [[202, 210]]);
  const view = filterHistoryRows(app.store.messages, "result");
  const anchor = view.rows.at(-1);
  assert.equal(anchor.text, "");
  assert.deepEqual(anchor.tools, []);
  assert.deepEqual(view.summaries.get(anchor).process, [app.store.messages.at(-1)]);
});

test("background results fold in event order only with the answer of their receiving turn", () => {
  let seq = 100;
  const emit = (type, payload) => latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  const complete = (run_id) => emit("child_session_summary", {
    run_id, child_session_id: "child", agent_name: "explorer", status: "completed", summary: run_id,
  });
  complete("before");
  emit("turn_started", {});
  emit("tool_started", { call_id: "r", name: "fs__read", summary: "read" });
  emit("tool_finished", { call_id: "r", outcome: "success" });
  complete("during");
  emit("assistant_delta", { delta: "done" });
  emit("turn_finished", { outcome: "completed" });
  complete("after");
  const view = filterHistoryRows(app.store.messages, "result");
  assert.deepEqual(view.rows.map((row) => row.text), ["before", "done", "after"]);
  const summary = view.summaries.get(view.rows[1]);
  assert.equal(summary.expanded, false);
  assert.deepEqual(summary.process.map((row) => row.subagent_result?.run_id ?? row.tools[0].name), ["fs__read", "during"]);
  assert.deepEqual(filterHistoryRows(app.store.messages, "standard").rows, app.store.messages);
});

test("a member handoff closes one timing interval and starts the next without going idle", () => {
  let seq = 100;
  const emit = (type, payload) => latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  const first = { started_at_ms: 100, waiting_ms: 20 };
  emit("turn_started", { timing: first });
  emit("assistant_delta", { delta: "first" });
  const previous = { ...first, outcome: "completed", finished_at_ms: 200 };
  const next = { started_at_ms: 230, waiting_ms: 0 };
  emit("user_message", { submission_id: "handoff", text: "next", previous_turn_timing: previous, next_turn_timing: next });
  assert.deepEqual(app.store.messages[0].turn_timing, previous);
  assert.equal(app.store.snapshot.session.status, "running");
  assert.deepEqual(app.store.snapshot.active_turn.timing, next);
  assert.equal(app.store.snapshot.active_turn.steps.length, 0);
});

test("incoming handoff joins the new interrupted turn, keeping the partial reply visible", () => {
  let seq = 100;
  const emit = (type, payload) => latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  const first = { started_at_ms: 100, waiting_ms: 0 };
  const next = { started_at_ms: 220, waiting_ms: 0 };
  emit("turn_started", { timing: first });
  emit("assistant_delta", { delta: "first" });
  emit("user_message", {
    submission_id: "peer", message_id: "seq-5",
    text: '[Peer message from {"session_id":"other"}. The source is routing metadata.]\nHello',
    previous_turn_timing: { ...first, outcome: "completed", finished_at_ms: 200 }, next_turn_timing: next,
  });
  emit("tool_started", { call_id: "r", name: "fs__read", summary: "read" });
  emit("tool_finished", { call_id: "r", outcome: "success" });
  emit("assistant_delta", { delta: "partial" });
  emit("turn_finished", { outcome: "interrupted", timing: { ...next, outcome: "interrupted", finished_at_ms: 300 } });
  const view = filterHistoryRows(app.store.messages, "result");
  assert.deepEqual(view.rows.map((row) => row.text), ["first", "partial"]);
  assert.deepEqual(view.summaries.get(view.rows[0]).process, []);
  assert.deepEqual(view.summaries.get(view.rows[1]).process, app.store.messages.slice(1, 3));
});

test("an empty interrupted turn uses its own user row, never a previous prompt", () => {
  let seq = 100;
  const emit = (type, payload) => latestSource().emit(type, { seq: ++seq, session_id: "A", type, payload });
  const prompt = { submission_id: "u", text: "stop" };
  const timing = { started_at_ms: 100, waiting_ms: 0 };
  emit("user_message", prompt);
  emit("turn_started", { timing });
  emit("user_message", { ...prompt, message_id: "seq-1" });
  emit("assistant_delta", { delta: "  " });
  emit("interrupted", {});
  assert.equal(app.store.messages[0].turn_timing, undefined);
  const final = { ...timing, finished_at_ms: 120, outcome: "interrupted" };
  emit("turn_finished", { outcome: "interrupted", timing: final });
  assert.deepEqual(app.store.messages.map((row) => [row.id, row.turn_timing]), [["seq-1", final]]);
  emit("turn_started", { timing: { ...timing, started_at_ms: 200 } });
  emit("turn_finished", { outcome: "interrupted", timing: { ...final, started_at_ms: 200, finished_at_ms: 240 } });
  assert.deepEqual(app.store.messages.map((row) => row.turn_timing), [final]);
});

test("resync keeps one live row per recorded reply through tool completion and turn finish", async () => {
  const text = "Checking the files";
  const tool = { call_id: "read-1", name: "fs__read", summary: "read", status: "running", output: "" };
  const reply = (sequence, tools) => ({ id: `seq-${sequence}`, sequence, role: "assistant", text, tools });
  const step = (message_id, tools) => ({ message_id, assistant_text: text, reasoning: "", reasoning_done: true, tools });
  const snapshot = snapshots.get("A");
  snapshot.session.status = "running";
  const timing = { started_at_ms: 100, waiting_ms: 10 };
  snapshot.active_turn = { timing, steps: [step("seq-9", []), step(null, [{ ...tool, started_at_ms: 120 }])] };
  const earlier = { started_at_ms: 10, waiting_ms: 0, finished_at_ms: 80, outcome: "completed" };
  const answer = { ...reply(4, []), turn_row: { kind: "answer" }, turn_timing: earlier };
  const process = { ...reply(2, [{ ...tool, started_at_ms: 20, finished_at_ms: 40 }]), turn_row: { kind: "process" }, turn_timing: earlier };
  override = (url) => {
    if (!url.pathname.endsWith("/messages")) return;
    return url.searchParams.has("before")
      ? Response.json({ messages: [process, answer], next_before: null })
      : Response.json({ messages: [answer, reply(9, []), reply(11, [tool])], next_before: 4 });
  };
  const oldSource = latestSource();
  oldSource.emit("resync_required", {});
  await until(() => latestSource() !== oldSource);
  const rows = () => timelineRows(app.store.messages, app.store.snapshot.active_turn?.steps ?? [], []);
  assert.deepEqual(rows().map((row) => row.text ?? row.assistant_text), [text, text, text]);
  const emit = (seq, type, payload) => latestSource().emit(type, { seq, session_id: "A", type, payload });
  emit(101, "assistant_persisted", { message_id: "seq-11" });
  assert.deepEqual(app.store.snapshot.active_turn.timing, timing);
  emit(102, "tool_finished", { call_id: tool.call_id, outcome: "success", summary: "read", output: "contents", finished_at_ms: 140 });
  assert.equal(rows().at(-1).tools[0].status, "success");
  emit(103, "tool_pending", { call_id: "read-2", name: tool.name });
  emit(104, "assistant_persisted", { message_id: "seq-14" });
  emit(105, "tool_finished", { call_id: "read-2", outcome: "success", summary: "read" });
  emit(106, "assistant_delta", { delta: text });
  emit(107, "assistant_persisted", { message_id: "seq-17" });
  const final = { ...timing, outcome: "completed", finished_at_ms: 180 };
  emit(108, "turn_finished", { outcome: "completed", timing: final });
  assert.deepEqual(rows().map((row) => row.id), ["seq-4", "seq-9", "seq-11", "seq-14", "seq-17"]);
  assert.deepEqual(rows().map((row) => row.turn_timing), [earlier, final, final, final, final]);
  assert.equal(rows()[2].tools[0].started_at_ms, 120);
  assert.equal(rows()[2].tools[0].finished_at_ms, 140);
  assert.equal(rows()[3].tools[0].started_at_ms, undefined);
  assert.equal(rows()[3].tools[0].finished_at_ms, undefined);
  assert.equal(rows()[2].tools[0].output, "contents");
  assert.equal(rows()[3].tools[0].call_id, "read-2");
  assert.equal(rows()[4].text, text);
  assert.deepEqual(rows().map((row) => row.turn_row?.kind), [
    "answer", "process", "process", "process", "answer",
  ]);
  await app.loadEarlierMessages();
  assert.deepEqual(rows().map((row) => row.id), ["seq-2", "seq-4", "seq-9", "seq-11", "seq-14", "seq-17"]);
  assert.deepEqual(rows()[0].turn_timing, earlier);
  assert.equal(rows()[0].turn_row.kind, "process");
  assert.deepEqual(rows()[0].tools, process.tools);
});

test("switching sessions discards an older recovery and uses the new session cursor", async () => {
  const oldSource = latestSource();
  const pending = deferred();
  override = (url) => url.pathname === "/v1/state" && url.searchParams.get("session_id") === "A"
    ? pending.promise : undefined;
  oldSource.emit("resync_required", {});
  await app.switchSession("B");
  const sourceB = latestSource();
  assert.equal(sourceB.url.searchParams.get("session_id"), "B");
  assert.equal(sourceB.url.searchParams.get("after_seq"), "5");
  pending.resolve(missing());
  await tick();
  await tick();
  assert.equal(app.store.snapshot.session.id, "B");
  assert.equal(saved.get("letcode.activeSessionId:ws1"), "B");
  assert.equal(oldSource.closed, true);
  assert.equal(calls.some((path) => path === "/w/ws1/v1/sessions/A/resume"), false);
  oldSource.emit("turn_started", { seq: 101, session_id: "A", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "idle");
  sourceB.emit("turn_started", { seq: 6, session_id: "B", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "running");
});

test("removing the active workspace clears the view without stopping or starting workers", async () => {
  const oldSource = latestSource();
  const pending = deferred();
  let requested = false;
  override = (url) => {
    if (url.pathname === "/v1/state" && url.searchParams.get("session_id") === "A") {
      requested = true;
      return pending.promise;
    }
    return undefined;
  };
  oldSource.emit("resync_required", {});
  await until(() => requested);

  assert.equal(await app.removeWorkspace("ws1"), true);
  assert.equal(app.store.activeWorkspaceId, null);
  assert.equal(app.store.snapshot, null);
  assert.equal(app.store.workspaces.some((item) => item.id === "ws1"), false);
  assert.equal(saved.has("letcode.activeSessionId:ws1"), false);
  assert.equal(oldSource.closed, true);
  assert.deepEqual(
    calls.filter((path) => path.endsWith("/start") || path.endsWith("/stop")),
    [],
  );

  pending.resolve(Response.json(makeSnapshot("A", 999)));
  await tick();
  await tick();
  const requestCount = calls.length;
  windowListeners.get("online")();
  await app.startNewSession();
  await tick();
  assert.equal(calls.length, requestCount);
  assert.equal(app.store.snapshot, null);
});

test("a lost session returns to the workspace list without opening another instance", async () => {
  snapshots.delete("A");
  defaultId = "B";
  const source = latestSource();
  source.emit("resync_required", {});
  await until(() => latestSource() !== source);
  assert.equal(app.store.snapshot, null);
  assert.equal(saved.has("letcode.activeSessionId:ws1"), false);
  assert.equal(latestSource().url.search, "");
  assert.deepEqual(app.store.sessions.map(({ id }) => id), ["B"]);
  assert.equal(calls.some((path) => path.endsWith("/resume")), false);
  assert.equal(calls.some((path) => path.endsWith("/v1/state")), false);
});

test("logout invalidates pending recovery without blocking recovery after a new login", async () => {
  const pending = deferred();
  override = (url) => url.pathname === "/v1/state" ? pending.promise : undefined;
  latestSource().emit("resync_required", {});
  await app.logout();
  override = undefined;
  await app.initApp();
  const source = latestSource();
  snapshots.set("A", makeSnapshot("A", 200));
  source.emit("resync_required", {});
  await until(() => latestSource() !== source);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "200");
  pending.resolve(Response.json(makeSnapshot("A", 110)));
  await tick();
  await tick();
  assert.equal(app.store.authStatus, "authenticated");
  assert.equal(latestSource().url.searchParams.get("after_seq"), "200");
});

test("output rate follows the selected session across turns and switches", async () => {
  const source = latestSource();
  source.emit("turn_started", { seq: 101, session_id: "A", type: "turn_started", payload: {} });
  source.emit("output_token_rate", { seq: 102, session_id: "A", type: "output_token_rate", payload: 65 });
  source.emit("turn_finished", { seq: 103, session_id: "A", type: "turn_finished", payload: { outcome: "completed" } });
  assert.equal(app.store.snapshot.output_token_rate, 65);
  await app.switchSession("B");
  assert.equal(app.store.snapshot.output_token_rate, undefined);
  snapshots.get("A").output_token_rate = 80;
  await app.switchSession("A");
  assert.equal(app.store.snapshot.output_token_rate, 80);
});

test("reusing the current empty draft keeps receiving session events", async () => {
  await app.startNewSession();
  assert.equal(app.store.sessionTransition, null);
  latestSource().emit("turn_started", { seq: 101, session_id: "A", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "running");
});

test("new session reopens this tab's empty draft after a reload", async () => {
  await app.switchSession("B");
  dispose();
  app = await import(`../src/store.ts?instance=${++instance}`);
  await createRoot((cleanup) => {
    dispose = cleanup;
    return app.initApp();
  });
  assert.equal(app.store.snapshot.session.id, "B");
  const sessions = [
    { id: "other", is_empty_draft: true },
    { id: "B", is_empty_draft: false },
    { id: "A", is_empty_draft: true },
  ];
  latestSource().emit("session_list", { sessions });
  override = (url, init) => {
    if (url.pathname === "/v1/sessions" && init?.method !== "POST") return Response.json({ sessions });
  };
  await app.startNewSession();
  assert.equal(app.store.snapshot.session.id, "A");
});

test("redaction reflects the session update after saving the setting", async () => {
  override = (url, init) => {
    if (url.pathname === "/v1/settings" && init?.method === "PATCH") {
      assert.equal(JSON.parse(init.body).redact_enabled, true);
      return new Response(null, { status: 202 });
    }
  };
  assert.equal(await app.toggleRedact(), true);
  assert.equal(app.store.snapshot.settings.redact_enabled, false);

  latestSource().emit("settings_changed", {
    seq: 101, session_id: "A", type: "settings_changed",
    payload: { ...snapshots.get("A").settings, redact_enabled: true },
  });
  assert.equal(app.store.snapshot.settings.redact_enabled, true);
});

test("creating a session inherits the previous session settings", async () => {
  app.store.messages.push({ id: "old", role: "user", text: "previous" });
  for (const session of app.store.sessions) session.is_empty_draft = false;
  const requests = [];
  override = (url, init) => {
    if (url.pathname === "/v1/sessions" && init?.method === "POST") {
      const settings = JSON.parse(init.body);
      requests.push(settings);
      const snapshot = makeSnapshot("B", 6, {
        ...settings,
        model_label: "Inherited model",
        mcp_servers: [{ name: "docs", enabled: false }],
      });
      return Response.json({ session_id: "B", instance_id: snapshot.instance_id, snapshot });
    }
    if (url.pathname === "/v1/sessions") {
      return Response.json({ sessions: [{ id: "A", is_empty_draft: false }] });
    }
    if (url.pathname === "/v1/settings" && init?.method === "PATCH") {
      requests.push(JSON.parse(init.body));
      return new Response(null, { status: 202 });
    }
  };

  await app.startNewSession();

  assert.equal(app.store.snapshot.session.id, "B");
  assert.deepEqual(requests, [{
    model_id: "openai/gpt-5",
    permission_mode: "default",
    fast_mode: null,
    fake_client: null,
    reasoning_effort: "medium",
  }]);
  assert.equal(app.store.snapshot.settings.model_label, "Inherited model");
  assert.equal(app.store.snapshot.settings.mcp_servers[0].enabled, false);
});

test("a remote session switch selects and reconnects the effective session", async () => {
  latestSource().emit("session_switched", {
    seq: 101,
    session_id: "B",
    type: "session_switched",
    payload: { session_id: "B", kind: "resume" },
  });
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  assert.equal(app.store.snapshot.session.id, "B");
  assert.equal(saved.get("letcode.activeSessionId:ws1"), "B");
});

for (const [target, messages, nextBefore] of [
  ["a history entry", [{ id: "entry-7", role: "user", text: "Earlier message" }], 7],
  ["the session start", [], null],
]) {
  test(`resuming the current session at ${target} replaces its timeline`, async () => {
    const oldSource = latestSource();
    oldSource.emit("user_message", {
      seq: 101,
      session_id: "A",
      type: "user_message",
      payload: { submission_id: "old", text: "Old branch message" },
    });
    assert.equal(app.store.messages[0].text, "Old branch message");

    snapshots.set("A", makeSnapshot("A", 110));
    override = (url) => url.pathname === "/v1/sessions/A/messages"
      ? Response.json({ messages, next_before: nextBefore }) : undefined;
    oldSource.emit("session_switched", {
      seq: 102,
      session_id: "A",
      type: "session_switched",
      payload: { session_id: "A", kind: "resumed" },
    });

    await until(() => latestSource() !== oldSource);
    assert.equal(app.store.snapshot.session.id, "A");
    assert.equal(saved.get("letcode.activeSessionId:ws1"), "A");
    assert.deepEqual(app.store.messages.map((message) => message.text), messages.map((message) => message.text));
    assert.equal(app.store.nextBefore, nextBefore);
    assert.equal(oldSource.closed, true);
    const source = latestSource();
    assert.equal(source.url.searchParams.get("session_id"), "A");
    assert.equal(source.url.searchParams.get("after_seq"), "110");
    source.emit("user_message", {
      seq: 111,
      session_id: "A",
      type: "user_message",
      payload: { submission_id: "new", text: "New branch message" },
    });
    assert.deepEqual(app.store.messages.map((message) => message.text), [
      ...messages.map((message) => message.text),
      "New branch message",
    ]);
  });
}

test("navigation during session activation replaces the pending history page and sets the reconnect cursor", async () => {
  const page = deferred();
  override = (url) => url.pathname === "/v1/sessions/B/messages" ? page.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  const source = latestSource();
  const current = { id: "seq-1", role: "user", text: "current" };
  const snapshot = makeSnapshot("B", 6);
  source.emit("session_switched", {
    seq: 6, session_id: "B", type: "session_switched",
    payload: { session_id: "B", kind: "resumed", snapshot, messages: [current], next_before: null },
  });
  page.resolve(Response.json({
    messages: [current, { id: "seq-3", role: "user", text: "undone" }], next_before: 3,
  }));
  await switching;
  assert.equal(app.store.sessionTransition, null);
  assert.equal(app.store.snapshot.latest_seq, 6);
  assert.deepEqual(app.store.messages.map((message) => message.text), ["current"]);
  assert.equal(app.store.nextBefore, null);
  snapshots.set("B", snapshot);
  source.onerror();
  windowListeners.get("online")();
  await until(() => latestSource() !== source);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "6");
});

test("recovery requested while activation finishes is applied after the transition", async () => {
  const pending = deferred();
  override = (url) => url.pathname === "/v1/sessions/B/messages"
    ? pending.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  const source = latestSource();
  snapshots.set("B", makeSnapshot("B", 20));
  source.emit("resync_required", {});
  override = undefined;
  pending.resolve(Response.json({ messages: [], next_before: null }));
  await switching;
  await until(() => latestSource() !== source);
  assert.equal(app.store.sessionTransition, null);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "20");
});

test("a new session waits for its instance snapshot before issuing commands or subscribing", async () => {
  override = (url) => url.pathname === "/v1/state" && url.searchParams.get("session_id") === "B"
    ? Response.json({ error: { message: "temporary" } }, { status: 500 }) : undefined;
  const oldSource = latestSource();
  oldSource.emit("session_switched", {
    seq: 101,
    session_id: "B",
    type: "session_switched",
    payload: { session_id: "B", kind: "resume" },
  });
  await until(() => app.store.errorBanner?.message === "temporary");
  assert.equal(oldSource.closed, true);
  assert.equal(app.store.snapshot, null);
  assert.equal(await app.sendPrompt("late", []), false);
  override = undefined;
  app.reconnectNow();
  await until(() => latestSource() !== oldSource);
  assert.equal(latestSource().url.searchParams.get("session_id"), "B");
  assert.equal(latestSource().url.searchParams.get("instance_id"), "run-B");
  assert.equal(latestSource().url.searchParams.get("after_seq"), "5");
});

test("cached session recovery uses the cached cursor when activation and state reads fail", async () => {
  await app.switchSession("B");
  latestSource().emit("user_message", {
    seq: 6, session_id: "B", type: "user_message",
    payload: { submission_id: "first", text: "Already delivered" },
  });
  await app.switchSession("A");
  override = (url) => (url.pathname === "/v1/state" && url.searchParams.get("session_id") === "B")
    || url.pathname === "/v1/sessions/B/resume"
    ? Response.json({ error: { message: "temporary" } }, { status: 500 }) : undefined;
  const sourceA = latestSource();
  sourceA.onerror();
  await app.switchSession("B");
  assert.equal(app.store.snapshot.session.id, "B");
  windowListeners.get("online")();
  await until(() => latestSource() !== sourceA);
  assert.equal(latestSource().url.searchParams.get("session_id"), "B");
  assert.equal(latestSource().url.searchParams.get("instance_id"), "run-B");
  assert.equal(latestSource().url.searchParams.get("after_seq"), "6");
  assert.deepEqual(app.store.messages.map(({ text }) => text), ["Already delivered"]);
});

test("deleting the activation target invalidates its delayed history and leaves the list open", async () => {
  const pending = deferred();
  override = (url) => url.pathname === "/v1/sessions/B/messages"
    ? pending.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  snapshots.delete("B");
  latestSource().emit("session_status_changed", { session_id: "B", deleted: true });
  override = undefined;
  pending.resolve(Response.json({ messages: [{ id: "seq-4", text: "late B" }] }));
  await switching;
  assert.equal(app.store.snapshot, null);
  assert.deepEqual(app.store.messages, []);
  assert.equal(app.store.sessionTransition, null);
  assert.equal(latestSource().url.search, "");
  assert.deepEqual(app.store.sessions.map(({ id }) => id), ["A"]);
});

test("child interactions remain pending after the parent turn until each request ends", () => {
  const source = latestSource();
  const emit = (seq, type, payload) => source.emit(type, { seq, session_id: "A", type, payload });
  const child = { request_id: "perm-child", call_id: "shared", child_session_id: "child" };
  const question = { request_id: "q-child", child_session_id: "child", questions: [] };
  emit(101, "permission_requested", child);
  emit(102, "question_requested", question);
  emit(103, "permission_requested", { request_id: "perm-parent", call_id: "shared" });
  emit(104, "permission_resolved", { request_id: "perm-parent", decision: "deny" });
  emit(105, "turn_finished", { outcome: "completed" });
  assert.deepEqual(app.store.snapshot.pending_permissions, [child]);
  assert.deepEqual(app.store.snapshot.pending_questions, [question]);
  emit(106, "question_resolved", { request_id: question.request_id, action: "cancelled" });
  assert.deepEqual(app.store.snapshot.pending_questions, []);
  assert.deepEqual(app.store.snapshot.pending_permissions, [child]);
  emit(107, "permission_resolved", { request_id: child.request_id, decision: "allow_once" });
  assert.deepEqual(app.store.snapshot.pending_permissions, []);
});

const staged = (id) => ({ attachment_id: id, mime: "image/png", label: id + ".png", size_bytes: 10 });
const rejected = (message = "not accepted") => Response.json({ error: { message } }, { status: 400 });

async function reconnect() {
  const old = latestSource();
  app.reconnectNow();
  await until(() => latestSource() !== old);
  return latestSource();
}

test("a receipt event releases a submission even when its HTTP response arrives late", async () => {
  const response = deferred();
  let body;
  override = (url, init) => {
    if (url.pathname === "/v1/prompts") {
      body = JSON.parse(init.body);
      return response.promise;
    }
  };
  const sent = app.sendPrompt("original", [staged("upload")]);
  latestSource().emit("user_message", { seq: 101, session_id: "A", type: "user_message", payload: body });
  assert.equal(await sent, true);
  response.resolve(rejected());
  await tick();
  assert.deepEqual(app.unsentMessages(), []);
  assert.equal(app.store.errorBanner, null);
  assert.equal(app.store.messages[0].text, "original");
});

test("a rejected submit can fill only the original empty draft", async () => {
  const key = composerDraftKey("ws1", "A");
  let restores = 0;
  const send = () => app.sendPrompt("  unsent  ", [staged("file")], ["git"], undefined, () => {
    restores++;
    return true;
  });
  override = (url) => url.pathname === "/v1/prompts" ? rejected() : undefined;
  assert.equal(await send(), false);
  assert.equal(restores, 1);
  assert.deepEqual(app.unsentMessages(), []);
  assert.equal(app.store.errorBanner.message, "not accepted");

  for (const next of [{ text: "edit" }, { skills: ["other"] }, { shellMode: true }, { attachments: [staged("next")] }]) {
    const pending = send();
    composerDrafts.patch(key, next);
    if (next.attachments) composerDrafts.setAttachments(key, next.attachments);
    const draft = composerDrafts.get(key);
    assert.equal(await pending, false);
    assert.equal(restores, 1);
    const retrieved = app.takeUnsent(app.unsentMessages()[0]);
    assert.equal(retrieved.text, "  unsent  ");
    assert.deepEqual(retrieved.attachments, [staged("file")]);
    assert.deepEqual(retrieved.skills, ["git"]);
    assert.deepEqual(composerDrafts.get(key), draft);
    assert.deepEqual(composerDrafts.getAttachments(key), next.attachments ?? []);
    composerDrafts.clearSession("ws1", "A");
  }
});

test("after switching sessions the failed submission stays available in the original session", async () => {
  const response = deferred();
  override = (url) => url.pathname === "/v1/prompts" ? response.promise : undefined;
  const sent = app.sendPrompt("unsent A", [], [], undefined, () => assert.fail("must not fill B"));
  await app.switchSession("B");
  response.resolve(rejected());
  assert.equal(await sent, false);
  assert.deepEqual(app.unsentMessages(), []);
  assert.equal(app.store.errorBanner, null);
  await app.switchSession("A");
  assert.equal(app.takeUnsent(app.unsentMessages()[0]).text, "unsent A");
});

for (const receipt of ["view", "event", "evicted"]) {
  test(`a lost submission receipt is reconciled after replay (${receipt})`, async () => {
    const requests = [];
    override = (url, init) => {
      if (url.pathname !== "/v1/prompts") return;
      requests.push([url.searchParams.get("instance_id"), JSON.parse(init.body)]);
      if (requests.length === 1) return Promise.reject(new TypeError("connection lost"));
      return new Response(null, { status: 202 });
    };
    const skills = ["git"];
    const history = { entry_id: "entry-1", names: ["git"] };
    const file = staged("upload");
    assert.equal(await app.sendPrompt("original", [file], skills, history), false);
    file.attachment_id = "different";
    skills.push("extra");
    history.names.length = 0;
    const [, payload] = requests[0];
    assert.ok(payload.submission_id);
    if (receipt === "view") snapshots.get("A").queued_prompts.push(payload);
    let source = await reconnect();
    if (receipt === "event") {
      source.emit("queued_prompt_accepted", { seq: 101, session_id: "A", type: "queued_prompt_accepted", payload });
    }
    if (receipt === "evicted") {
      snapshots.get("A").latest_seq = 150;
      source.emit("resync_required", { reason: "cursor_evicted_from_buffer" });
      await until(() => latestSource() !== source);
      source = latestSource();
    }
    assert.equal(requests.length, 1);
    source.emit("connected", { latest_seq: 150 });
    await tick();
    if (receipt === "evicted") assert.deepEqual(requests, [["run-A", payload], ["run-A", payload]]);
    else assert.equal(requests.length, 1);
    snapshots.set("A", makeSnapshot("A", 30, {}, "fresh"));
    source.emit("resync_required", { reason: "instance_changed" });
    await until(() => app.store.snapshot.instance_id === "fresh");
    assert.deepEqual(app.unsentMessages(), []);
  });
}

test("an expired staged attachment leaves the message and other references available", async () => {
  let requests = 0;
  override = (url) => {
    if (url.pathname !== "/v1/prompts") return;
    if (++requests === 1) return Promise.reject(new TypeError("offline"));
    return Response.json({ error: {
      code: "attachment_expired", message: "expired", details: { attachment_id: "expired" },
    } }, { status: 400 });
  };
  const history = { entry_id: "entry-1", names: ["git"] };
  await app.sendPrompt("original", [staged("expired"), staged("other")], ["git"], history);
  (await reconnect()).emit("connected", { latest_seq: 100 });
  await until(() => app.unsentMessages().length === 1);
  assert.equal(app.store.errorBanner.code, "attachment_expired");
  const draft = app.takeUnsent(app.unsentMessages()[0]);
  assert.equal(draft.text, "original");
  assert.deepEqual(draft.attachments, [staged("other")]);
  assert.deepEqual(draft.historySkills, history);
  assert.deepEqual(draft.skills, ["git"]);
});

test("a late acknowledgement can release only its own saved submission after replacement", async () => {
  const response = deferred();
  const key = composerDraftKey("ws1", "A");
  override = (url) => url.pathname === "/v1/prompts" ? response.promise : undefined;
  const pending = app.sendPrompt("original", []);
  composerDrafts.patch(key, { text: "new draft" });
  snapshots.set("A", makeSnapshot("A", 180, {}, "fresh"));
  latestSource().emit("resync_required", { reason: "instance_changed" });
  assert.equal(await pending, false);
  assert.equal(app.unsentMessages()[0].message.text, "original");
  response.resolve(new Response(null, { status: 202 }));
  await until(() => !app.unsentMessages().length);
  assert.equal(composerDrafts.get(key).text, "new draft");
});

test("a replacement does not automatically send a history retry to the new instance", async () => {
  const requests = [];
  latestSource().emit("user_message", {
    seq: 101, session_id: "A", type: "user_message",
    payload: { submission_id: "first", message_id: "seq-7", text: "original" },
  });
  override = (url, init) => {
    if (!url.pathname.endsWith("/retry")) return;
    requests.push({ instance: url.searchParams.get("instance_id"), path: url.pathname, body: JSON.parse(init.body) });
    if (requests.length === 1) return Promise.reject(new TypeError("offline"));
    return new Response(null, { status: 202 });
  };
  await app.retryMessage("seq-7", "edited");
  snapshots.set("A", makeSnapshot("A", 180, {}, "fresh"));
  (await reconnect()).emit("connected", { latest_seq: 180 });
  await tick();
  assert.equal(requests.length, 1);
  const [unsent] = app.unsentMessages();
  assert.equal(unsent.message.text, "edited");
  assert.equal(await app.retryUnsent(unsent), true);
  assert.equal(requests[1].instance, "fresh");
  assert.equal(requests[1].path, "/v1/sessions/A/messages/seq-7/retry");
  assert.equal(requests[1].body.text, "edited");
  assert.notEqual(requests[1].body.submission_id, requests[0].body.submission_id);
});

test("session queue keeps repeated settings in order across prompts and reconnects", async () => {
  const reply = deferred();
  override = (url, init) => {
    if (url.pathname === "/v1/settings" && init?.method === "PATCH") return reply.promise;
  };
  const source = latestSource();
  const emit = (seq, type, payload) => source.emit(type, { seq, session_id: "A", type, payload });
  const first = { kind: "setting", setting: { permission_mode: "safe" } };
  const second = { kind: "setting", setting: { permission_mode: "auto" } };
  const prompt = { submission_id: "p", text: "next turn", attachment_count: 0 };
  const mcp = { kind: "setting", setting: { toggle_mcp_server: "docs" } };
  const queue = [first, { kind: "prompt", submission_id: "p" }, mcp, second];
  const rows = () => queueRows(app.store.snapshot.pending_queue, app.store.snapshot.queued_prompts);

  const saving = app.patchSettings(first.setting);
  assert.deepEqual(app.store.settingsPending, ["permission_mode"]);
  assert.equal(app.store.snapshot.settings.permission_mode, "default");
  emit(101, "queue_changed", { pending_queue: [first] });
  emit(102, "settings_changed", { ...snapshots.get("A").settings, fast_mode: "fast" });
  assert.equal(app.store.snapshot.settings.permission_mode, "default");
  reply.resolve(new Response(null, { status: 202 }));
  assert.equal(await saving, true);
  assert.deepEqual(app.store.settingsPending, []);
  assert.deepEqual(rows(), [first]);
  emit(103, "queued_prompt_accepted", prompt);
  assert.equal(await app.toggleMcpServer("docs"), true);
  emit(104, "queue_changed", { pending_queue: queue });
  assert.deepEqual(rows(), [first, prompt, mcp, second]);

  const restored = makeSnapshot("A", 110, { permission_mode: "safe" });
  restored.queued_prompts = [prompt];
  restored.pending_queue = queue.slice(1);
  snapshots.set("A", restored);
  source.emit("resync_required", { reason: "stream_lagged" });
  await until(() => latestSource() !== source);
  assert.equal(app.store.snapshot.settings.permission_mode, "safe");
  assert.deepEqual(rows(), [prompt, mcp, second]);
  latestSource().emit("prompt_cancelled", {
    seq: 111, session_id: "A", type: "prompt_cancelled", payload: { submission_id: "p" },
  });
  latestSource().emit("queue_changed", {
    seq: 112, session_id: "A", type: "queue_changed", payload: { pending_queue: [second] },
  });
  assert.deepEqual(rows(), [second]);
  latestSource().emit("queue_changed", {
    seq: 113, session_id: "A", type: "queue_changed", payload: { pending_queue: [] },
  });
  assert.deepEqual(rows(), []);
  assert.equal(app.store.snapshot.settings.permission_mode, "safe");
});

test("queued prompts stay out of the timeline until dispatched", async () => {
  const source = latestSource();
  const emit = (seq, type, payload) => source.emit(type, { seq, session_id: "A", type, payload });
  const submissions = [];
  override = (url, init) => {
    if (url.pathname !== "/v1/prompts") return undefined;
    submissions.push(JSON.parse(init.body));
    return new Response(null, { status: 202 });
  };
  emit(101, "turn_started", {});
  for (const [index, text] of ["Cancel me", "Send me later"].entries()) {
    const sending = app.sendPrompt(text, []);
    assert.deepEqual(app.store.messages, []);
    assert.equal(await sending, true);
    emit(102 + index, "queued_prompt_accepted", { ...submissions[index], attachment_count: 0 });
  }
  const [cancelled, sent] = submissions;
  assert.deepEqual(app.store.snapshot.queued_prompts.map((prompt) => prompt.text), ["Cancel me", "Send me later"]);
  assert.deepEqual(app.store.messages, []);

  emit(104, "prompt_cancelled", { submission_id: cancelled.submission_id });
  assert.deepEqual(app.store.snapshot.queued_prompts.map((prompt) => prompt.text), ["Send me later"]);
  assert.deepEqual(app.store.messages, []);

  emit(105, "user_message", sent);
  emit(106, "user_message", { ...sent, message_id: "seq-106" });
  assert.deepEqual(app.store.snapshot.queued_prompts, []);
  assert.deepEqual(app.store.messages.map(({ id, text }) => [id, text]), [["seq-106", "Send me later"]]);
});

test("editing a cancelled prompt keeps only its retained skills and waits for the matching event", async () => {
  const source = latestSource();
  const emit = (seq, type, payload) => source.emit(type, { seq, session_id: "A", type, payload });
  const queued = {
    submission_id: "draft", text: "", selected_skills: ["review", "inspect"],
    history_skills: { entry_id: "entry-3", names: ["review"] }, attachment_count: 0,
  };
  const requests = [];
  override = (url, init) => {
    if (url.pathname === "/v1/prompts/draft" && init?.method === "DELETE") {
      assert.equal(url.searchParams.get("session_id"), "A");
      return new Response(null, { status: 202 });
    }
    if (url.pathname === "/v1/prompts") {
      requests.push(JSON.parse(init.body));
      return new Response(null, { status: 202 });
    }
  };
  const edits = [];
  emit(101, "queued_prompt_accepted", queued);
  await app.cancelPrompt(queued.submission_id, (item) => edits.push(historyDraftSnapshot(item)));
  assert.equal(edits.length, 0);
  emit(102, "prompt_cancelled", { submission_id: "other" });
  assert.equal(edits.length, 0);
  emit(103, "prompt_cancelled", { submission_id: queued.submission_id });
  assert.equal(edits.length, 1);
  const { text, resources } = edits[0];
  app.setAttachedSkills(resources.skills, resources.historySkills);
  const submit = () => {
    const draft = composerDrafts.get(composerDraftKey("ws1", "A"));
    return app.sendPrompt(text, [], draft.skills, draft.historySkills);
  };
  assert.ok(await submit());
  assert.deepEqual(requests[0].history_skills, queued.history_skills);
  assert.deepEqual(requests[0].selected_skills, queued.selected_skills);
  app.detachSkill("review");
  app.attachSkill("review");
  assert.ok(await submit());
  assert.equal(requests[1].history_skills, undefined);
});

test("a queued skill dispatched during withdrawal stays in the timeline", async () => {
  const source = latestSource();
  const emit = (seq, type, payload) => source.emit(type, { seq, session_id: "A", type, payload });
  const queued = { submission_id: "running", text: "", selected_skills: ["review"], attachment_count: 0 };
  const deletion = deferred();
  override = (url) => url.pathname === "/v1/prompts/running" ? deletion.promise : undefined;
  emit(101, "queued_prompt_accepted", queued);
  let restored = false;
  const pending = app.cancelPrompt(queued.submission_id, () => { restored = true; });
  emit(102, "user_message", queued);
  emit(103, "user_message", { ...queued, message_id: "seq-8" });
  deletion.resolve(Response.json({
    error: { code: "conflict", message: "Prompt 'running' is no longer queued" },
  }, { status: 409 }));
  assert.equal(await pending, false);
  assert.equal(app.store.errorBanner?.code, "conflict");
  assert.equal(latestSource(), source);
  assert.equal(restored, false);
  assert.equal(app.store.messages.length, 1);
  const message = app.store.messages[0];
  assert.equal(message.id, "seq-8");
  assert.deepEqual(message.selected_skills, ["review"]);
  assert.ok(hasComposerInput("", message.attachments, message.selected_skills));
});

test("persisted user messages acquire their history id without moving or duplicating", () => {
  const source = latestSource();
  const user = (seq, submissionId, messageId, text) => source.emit("user_message", {
    seq, session_id: "A", type: "user_message",
    payload: { submission_id: submissionId, message_id: messageId, text },
  });
  user(101, "first", null, "First");
  user(102, "queued", null, "Queued");
  user(103, "first", "seq-7", "First");
  assert.deepEqual(app.store.messages.map(({ id, text }) => [id, text]), [
    ["seq-7", "First"], ["queued", "Queued"],
  ]);
  assert.equal(app.canActOnMessage("seq-7"), true);
  assert.equal(app.canActOnMessage("queued"), false);
  user(104, "first", "seq-7", "First");
  assert.equal(app.store.messages.length, 2);
});

for (const [action, text] of [["retry", undefined], ["retry", "Edited prompt"], ["continue", undefined]]) {
  test(`${action} of a persisted user message${text ? " with edits" : ""} waits for navigation`, async () => {
    latestSource().emit("user_message", {
      seq: 101, session_id: "A", type: "user_message",
      payload: { submission_id: "original", message_id: "seq-7", text: "Original" },
    });
    let request;
    override = (url, init) => {
      if (init?.method === "POST") {
        request = { path: url.pathname, body: JSON.parse(init.body) };
        return new Response(null, { status: 202 });
      }
    };
    const ok = action === "retry"
      ? await app.retryMessage("seq-7", text)
      : await app.continueFromMessage("seq-7");
    assert.equal(ok, true);
    assert.equal(app.canActOnMessage("seq-7"), false);
    assert.equal(app.store.messages[0].text, "Original");
    assert.equal(await app.retryMessage("seq-7"), false);
    if (action === "retry") {
      assert.equal(request.path, "/v1/sessions/A/messages/seq-7/retry");
      assert.ok(request.body.submission_id);
      assert.equal(request.body.text, text);
      assert.equal("text" in request.body, text !== undefined);
    } else {
      assert.equal(request.path, "/v1/sessions/A/navigate");
      assert.deepEqual(request.body, { target_entry_id: "entry-7" });
    }
    latestSource().emit("error", {
      seq: 102, session_id: "A", type: "error", payload: { message: "navigation failed" },
    });
    assert.equal(app.store.messageActionPending, null);
    assert.equal(app.canActOnMessage("seq-7"), true);
    assert.equal(app.store.messages[0].text, "Original");
    assert.equal(app.store.errorBanner.message, "navigation failed");
  });
}

test("history selection returns the original draft after the navigation event and sends it once", async () => {
  const request = deferred();
  const posts = [];
  override = (url, init) => {
    if (init?.method !== "POST") return;
    posts.push([url.pathname, JSON.parse(init.body)]);
    if (url.pathname.endsWith("/history/select")) return request.promise;
    return new Response(null, { status: 202 });
  };
  const draft = {
    text: "Describe this", selected_skills: ["review"],
    attachments: [{ attachment_id: "staged", label: "image.png", mime: "image/png", size_bytes: 16 }],
  };
  const pending = app.selectHistoryEntry("A", "entry-7");
  latestSource().emit("session_switched", {
    seq: 101, session_id: "A", type: "session_switched",
    payload: { session_id: "A", kind: "resumed", snapshot: makeSnapshot("A", 101), messages: [] },
  });
  request.resolve(Response.json({ session_id: "A", draft }));
  const restored = historyDraftSnapshot(await pending);
  assert.deepEqual(posts, [["/v1/sessions/A/history/select", { entry_id: "entry-7" }]]);
  const { attachments, skills, historySkills } = restored.resources;
  app.setAttachedSkills(skills, historySkills);
  app.attachSkill("new");
  const submitted = composerDrafts.get(composerDraftKey("ws1", "A"));
  assert.ok(hasComposerInput(restored.text, attachments, app.store.attachedSkills));
  app.clearAttachedSkills();
  assert.ok(await app.sendPrompt("Edited", attachments, submitted.skills, submitted.historySkills));
  assert.equal(posts.length, 2);
  const [url, body] = posts[1];
  assert.equal(url, "/v1/prompts");
  assert.equal(body.session_id, "A");
  assert.equal(body.text, "Edited");
  assert.deepEqual(body.selected_skills, ["review", "new"]);
  assert.deepEqual(body.history_skills, { entry_id: "entry-7", names: ["review"] });
  assert.equal(body.skill_material, undefined);
  assert.deepEqual(body.attachment_ids, ["staged"]);
});

test("a recalled skill can be sent without text or attachments", async () => {
  let submitted;
  override = (url, init) => {
    if (url.pathname.endsWith("/history/select")) {
      return Response.json({ session_id: "A", draft: { text: "", attachments: [], selected_skills: ["inspect"] } });
    }
    if (url.pathname === "/v1/prompts") {
      submitted = JSON.parse(init.body);
      return new Response(null, { status: 202 });
    }
  };
  const { text, resources } = historyDraftSnapshot(await app.selectHistoryEntry("A", "entry-3"));
  assert.ok(hasComposerInput(text, resources.attachments, resources.skills));
  assert.ok(await app.sendPrompt(text, [], resources.skills, resources.historySkills));
  assert.equal(submitted.text, "");
  assert.deepEqual(submitted.selected_skills, ["inspect"]);
  assert.deepEqual(submitted.history_skills, { entry_id: "entry-3", names: ["inspect"] });

  app.setAttachedSkills(resources.skills, resources.historySkills);
  app.detachSkill("inspect");
  app.attachSkill("inspect");
  const draft = composerDrafts.get(composerDraftKey("ws1", "A"));
  assert.ok(await app.sendPrompt(text, [], draft.skills, draft.historySkills));
  assert.deepEqual(submitted.selected_skills, ["inspect"]);
  assert.equal(submitted.history_skills, undefined);
});

test("failed history selection and navigation to the root leave the draft untouched", async () => {
  const key = composerDraftKey("ws1", "A");
  composerDrafts.patch(key, { text: "keep me", skills: ["local"] });
  composerDrafts.setAttachments(key, [{ attachment_id: "pending" }]);
  override = (url, init) => {
    if (!url.pathname.endsWith("/history/select")) return;
    return JSON.parse(init.body).entry_id === "entry-0"
      ? Response.json({ session_id: "A", draft: null })
      : Response.json({ error: { message: "navigation failed" } }, { status: 409 });
  };
  await assert.rejects(app.selectHistoryEntry("A", "entry-7"), /navigation failed/);
  assert.equal(await app.selectHistoryEntry("A", "entry-0"), null);
  assert.deepEqual(composerDrafts.get(key), { text: "keep me", skills: ["local"], shellMode: false });
  assert.deepEqual(composerDrafts.getAttachments(key), [{ attachment_id: "pending" }]);
});

test("a late history response cannot refill a different session", async () => {
  const request = deferred();
  override = (url) => url.pathname.endsWith("/history/select") ? request.promise : undefined;
  const pending = app.selectHistoryEntry("A", "entry-4");
  await app.switchSession("B");
  request.resolve(Response.json({
    session_id: "A", draft: { text: "from A", attachments: [], selected_skills: [] },
  }));
  assert.equal(await pending, null);
  assert.equal(app.store.snapshot.session.id, "B");
});

test("message actions reject running sessions and release pending state on HTTP failure", async () => {
  const source = latestSource();
  source.emit("user_message", {
    seq: 101, session_id: "A", type: "user_message",
    payload: { submission_id: "original", message_id: "seq-7", text: "Original" },
  });
  override = (url) => url.pathname.endsWith("/retry")
    ? Response.json({ error: { message: "cannot retry" } }, { status: 409 }) : undefined;
  assert.equal(await app.retryMessage("seq-7"), false);
  assert.equal(app.store.messageActionPending, null);
  assert.equal(app.store.errorBanner.message, "cannot retry");
  source.emit("turn_started", { seq: 102, session_id: "A", type: "turn_started", payload: {} });
  const count = calls.length;
  assert.equal(app.canActOnMessage("seq-7"), false);
  assert.equal(await app.retryMessage("seq-7"), false);
  assert.equal(await app.continueFromMessage("seq-7"), false);
  assert.equal(calls.length, count);
});

test("history navigation installs its event baseline before the retried turn without fetching messages", async () => {
  const source = latestSource();
  source.emit("user_message", {
    seq: 101, session_id: "A", type: "user_message",
    payload: { submission_id: "old", message_id: "seq-7", text: "Old branch" },
  });
  override = (url) => url.pathname.endsWith("/retry")
    ? new Response(null, { status: 202 }) : undefined;
  await app.retryMessage("seq-7");
  const baseline = makeSnapshot("A", 102);
  const emit = (seq, type, payload) => source.emit(type, { seq, session_id: "A", type, payload });
  emit(102, "session_switched", {
    session_id: "A", kind: "resumed", snapshot: baseline,
    messages: [{ id: "seq-2", role: "user", text: "Earlier prompt" }], next_before: null,
  });
  emit(103, "turn_started", {});
  emit(104, "user_message", { submission_id: "retry", message_id: "seq-20", text: "Edited prompt" });
  emit(105, "assistant_delta", { message_id: "answer", delta: "New answer" });
  emit(106, "assistant_done", { message_id: "answer" });
  emit(107, "turn_finished", { outcome: "completed" });
  await tick();
  assert.equal(latestSource(), source);
  assert.equal(source.closed, false);
  assert.equal(app.store.messageActionPending, null);
  assert.deepEqual(app.store.messages.map((message) => message.text), ["Earlier prompt", "Edited prompt", "New answer"]);
  assert.equal(calls.some((path) => path.includes("/messages?") || path === "/w/ws1/v1/state?session_id=A"), false);
});

test("undo keeps child interactions received while its history reload is pending", async () => {
  const source = latestSource();
  const history = deferred();
  override = (url) => {
    if (url.pathname.endsWith("/undo")) return new Response(null, { status: 202 });
    if (url.pathname.endsWith("/messages")) return history.promise;
  };
  const pending = app.undo();
  await until(() => calls.some((path) => path.includes("/messages")));
  const permission = { request_id: "perm-new", child_session_id: "child", tool_name: "fs__write" };
  source.emit("permission_requested", {
    seq: 101, session_id: "A", type: "permission_requested", payload: permission,
  });
  history.resolve(Response.json({ messages: [], next_before: null }));
  await pending;
  assert.deepEqual(app.store.snapshot.pending_permissions, [permission]);
});

test("redo uses the navigation event when available and reloads history while disconnected", async () => {
  const source = latestSource();
  const request = deferred();
  override = (url) => url.pathname.endsWith("/redo") ? request.promise : undefined;
  const pending = app.redo();
  source.emit("session_switched", {
    seq: 101, session_id: "A", type: "session_switched",
    payload: {
      session_id: "A", kind: "resumed", snapshot: makeSnapshot("A", 101),
      messages: [{ id: "seq-2", role: "user", text: "Restored" }],
    },
  });
  request.resolve(new Response(null, { status: 202 }));
  await pending;
  assert.equal(app.store.messages[0].text, "Restored");
  assert.equal(calls.some((path) => path.includes("/v1/state")), false);

  source.onerror();
  snapshots.set("A", makeSnapshot("A", 102));
  override = (url) => {
    if (url.pathname.endsWith("/redo")) return new Response(null, { status: 202 });
    if (url.pathname.endsWith("/messages")) {
      return Response.json({ messages: [{ id: "seq-3", role: "user", text: "Next turn" }] });
    }
  };
  await app.redo();
  assert.equal(app.store.snapshot.latest_seq, 102);
  assert.equal(app.store.messages[0].text, "Next turn");
});

test("switching workspaces closes the old stream, scopes requests, and restores that workspace's session", async () => {
  const oldSource = latestSource();
  saved.set("letcode.activeSessionId:ws2", "B");
  const starts = [];
  override = (url, init) => {
    if (url.pathname === "/v1/workspaces/ws2/start" && init?.method === "POST") {
      starts.push(url.pathname);
      return Response.json({ id: "ws2", name: "ws2", path: "/tmp/ws2", status: "running" });
    }
  };

  await app.switchWorkspace("ws2");

  assert.equal(oldSource.closed, true);
  assert.equal(app.store.workspaceTransition, false);
  assert.equal(app.store.activeWorkspaceId, "ws2");
  assert.equal(saved.get("letcode.activeWorkspaceId"), "ws2");
  assert.equal(app.store.workspaceError, null, app.store.workspaceError);
  assert.equal(app.store.snapshot?.session.id, "B");
  assert.equal(saved.get("letcode.activeSessionId:ws2"), "B");
  assert.deepEqual(starts, ["/v1/workspaces/ws2/start"]);
  assert.ok(calls.includes("/w/ws2/v1/state?session_id=B"));
  assert.equal(latestSource().url.pathname, "/w/ws2/v1/events");
  assert.equal(latestSource().url.searchParams.get("session_id"), "B");
  assert.equal(calls.some((path) => path.endsWith("/stop")), false);

  await app.switchWorkspace("ws1");

  assert.equal(app.store.activeWorkspaceId, "ws1");
  assert.equal(app.store.snapshot.session.id, "A");
  assert.equal(latestSource().url.pathname, "/w/ws1/v1/events");
  assert.equal(saved.get("letcode.activeSessionId:ws1"), "A");
});

test("a deep-linked workspace id survives the login redirect", async () => {
  window.location.href = "http://localhost/?workspace_id=ws2";
  saved.set("letcode.activeSessionId:ws2", "B");
  let authed = false;
  override = (url, init) => {
    if (!authed && (url.pathname === "/v1/workspaces" || url.pathname === "/v1/state")) {
      return Response.json({ error: { message: "unauthorized" } }, { status: 401 });
    }
    if (url.pathname === "/v1/workspaces/ws2/start" && init?.method === "POST") {
      return Response.json({ id: "ws2", name: "ws2", path: "/tmp/ws2", status: "running" });
    }
  };

  try {
    await app.initApp();
    assert.equal(app.store.authStatus, "unauthenticated");

    authed = true;
    assert.equal(await app.login("token"), true);
    assert.equal(app.store.activeWorkspaceId, "ws2");
    assert.equal(app.store.snapshot.session.id, "B");
    assert.ok(calls.includes("/w/ws2/v1/state?session_id=B"));
    assert.equal(latestSource().url.pathname, "/w/ws2/v1/events");
  } finally {
    window.location.href = "http://localhost/";
  }
});

test("a stale child-session response cannot overwrite the switched workspace", async () => {
  const pending = deferred();
  let armed = false;
  override = (url, init) => {
    if (url.pathname === "/v1/workspaces/ws2/start" && init?.method === "POST") {
      return Response.json({ id: "ws2", name: "ws2", path: "/tmp/ws2", status: "running" });
    }
    if (url.pathname.endsWith("/children")) {
      if (armed) {
        armed = false;
        return pending.promise;
      }
      return Response.json({ children: [{ id: "ws2-child" }] });
    }
  };
  saved.set("letcode.activeSessionId:ws2", "A");

  armed = true;
  const loading = app.refreshChildSessions();
  await app.switchWorkspace("ws2");
  assert.deepEqual(app.store.childSessions.map((child) => child.id), ["ws2-child"]);

  pending.resolve(Response.json({ children: [{ id: "ws1-child" }] }));
  await loading;

  assert.deepEqual(app.store.childSessions.map((child) => child.id), ["ws2-child"]);
});

test("stopping the active workspace invalidates an in-flight recovery", async () => {
  const pending = deferred();
  override = (url, init) => {
    if (url.pathname === "/v1/state" && url.searchParams.get("session_id") === "A") {
      return pending.promise;
    }
    if (url.pathname === "/v1/workspaces/ws1/stop" && init?.method === "POST") {
      return new Response(null, { status: 204 });
    }
  };

  latestSource().emit("resync_required", {});
  await tick();
  assert.equal(await app.stopWorkspace("ws1"), true);
  const sourcesAfterStop = FakeEventSource.all.length;

  pending.resolve(Response.json(makeSnapshot("A", 300)));
  await tick();
  await tick();

  assert.equal(app.store.snapshot, null);
  assert.equal(app.store.activeWorkspaceId, "ws1");
  assert.equal(FakeEventSource.all.length, sourcesAfterStop);
});

test("shell events update an independent shell list without user or tool messages", async () => {
  const source = latestSource();
  source.emit("user_shell_started", {
    seq: 101,
    session_id: "A",
    type: "user_shell_started",
    payload: { id: "shell-1", session_id: "A", command: "printf ok" },
  });
  assert.deepEqual(
    app.store.snapshot.shells.map((shell) => [shell.id, shell.status, shell.command]),
    [["shell-1", "running", "printf ok"]],
  );
  assert.equal(app.store.messages.length, 0);
  assert.equal(app.store.snapshot.active_turn, null);
  assert.equal(app.store.snapshot.session.status, "idle");

  source.emit("user_shell_output", {
    seq: 102,
    session_id: "A",
    type: "user_shell_output",
    payload: { id: "shell-1", session_id: "A", stream: "stdout", chunk: "ok\n" },
  });
  source.emit("user_shell_finished", {
    seq: 103,
    session_id: "A",
    type: "user_shell_finished",
    payload: {
      id: "shell-1",
      session_id: "A",
      status: "finished",
      stdout: "ok\n",
      stderr: "",
      stdout_truncated: false,
      stderr_truncated: false,
      exit_code: 0,
      cancelled: false,
      error: null,
    },
  });

  const shell = app.store.snapshot.shells[0];
  assert.equal(shell.status, "finished");
  assert.equal(shell.stdout, "ok\n");
  assert.equal(shell.exit_code, 0);
  assert.equal(app.store.messages.length, 0);
  assert.equal(app.store.snapshot.active_turn, null);

  source.emit("user_shell_started", {
    seq: 104,
    session_id: "A",
    type: "user_shell_started",
    payload: { id: "shell-1", session_id: "A", command: "sleep 1", sequence: 12 },
  });
  assert.equal(app.store.snapshot.shells.length, 1);
  const restarted = app.store.snapshot.shells[0];
  assert.equal(restarted.command, "sleep 1");
  assert.equal(restarted.sequence, 12);
  assert.equal(restarted.event_seq, 104);
  assert.equal(restarted.stdout, "");
  assert.equal(restarted.exit_code, null);
});

test("a hosted web search promotes the assistant reply while preserving the tool in history", () => {
  const source = latestSource();
  let seq = 100;
  const emit = (type, payload = {}) => source.emit(type, { seq: ++seq, session_id: "A", type, payload });
  const tool = { call_id: "ws-1", name: "web_search" };
  const args = JSON.stringify({ type: "search", queries: ["release notes", "references"] });
  const answer = "[Source](https://example.com/reference)";

  emit("turn_started");
  emit("tool_pending", tool);
  assert.equal(app.store.snapshot.active_turn.steps[0].tools[0].status, "pending");
  emit("tool_started", { ...tool, summary: "Web search", arguments: args });
  assert.equal(app.store.snapshot.active_turn.steps[0].tools[0].arguments, args);
  emit("tool_finished", { ...tool, summary: "Web search", outcome: "success" });
  emit("assistant_delta", { delta: answer });
  emit("assistant_persisted", { message_id: "seq-2" });
  emit("turn_finished", { outcome: "completed" });

  assert.equal(app.store.messages.at(-1).turn_row.kind, "answer");
  assert.equal(app.store.messages.at(-1).text, answer);
  const calls = app.store.messages.flatMap((message) => message.tools);
  assert.equal(calls.length, 1);
  assert.equal(calls[0].status, "success");
  assert.equal(calls[0].arguments, args);
});

test("result mode preserves replies across peer calls and opens unexpected stops by default", () => {
  const source = latestSource();
  let seq = 100;
  const emit = (type, payload = {}) => source.emit(type, { seq: ++seq, session_id: "A", type, payload });
  const call = (name) => {
    const tool = { call_id: `call-${seq}`, name, summary: name };
    emit("tool_pending", tool);
    emit("tool_started", tool);
    emit("tool_finished", { ...tool, outcome: "success" });
  };
  for (const [outcome, last_message, tail, expected] of [
    ["completed", "Done.", "peer__send", ["process", "answer", "process"]],
    ["completed", "", "peer__send", [undefined, undefined, undefined]],
    ["completed", "Done.", "fs__read", [undefined, undefined, undefined]],
    ["interrupted", "Done.", "peer__send", ["process", "answer", "process"]],
    ["failed", "Done.", "peer__send", ["process", "answer", "process"]],
    ["aborted", "", "fs__read", [undefined, undefined, undefined]],
  ]) {
    emit("turn_started");
    call("edit__apply_patch");
    emit("assistant_delta", { delta: "Reading. Done." });
    call("peer__discover");
    emit("assistant_persisted", { message_id: `seq-${seq}`, last_message });
    call(tail);
    emit("turn_finished", { outcome });
    const rows = app.store.messages.slice(-3);
    assert.deepEqual(rows.map((row) => row.turn_row?.kind), expected);
    if (expected[1]) assert.equal(rows[1].turn_row.text, "Done.");
    if (outcome !== "completed") {
      const view = filterHistoryRows(rows, "result");
      const summary = view.summaries.get(view.rows[0]);
      assert.equal(summary.expanded, outcome !== "interrupted");
      assert.equal(summary.process.length, 3);
      assert.equal(view.rows[0].text, last_message);
    }
  }
});

test("shell stays between the same model steps through output and turn completion", () => {
  const source = latestSource();
  let seq = 100;
  const emit = (type, payload = {}) => source.emit(type, { seq: ++seq, session_id: "A", type, payload });
  const rows = () => timelineRows(
    app.store.messages,
    app.store.snapshot.active_turn?.steps ?? [],
    app.store.snapshot.shells,
  ).map((row) => row.command ?? row.assistant_text ?? row.text);

  emit("turn_started");
  emit("user_message", { message_id: "seq-1", submission_id: "prompt-1", text: "prompt" });
  emit("assistant_delta", { delta: "before" });
  emit("tool_started", { call_id: "tool-1", name: "tool", summary: "tool" });
  emit("user_shell_started", { id: "shell-1", session_id: "A", command: "printf ok", sequence: 3 });
  assert.deepEqual(rows(), ["prompt", "before", "printf ok"]);

  emit("tool_finished", { call_id: "tool-1", outcome: "success", summary: "tool" });
  emit("assistant_delta", { delta: "after" });
  emit("user_shell_output", { id: "shell-1", session_id: "A", stream: "stdout", chunk: "ok" });
  const expected = ["prompt", "before", "printf ok", "after"];
  assert.deepEqual(rows(), expected);

  emit("turn_finished", { outcome: "completed" });
  assert.deepEqual(rows(), expected);
  emit("user_shell_finished", { id: "shell-1", session_id: "A", status: "finished", stdout: "ok" });
  assert.deepEqual(rows(), expected);
  assert.equal(app.store.snapshot.shells[0].status, "finished");

  emit("turn_started");
  emit("user_message", { message_id: "seq-5", submission_id: "prompt-2", text: "next prompt" });
  assert.deepEqual(rows(), [...expected, "next prompt"]);
});

test("timeline merges restored journal rows and snapshot steps without comparing unrelated sequences", () => {
  const messages = [
    { role: "user", text: "prompt", sequence: 100 },
    { role: "assistant", text: "persisted reply", sequence: 103 },
  ];
  const steps = [
    { assistant_text: "first live step", event_seq: 2 },
    { assistant_text: "last live step", event_seq: 4 },
  ];
  const shells = [
    { command: "restored shell", sequence: 102 },
    { command: "live shell", sequence: 104, event_seq: 3 },
  ];
  const rows = () => timelineRows(messages, steps, shells).map((row) => row.text ?? row.assistant_text ?? row.command);
  assert.deepEqual(rows(), ["prompt", "restored shell", "persisted reply", "first live step", "live shell", "last live step"]);

  messages.unshift({ role: "assistant", text: "earlier page", sequence: 99 });
  assert.deepEqual(rows(), ["earlier page", "prompt", "restored shell", "persisted reply", "first live step", "live shell", "last live step"]);
});

test("shell rejection keeps an already started shell running", async () => {
  const source = latestSource();
  source.emit("user_shell_started", {
    seq: 101,
    session_id: "A",
    type: "user_shell_started",
    payload: { id: "shell-1", session_id: "A", command: "sleep 10" },
  });
  source.emit("user_shell_rejected", {
    seq: 102,
    session_id: "A",
    type: "user_shell_rejected",
    payload: { id: "shell-1", session_id: "A", error: "already exists" },
  });
  assert.deepEqual(
    app.store.snapshot.shells.map((shell) => [shell.id, shell.status]),
    [["shell-1", "running"]],
  );

  source.emit("user_shell_rejected", {
    seq: 103,
    session_id: "A",
    type: "user_shell_rejected",
    payload: { id: "shell-2", session_id: "A", error: "spawn failed" },
  });
  assert.deepEqual(
    app.store.snapshot.shells.map((shell) => [shell.id, shell.status, shell.error]),
    [
      ["shell-1", "running", null],
      ["shell-2", "error", "spawn failed"],
    ],
  );
});

test("running a shell posts to the shell API and cancel targets one shell", async () => {
  const source = latestSource();
  source.emit("user_shell_started", {
    seq: 101,
    session_id: "A",
    type: "user_shell_started",
    payload: { id: "shell-1", session_id: "A", command: "sleep 10" },
  });
  calls.length = 0;
  assert.equal(await app.runShell("printf ok"), true);
  const submit = calls.find((path) => path.endsWith("/v1/shells?instance_id=run-A"));
  assert.ok(submit);
  assert.equal(calls.some((path) => path.includes("/v1/prompts")), false);

  calls.length = 0;
  await app.cancelShell("shell-1");
  assert.ok(calls.some((path) => path.includes("/v1/shells/shell-1")));
  assert.equal(app.store.snapshot.session.status, "idle");
});


test("shell completion during session activation survives delayed history loading", async () => {
  const shell = {
    id: "shell-1", session_id: "B", command: "printf ok", status: "running",
    stdout: "", stderr: "", stdout_truncated: false, stderr_truncated: false,
    exit_code: null, cancelled: false, error: null,
  };
  snapshots.get("B").shells = [shell];
  const pending = deferred();
  override = (url) => {
    if (url.pathname === "/v1/sessions/B/messages") return pending.promise;
    if (url.pathname === "/v1/shells") return Response.json({ session_id: "B", shells: [shell] });
  };
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  latestSource().emit("user_shell_finished", {
    seq: 6, session_id: "B", type: "user_shell_finished",
    payload: { ...shell, status: "finished", stdout: "ok\n", exit_code: 0 },
  });
  pending.resolve(Response.json({ messages: [], next_before: null }));
  await switching;
  assert.equal(app.store.snapshot.shells[0].status, "finished");
  assert.equal(app.store.snapshot.shells[0].stdout, "ok\n");
});

test("attached skills stay scoped per workspace and session across switches", async () => {
  const ws2Snap = makeSnapshot("W2A", 1);
  override = (url, init) => {
    if (url.pathname === "/v1/workspaces/ws2/start" && init?.method === "POST") {
      return Response.json({ id: "ws2", name: "ws2", path: "/tmp/ws2", status: "running" });
    }
    if (calls.at(-1)?.startsWith("/w/ws2/") && url.pathname === "/v1/state") {
      return Response.json(ws2Snap);
    }
    if (calls.at(-1)?.startsWith("/w/ws2/") && url.pathname === "/v1/sessions") {
      return Response.json({ sessions: [{ id: "W2A", is_empty_draft: true }] });
    }
  };

  app.attachSkill("review");
  assert.deepEqual(app.store.attachedSkills, ["review"]);

  await app.switchSession("B");
  assert.deepEqual(app.store.attachedSkills, []);

  app.attachSkill("debug");
  await app.switchSession("A");
  assert.deepEqual(app.store.attachedSkills, ["review"]);

  await app.switchWorkspace("ws2");
  assert.deepEqual(app.store.attachedSkills, []);

  await app.switchWorkspace("ws1");
  assert.deepEqual(app.store.attachedSkills, ["review"]);
});

test("deleting a selected session clears only that history's draft and never selects a replacement", async () => {
  const key = composerDraftKey("ws1", "A");
  const other = composerDraftKey("ws1", "B");
  composerDrafts.patch(key, { text: "remove" });
  composerDrafts.patch(other, { text: "keep" });
  const source = latestSource();
  override = (url, init) => {
    if (url.pathname === "/v1/sessions/A" && init?.method === "DELETE") {
      snapshots.delete("A");
      source.emit("session_status_changed", { session_id: "A", deleted: true, active: false });
      return new Response(null, { status: 204 });
    }
  };
  assert.equal(await app.removeSession("A"), true);
  assert.equal(app.store.snapshot, null);
  assert.deepEqual(app.store.sessions.map((item) => item.id), ["B"]);
  assert.equal(latestSource().url.search, "");
  assert.equal(composerDrafts.get(key).text, "");
  assert.equal(composerDrafts.get(other).text, "keep");
});

test("closing the last instance keeps the draft and follows new sessions via the workspace stream", async () => {
  const key = composerDraftKey("ws1", "A");
  composerDrafts.patch(key, { text: "unfinished", skills: ["git"] });
  const source = latestSource();
  const requests = [];
  override = (url, init) => {
    requests.push([url.pathname, init.method, url.searchParams.get("instance_id")]);
    if (url.pathname === "/v1/sessions/A/close") {
      snapshots.clear();
      return new Response(null, { status: 204 });
    }
  };
  await app.closeSession();
  assert.deepEqual(requests, [["/v1/sessions/A/close", "POST", "run-A"]]);
  assert.equal(source.closed, true);
  assert.equal(app.store.snapshot, null);
  assert.deepEqual(app.store.sessions, []);
  const list = latestSource();
  assert.equal(list.url.pathname, "/w/ws1/v1/events");
  assert.equal(list.url.search, "");
  const other = { id: "B", is_empty_draft: true, active: true, status: "idle" };
  list.emit("session_status_changed", { session_id: "B", session: other, active: true, deleted: false });
  assert.equal(app.store.sessions[0].id, "B");
  assert.equal(app.store.snapshot, null);
  list.emit("session_status_changed", { session_id: "B", active: false, deleted: false });
  assert.deepEqual(app.store.sessions, []);
  snapshots.set("A", makeSnapshot("A", 3, {}, "reopened"));
  list.onerror();
  const next = await reconnect();
  assert.equal(next.url.search, "");
  assert.equal(app.store.snapshot, null);
  await app.switchSession("A");
  assert.equal(app.store.snapshot.instance_id, "reopened");
  assert.equal(composerDrafts.get(key).text, "unfinished");
  assert.deepEqual(app.store.attachedSkills, ["git"]);
});

test("a fresh workspace without an instance subscribes only to the list and allows explicit creation", async () => {
  await app.logout();
  snapshots.clear();
  saved.clear();
  await app.login("token");
  assert.equal(app.store.snapshot, null);
  assert.equal(latestSource().url.search, "");
  const created = makeSnapshot("C", 7, {}, "created");
  override = (url, init) => {
    if (url.pathname === "/v1/sessions" && init?.method === "POST") {
      snapshots.set("C", created);
      return Response.json({ session_id: "C", instance_id: "created", snapshot: created });
    }
  };
  await app.startNewSession();
  assert.equal(app.store.snapshot.session.id, "C");
  assert.equal(latestSource().url.searchParams.get("instance_id"), "created");
  assert.equal(latestSource().url.searchParams.get("after_seq"), "7");
  assert.equal(calls.some((path) => path.includes("/settings")), false);
});

test("the new connection supplies list changes missed during selection without moving its detail cursor", async () => {
  const source = latestSource();
  const resume = deferred();
  override = (url) => url.pathname.endsWith("/resume") ? resume.promise : undefined;
  const switching = app.switchSession("B");
  assert.equal(source.closed, true);
  const snapshot = snapshots.get("B");
  resume.resolve(Response.json({ session_id: "B", instance_id: "run-B", snapshot }));
  await switching;
  const current = latestSource();
  const session = { id: "A", active: true, is_empty_draft: false, pending_permissions_count: 2 };
  current.emit("session_list", { sessions: [session, { id: "B", active: true }] });
  source.emit("session_status_changed", { session_id: "A", pending_permissions_count: 7, active: true });
  assert.equal(app.store.sessions[0].pending_permissions_count, 2);
  current.emit("session_status_changed", { session_id: "A", session: { ...session, pending_permissions_count: 1 },
    status: "running", active: true, pending_permissions_count: 1, pending_questions_count: 0 });
  assert.equal(app.store.sessions[0].pending_permissions_count, 1);
  current.onerror();
  const next = await reconnect();
  assert.equal(next.url.searchParams.get("session_id"), "B");
  assert.equal(next.url.searchParams.get("after_seq"), "5");
});

test("restarting a background workspace stops and starts it without switching active workspace", async () => {
  const actions = [];
  override = (url, init) => {
    if (url.pathname === "/v1/workspaces" && (!init?.method || init.method === "GET")) {
      return Response.json({
        default_workspace_id: "ws1",
        workspaces: [
          { id: "ws1", name: "ws1", path: "/tmp/ws1", status: "running" },
          { id: "ws2", name: "ws2", path: "/tmp/ws2", status: "running" },
        ],
      });
    }
    if (url.pathname === "/v1/workspaces/ws2/stop" && init?.method === "POST") {
      actions.push("stop:ws2");
      return new Response(null, { status: 204 });
    }
    if (url.pathname === "/v1/workspaces/ws2/start" && init?.method === "POST") {
      actions.push("start:ws2");
      return Response.json({ id: "ws2", name: "ws2", path: "/tmp/ws2", status: "running" });
    }
  };

  await app.refreshWorkspaces();
  assert.equal(app.store.workspaces.find((item) => item.id === "ws2")?.status, "running");

  const ok = await app.restartWorkspace("ws2");
  assert.equal(ok, true);
  assert.deepEqual(actions, ["stop:ws2", "start:ws2"]);
  assert.equal(app.store.activeWorkspaceId, "ws1");
  assert.equal(app.store.snapshot.session.id, "A");
  assert.equal(app.store.workspaces.find((item) => item.id === "ws2")?.status, "running");
});

for (const latest of [80, 180]) {
  test(`reconnecting to a replacement at sequence ${latest} installs its view and history`, async () => {
    const old = latestSource();
    old.emit("assistant_delta", { seq: 101, session_id: "A", type: "assistant_delta", payload: { delta: "old" } });
    old.emit("permission_requested", { seq: 102, session_id: "A", type: "permission_requested", payload: { request_id: "old" } });
    snapshots.set("A", makeSnapshot("A", latest, {}, "fresh"));
    override = (url) => url.pathname.endsWith("/messages")
      ? Response.json({ messages: [{ id: "seq-1", role: "user", text: "fresh history" }] }) : undefined;
    old.onerror();
    app.reconnectNow();
    await until(() => latestSource() !== old);
    const next = latestSource();
    assert.equal(next.url.searchParams.get("instance_id"), "fresh");
    assert.equal(next.url.searchParams.get("after_seq"), String(latest));
    assert.equal(app.store.snapshot.instance_id, "fresh");
    assert.equal(app.store.snapshot.active_turn, null);
    assert.deepEqual(app.store.snapshot.pending_permissions, []);
    assert.deepEqual(app.store.messages.map(({ text }) => text), ["fresh history"]);
    old.emit("assistant_delta", { seq: 300, session_id: "A", type: "assistant_delta", payload: { delta: "late" } });
    next.emit("assistant_delta", { seq: latest + 1, session_id: "A", type: "assistant_delta", payload: { delta: "new" } });
    assert.equal(app.store.snapshot.active_turn.steps[0].assistant_text, "new");
  });
}

test("old commands and late responses cannot change a reopened session", async () => {
  const old = latestSource();
  const setting = deferred();
  const selection = deferred();
  const children = deferred();
  const settings = [];
  let waitForChildren = true;
  override = (url, init) => {
    if (url.pathname === "/v1/settings") {
      const instance = url.searchParams.get("instance_id");
      settings.push([instance, JSON.parse(init.body).permission_mode]);
      return instance === "run-A" ? setting.promise : new Response(null, { status: 202 });
    }
    if (url.pathname.endsWith("/history/select")) {
      assert.equal(url.searchParams.get("instance_id"), "run-A");
      return selection.promise;
    }
    if (url.pathname.endsWith("/children") && waitForChildren) {
      waitForChildren = false;
      return children.promise;
    }
  };
  const loadChildren = app.refreshChildSessions();
  const select = app.selectHistoryEntry("A", "entry-7");
  const first = app.patchSettings({ permission_mode: "safe" });
  const queued = app.patchSettings({ permission_mode: "auto" });
  await until(() => settings.length === 1);
  snapshots.set("A", makeSnapshot("A", 100, {}, "fresh"));
  old.emit("resync_required", { reason: "instance_changed", instance_id: "fresh" });
  await until(() => latestSource() !== old);
  assert.deepEqual(app.store.settingsPending, []);
  assert.equal(await app.patchSettings({ permission_mode: "auto" }), true);
  latestSource().emit("settings_changed", {
    seq: 101, session_id: "A", type: "settings_changed",
    payload: { ...snapshots.get("A").settings, permission_mode: "auto" },
  });
  setting.resolve(Response.json({ error: { message: "old response" } }, { status: 409 }));
  selection.resolve(Response.json({ session_id: "A", draft: { text: "old draft" } }));
  children.resolve(Response.json({ children: [{ child_session_id: "old" }] }));
  await loadChildren;
  assert.equal(await select, null);
  assert.equal(await first, false);
  assert.equal(await queued, false);
  assert.deepEqual(settings, [["run-A", "safe"], ["fresh", "auto"]]);
  assert.equal(app.store.snapshot.settings.permission_mode, "auto");
  assert.equal(app.store.errorBanner, null);
  assert.deepEqual(app.store.childSessions, []);
});

test("a stale interrupt refreshes the instance without repeating the command", async () => {
  const source = latestSource();
  const interrupts = [];
  snapshots.set("A", makeSnapshot("A", 120, {}, "fresh"));
  override = (url) => {
    if (url.pathname === "/v1/interrupt") {
      interrupts.push([url.searchParams.get("session_id"), url.searchParams.get("instance_id")]);
      return Response.json({ error: { code: "instance_changed", message: "reopened" } }, { status: 409 });
    }
  };
  await app.interrupt();
  await until(() => latestSource() !== source);
  assert.deepEqual(interrupts, [["A", "run-A"]]);
  assert.equal(latestSource().url.searchParams.get("instance_id"), "fresh");
  assert.equal(app.store.snapshot.instance_id, "fresh");
});

test("a failed replacement history read cannot reconnect using the abandoned cursor", async () => {
  const old = latestSource();
  old.onerror();
  snapshots.set("A", makeSnapshot("A", 180, {}, "fresh"));
  override = (url) => url.pathname.endsWith("/messages")
    ? Response.json({ error: { message: "history unavailable" } }, { status: 503 }) : undefined;
  app.reconnectNow();
  await until(() => app.store.errorBanner?.message === "history unavailable");
  assert.equal(old.closed, true);
  assert.equal(latestSource(), old);
  override = undefined;
  app.reconnectNow();
  await until(() => latestSource() !== old);
  const source = latestSource();
  assert.equal(source.url.searchParams.get("instance_id"), "fresh");
  assert.equal(source.url.searchParams.get("after_seq"), "180");
});

test("returning to a replaced cached instance reads its history after activation", async () => {
  await app.switchSession("B");
  await app.switchSession("A");
  const activation = deferred();
  let text = "before resume";
  override = (url) => {
    if (url.pathname === "/v1/sessions/B/resume") return activation.promise;
    if (url.pathname === "/v1/sessions/B/messages") {
      return Response.json({ messages: [{ role: "user", id: "seq-1", text }] });
    }
  };
  const switching = app.switchSession("B");
  await tick();
  text = "after resume";
  const snapshot = makeSnapshot("B", 50, {}, "new-B");
  activation.resolve(Response.json({ session_id: "B", instance_id: "new-B", snapshot }));
  await switching;
  assert.equal(latestSource().url.searchParams.get("instance_id"), "new-B");
  assert.equal(app.store.messages[0].text, "after resume");
});

test("deselecting leaves the instance running and keeps receiving list updates", async () => {
  const source = latestSource();
  app.deselectSession();
  await tick();
  assert.equal(source.closed, true);
  assert.equal(app.store.snapshot, null);
  assert.equal(latestSource().url.search, "");
  assert.deepEqual(calls, []);
  latestSource().emit("session_status_changed", {
    session_id: "A", active: true, status: "running", pending_questions_count: 1, pending_permissions_count: 0,
  });
  assert.equal(app.store.sessions.find((row) => row.id === "A").pending_questions_count, 1);
  await app.switchSession("A");
  assert.equal(app.store.snapshot.instance_id, "run-A");
});

test("list-only reconnect detects expired authentication without reopening a session", async () => {
  app.deselectSession();
  const source = latestSource();
  override = (url) => url.pathname === "/v1/sessions"
    ? Response.json({ error: { message: "login required" } }, { status: 401 }) : undefined;
  source.onerror();
  app.reconnectNow();
  await until(() => app.store.authStatus === "unauthenticated");
  assert.equal(latestSource(), source);
  assert.equal(app.store.snapshot, null);
});

test("an interrupted snapshot turn can finish before its user row loads", async () => {
  const history = deferred();
  const timing = { started_at_ms: 100, waiting_ms: 0 };
  snapshots.get("B").active_turn = { user_message_id: "seq-9", timing, steps: [] };
  override = (url) => url.pathname === "/v1/sessions/B/messages" ? history.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  const final = { ...timing, finished_at_ms: 200, outcome: "interrupted" };
  latestSource().emit("turn_finished", {
    seq: 6, session_id: "B", type: "turn_finished", payload: { outcome: "interrupted", timing: final },
  });
  history.resolve(Response.json({ messages: [
    { id: "seq-9", role: "user", text: "stop" },
    { id: "seq-12", role: "user", text: "next" },
  ] }));
  await switching;
  assert.deepEqual(app.store.messages.map((row) => row.turn_timing), [final, undefined]);
});

test("a late history page keeps messages streamed while opening the session", async () => {
  const history = deferred();
  override = (url) => url.pathname === "/v1/sessions/B/messages" ? history.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  const source = latestSource();
  const emit = (seq, type, payload) => source.emit(type, { seq, type, payload, session_id: "B" });
  emit(6, "user_message", { submission_id: "u", message_id: "seq-9", text: "new" });
  emit(7, "assistant_delta", { delta: "live answer" });
  emit(8, "assistant_persisted", { message_id: "seq-11" });
  emit(9, "turn_finished", { outcome: "completed" });
  history.resolve(Response.json({
    messages: [{ id: "seq-7", role: "user", text: "earlier" }],
    next_before: 7,
  }));
  await switching;
  assert.deepEqual(app.store.messages.map((row) => row.text), ["earlier", "new", "live answer"]);
  assert.equal(app.store.nextBefore, 7);
});

test("a slower child query does not replace newer child activity on the same connection", async () => {
  const pending = deferred();
  let first = true;
  override = (url) => {
    if (!url.pathname.endsWith("/children")) return;
    if (first) {
      first = false;
      return pending.promise;
    }
    return Response.json({ children: [{ child_session_id: "newer" }] });
  };
  const old = app.refreshChildSessions();
  latestSource().emit("child_session_activity", { seq: 101, session_id: "A", type: "child_session_activity", payload: {} });
  await until(() => app.store.childSessions[0]?.child_session_id === "newer");
  pending.resolve(Response.json({ children: [] }));
  await old;
  assert.equal(app.store.childSessions[0]?.child_session_id, "newer");
});

test("resync preserves local skill references, reopening adopts the other tab's saved draft", async () => {
  const key = composerDraftKey("ws1", "A");
  const otherTab = new ComposerDraftStore({ storage });
  const selected = { entry_id: "entry-5", names: ["local"] };
  app.setAttachedSkills(["local"], selected);
  composerDrafts.patch(key, { text: "typing" });
  otherTab.patch(key, { text: "other tab", skills: ["shared"] });
  const source = latestSource();
  source.emit("resync_required", {});
  await until(() => latestSource() !== source);
  assert.deepEqual(app.store.attachedSkills, ["local"]);
  assert.equal(composerDrafts.get(key).text, "typing");
  assert.deepEqual(composerDrafts.get(key).historySkills, selected);
  await app.switchSession("B");
  await app.switchSession("A");
  assert.deepEqual(app.store.attachedSkills, ["shared"]);
  assert.equal(composerDrafts.get(key).text, "other tab");
  assert.equal(composerDrafts.get(key).historySkills, undefined);
});

test("a history page between provisional input and its journal id leaves a single user row", async () => {
  const history = deferred();
  override = (url) => url.pathname === "/v1/sessions/B/messages" ? history.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  const input = (seq, message_id) => latestSource().emit("user_message", {
    seq, session_id: "B", type: "user_message", payload: { submission_id: "u", message_id, text: "input" },
  });
  input(6, null);
  history.resolve(Response.json({ messages: [{ id: "seq-7", role: "user", text: "input", sequence: 7 }] }));
  await switching;
  input(7, "seq-7");
  assert.deepEqual(app.store.messages.map((row) => row.id), ["seq-7"]);
});

test("a late reconnect probe keeps the newer history reload cursor", async () => {
  const probe = deferred();
  let first = true;
  override = (url) => {
    if (url.pathname.endsWith("/undo")) return new Response(null, { status: 202 });
    if (url.pathname === "/v1/state" && first) {
      first = false;
      return probe.promise;
    }
    if (url.pathname.endsWith("/messages")) {
      return Response.json({ messages: [{ id: "seq-9", role: "user", text: "current" }] });
    }
  };
  const before = latestSource();
  before.onerror();
  app.reconnectNow();
  await until(() => !first);
  snapshots.set("A", makeSnapshot("A", 120));
  await app.undo();
  assert.equal(app.store.snapshot.latest_seq, 120);
  probe.resolve(Response.json(makeSnapshot("A", 105)));
  await until(() => latestSource() !== before);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "120");
});

test("a delayed resync cannot replace a newer navigation snapshot from the same instance", async () => {
  const old = deferred();
  let historyReads = 0;
  override = (url) => {
    if (url.pathname.endsWith("/undo")) return new Response(null, { status: 202 });
    if (url.pathname.endsWith("/messages")) {
      if (++historyReads === 1) return old.promise;
      return Response.json({ messages: [{ id: "seq-9", role: "user", text: "current" }] });
    }
  };
  const source = latestSource();
  source.emit("resync_required", {});
  await until(() => historyReads === 1);
  snapshots.set("A", makeSnapshot("A", 120));
  await app.undo();
  assert.equal(app.store.snapshot.latest_seq, 120);
  old.resolve(Response.json({ messages: [{ id: "seq-1", role: "user", text: "old" }] }));
  await until(() => latestSource() !== source);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "120");
  assert.equal(app.store.snapshot.latest_seq, 120);
  assert.equal(app.store.messages[0].text, "current");
});
