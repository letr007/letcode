import assert from "node:assert/strict";
import { test } from "node:test";
import { ComposerDraftStore, composerDraftKey } from "../src/composerDrafts.ts";

function createMemoryStorage() {
  const map = new Map();
  return {
    map,
    get length() { return map.size; },
    key: (index) => [...map.keys()][index] ?? null,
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

for (const [workspace, session] of [["ws", "B"], ["elsewhere", "A"]]) {
  test(`two tabs can independently save and clear drafts for ws/A and ${workspace}/${session}`, () => {
    const storage = createMemoryStorage();
    const left = new ComposerDraftStore({ storage });
    const right = new ComposerDraftStore({ storage });
    const a = composerDraftKey("ws", "A");
    const b = composerDraftKey(workspace, session);
    left.get(a);
    right.get(b);
    left.patch(a, { text: "left", skills: ["git"] });
    right.patch(b, { text: "right", shellMode: true });
    const reloaded = new ComposerDraftStore({ storage });
    assert.deepEqual(reloaded.get(a), { text: "left", skills: ["git"], shellMode: false });
    assert.deepEqual(reloaded.get(b), { text: "right", skills: [], shellMode: true });
    left.clearSession("ws", "A");
    right.patch(b, { text: "updated" });
    assert.equal(reloaded.open(a).text, "");
    assert.equal(reloaded.open(b).text, "updated");
    left.clearWorkspace(workspace);
    assert.equal(reloaded.open(b).text, "");
    assert.equal(right.get(b).text, "updated");
  });
}

test("the last save wins when reopening a shared draft while attachments stay in their own tabs", () => {
  const storage = createMemoryStorage();
  const left = new ComposerDraftStore({ storage });
  const right = new ComposerDraftStore({ storage });
  const key = composerDraftKey("ws", "A");
  const historySkills = { entry_id: "entry-1", names: ["review"] };
  left.open(key);
  right.open(key);
  left.patch(key, { text: "first", skills: ["review"], historySkills });
  left.setAttachments(key, [{ attachment_id: "tab-local" }]);
  right.patch(key, { text: "second" });
  assert.equal(left.get(key).text, "first");
  assert.equal(right.get(key).text, "second");
  assert.equal(new ComposerDraftStore({ storage }).get(key).text, "second");
  left.patch(key, { text: "edited first" });
  assert.equal(right.get(key).text, "second");
  assert.deepEqual(right.open(key), { text: "edited first", skills: ["review"], historySkills, shellMode: false });
  assert.deepEqual(right.getAttachments(key), []);
  assert.deepEqual(left.getAttachments(key), [{ attachment_id: "tab-local" }]);
  right.patch(key, { text: "", skills: [] });
  assert.equal(left.get(key).text, "edited first");
  assert.equal(left.open(key).text, "");
});

test("existing draft data and newly saved drafts share the retention limit across tabs", () => {
  const storage = createMemoryStorage();
  const a = composerDraftKey("ws1", "A");
  const b = composerDraftKey("ws2", "B");
  const c = composerDraftKey("ws2", "C");
  const draft = { text: "older", skills: ["git"], historySkills: { entry_id: "entry-2", names: ["git"] }, shellMode: false };
  storage.setItem("letcode.composerDrafts", JSON.stringify([[a, draft], [b, { ...draft, text: "newer" }]]));
  const left = new ComposerDraftStore({ storage, maxDrafts: 2 });
  const right = new ComposerDraftStore({ storage, maxDrafts: 2 });
  assert.deepEqual(left.get(a), draft);
  right.patch(a, { text: "edited" });
  left.patch(c, { text: "new" });
  const reloaded = new ComposerDraftStore({ storage, maxDrafts: 2 });
  assert.deepEqual(reloaded.get(a), { ...draft, text: "edited" });
  assert.equal(reloaded.get(b).text, "");
  assert.equal(reloaded.get(c).text, "new");
});
