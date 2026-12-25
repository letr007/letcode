import test from "node:test";
import assert from "node:assert/strict";

import { SessionStream } from "../src/session/stream.ts";

class MockEventSource {
  static instances = [];

  constructor(url, options) {
    this.url = url;
    this.options = options;
    this.handlers = new Map();
    this.closed = false;
    this.onopen = null;
    this.onerror = null;
    MockEventSource.instances.push(this);
  }

  addEventListener(name, handler) {
    const list = this.handlers.get(name) ?? [];
    list.push(handler);
    this.handlers.set(name, list);
  }

  dispatch(name, data) {
    const event = new MessageEvent(name, { data });
    for (const handler of this.handlers.get(name) ?? []) {
      handler(event);
    }
    if (name === "error") this.onerror?.(event);
  }

  dispatchJson(name, payload) {
    this.dispatch(name, JSON.stringify(payload));
  }

  open() {
    this.onopen?.();
  }

  fail() {
    this.onerror?.();
  }

  close() {
    this.closed = true;
  }
}

const timers = [];
let timerId = 0;

globalThis.EventSource = MockEventSource;
globalThis.window = {
  setTimeout(fn, delay) {
    timerId += 1;
    timers.push({ id: timerId, fn, delay, cleared: false });
    return timerId;
  },
  clearTimeout(id) {
    const timer = timers.find((item) => item.id === id);
    if (timer) {
      timer.cleared = true;
    }
  },
};

function resetMocks() {
  MockEventSource.instances.length = 0;
  timers.length = 0;
  timerId = 0;
}

function runTimers() {
  for (const timer of timers) {
    if (!timer.cleared) {
      timer.cleared = true;
      timer.fn();
    }
  }
}

function target(session_id, instance_id = `instance-${session_id}`) {
  return { session_id, instance_id };
}

function envelope(seq, sessionId, type = "assistant_delta") {
  return { seq, ts_ms: seq, ...target(sessionId), type, payload: null };
}

test("binds explicit session, dedupes envelopes and filters other sessions", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect(target("s1"), 5, (event) => events.push(event));
  const es = MockEventSource.instances[0];

  assert.deepEqual(events.at(-1), { type: "connection", status: "connecting" });
  assert.equal(es.url, "/v1/events?after_seq=5&session_id=s1&instance_id=instance-s1");
  assert.deepEqual(es.options, { withCredentials: true });

  es.open();
  assert.deepEqual(events.at(-1), { type: "connection", status: "connected" });

  es.dispatchJson("assistant_delta", envelope(6, "s1"));
  assert.equal(events.at(-1).type, "envelope");
  assert.equal(events.at(-1).envelope.seq, 6);
  assert.equal(stream.cursorFor(target("s1")), 6);

  es.dispatchJson("assistant_delta", envelope(6, "s1"));
  assert.equal(events.filter((event) => event.type === "envelope").length, 1);

  es.dispatchJson("assistant_delta", envelope(7, "s2"));
  assert.equal(stream.cursorFor(target("s1")), 6);
  assert.equal(events.filter((event) => event.type === "envelope").length, 1);

  es.dispatchJson("session_switched", envelope(7, "s2", "session_switched"));
  assert.equal(stream.cursorFor(target("s1")), 6);
  assert.equal(events.at(-1).envelope.type, "session_switched");
});

test("application errors keep the event stream open for subsequent messages", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect(target("s1"), 0, (event) => events.push(event));
  const source = MockEventSource.instances[0];
  source.dispatchJson("error", envelope(1, "s1", "error"));
  source.dispatchJson("assistant_delta", envelope(2, "s1"));
  assert.equal(source.closed, false);
  assert.equal(timers.length, 0);
  assert.deepEqual(events.filter((event) => event.type === "envelope").map((event) => event.envelope.type), ["error", "assistant_delta"]);
});

test("stop cancels reconnect timer and queued callback cannot reach a new listener", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect(target("s1"), 3, (event) => events.push(event));
  const es = MockEventSource.instances[0];

  es.fail();
  assert.equal(timers.length, 1);
  assert.equal(timers[0].delay, 1000);
  const pending = timers[0];

  stream.stop();
  assert.equal(pending.cleared, true);

  stream.connect(target("s2"), 0, (event) => events.push(event));
  pending.fn();
  assert.equal(events.some((event) => event.type === "reconnect"), false);
});

test("connection failures request reconnection with increasing delay", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect(target("s1"), 0, (event) => events.push(event));
  const first = MockEventSource.instances[0];

  first.fail();
  assert.deepEqual(events.at(-1), { type: "connection", status: "reconnecting" });
  assert.equal(timers.at(-1).delay, 1000);
  runTimers();
  assert.equal(events.at(-1).type, "reconnect");

  stream.connect(target("s1"), stream.cursorFor(target("s1")), (event) => events.push(event));
  const second = MockEventSource.instances[1];
  second.fail();
  assert.equal(timers.at(-1).delay, 2000);

});

test("a new instance never consumes an earlier instance's cursor or late events", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  const old = target("s1", "old");
  const fresh = target("s1", "fresh");
  stream.connect(old, 50, (event) => events.push(event));
  const previous = MockEventSource.instances.at(-1);
  assert.equal(stream.cursorFor(fresh), undefined);
  previous.dispatchJson("assistant_delta", { ...envelope(51, "s1"), ...fresh });
  assert.equal(events.at(-1).type, "resync_required");
  assert.equal(previous.closed, true);
  assert.equal(stream.cursorFor(old), 50);
  stream.connect(fresh, 80, (event) => events.push(event));
  previous.dispatchJson("assistant_delta", { ...envelope(90, "s1"), ...old });
  assert.equal(stream.cursorFor(fresh), 80);
  assert.equal(stream.cursorFor(old), undefined);
  const next = MockEventSource.instances.at(-1);
  next.dispatchJson("assistant_delta", { ...envelope(81, "s1"), ...fresh });
  assert.deepEqual(events.filter((event) => event.type === "envelope").map(({ envelope }) => envelope.seq), [81]);
});

test("a changed instance between the state read and handshake requires a new view", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  const old = target("s1", "old");
  stream.connect(old, 50, (event) => events.push(event));
  MockEventSource.instances.at(-1).dispatchJson("connected", { latest_seq: 80, instance_id: "fresh" });
  assert.equal(stream.cursorFor(old), 50);
  assert.equal(events.at(-1).type, "resync_required");
});

test("a list-only connection never carries or advances a detail cursor", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  const listener = (event) => events.push(event);
  stream.connect(target("s1"), 5, listener);
  const previous = MockEventSource.instances[0];
  stream.connect(null, 0, listener);
  const list = MockEventSource.instances[1];
  assert.equal(previous.closed, true);
  assert.equal(list.url, "/v1/events");
  previous.dispatchJson("session_list", { sessions: [{ id: "old" }] });
  list.dispatchJson("session_list", { sessions: [] });
  list.dispatchJson("session_status_changed", { session_id: "s2", active: true });
  list.dispatchJson("session_list", { sessions: [{ id: "s2" }] });
  list.dispatchJson("assistant_delta", envelope(6, "s1"));
  assert.deepEqual(events.slice(2), [
    { type: "session_list", list: { sessions: [] } },
    { type: "session_status", change: { session_id: "s2", active: true } },
    { type: "session_list", list: { sessions: [{ id: "s2" }] } },
  ]);
  assert.equal(stream.cursorFor(target("s1")), undefined);
});

test("each tab follows its own child across replacement and reconnect without advancing the parent cursor", () => {
  resetMocks();
  const parent = target("parent");
  const tabs = [new SessionStream(), new SessionStream()];
  const received = [[], []];
  function select(index, id) {
    tabs[index].selectChild({ target: parent, id, receive: (output) => received[index].push(output) });
    return MockEventSource.instances.at(-1);
  }
  function send(source, child, instance, output) {
    source.dispatchJson("child_session_output", {
      ...parent, child_session_id: child, child_instance_id: instance, output,
    });
  }
  const snapshot = { kind: "snapshot", messages: [], active_turn: { steps: [] } };
  const delta = { kind: "assistant_delta", delta: "answer" };
  for (const stream of tabs) stream.connect(parent, 17, () => {});
  const left = select(0, "a");
  const right = select(1, "b");
  assert.match(left.url, /after_seq=17.*child_session_id=a/);
  assert.match(right.url, /after_seq=17.*child_session_id=b/);
  send(left, "a", "old", snapshot);
  send(right, "b", "other", snapshot);
  send(left, "a", "new", snapshot);
  send(left, "a", "old", delta);
  send(right, "a", "new", delta);
  send(left, "a", "new", delta);
  assert.deepEqual(received[0], [snapshot, snapshot, delta]);
  assert.deepEqual(received[1], [snapshot]);
  assert.equal(tabs[0].cursorFor(parent), 17);

  tabs[0].connect(parent, 17, () => {});
  const resumed = MockEventSource.instances.at(-1);
  assert.match(resumed.url, /after_seq=17.*child_session_id=a/);
  send(left, "a", "new", delta);
  send(resumed, "a", "new", snapshot);
  tabs[0].selectChild(null);
  assert.ok(resumed.closed);
  assert.doesNotMatch(MockEventSource.instances.at(-1).url, /child_session_id/);
  send(resumed, "a", "new", delta);
  assert.deepEqual(received[0], [snapshot, snapshot, delta, snapshot]);
  assert.equal(right.closed, false);
});
