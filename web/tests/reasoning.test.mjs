import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compactReasoningRows,
  filterActiveSteps,
  filterHistoryRows,
} from "../src/components/reasoning.ts";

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

test("result mode shows compact steps and only the last reply of a completed turn", () => {
  const steps = [step("Reading"), step("Checking"), step("", { assistant_text: "Draft" })];
  assert.deepEqual(filterActiveSteps(steps, "result"), filterActiveSteps(steps, "compact"));

  const user = message(null, { role: "user", text: "Fix bug" });
  const progress = message("Checking", { text: "Working", turn_row: { kind: "process" } });
  const reply = message("Wrapping up", { text: "Progress. Done.", turn_row: { kind: "answer", text: "Done." } });
  const partial = message("Interrupted", { text: "Partial reply" });
  const history = [user, progress, reply, partial];
  const { rows, titles } = filterHistoryRows(history, "result");
  assert.deepEqual(rows.map((row) => row.text), ["Fix bug", "Done.", "Partial reply"]);
  assert.equal(rows[1].reasoning, null);
  assert.equal(titles.get(partial), "Interrupted");
  assert.equal(reply.text, "Progress. Done.");
  assert.deepEqual(filterHistoryRows(history, "standard").rows, history);
});
