import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compactReasoningRows,
  filterActiveSteps,
  filterHistoryRows,
} from "../src/components/reasoning.ts";

const message = (reasoning, fields = {}) => ({ role: "assistant", text: "", reasoning, ...fields });
const ended = (timing, id) => ({
  turn_timing: timing, turn_end: { id, outcome: timing.outcome, recovered: false },
});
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
  const process = message("Plan", { tools: calls, turn_row: { kind: "process" }, ...ended(timing, "work") });
  const answer = message("Check", {
    tools: [], text: "Progress. Done.", stream_key: "stream", ...ended({ ...timing }, "work"),
    turn_row: { kind: "answer", text: "Done." },
  });
  const tail = message(null, { tools: [{ name: "peer__send" }], turn_row: { kind: "process" }, ...ended(timing, "work") });
  const other = message(null, { text: "Next", tools: [], ...ended(turn(5000, 3100), "next"), turn_row: { kind: "answer" } });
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
  const reply = (end) => message(null, { text: "Reply", tools: [], stream_key: "live", ...end });
  const short = reply(ended(turn(100, 2999), "short"));
  const long = reply(ended(turn(4000, 3000), "long"));
  const failure = ended(turn(8000, 100, "failed"), "error");
  const failed = { ...reply(failure), turn_row: { kind: "answer" } };
  const partial = message("Reading", { tools: [], ...failure });
  const interrupted = { ...reply(ended(turn(9000, 300, "interrupted"), "stop")), role: "user" };
  const history = [short, long, partial, failed, interrupted];
  const { rows, summaries } = filterHistoryRows(history, "result");
  assert.deepEqual(rows, [short, long, failed, interrupted]);
  assert.deepEqual([...summaries.keys()], [short, long, failed, interrupted]);
  assert.deepEqual([...summaries.values()].map((summary) => summary.quiet), [true, false, false, false]);
  assert.deepEqual(summaries.get(failed).process, [partial]);
  assert.equal(summaries.get(failed).expanded, true);
  assert.deepEqual(summaries.get(interrupted).process, []);
});

test("received messages fold in order with their own reply; standalone messages stay visible", () => {
  const timing = turn(100, 400);
  const peer = message(null, {
    role: "user", ...ended(timing, "work"),
    text: '[Peer message from {"session_id":"p"}. The source is routing metadata.]\nHello',
  });
  const swarm = message(null, {
    role: "user", text: "[Swarm message from session_id=a to session_id=b]\n\nNext", ...ended(timing, "work"),
  });
  const tool = message(null, { tools: [{ name: "peer__send" }], turn_row: { kind: "process" }, ...ended(timing, "work") });
  const answer = message(null, { text: "Done", tools: [], turn_row: { kind: "answer" }, ...ended(timing, "work") });
  const standalone = { ...peer, turn_timing: undefined, turn_end: undefined };
  const history = [peer, tool, swarm, answer, standalone];
  const { rows, summaries } = filterHistoryRows(history, "result");
  assert.deepEqual(rows, [answer, standalone]);
  assert.deepEqual(summaries.get(answer).process, [peer, tool, swarm]);
  assert.equal(summaries.get(answer).quiet, false);
  assert.deepEqual(filterHistoryRows([peer], "result").rows, [peer]);
  for (const mode of ["compact", "standard", "full"]) {
    assert.deepEqual(filterHistoryRows(history, mode).rows, history);
  }
});

test("recovery is expandable without timing and adjacent turns can share a timestamp", () => {
  const step = (id, end) => message(null, { id, tools: [{ name: "fs__read", status: "cancelled" }], ...end });
  const stopped = step("one", ended(turn(100, 0, "interrupted"), "one"));
  const aborted = step("two", ended(turn(100, 400, "aborted"), "two"));
  const recovered = step("three", { turn_end: { id: "three", outcome: "interrupted", recovered: true } });
  const active = step("four", { turn_timing: { started_at_ms: 800, waiting_ms: 0 } });
  const history = [stopped, aborted, recovered, active];
  const view = filterHistoryRows(history, "result");
  assert.deepEqual(view.rows.map(row => row.tools.length), [0, 0, 0, 1]);
  const summaries = [...view.summaries.values()];
  assert.deepEqual(summaries.map(s => s.expanded), [false, true, true]);
  assert.deepEqual(summaries.map(s => s.process), [[stopped], [aborted], [recovered]]);
  assert.equal(summaries[2].timing, undefined);
  assert.deepEqual(filterHistoryRows(history, "full").rows, history);
});
