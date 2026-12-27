import assert from "node:assert/strict";
import { afterEach, beforeEach, test } from "node:test";
import * as api from "../src/api.ts";
import { setWorkspaceScope } from "../src/workspace/scope.ts";

const originalWindow = globalThis.window;
const originalFetch = globalThis.fetch;
let delays;

beforeEach(() => {
  delays = [];
  globalThis.window = {
    setTimeout(_fn, ms) {
      delays.push(ms);
      return 1;
    },
    clearTimeout() {},
  };
  globalThis.fetch = async () =>
    Response.json({ id: "ws1", name: "ws1", path: "/tmp/ws1", status: "running" });
});

afterEach(() => {
  globalThis.window = originalWindow;
  globalThis.fetch = originalFetch;
});

test("starting or opening a workspace outlasts the server worker ready timeout", async () => {
  await api.startWorkspace("ws1");
  await api.registerWorkspace("/tmp/ws2");

  assert.equal(delays.length, 2);
  for (const delay of delays) {
    assert.ok(delay > 30_000, `request timeout ${delay}ms does not outlast the 30s ready timeout`);
  }
});

test("directory browsing stays on the global workspaces path and encodes the absolute path", async () => {
  const urls = [];
  globalThis.fetch = async (input) => {
    urls.push(String(input));
    return Response.json({ path: "/tmp/项目", parent: "/tmp", directories: [] });
  };
  setWorkspaceScope("ws1");
  try {
    await api.fetchWorkspaceDirectories("/tmp/项目");
    await api.fetchWorkspaceDirectories();
  } finally {
    setWorkspaceScope(null);
  }

  assert.equal(urls[0], `/v1/workspaces/directories?path=${encodeURIComponent("/tmp/项目")}`);
  assert.equal(urls[1], "/v1/workspaces/directories");
});

test("remote workspace probe and connect stay on global routes", async () => {
  const calls = [];
  globalThis.fetch = async (input, init) => {
    calls.push({ url: String(input), method: init?.method, body: JSON.parse(String(init?.body)) });
    return Response.json({ id: "r1", name: "remote", path: "/srv/app", status: "running" });
  };
  setWorkspaceScope("ws1");
  try {
    await api.probeRemoteServer("http://10.0.0.2:8787", "tok");
    await api.registerRemoteWorkspace({
      url: "http://10.0.0.2:8787",
      token: "tok",
      workspace_id: "remote-1",
    });
  } finally {
    setWorkspaceScope(null);
  }

  assert.equal(calls[0].url, "/v1/workspaces/remote/probe");
  assert.deepEqual(calls[0].body, { url: "http://10.0.0.2:8787", token: "tok" });
  assert.equal(calls[1].url, "/v1/workspaces/remote");
  assert.deepEqual(calls[1].body, {
    url: "http://10.0.0.2:8787",
    token: "tok",
    workspace_id: "remote-1",
  });
});


test("client settings follow the selected server while sessions stay workspace-scoped", async () => {
  const urls = [];
  const edits = [];
  globalThis.fetch = async (input, init) => {
    urls.push(String(input));
    if (init.method === "PATCH") edits.push(JSON.parse(init.body));
    return Response.json({ models: [], revision: "file-" + urls.length });
  };
  try {
    setWorkspaceScope("remote-1", true);
    const config = await api.fetchConfig();
    await api.updateConfig({ revision: config.revision, active_provider: "dev" });
    await api.listProviderModels({});
    const agents = await api.fetchAgents();
    await api.updateAgentModels("review", ["any"], agents.revision);
    await api.updateSettings({ redact_enabled: true });
    await api.connectRemoteClient({ url: "http://10.0.0.2:8787", token: "tok" });
    await api.syncRemoteClient("remote-2");
    await api.disconnectRemoteClient("remote-2");
    setWorkspaceScope("local");
    await api.fetchConfig();
    await api.fetchAgents();
  } finally {
    setWorkspaceScope(null);
  }
  assert.deepEqual(edits.slice(0, 2), [
    { revision: "file-1", active_provider: "dev" },
    { revision: "file-4", model_ids: ["any"] },
  ]);
  assert.deepEqual(urls, [
    "/w/remote-1/v1/config", "/w/remote-1/v1/config", "/w/remote-1/v1/config/provider-models",
    "/w/remote-1/v1/agents", "/w/remote-1/v1/agents/review/models", "/w/remote-1/v1/settings",
    "/v1/workspaces/remote/connect", "/v1/workspaces/remote-2/client", "/v1/workspaces/remote-2/client",
    "/v1/config", "/v1/agents",
  ]);
});

test("a saved client browses and opens its own directories and manages remote workers", async () => {
  const calls = [];
  globalThis.fetch = async (input, init) => {
    calls.push([String(input), init?.method ?? "GET", init?.body]);
    return Response.json({});
  };
  const path = "C:\\项目\\demo";
  setWorkspaceScope("elsewhere", true);
  try {
    await api.fetchWorkspaceDirectories(path, undefined, "office");
    await api.registerWorkspace(path, "office");
    await api.stopWorkspace("mounted", true);
    await api.removeWorkspace("mounted", true);
    await api.removeWorkspace("local");
  } finally {
    setWorkspaceScope(null);
  }
  assert.deepEqual(calls, [
    [`/v1/workspaces/office/client/directories?path=${encodeURIComponent(path)}`, "GET", undefined],
    ["/v1/workspaces/office/client/open", "POST", JSON.stringify({path})],
    ["/v1/workspaces/mounted/remote/stop", "POST", undefined],
    ["/v1/workspaces/mounted/remote", "DELETE", undefined],
    ["/v1/workspaces/local", "DELETE", undefined],
  ]);
});

test("runtime commands bind the captured instance without changing the session address", async () => {
  const target = { session_id: "session", instance_id: "run+1" };
  const calls = [];
  globalThis.fetch = async (input, init) => {
    const url = new URL(input, "http://localhost");
    const body = init.body ? JSON.parse(init.body) : {};
    calls.push([url.pathname, url.searchParams.get("instance_id"), url.searchParams.get("session_id"), body.session_id]);
    return new Response(null, { status: 202 });
  };
  await api.submitPrompt("s", "hello", [], [], target);
  await api.runShell("c", "pwd", target);
  await api.cancelTask("shell", "t", target);
  await api.cancelShell("c", target);
  await api.cancelQueuedPrompt("s", target);
  await api.interruptTurn(target);
  await api.updateSettings({ model_id: "new" }, target);
  await api.renameSession(target, "new title");
  await api.retryMessage(target, "seq-1", "s");
  await api.selectHistoryEntry(target, "entry-1");
  await api.navigateHistory(target, "entry-1");
  await api.undoTurn(target);
  await api.redoTurn(target);
  await api.compactSession(target);
  await api.updateSettings({ toggle_mcp_server: "docs" }, target);
  await api.respondPermission("request", "deny");
  await api.answerQuestion("request", [["yes"]]);
  assert.deepEqual(calls, [
    ...["prompts", "shells"].map((path) => [`/v1/${path}`, "run+1", null, "session"]),
    ...["tasks/shell/t", "shells/c", "prompts/s", "interrupt", "settings"]
      .map((path) => [`/v1/${path}`, "run+1", "session", undefined]),
    ...["", "/messages/seq-1/retry", "/history/select", "/navigate", "/undo", "/redo", "/compact"]
      .map((path) => [`/v1/sessions/session${path}`, "run+1", null, undefined]),
    ["/v1/settings", "run+1", "session", undefined],
    ["/v1/permissions/request", null, null, undefined],
    ["/v1/questions/request", null, null, undefined],
  ]);
});

test("manual ChatGPT callbacks are posted to the selected server with their login ticket", async () => {
  const calls = [];
  globalThis.fetch = async (input, init) => {
    calls.push([String(input), init.method, JSON.parse(init.body)]);
    return Response.json(null);
  };
  const callback = "http://127.0.0.1:54127/auth/callback?code=one-time&state=abc";
  try {
    setWorkspaceScope("remote-1", true);
    await api.chatgpt.poll("ticket", callback);
  } finally {
    setWorkspaceScope(null);
  }
  assert.deepEqual(calls, [
    ["/w/remote-1/v1/config/chatgpt/poll", "POST", { ticket: "ticket", callback, cancel: false }],
  ]);
});
