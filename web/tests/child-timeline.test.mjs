import assert from "node:assert/strict";
import { test } from "node:test";
import { childTimeline } from "../src/components/childTimeline.ts";
import { compactReasoningRows } from "../src/components/reasoning.ts";

const tool = (call_id, status = "success") => ({ call_id, name: "fs__read", status });
const message = (id, toolCalls, fields = {}) => ({ id, role: "assistant", text: "", tools: toolCalls, ...fields });
const step = (tools, fields = {}) => ({ reasoning: "", reasoning_done: true, assistant_text: "", tools, ...fields });

test("child tool calls stay grouped by message or active step and appear only once", () => {
  const read = tool("read");
  const search = tool("search");
  const list = tool("list", "running");
  const edit = tool("edit", "pending");
  const check = tool("check", "pending");
  const timeline = childTimeline([
    message("prompt", [], { role: "user", text: "Inspect the project" }),
    message("first", [read, search]),
    message("duplicate", [read]),
  ], { steps: [step([search, list, edit]), step([check])] });

  const calls = ({ tools }) => tools.map(({ call_id }) => call_id);
  assert.deepEqual(timeline.messages.map((row) => [row.id, calls(row)]), [
    ["prompt", []], ["first", ["read", "search"]],
  ]);
  assert.deepEqual(timeline.steps.map(calls), [["list", "edit"], ["check"]]);
});

test("child reasoning uses the same compact rows for history and active steps", () => {
  const timeline = childTimeline([
    message("thinking", [], { reasoning: "Looking at the files\nDetails" }),
    message("reading", [tool("read")], { reasoning: "Reading the settings" }),
  ], { steps: [
    step([], { reasoning: "Checking the result" }),
    step([], { reasoning: "**Following up**\nLatest details", reasoning_done: false }),
  ] });

  const [thinking, reading] = timeline.messages;
  const active = compactReasoningRows(timeline.steps);
  const history = compactReasoningRows(timeline.messages);
  assert.deepEqual(history.rows, [thinking, reading]);
  assert.deepEqual([...history.titles.values()], ["Reading the settings"]);
  assert.deepEqual(active.rows, [timeline.steps[0]]);
  assert.deepEqual([...active.titles.values()], ["Following up"]);
  assert.equal(timeline.steps[1].reasoning_done, false);
});
