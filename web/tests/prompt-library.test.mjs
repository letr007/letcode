import assert from "node:assert/strict";
import { test } from "node:test";
import { PromptLibraryStore, insertPromptAtSelection } from "../src/promptLibrary.ts";

function createMemoryStorage(initial) {
  const map = new Map(initial ? [["letcode.promptLibrary", initial]] : []);
  return {
    map,
    get length() {
      return map.size;
    },
    key: (index) => [...map.keys()][index] ?? null,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => map.set(key, value),
    removeItem: (key) => map.delete(key),
  };
}

function createClock(values) {
  let index = 0;
  return () => values[Math.min(index++, values.length - 1)];
}

test("prompt library persists global and workspace entries and exposes global entries in a workspace", () => {
  const storage = createMemoryStorage();
  const store = new PromptLibraryStore({
    storage,
    now: createClock([100, 200, 300]),
    makeId: (now) => `prompt-${now}`,
  });

  const global = store.save({ title: "Review", prompt: "Review this diff" });
  const workspace = store.save({
    title: "Tests",
    prompt: "Add regression tests",
    workspaceId: "workspace-a",
  });
  assert.ok(global);
  assert.ok(workspace);
  assert.deepEqual(
    store.list({ workspaceId: "workspace-a" }).map((entry) => entry.id),
    [workspace.id, global.id],
  );
  assert.deepEqual(
    store.list({ workspaceId: "workspace-b" }).map((entry) => entry.id),
    [global.id],
  );
  assert.deepEqual(store.list({ workspaceId: null }).map((entry) => entry.id), [global.id]);

  const reloaded = new PromptLibraryStore({ storage });
  assert.deepEqual(reloaded.get(global.id), global);
  assert.deepEqual(reloaded.get(workspace.id), workspace);
});

test("prompt library searches title and body, derives a title, and updates entries", () => {
  const storage = createMemoryStorage();
  let now = 10;
  const store = new PromptLibraryStore({
    storage,
    now: () => now,
    makeId: () => "prompt-1",
  });

  const entry = store.save({ title: "", prompt: "Explain the failing\nunit test" });
  assert.ok(entry);
  assert.equal(entry.title, "Explain the failing");
  assert.equal(store.search("UNIT TEST")[0].id, entry.id);
  assert.equal(store.search("missing").length, 0);

  now = 20;
  const updated = store.update(entry.id, { title: "Debug test", workspaceId: "workspace-a" });
  assert.ok(updated);
  assert.equal(updated.createdAt, 10);
  assert.equal(updated.updatedAt, 20);
  assert.equal(updated.workspaceId, "workspace-a");
  assert.equal(store.get(entry.id).title, "Debug test");

  const globalEntry = store.update(entry.id, { workspaceId: null });
  assert.ok(globalEntry);
  assert.equal(globalEntry.workspaceId, null);
  assert.deepEqual(store.list({ workspaceId: null }).map((item) => item.id), [entry.id]);
});

test("markUsed changes recent ordering and remove persists", () => {
  const storage = createMemoryStorage();
  let now = 10;
  let nextId = 0;
  const store = new PromptLibraryStore({
    storage,
    now: () => now,
    makeId: () => `prompt-${++nextId}`,
  });

  const first = store.save({ title: "First", prompt: "first" });
  now = 20;
  const second = store.save({ title: "Second", prompt: "second" });
  assert.deepEqual(store.list().map((entry) => entry.id), [second.id, first.id]);

  now = 30;
  store.markUsed(first.id);
  assert.deepEqual(store.list().map((entry) => entry.id), [first.id, second.id]);

  assert.equal(store.remove(second.id), true);
  assert.equal(store.remove(second.id), false);
  const reloaded = new PromptLibraryStore({ storage });
  assert.deepEqual(reloaded.list().map((entry) => entry.id), [first.id]);
});

test("prompt library ignores malformed storage and evicts the least recent entries", () => {
  const malformed = createMemoryStorage("{broken json");
  const empty = new PromptLibraryStore({ storage: malformed });
  assert.deepEqual(empty.list(), []);

  const storage = createMemoryStorage();
  let now = 1;
  let nextId = 0;
  const store = new PromptLibraryStore({
    storage,
    maxEntries: 2,
    now: () => now,
    makeId: () => `prompt-${++nextId}`,
  });
  const first = store.save({ title: "First", prompt: "first" });
  now = 2;
  const second = store.save({ title: "Second", prompt: "second" });
  now = 3;
  const third = store.save({ title: "Third", prompt: "third" });
  assert.equal(store.get(first.id), null);
  assert.deepEqual(store.list().map((entry) => entry.id), [third.id, second.id]);
});

test("separate tabs preserve each other's prompt saves and observe removals", () => {
  const storage = createMemoryStorage();
  const firstTab = new PromptLibraryStore({
    storage,
    now: () => 1,
    makeId: () => "first-tab",
  });
  const secondTab = new PromptLibraryStore({
    storage,
    now: () => 2,
    makeId: () => "second-tab",
  });

  firstTab.list();
  secondTab.list();
  const first = firstTab.save({ title: "First", prompt: "saved in tab one" });
  const second = secondTab.save({ title: "Second", prompt: "saved in tab two" });

  assert.ok(first);
  assert.ok(second);
  assert.deepEqual(
    new PromptLibraryStore({ storage }).list().map((entry) => entry.id),
    [second.id, first.id],
  );
  assert.equal(secondTab.remove(first.id), true);
  assert.deepEqual(firstTab.list().map((entry) => entry.id), [second.id]);
});

test("interleaved tab writes keep the latest entries within the storage limit", () => {
  const storage = createMemoryStorage();
  let now = 0;
  const firstTab = new PromptLibraryStore({
    storage,
    maxEntries: 200,
    now: () => ++now,
    makeId: (timestamp) => `first-${timestamp}`,
  });
  const secondTab = new PromptLibraryStore({
    storage,
    maxEntries: 200,
    now: () => ++now,
    makeId: (timestamp) => `second-${timestamp}`,
  });

  for (let index = 0; index < 150; index += 1) {
    assert.ok(firstTab.save({ title: `First ${index}`, prompt: `first prompt ${index}` }));
    assert.ok(secondTab.save({ title: `Second ${index}`, prompt: `second prompt ${index}` }));
  }

  const entries = new PromptLibraryStore({ storage, maxEntries: 200 }).list();
  assert.equal(entries.length, 200);
  assert.equal(new Set(entries.map((entry) => entry.id)).size, 200);
  assert.equal(entries.filter((entry) => entry.id.startsWith("first-")).length, 100);
  assert.equal(entries.filter((entry) => entry.id.startsWith("second-")).length, 100);
});

test("legacy prompt storage migrates to individual entries", () => {
  const legacy = JSON.stringify([
    {
      id: "legacy-entry",
      title: "Legacy",
      prompt: "Existing saved prompt",
      workspaceId: null,
      createdAt: 1,
      updatedAt: 2,
      lastUsedAt: null,
    },
  ]);
  const storage = createMemoryStorage(legacy);
  const store = new PromptLibraryStore({ storage });

  assert.equal(store.get("legacy-entry").prompt, "Existing saved prompt");
  assert.equal(storage.map.has("letcode.promptLibrary"), false);
  assert.equal(storage.map.has("letcode.promptLibrary.entry:legacy-entry"), true);
});

test("malformed legacy storage is retained for recovery", () => {
  const storage = createMemoryStorage("{broken json");
  const store = new PromptLibraryStore({ storage });

  assert.deepEqual(store.list(), []);
  assert.equal(storage.map.get("letcode.promptLibrary"), "{broken json");
});

test("legacy entries remain removable when migration writes fail", () => {
  const legacy = JSON.stringify([
    {
      id: "legacy-entry",
      title: "Legacy",
      prompt: "Existing saved prompt",
      workspaceId: "workspace-a",
      createdAt: 1,
      updatedAt: 2,
      lastUsedAt: null,
    },
  ]);
  const storage = createMemoryStorage(legacy);
  const setItem = storage.setItem;
  storage.setItem = (key, value) => {
    if (key.startsWith("letcode.promptLibrary.entry:")) {
      throw new Error("QuotaExceededError");
    }
    setItem(key, value);
  };

  const store = new PromptLibraryStore({ storage });
  assert.equal(store.list().length, 1);
  assert.equal(store.remove("legacy-entry"), true);
  assert.deepEqual(new PromptLibraryStore({ storage }).list(), []);

  storage.setItem("letcode.promptLibrary", legacy);
  store.clearWorkspace("workspace-a");
  assert.deepEqual(new PromptLibraryStore({ storage }).list(), []);
});

test("legacy entries are retained when cleanup cannot be persisted", () => {
  const legacy = JSON.stringify([
    {
      id: "legacy-entry",
      title: "Legacy",
      prompt: "Existing saved prompt",
      workspaceId: null,
      createdAt: 1,
      updatedAt: 2,
      lastUsedAt: null,
    },
  ]);
  const storage = createMemoryStorage(legacy);
  storage.setItem = () => {
    throw new Error("QuotaExceededError");
  };
  const store = new PromptLibraryStore({ storage });

  assert.equal(store.list().length, 1);
  assert.equal(store.remove("legacy-entry"), false);
  assert.equal(new PromptLibraryStore({ storage }).list().length, 1);
});

test("storage write failures do not report a saved entry", () => {
  const storage = createMemoryStorage();
  storage.setItem = () => {
    throw new Error("QuotaExceededError");
  };
  const store = new PromptLibraryStore({
    storage,
    makeId: () => "not-persisted",
  });

  assert.equal(store.save({ title: "Unsaved", prompt: "This will fail" }), null);
  assert.deepEqual(store.list(), []);
});

test("malformed individual entries do not hide valid prompts", () => {
  const storage = createMemoryStorage();
  storage.map.set("letcode.promptLibrary.entry:broken", "{broken json");
  storage.map.set(
    "letcode.promptLibrary.entry:valid",
    JSON.stringify({ id: "valid", title: "Valid", prompt: "keep me" }),
  );

  assert.deepEqual(
    new PromptLibraryStore({ storage }).list().map((entry) => entry.id),
    ["valid"],
  );
});

test("prompt insertion replaces the selected range and clamps stale cursors", () => {
  assert.deepEqual(insertPromptAtSelection("hello world", 6, 11, "letcode"), {
    text: "hello letcode",
    selectionStart: 13,
    selectionEnd: 13,
  });
  assert.deepEqual(insertPromptAtSelection("abc", -10, 99, "prompt"), {
    text: "prompt",
    selectionStart: 6,
    selectionEnd: 6,
  });
});
