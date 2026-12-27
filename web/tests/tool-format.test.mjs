import assert from "node:assert/strict";
import { test } from "node:test";
import {
  formatGitCommand,
  hostedWebAction,
  parseToolArgs,
  parseToolOutput,
} from "../src/components/toolFormat.ts";

const okEnvelope = (tool, data) => JSON.stringify({ ok: true, tool, data });
const errEnvelope = (tool, message, data = null) =>
  JSON.stringify({ ok: false, tool, data, error: { message } });

test("parseToolArgs formats shell, git, todos, questions, and generic key-value fields", () => {
  assert.deepEqual(
    parseToolArgs("shell__exec", {
      command: "cargo test",
      title: "Run tests",
      timeout_secs: 60,
      background: true,
    }),
    { kind: "command", command: "cargo test", timeoutSecs: 60, background: true },
  );

  assert.equal(
    formatGitCommand({ action: "diff", staged: true, ref: "HEAD~1", path: "src/main.rs" }),
    "git diff --cached HEAD~1 -- src/main.rs",
  );
  assert.deepEqual(
    parseToolArgs("git", { action: "log", max_count: 5, path: null, staged: false, ref: null }),
    { kind: "git", command: "git log", maxCount: 5 },
  );

  assert.deepEqual(
    parseToolArgs("search__rg", { pattern: "foo", path: "src", glob: null, title: "Find foo" }),
    {
      kind: "fields",
      fields: [
        { key: "pattern", value: "foo", multiline: false, mono: true },
        { key: "path", value: "src", multiline: false, mono: true },
      ],
    },
  );
});

test("hosted web actions expose search keywords, page URLs, and find patterns", () => {
  const url = "https://example.com/reference";
  assert.deepEqual(hostedWebAction({ type: "search", queries: ["alpha", "beta"] }), {
    type: "search", detail: "alpha, beta",
  });
  assert.deepEqual(hostedWebAction({ type: "search", query: "alpha" }), {
    type: "search", detail: "alpha",
  });
  assert.deepEqual(hostedWebAction({ type: "open_page", url }), { type: "open_page", detail: url });
  assert.deepEqual(hostedWebAction({ type: "find_in_page", pattern: "needle", url }), {
    type: "find_in_page", detail: `needle · ${url}`,
  });
});

test("parseToolOutput parses command exited, background, killed, timeout, and shell task results", () => {
  const exited = parseToolOutput(
    "shell__exec",
    okEnvelope("shell__exec", {
      command: "echo hi",
      shell: "/bin/sh",
      state: "exited",
      status: 0,
      success: true,
      stdout: "hi\n",
      stdout_truncated: false,
      stderr: "",
      stderr_truncated: false,
    }),
  );
  assert.equal(exited?.kind, "command");
  assert.equal(exited?.state, "exited");
  assert.equal(exited?.exitCode, 0);
  assert.equal(exited?.stdout.text, "hi\n");

  const bg = parseToolOutput(
    "shell__exec",
    okEnvelope("shell__exec", {
      command: "cargo build",
      state: "background",
      task_id: "bg-1",
      output_bytes: 512,
      output_path: "/tmp/out.log",
      preview: "Compiling...",
    }),
  );
  assert.equal(bg?.kind, "command");
  assert.equal(bg?.state, "background");
  assert.equal(bg?.taskId, "bg-1");

  const timedOut = parseToolOutput(
    "git",
    okEnvelope("git", { error: "command timed out after 300s" }),
  );
  assert.equal(timedOut?.kind, "command");
  assert.equal(timedOut?.state, "timeout");
  assert.equal(timedOut?.reason, "command timed out after 300s");

  const task = parseToolOutput(
    "shell__wait",
    okEnvelope("shell__wait", {
      task_id: "bg-1",
      state: "exited",
      exit_code: 0,
      window_start: 0,
      next_offset: 12,
      total_bytes: 12,
      text: "done\n",
    }),
  );
  assert.equal(task?.kind, "shell_task");
  assert.equal(task?.text, "done\n");
});

test("parseToolOutput parses fs__list, fs__read media, ast search, ast replace preview, and web__fetch", () => {
  const list = parseToolOutput(
    "fs__list",
    okEnvelope("fs__list", {
      entries: [
        { name: "src", path: "src", kind: "dir", bytes: 0 },
        { name: "Cargo.toml", path: "Cargo.toml", kind: "file", bytes: 1024 },
      ],
      total: 5,
      returned: 2,
      truncated: true,
      next_offset: 2,
    }),
  );
  assert.equal(list?.kind, "list");
  assert.equal(list?.entries.length, 2);
  assert.equal(list?.nextOffset, 2);

  const img = parseToolOutput(
    "fs__read",
    okEnvelope("fs__read", { path: "shot.png", kind: "image", mime: "image/png", bytes: 4096 }),
  );
  assert.deepEqual(img, {
    kind: "media",
    path: "shot.png",
    mediaKind: "image",
    mime: "image/png",
    bytes: 4096,
  });

  const astSearch = parseToolOutput(
    "code__ast_search",
    okEnvelope("code__ast_search", {
      pattern: "fn $NAME()",
      path: "src",
      matches: [{ file: "src/main.rs", lines: "fn main() {}", range: { start: { line: 9 } } }],
      match_count: 1,
      truncated: false,
      stderr: "",
    }),
  );
  assert.equal(astSearch?.kind, "matches");
  assert.equal(astSearch?.matches[0].line, 10);

  const astReplace = parseToolOutput(
    "code__ast_replace_preview",
    okEnvelope("code__ast_replace_preview", {
      path: "src",
      language: "rust",
      pattern: "a",
      rewrite: "b",
      diff_preview: "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n",
      diff_preview_truncated: false,
      stderr: "",
    }),
  );
  assert.equal(astReplace?.kind, "diff_preview");
  assert.equal(astReplace?.language, "rust");

  const fetched = parseToolOutput(
    "web__fetch",
    okEnvelope("web__fetch", {
      requested_url: "http://example.com",
      final_url: "https://example.com/",
      status: 200,
      content_type: "text/html",
      content_bytes: 120,
      truncated: false,
      redirects: [{ status: 301, from: "http://example.com", to: "https://example.com/" }],
      content: "<h1>Hello</h1>",
    }),
  );
  assert.equal(fetched?.kind, "web_fetch");
  assert.equal(fetched?.redirects.length, 1);
});

test("parseToolOutput parses workflow, question, skill, config, context, peers, agents, mcp, errors, and fallback", () => {
  const todos = parseToolOutput(
    "workflow__todos",
    okEnvelope("workflow__todos", {
      items: [{ id: "1", content: "Ship it", status: "completed" }],
    }),
  );
  assert.equal(todos?.kind, "todos");

  const archived = parseToolOutput(
    "workflow__auto_continue",
    okEnvelope("workflow__auto_continue", { enabled: true }),
  );
  assert.equal(archived?.kind, "fields");
  assert.deepEqual(archived.fields.map(({ key, value }) => [key, value]), [["enabled", "true"]]);

  const question = parseToolOutput(
    "question",
    okEnvelope("question", { answers: [["Option A"]], message: "Q: Option A" }),
    { questions: [{ header: "Scope", question: "Pick one" }] },
  );
  assert.equal(question?.kind, "question");
  assert.deepEqual(question?.pairs, [{ header: "Scope", question: "Pick one", answers: ["Option A"] }]);

  const skill = parseToolOutput(
    "skill",
    okEnvelope("skill", { name: "zh-tech-writing", description: "Guide", content: "# Doc", files: [] }),
  );
  assert.equal(skill?.kind, "skill");

  const cfg = parseToolOutput(
    "config__validate",
    okEnvelope("config__validate", { valid: true, path: "/tmp/letcode.toml", active_route: "p/m" }),
  );
  assert.equal(cfg?.kind, "config_validate");
  assert.equal(cfg?.valid, true);

  const ctx = parseToolOutput(
    "context__search",
    okEnvelope("context__search", {
      results: [{ id: "r1", kind: "message", preview: "hello", source_ids: [] }],
      total: 1,
    }),
  );
  assert.equal(ctx?.kind, "context_search");

  const peers = parseToolOutput(
    "peer__discover",
    okEnvelope("peer__discover", {
      peers: [{ address: { instance_id: "i1", session_id: "s1" }, workspace: "/repo", title: "Main" }],
    }),
  );
  assert.equal(peers?.kind, "peers");

  const jobs = parseToolOutput(
    "agent__jobs",
    okEnvelope("agent__jobs", {
      jobs: [{ run_id: "run-1", agent_name: "explore", status: "completed", summary: "Found 2 files" }],
    }),
  );
  assert.equal(jobs?.kind, "agent_jobs");

  for (const name of ["mcp__docs__search", "docs__search"]) {
    const mcp = parseToolOutput(
      name,
      okEnvelope(name, {
        server: "docs",
        tool: "search",
        content: [{ type: "text", text: "Result body" }],
      }),
    );
    assert.equal(mcp?.kind, "mcp");
    assert.equal(mcp?.blocks[0].text, "Result body");
  }

  const generic = parseToolOutput(
    "fs__mkdir",
    okEnvelope("fs__mkdir", { path: "tmp/a", created: true }),
  );
  assert.equal(generic?.kind, "fields");

  const err = parseToolOutput("edit__apply_patch", errEnvelope("edit__apply_patch", "not found"));
  assert.deepEqual(err, { kind: "error", message: "not found", details: null });

  assert.equal(parseToolOutput("shell__exec", "streaming plain output..."), null);
});
