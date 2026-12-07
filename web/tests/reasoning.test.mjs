import assert from "node:assert/strict";
import { test } from "node:test";
import { compactReasoningRows } from "../src/components/reasoning.ts";

const message = (reasoning, fields = {}) => ({ role: "assistant", text: "", reasoning, ...fields });
const step = (reasoning, fields = {}) => ({ reasoning, assistant_text: "", tools: [], ...fields });

test("compact history shows one title per consecutive run without hiding replies or tool calls", () => {
  const first = message("**Inspecting scope**\nDetails");
  const withTool = message("### Checking status", { tools: [{ name: "status" }] });
  const withReply = message("Writing reply", { text: "Done." });
  const user = message(null, { role: "user", text: "Continue" });
  const next = message("Continuing");

  const { rows, titles } = compactReasoningRows([
    first, message("Reading state"), withTool, withReply, user, next,
  ]);

  assert.deepEqual(rows, [first, withTool, withReply, user, next]);
  assert.deepEqual([...titles], [[first, "Checking status"], [withReply, "Writing reply"], [next, "Continuing"]]);
});

test("compact streaming keeps the first row and updates its title as reasoning continues", () => {
  const first = step("Inspecting scope");
  const empty = step("\n ");
  const latest = step("Checking `status`\nDetails");
  const reply = step("", { assistant_text: "Here is what I found." });
  const next = step("Reviewing results");

  assert.deepEqual(compactReasoningRows([first, empty]).rows, [first]);
  const { rows, titles } = compactReasoningRows([first, empty, latest, reply, next]);
  assert.deepEqual(rows, [first, reply, next]);
  assert.deepEqual([...titles], [[first, "Checking status"], [next, "Reviewing results"]]);
});
