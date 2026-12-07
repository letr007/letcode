import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import { createRoot, createSignal } from "solid-js";
import { useTitleRewrite } from "../src/components/useTitleRewrite.ts";

const originalWindow = globalThis.window;
const originalRequest = globalThis.requestAnimationFrame;
const originalCancel = globalThis.cancelAnimationFrame;
let frames;
let reduced;
let nextId;
let dispose;

beforeEach(() => {
  frames = new Map();
  reduced = false;
  nextId = 0;
  globalThis.window = { matchMedia: () => ({ matches: reduced }) };
  globalThis.requestAnimationFrame = (callback) => {
    frames.set(++nextId, callback);
    return nextId;
  };
  globalThis.cancelAnimationFrame = (id) => frames.delete(id);
});

afterEach(() => {
  dispose?.();
  dispose = undefined;
  globalThis.window = originalWindow;
  globalThis.requestAnimationFrame = originalRequest;
  globalThis.cancelAnimationFrame = originalCancel;
});

function mount(initialTitle) {
  return createRoot((cleanup) => {
    dispose = cleanup;
    const [id, setId] = createSignal("A");
    const [title, setTitle] = createSignal(initialTitle);
    const view = useTitleRewrite(id, title);
    return { view, setId, setTitle };
  });
}

function advance(now) {
  const pending = [...frames.values()];
  frames.clear();
  for (const frame of pending) frame(now);
}

test("the first title appears immediately and replacements erase and type whole graphemes", () => {
  const { view, setTitle } = mount(null);
  setTitle("旧👩‍💻e\u0301");
  assert.equal(view.text(), "旧👩‍💻e\u0301");
  assert.equal(view.active(), false);
  assert.equal(frames.size, 0);

  setTitle("新标题");
  assert.equal(view.active(), true);
  advance(0);
  advance(18);
  assert.equal(view.text(), "旧👩‍💻");
  advance(36);
  assert.equal(view.text(), "旧");
  advance(54);
  assert.equal(view.text(), "");
  assert.equal(view.active(), true);
  advance(222);
  assert.equal(view.text(), "新");
  advance(278);
  assert.equal(view.text(), "新标题");
  assert.equal(view.active(), false);
  assert.equal(frames.size, 0);
});

test("a newer title replaces an in-flight rewrite and switching sessions or disposal cancels it", () => {
  const { view, setId, setTitle } = mount("Original title");
  setTitle("Generated title");
  advance(0);
  advance(100);
  const partial = view.text();
  setTitle("Renamed title");
  assert.equal(frames.size, 1);
  assert.equal(view.text(), partial);
  advance(100);
  advance(2000);
  assert.equal(view.text(), "Renamed title");
  assert.equal(view.active(), false);

  setTitle("Another title");
  setId("B");
  assert.equal(view.text(), "Another title");
  assert.equal(view.active(), false);
  assert.equal(frames.size, 0);
  setTitle("B's generated title");
  assert.equal(frames.size, 1);
  dispose();
  assert.equal(frames.size, 0);
});

test("reduced motion shows the replacement without animation", () => {
  const { view, setTitle } = mount("User message");
  reduced = true;
  setTitle("Generated title");
  assert.equal(view.text(), "Generated title");
  assert.equal(view.active(), false);
  assert.equal(frames.size, 0);
});
