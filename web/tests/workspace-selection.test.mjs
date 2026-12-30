import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import { SessionSelection } from "../src/session/selection.ts";
import { WorkspaceSelection } from "../src/workspace/selection.ts";
import { scopedPath, setWorkspaceScope } from "../src/workspace/scope.ts";

const originalWindow = globalThis.window;
let saved;

beforeEach(() => {
  saved = new Map();
  globalThis.window = {
    sessionStorage: {
      getItem: (key) => saved.get(key) ?? null,
      setItem: (key, value) => saved.set(key, value),
      removeItem: (key) => saved.delete(key),
    },
  };
});

afterEach(() => {
  globalThis.window = originalWindow;
  setWorkspaceScope(null);
});

test("workspace scope prefixes workspace routes and leaves global routes untouched", () => {
  setWorkspaceScope("ws1");
  assert.equal(scopedPath("/v1/state?session_id=A"), "/w/ws1/v1/state?session_id=A");
  assert.equal(scopedPath("/v1/sessions"), "/w/ws1/v1/sessions");
  assert.equal(scopedPath("/v1/attachments"), "/w/ws1/v1/attachments");
  assert.equal(scopedPath("/v1/settings"), "/w/ws1/v1/settings");
  assert.equal(scopedPath("/v1/events?after_seq=1"), "/w/ws1/v1/events?after_seq=1");
  assert.equal(scopedPath("/v1/config"), "/v1/config");
  assert.equal(scopedPath("/v1/config?x=1"), "/v1/config?x=1");
  assert.equal(scopedPath("/v1/agents"), "/v1/agents");
  assert.equal(scopedPath("/v1/agents/expert/models"), "/v1/agents/expert/models");
  assert.equal(scopedPath("/v1/workspaces/ws1/start"), "/v1/workspaces/ws1/start");
  assert.equal(scopedPath("/v1/auth/login"), "/v1/auth/login");
  assert.equal(scopedPath("/w/ws2/v1/state"), "/w/ws2/v1/state");
});

test("workspace selection persists per tab and session selection is remembered per workspace", () => {
  const workspace = new WorkspaceSelection();
  assert.equal(workspace.id, undefined);
  workspace.set("ws1");
  assert.equal(saved.get("letcode.activeWorkspaceId"), "ws1");
  workspace.set("ws2");
  assert.equal(new WorkspaceSelection().id, "ws2");

  const selection = new SessionSelection();
  selection.useWorkspace("ws1");
  selection.commit("session-a", selection.begin());
  selection.setDraft("draft-a");
  assert.equal(saved.get("letcode.activeSessionId:ws1"), "session-a");

  selection.useWorkspace("ws2");
  assert.equal(selection.id, undefined);
  assert.equal(selection.draftId, undefined);
  selection.commit("session-b", selection.begin());
  assert.equal(saved.get("letcode.activeSessionId:ws2"), "session-b");

  selection.useWorkspace("ws1");
  assert.equal(selection.id, "session-a");
  assert.equal(selection.draftId, "draft-a");
  selection.commit(null, selection.begin());
  assert.equal(saved.has("letcode.activeSessionId:ws1"), false);
  assert.equal(saved.get("letcode.activeSessionId:ws2"), "session-b");
});
