import assert from "node:assert/strict";
import { beforeEach, afterEach, test } from "node:test";
import { createRoot } from "solid-js";

const saved = new Map([["letcode.activeSessionId", "A"]]);
const windowListeners = new Map();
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
globalThis.document = { hidden: false, addEventListener() {} };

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
const makeSnapshot = (id, seq) => ({
  latest_seq: seq,
  session: { id, title: id, status: "idle" },
  settings: { models: [] },
  active_turn: null,
  queued_prompts: [],
  pending_permissions: [],
  pending_questions: [],
  tasks: [],
  todos: [],
  token_usage: null,
});
const missing = () => Response.json({ error: { message: "missing" } }, { status: 404 });

globalThis.fetch = async (path, init) => {
  const url = new URL(path, "http://localhost");
  calls?.push(path);
  const custom = override?.(url, init);
  if (custom !== undefined) return custom;
  if (url.pathname.startsWith("/v1/auth/")) return new Response(null, { status: 204 });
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
  snapshots = new Map([["A", makeSnapshot("A", 100)], ["B", makeSnapshot("B", 5)]]);
  defaultId = "A";
  saved.clear();
  saved.set("letcode.activeSessionId", "A");
  windowListeners.clear();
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
  assert.equal(saved.get("letcode.activeSessionId"), "B");
  assert.equal(oldSource.closed, true);
  assert.equal(calls.some((path) => path === "/v1/sessions/A/resume"), false);
  oldSource.emit("turn_started", { seq: 101, session_id: "A", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "idle");
  sourceB.emit("turn_started", { seq: 6, session_id: "B", type: "turn_started", payload: {} });
  assert.equal(app.store.snapshot.session.status, "running");
});

test("recovery rebinds an unavailable session to an available session", async () => {
  snapshots.delete("A");
  defaultId = "B";
  const source = latestSource();
  source.emit("resync_required", {});
  await until(() => app.store.snapshot.session.id === "B");
  assert.equal(saved.get("letcode.activeSessionId"), "B");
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

test("a remote session switch selects and reconnects the effective session", async () => {
  latestSource().emit("session_switched", {
    seq: 101,
    session_id: "B",
    type: "session_switched",
    payload: { session_id: "B", kind: "resume" },
  });
  await until(() => latestSource().url.searchParams.get("session_id") === "B");
  assert.equal(app.store.snapshot.session.id, "B");
  assert.equal(saved.get("letcode.activeSessionId"), "B");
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
    assert.equal(saved.get("letcode.activeSessionId"), "A");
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
