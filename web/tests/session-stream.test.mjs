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

function envelope(seq, sessionId, type = "assistant_delta") {
  return { seq, ts_ms: seq, session_id: sessionId, type, payload: null };
}

test("binds explicit session, dedupes envelopes and filters other sessions", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect("s1", 5, (event) => events.push(event));
  const es = MockEventSource.instances[0];

  assert.deepEqual(events.at(-1), { type: "connection", status: "connecting" });
  assert.equal(es.url, "/v1/events?after_seq=5&session_id=s1");
  assert.deepEqual(es.options, { withCredentials: true });

  es.open();
  assert.deepEqual(events.at(-1), { type: "connection", status: "connected" });

  es.dispatchJson("assistant_delta", envelope(6, "s1"));
  assert.equal(events.at(-1).type, "envelope");
  assert.equal(events.at(-1).envelope.seq, 6);
  assert.equal(stream.cursorFor("s1"), 6);

  es.dispatchJson("assistant_delta", envelope(6, "s1"));
  assert.equal(events.filter((event) => event.type === "envelope").length, 1);

  es.dispatchJson("assistant_delta", envelope(7, "s2"));
  assert.equal(stream.cursorFor("s1"), 6);
  assert.equal(events.filter((event) => event.type === "envelope").length, 1);

  es.dispatchJson("session_switched", envelope(7, "s2", "session_switched"));
  assert.equal(stream.cursorFor("s1"), 7);
  assert.equal(events.at(-1).envelope.type, "session_switched");
});

test("application errors keep the event stream open for subsequent messages", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect("s1", 0, (event) => events.push(event));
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
  stream.connect("s1", 3, (event) => events.push(event));
  const es = MockEventSource.instances[0];

  es.fail();
  assert.equal(timers.length, 1);
  assert.equal(timers[0].delay, 1000);
  const pending = timers[0];

  stream.stop();
  assert.equal(pending.cleared, true);

  stream.connect("s2", 0, (event) => events.push(event));
  pending.fn();
  assert.equal(events.some((event) => event.type === "reconnect"), false);
});

test("connection failures request reconnection with increasing delay", () => {
  resetMocks();
  const stream = new SessionStream();
  const events = [];
  stream.connect("s1", 0, (event) => events.push(event));
  const first = MockEventSource.instances[0];

  first.fail();
  assert.deepEqual(events.at(-1), { type: "connection", status: "reconnecting" });
  assert.equal(timers.at(-1).delay, 1000);
  runTimers();
  assert.equal(events.at(-1).type, "reconnect");

  stream.connect("s1", stream.cursorFor("s1"), (event) => events.push(event));
  const second = MockEventSource.instances[1];
  second.fail();
  assert.equal(timers.at(-1).delay, 2000);

});
