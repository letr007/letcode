import assert from "node:assert/strict";
import { test } from "node:test";
import { applyComposerInput, composerShellKeyAction } from "../src/components/shellMode.ts";

test("leading bang enters shell mode and strips the marker for typed or pasted input", () => {
  assert.deepEqual(applyComposerInput(false, "!ls -la"), {
    shellMode: true,
    text: "ls -la",
  });
  assert.deepEqual(applyComposerInput(true, "echo !"), {
    shellMode: true,
    text: "echo !",
  });
  assert.deepEqual(applyComposerInput(false, "normal prompt"), {
    shellMode: false,
    text: "normal prompt",
  });
});

test("escape or empty backspace exits shell mode", () => {
  assert.equal(composerShellKeyAction(true, "Escape", "ls"), "exit");
  assert.equal(composerShellKeyAction(true, "Backspace", ""), "exit");
  assert.equal(composerShellKeyAction(true, "Backspace", "ls"), null);
  assert.equal(composerShellKeyAction(false, "Escape", ""), null);
});
