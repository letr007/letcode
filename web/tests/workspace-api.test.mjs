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
