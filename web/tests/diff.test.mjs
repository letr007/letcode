import assert from "node:assert/strict";
import { test } from "node:test";
import { diffStats, parseDiff } from "../src/components/diff.ts";

test("unified diffs keep source line numbers and count marker-like code inside a hunk", () => {
  const patch = [
    "diff --git a/a file.ts b/a file.ts", "index 123..456 100644",
    "--- a/a file.ts", "+++ b/a file.ts", "@@ -98,2 +101,3 @@ function run()",
    " unchanged", "--- old", "+++ new", "++count", "\\ No newline at end of file",
    "--- /dev/null", "+++ b/new.ts", "@@ -0,0 +1 @@", "+first", "",
  ].join("\r\n");
  const files = parseDiff(patch);
  assert.deepEqual(files.map(f => f.path), ["a file.ts", "new.ts"]);
  assert.deepEqual(files[0].rows.slice(1, 5).map(r => [r.text, r.oldLine, r.newLine]), [
    ["unchanged", 98, 101], ["-- old", 99, null], ["++ new", null, 102], ["+count", null, 103],
  ]);
  assert.equal(files[1].rows.at(-1).newLine, 1);
  assert.deepEqual(diffStats(patch), { added: 3, removed: 1, lines: 8 });
});

test("edit fragments share a file heading without inventing line numbers", () => {
  const edit = "--- a/src/main.ts\n+++ b/src/main.ts\n@@\n--- old\n+++ new";
  const [file] = parseDiff(`${edit}\n${edit}`);
  assert.equal(file.path, "src/main.ts");
  assert.equal(file.added, 2);
  assert.equal(file.removed, 2);
  assert.ok(file.rows.every(row => row.oldLine === null && row.newLine === null));
});
