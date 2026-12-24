import assert from "node:assert/strict";
import { beforeEach, afterEach, test } from "node:test";
import { createRoot } from "solid-js";
import { timelineRows } from "../src/components/timelineRows.ts";
import { composerDraftKey, composerDrafts } from "../src/composerDrafts.ts";
import { hasComposerInput, historyDraftSnapshot } from "../src/components/composerEdit.ts";

const saved = new Map([["letcode.activeSessionId:ws1", "A"]]);
const windowListeners = new Map();
const documentListeners = new Map();
const storage = {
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
  }
  addEventListener(name, listener) { this.listeners.set(name, listener); }
  close() { this.closed = true; }
  emit(name, payload) { this.listeners.get(name)?.({ data: JSON.stringify(payload) }); }
}
globalThis.EventSource = FakeEventSource;

let override;
let calls;
let snapshots;
let defaultId;
const makeSnapshot = (id, seq, settings = {}) => ({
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
    return snapshots.has(id) ? Response.json({ session_id: id, snapshot: snapshots.get(id) }) : missing();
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
  assert.ok(calls.some((path) => path.includes("/v1/sessions?")));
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

test("resync keeps one live row per recorded reply through tool completion and turn finish", async () => {
  const text = "Checking the files";
  const tool = { call_id: "read-1", name: "fs__read", summary: "read", status: "running", output: "" };
  const reply = (sequence, tools) => ({ id: `seq-${sequence}`, sequence, role: "assistant", text, tools });
  const step = (message_id, tools) => ({ message_id, assistant_text: text, reasoning: "", reasoning_done: true, tools });
  const snapshot = snapshots.get("A");
  snapshot.session.status = "running";
  snapshot.active_turn = { steps: [step("seq-9", []), step(null, [tool])] };
  override = (url) => url.pathname.endsWith("/messages")
    ? Response.json({ messages: [reply(4, []), reply(9, []), reply(11, [tool])], next_before: 1 })
    : undefined;
  const oldSource = latestSource();
  oldSource.emit("resync_required", {});
  await until(() => latestSource() !== oldSource);
  const rows = () => timelineRows(app.store.messages, app.store.snapshot.active_turn?.steps ?? [], []);
  assert.deepEqual(rows().map((row) => row.text ?? row.assistant_text), [text, text, text]);
  const emit = (seq, type, payload) => latestSource().emit(type, { seq, session_id: "A", type, payload });
  emit(101, "assistant_persisted", { message_id: "seq-11" });
  emit(102, "tool_finished", { call_id: tool.call_id, outcome: "success", summary: "read", output: "contents" });
  assert.equal(rows().at(-1).tools[0].status, "success");
  emit(103, "tool_pending", { call_id: "read-2", name: tool.name });
  emit(104, "assistant_persisted", { message_id: "seq-14" });
  emit(105, "tool_finished", { call_id: "read-2", outcome: "success", summary: "read" });
  emit(106, "assistant_delta", { delta: text });
  emit(107, "assistant_persisted", { message_id: "seq-17" });
  emit(108, "turn_finished", { outcome: "completed" });
  assert.deepEqual(rows().map((row) => row.id), ["seq-4", "seq-9", "seq-11", "seq-14", "seq-17"]);
  assert.equal(rows()[2].tools[0].output, "contents");
  assert.equal(rows()[3].tools[0].call_id, "read-2");
  assert.equal(rows()[4].text, text);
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

test("recovery rebinds an unavailable session to an available session", async () => {
  snapshots.delete("A");
  defaultId = "B";
  const source = latestSource();
  source.emit("resync_required", {});
  await until(() => app.store.snapshot.session.id === "B");
  assert.equal(saved.get("letcode.activeSessionId:ws1"), "B");
  assert.equal(latestSource().url.searchParams.get("session_id"), "B");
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

test("reusing the current empty draft keeps receiving session events", async () => {
  await app.startNewSession();
  assert.equal(app.store.sessionTransition, null);
  latestSource().emit("turn_started", { seq: 101, session_id: "A", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "running");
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
  const created = makeSnapshot("B", 6, {
    model_id: "openai/gpt-4",
    model_label: "GPT-4",
    reasoning_effort: "low",
    permission_mode: "safe",
    fast_mode: null,
    fake_client: null,
    mcp_servers: [{ name: "docs", enabled: false }],
  });
  const settingsRequests = [];
  override = (url, init) => {
    if (url.pathname === "/v1/sessions" && init?.method === "POST") {
      return Response.json({ session_id: "B", snapshot: created });
    }
    if (url.pathname === "/v1/sessions" && init?.method !== "POST") {
      return Response.json({ sessions: [{ id: "A", is_empty_draft: false }] });
    }
    if (url.pathname === "/v1/settings" && init?.method === "PATCH") {
      settingsRequests.push(JSON.parse(init.body));
      return new Response(null, { status: 202 });
    }
    return undefined;
  };

  await app.startNewSession();

  assert.equal(app.store.snapshot.session.id, "B");
  assert.deepEqual(settingsRequests, [
    {
      model_id: "openai/gpt-5",
      permission_mode: "default",
      fast_mode: null,
      fake_client: null,
      reasoning_effort: "medium",
    },
    { toggle_mcp_server: "docs" },
  ]);
  assert.equal(app.store.snapshot.settings.model_id, "openai/gpt-5");
  assert.equal(app.store.snapshot.settings.permission_mode, "default");
  assert.equal(app.store.snapshot.settings.reasoning_effort, "medium");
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

test("recovery requested while activation finishes is applied after the transition", async () => {
  const pending = deferred();
  override = (url) => url.pathname === "/v1/sessions" && url.searchParams.get("session_id") === "B"
    ? pending.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  const source = latestSource();
  snapshots.set("B", makeSnapshot("B", 20));
  source.emit("resync_required", {});
  override = undefined;
  pending.resolve(Response.json({ sessions: [{ id: "A" }, { id: "B" }] }));
  await switching;
  await until(() => latestSource() !== source);
  assert.equal(app.store.sessionTransition, null);
  assert.equal(latestSource().url.searchParams.get("after_seq"), "20");
});

test("a new session starts its own replay cursor when its snapshot is temporarily unavailable", async () => {
  override = (url) => url.pathname === "/v1/state" && url.searchParams.get("session_id") === "B"
    ? Response.json({ error: { message: "temporary" } }, { status: 500 }) : undefined;
  const oldSource = latestSource();
  oldSource.emit("session_switched", {
    seq: 101,
    session_id: "B",
    type: "session_switched",
    payload: { session_id: "B", kind: "resume" },
  });
  await until(() => latestSource() !== oldSource);
  assert.equal(latestSource().url.searchParams.get("session_id"), "B");
  assert.equal(latestSource().url.searchParams.get("after_seq"), "0");
  latestSource().emit("turn_started", { seq: 6, session_id: "B", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "running");
});

test("cached session recovery uses the cached cursor when activation and state reads fail", async () => {
  await app.switchSession("B");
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
  assert.equal(latestSource().url.searchParams.get("after_seq"), "5");
});

test("a deleted activation target releases its transition before selecting a replacement", async () => {
  const pending = deferred();
  override = (url) => url.pathname === "/v1/sessions" && url.searchParams.get("session_id") === "B"
    ? pending.promise : undefined;
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  snapshots.delete("B");
  latestSource().emit("session_status_changed", { session_id: "B", deleted: true });
  override = undefined;
  pending.resolve(Response.json({ sessions: [{ id: "A" }] }));
  await switching;
  await until(() => app.store.snapshot.session.id === "A");
  assert.equal(app.store.sessionTransition, null);
  assert.equal(latestSource().url.searchParams.get("session_id"), "A");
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
  deletion.resolve(new Response(null, { status: 202 }));
  await pending;
  assert.equal(restored, false);
  assert.equal(app.store.messages.length, 1);
  const message = app.store.messages[0];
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
  assert.ok(await app.sendPrompt("Edited", attachments.map((file) => file.attachment_id), submitted.skills, submitted.historySkills));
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
  const submit = calls.find((path) => path.endsWith("/v1/shells"));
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
    if (url.pathname === "/v1/sessions" && url.searchParams.get("session_id") === "B") return pending.promise;
    if (url.pathname === "/v1/shells") return Response.json({ session_id: "B", shells: [shell] });
  };
  const switching = app.switchSession("B");
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  latestSource().emit("user_shell_finished", {
    seq: 6, session_id: "B", type: "user_shell_finished",
    payload: { ...shell, status: "finished", stdout: "ok\n", exit_code: 0 },
  });
  pending.resolve(Response.json({ sessions: [{ id: "A" }, { id: "B" }] }));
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

test("removing the sole active session recovers onto the server placeholder even when SSE delete arrives first", async () => {
  const placeholder = makeSnapshot("D", 1);
  snapshots.delete("B");
  snapshots.set("D", placeholder);
  override = (url, init) => {
    if (url.pathname === "/v1/sessions/A" && init?.method === "DELETE") {
      snapshots.delete("A");
      latestSource().emit("session_status_changed", { session_id: "A", deleted: true });
      return new Response(null, { status: 204 });
    }
    if (url.pathname === "/v1/state" && !url.searchParams.get("session_id")) {
      return Response.json(placeholder);
    }
    if (url.pathname === "/v1/sessions") {
      return Response.json({ sessions: [{ id: "D", is_empty_draft: true }] });
    }
  };

  latestSource().emit("session_status_changed", { session_id: "B", deleted: true });
  const removed = await app.removeSession("A");
  assert.equal(removed, true);
  assert.equal(app.store.snapshot.session.id, "D");
  assert.deepEqual(app.store.sessions.map((item) => item.id), ["D"]);
  assert.equal(latestSource().url.searchParams.get("session_id"), "D");
});

test("removing the active session switches to the next session without racing SSE delete", async () => {
  override = (url, init) => {
    if (url.pathname === "/v1/sessions/A" && init?.method === "DELETE") {
      snapshots.delete("A");
      latestSource().emit("session_status_changed", { session_id: "A", deleted: true });
      return new Response(null, { status: 204 });
    }
    if (url.pathname === "/v1/sessions") {
      return Response.json({ sessions: [{ id: "B" }] });
    }
  };

  const removed = await app.removeSession("A");
  assert.equal(removed, true);
  assert.equal(app.store.snapshot.session.id, "B");
  assert.deepEqual(app.store.sessions.map((item) => item.id), ["B"]);
  assert.equal(latestSource().url.searchParams.get("session_id"), "B");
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
