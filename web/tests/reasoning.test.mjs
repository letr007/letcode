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

const turn = (start, duration, outcome = "completed") => ({
  started_at_ms: start, finished_at_ms: start + duration, waiting_ms: 0, outcome,
});

test("a result keeps the final reply separate from the original steps, even across a page boundary", () => {
  const timing = turn(1000, 2200);
  const calls = [{ call_id: "one" }, { call_id: "two" }];
  const process = message("Plan", { tools: calls, turn_row: { kind: "process" }, turn_timing: timing });
  const answer = message("Check", {
    tools: [], text: "Progress. Done.", stream_key: "stream", turn_timing: { ...timing },
    turn_row: { kind: "answer", text: "Done." },
  });
  const tail = message(null, { tools: [{ name: "peer__send" }], turn_row: { kind: "process" }, turn_timing: timing });
  const other = message(null, { text: "Next", tools: [], turn_timing: turn(5000, 3100), turn_row: { kind: "answer" } });
  const partial = filterHistoryRows([answer, tail, other], "result");
  assert.deepEqual(partial.summaries.get(partial.rows[0]).process.map((row) => row.text), ["Progress. ", ""]);
  const history = [process, answer, tail, other];
  const { rows, summaries } = filterHistoryRows(history, "result");
  assert.deepEqual(rows.map((row) => row.text), ["Done.", "Next"]);
  assert.equal(rows[0].stream_key, null);
  const summary = summaries.get(rows[0]);
  assert.equal(summary.quiet, false);
  assert.deepEqual(summary.process, [process, { ...answer, text: "Progress. ", stream_key: null }, tail]);
  assert.equal(summary.process[0].tools, calls);
  assert.deepEqual(summaries.get(other).process, []);
  for (const mode of ["compact", "standard", "full"]) {
    const view = filterHistoryRows(history, mode);
    assert.deepEqual(view.rows, history);
    assert.equal(view.summaries.size, 2);
    assert.deepEqual(view.summaries.get(answer).process, []);
  }
});

test("only quick, simple successes are quiet; interrupted turns keep their partial reply or user anchor", () => {
  const reply = (timing) => message(null, { text: "Reply", tools: [], stream_key: "live", turn_timing: timing });
  const short = reply(turn(100, 2999));
  const long = reply(turn(4000, 3000));
  const failed = reply(turn(8000, 100, "failed"));
  const partial = message("Reading", { tools: [], turn_timing: failed.turn_timing });
  const interrupted = { ...reply(turn(9000, 300, "interrupted")), role: "user" };
  const history = [short, long, partial, failed, interrupted];
  const { rows, summaries } = filterHistoryRows(history, "result");
  assert.deepEqual(rows, history);
  assert.deepEqual([...summaries.keys()], [short, long, failed, interrupted]);
  assert.deepEqual([...summaries.values()].map((summary) => summary.quiet), [true, false, false, false]);
  assert.deepEqual(summaries.get(failed).process, []);
});
