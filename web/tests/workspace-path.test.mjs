import assert from "node:assert/strict";
import { test } from "node:test";
import { compactWorkspacePath, splitPathSegments } from "../src/workspace/path.ts";

test("compactWorkspacePath shortens Unix home paths and preserves tail segments", () => {
  assert.equal(compactWorkspacePath("/Users/alice/work/app", 3), "~/work/app");
  assert.equal(
    compactWorkspacePath("/Users/alice/a/b/c/d/app", 3),
    "…/c/d/app",
  );
  assert.equal(compactWorkspacePath("/srv/projects/letcode", 2), "…/projects/letcode");
  assert.equal(compactWorkspacePath("/srv/app", 2), "/srv/app");
  assert.equal(compactWorkspacePath("/"), "/");
});

test("splitPathSegments produces clickable ancestor segments for POSIX and Windows paths", () => {
  assert.deepEqual(splitPathSegments("/Users/alice/work"), [
    { label: "/", path: "/" },
    { label: "Users", path: "/Users" },
    { label: "alice", path: "/Users/alice" },
    { label: "work", path: "/Users/alice/work" },
  ]);

  assert.deepEqual(splitPathSegments("C:\\Users\\alice\\work"), [
    { label: "C:\\", path: "C:\\" },
    { label: "Users", path: "C:\\Users" },
    { label: "alice", path: "C:\\Users\\alice" },
    { label: "work", path: "C:\\Users\\alice\\work" },
  ]);
});
