import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compactReasoningRows,
  filterActiveSteps,
  filterHistoryRows,
  latestLiveActivity,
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

test("result mode hides completed thought-only and tool-only rows while preserving replies", () => {
  const user = message(null, { role: "user", text: "Fix bug" });
  const thoughtOnly = message("Planning");
  const toolOnly = message("Checking", { tools: [{ call_id: "1", name: "fs__read", status: "success" }] });
  const finalReply = message("Wrapping up", { text: "Fixed it." });

  assert.deepEqual(filterHistoryRows([user, thoughtOnly, toolOnly, finalReply], "result").rows, [
    user,
    finalReply,
  ]);
  assert.deepEqual(filterHistoryRows([user, thoughtOnly, toolOnly, finalReply], "standard").rows, [
    user,
    thoughtOnly,
    toolOnly,
    finalReply,
  ]);
});

test("latestLiveActivity replaces earlier activity in place and hides once final answer streams", () => {
  assert.deepEqual(latestLiveActivity([]), { kind: "idle" });

  const thoughtStep = step("**Inspecting**\nline 1\nline 2", { reasoning_done: false });
  assert.deepEqual(latestLiveActivity([thoughtStep]), {
    kind: "thought",
    title: "Inspecting",
  });

  const withTool = step("**Inspecting**\nline 1", {
    reasoning_done: true,
    tools: [
      { call_id: "c1", name: "fs__read", summary: "fs__read a.rs", arguments: '{"path":"a.rs"}', status: "success" },
      { call_id: "c2", name: "shell__exec", summary: "shell__exec cargo test", arguments: '{"command":"cargo test"}', status: "running" },
    ],
  });
  assert.equal(latestLiveActivity([withTool])?.kind, "tool");
  assert.equal(latestLiveActivity([withTool])?.name, "shell__exec");

  const nextThought = step("Planning edit\ndetailed body", { reasoning_done: false });
  assert.deepEqual(latestLiveActivity([withTool, nextThought]), {
    kind: "thought",
    title: "Planning edit",
  });
  assert.deepEqual(filterActiveSteps([withTool, nextThought], "result").rows, []);

  const streamingReply = step("Wrapping up", {
    reasoning_done: true,
    assistant_text: "Here is the summary.",
  });
  assert.equal(latestLiveActivity([withTool, streamingReply]), null);
  assert.deepEqual(filterActiveSteps([withTool, streamingReply], "result").rows, [streamingReply]);
});
