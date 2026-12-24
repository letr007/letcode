import assert from "node:assert/strict";
import { test } from "node:test";
import { ComposerDraftStore, composerDraftKey } from "../src/composerDrafts.ts";

function createMemoryStorage() {
  const map = new Map();
  return {
    map,
    getItem: (key) => map.get(key) ?? null,
    setItem: (key, value) => {
      map.set(key, value);
    },
    removeItem: (key) => {
      map.delete(key);
    },
  };
}

test("composer drafts stay isolated per workspace and session and persist across reload", () => {
  const storage = createMemoryStorage();
  const store = new ComposerDraftStore({ storage });

  const ws1A = composerDraftKey("ws1", "A");
  const ws1B = composerDraftKey("ws1", "B");
  const ws2A = composerDraftKey("ws2", "A");

  store.patch(ws1A, { text: "draft in ws1 A" });
  store.patch(ws1B, { text: "ls -la", shellMode: true });
  const historySkills = { entry_id: "entry-1", names: ["review"] };
  store.patch(ws2A, { text: "draft in ws2 A", skills: ["review", "inspect"], historySkills: {
    entry_id: "entry-1", names: ["review", "inspect"],
  } });
  store.patch(ws2A, { skills: ["review"] });
  store.patch(ws2A, { skills: ["review", "inspect"] });

  assert.deepEqual(store.get(ws1A), { text: "draft in ws1 A", shellMode: false, skills: [] });
  assert.deepEqual(store.get(ws1B), { text: "ls -la", shellMode: true, skills: [] });
  assert.deepEqual(store.get(ws2A), { text: "draft in ws2 A", shellMode: false, skills: ["review", "inspect"], historySkills });

  const reloaded = new ComposerDraftStore({ storage });
  assert.deepEqual(reloaded.get(ws1A), { text: "draft in ws1 A", shellMode: false, skills: [] });
  assert.deepEqual(reloaded.get(ws1B), { text: "ls -la", shellMode: true, skills: [] });
  assert.deepEqual(reloaded.get(ws2A), { text: "draft in ws2 A", shellMode: false, skills: ["review", "inspect"], historySkills });

  reloaded.patch(ws1A, { text: "" });
  assert.deepEqual(reloaded.get(ws1A), { text: "", shellMode: false, skills: [] });
  const afterClear = new ComposerDraftStore({ storage });
  assert.deepEqual(afterClear.get(ws1A), { text: "", shellMode: false, skills: [] });
});

test("workspace stop clears only attachments while workspace or session removal clears drafts", () => {
  const storage = createMemoryStorage();
  const store = new ComposerDraftStore({ storage });
  const ws1A = composerDraftKey("ws1", "A");
  const ws1B = composerDraftKey("ws1", "B");
  const ws2A = composerDraftKey("ws2", "A");

  store.patch(ws1A, { text: "keep text", skills: ["s1"] });
  store.patch(ws1B, { text: "other session" });
  store.patch(ws2A, { text: "other workspace" });
  store.setAttachments(ws1A, [{ attachment_id: "att-1", label: "a.png", mime: "image/png", size: 10 }]);
  store.setAttachments(ws2A, [{ attachment_id: "att-2", label: "b.png", mime: "image/png", size: 20 }]);

  store.clearWorkspaceAttachments("ws1");
  assert.deepEqual(store.getAttachments(ws1A), []);
  assert.deepEqual(store.get(ws1A), { text: "keep text", shellMode: false, skills: ["s1"] });
  assert.equal(store.getAttachments(ws2A).length, 1);

  store.clearSession("ws1", "A");
  assert.deepEqual(store.get(ws1A), { text: "", shellMode: false, skills: [] });
  assert.deepEqual(store.get(ws1B), { text: "other session", shellMode: false, skills: [] });

  store.clearWorkspace("ws1");
  assert.deepEqual(store.get(ws1B), { text: "", shellMode: false, skills: [] });
  assert.deepEqual(store.get(ws2A), { text: "other workspace", shellMode: false, skills: [] });
});

test("draft store evicts oldest entries beyond maxDrafts", () => {
  const storage = createMemoryStorage();
  const store = new ComposerDraftStore({ storage, maxDrafts: 2 });

  const k1 = composerDraftKey("ws1", "1");
  const k2 = composerDraftKey("ws1", "2");
  const k3 = composerDraftKey("ws1", "3");

  store.patch(k1, { text: "one" });
  store.patch(k2, { text: "two" });
  store.patch(k1, { text: "one updated" });
  store.patch(k3, { text: "three" });

  assert.deepEqual(store.get(k1), { text: "one updated", shellMode: false, skills: [] });
  assert.deepEqual(store.get(k2), { text: "", shellMode: false, skills: [] });
  assert.deepEqual(store.get(k3), { text: "three", shellMode: false, skills: [] });
});
