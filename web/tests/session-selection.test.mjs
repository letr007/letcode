import assert from "node:assert/strict";
import { beforeEach, afterEach, test } from "node:test";
import { SessionSelection } from "../src/session/selection.ts";

const originalWindow = globalThis.window;
const originalFetch = globalThis.fetch;
let saved;
let requests;
let respond;

beforeEach(() => {
  saved = new Map([["letcode.activeSessionId", "A"]]);
  requests = [];
  globalThis.window = {
    setTimeout,
    clearTimeout,
    sessionStorage: {
      getItem: (key) => saved.get(key) ?? null,
      setItem: (key, value) => saved.set(key, value),
      removeItem: (key) => saved.delete(key),
    },
  };
  globalThis.fetch = async (path, init) => {
    requests.push([path, init.method ?? "GET"]);
    return respond(path, init);
  };
});

afterEach(() => {
  globalThis.window = originalWindow;
  globalThis.fetch = originalFetch;
});

const snapshot = (id) => ({ session: { id }, latest_seq: 4 });
const missing = () => Response.json({ error: { code: "not_found", message: "missing" } }, { status: 404 });

test("a missing selection stays inactive until the history is explicitly opened", async () => {
  const selection = new SessionSelection();
  respond = (path) => path.endsWith("/resume")
    ? Response.json({ snapshot: snapshot("A") }) : missing();
  assert.equal(await selection.resolve(selection.begin()), null);
  assert.equal((await selection.resolve(selection.begin(), "A")).session.id, "A");
  assert.deepEqual(requests, [["/v1/state?session_id=A", "GET"], ["/v1/sessions/A/resume", "POST"]]);
});

test("authentication errors propagate without selecting another session", async () => {
  const selection = new SessionSelection();
  respond = () => Response.json({ error: { message: "unauthorized" } }, { status: 401 });
  await assert.rejects(selection.resolve(selection.begin()), { status: 401 });
  assert.equal(selection.id, "A");
  assert.equal(requests.length, 1);
});
