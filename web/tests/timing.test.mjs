import assert from "node:assert/strict";
import { test } from "node:test";
import { createMemo, createRoot, createSignal } from "solid-js";
import { childTimeline } from "../src/components/childTimeline.ts";
import {
  formatDuration,
  toolRange,
  turnDurations,
  useTimingEnd,
  waitingKind,
} from "../src/components/timing.ts";

test("elapsed time includes pending and past waits, counted only for the matching session", () => {
  const pending = { pending_permissions: [{ child_session_id: "child" }], pending_questions: [{}] };
  assert.equal(waitingKind(pending), "answer");
  assert.equal(waitingKind(pending, "child"), "approval");
  const timing = { started_at_ms: 1000, waiting_ms: 5000, waiting_since_ms: 66000 };
  const running = turnDurations(timing, 84000);
  assert.deepEqual(running, { total: 83000, waiting: 18000, cumulative: 23000 });
  assert.equal(formatDuration(running.total), "1m 23s");
  assert.deepEqual(turnDurations({ ...timing, waiting_since_ms: null, waiting_ms: 23000 }, 85000), {
    total: 84000, waiting: undefined, cumulative: 23000,
  });
  assert.deepEqual(turnDurations(timing, 900), { total: 0, waiting: 0, cumulative: 0 });
  assert.equal(formatDuration(999, true), "0s");
  assert.equal(formatDuration(999), "<1s");
  assert.equal(formatDuration(3723000), "1h 02m 03s");
});

test("parallel tools span the earliest start to the last finish without inventing missing times", () => {
  const first = { status: "success", started_at_ms: 1000, finished_at_ms: 6000 };
  const second = { status: "failure", started_at_ms: 2000, finished_at_ms: 2450 };
  assert.deepEqual(toolRange([second, first]), { started_at_ms: 1000, finished_at_ms: 6000 });
  assert.deepEqual(toolRange([first, { status: "running", started_at_ms: 4000 }]), {
    started_at_ms: 1000, finished_at_ms: undefined,
  });
  assert.equal(toolRange([{ status: "success", started_at_ms: 3000 }]), undefined);
  assert.equal(toolRange([{ status: "running" }]), undefined);
});

test("child calls keep the recorded start and the current stream in one tool row", () => {
  const call = { call_id: "one", status: "running" };
  const timing = { started_at_ms: 1000, waiting_ms: 0 };
  const child = childTimeline(
    [{ role: "assistant", tools: [{ ...call, started_at_ms: 2000 }] }],
    { timing, steps: [{ tools: [{ ...call, output: "stream" }] }] },
  );
  assert.deepEqual(child.timing, timing);
  assert.equal(child.steps.length, 0);
  const tool = child.messages[0].tools[0];
  assert.equal(tool.started_at_ms, 2000);
  assert.equal(tool.output, "stream");
});

test("live labels share a second clock, catch up after a pause and stop updating when finished", () => {
  const originalWindow = globalThis.window;
  const originalNow = Date.now;
  let now = 5000;
  const callbacks = new Set();
  let dispose;
  try {
    Date.now = () => now;
    globalThis.window = {
      setInterval(callback, delay) {
        assert.equal(delay, 1000);
        callbacks.add(callback);
        return callback;
      },
      clearInterval: (callback) => callbacks.delete(callback),
    };
    let renders = 0;
    const { end, task, finish, stop } = createRoot((cleanup) => {
      dispose = cleanup;
      const [turn, finish] = createSignal({ started_at_ms: 4000 });
      const [tool, stop] = createSignal({ started_at_ms: 4300 });
      const turnEnd = useTimingEnd(turn);
      return {
        end: createMemo(() => { renders++; return turnEnd(); }),
        task: useTimingEnd(tool), finish, stop,
      };
    });
    assert.equal(callbacks.size, 1);
    assert.equal(end(), 5000);
    now += 16000;
    callbacks.forEach((tick) => tick());
    assert.equal(end(), now);
    finish({ started_at_ms: 4000, finished_at_ms: 20000 });
    const frozen = renders;
    now += 1000;
    callbacks.forEach((tick) => tick());
    assert.equal(task(), now);
    assert.equal(end(), 20000);
    assert.equal(renders, frozen);
    stop({ started_at_ms: 4300, finished_at_ms: 21000 });
    assert.equal(callbacks.size, 0);
  } finally {
    dispose?.();
    Date.now = originalNow;
    globalThis.window = originalWindow;
  }
});
