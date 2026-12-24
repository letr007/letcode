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
