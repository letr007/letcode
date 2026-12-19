import assert from "node:assert/strict";
import { test } from "node:test";
import {
  groupReviewerTimeline,
  parseReviewDecision,
  parseReviewRequest,
} from "../src/components/reviewerCards.ts";

const SAMPLE_PROMPT = [
  "Approve or deny this tool permission request.",
  "",
  "User goal:",
  "再来",
  "",
  "Requester's most recent visible message:",
  "Running the echo check once more.",
  "",
  "Tool: shell__exec",
  "Class: command",
  "Summary: shell__exec 权限审批测试（第二次）",
  "Preview: (none)",
  "can_allow_always: false",
  "Arguments:",
  JSON.stringify(
    {
      command: "echo approval-test",
      title: "权限审批测试（第二次）",
      timeout_secs: 30,
      background: false,
    },
    null,
    2,
  ),
  "",
  "Reply with ONLY JSON:",
  '{"decision":"execute|ask_user|refuse","risk":"low|medium|high","rationale":"..."}',
].join("\n");

test("parseReviewRequest extracts arguments, requester context, and goal", () => {
  const parsed = parseReviewRequest(SAMPLE_PROMPT);
  assert.ok(parsed);
  assert.equal(parsed.tool, "shell__exec");
  assert.equal(parsed.class, "command");
  assert.equal(parsed.summary, "shell__exec 权限审批测试（第二次）");
  assert.equal(parsed.goal, "再来");
  assert.equal(parsed.executorContext, "Running the echo check once more.");
  assert.equal(parsed.canAllowAlways, false);
  assert.equal(parsed.preview, undefined);
  assert.ok(parsed.arguments?.includes('"command": "echo approval-test"'));
});

test("parseReviewDecision normalizes full backend decision vocabulary", () => {
  assert.deepEqual(
    parseReviewDecision('{"decision":"execute","risk":"LOW","rationale":"Safe read-only echo"}'),
    { decision: "allow_once", risk: "low", rationale: "Safe read-only echo" },
  );
  assert.deepEqual(
    parseReviewDecision('{"decision":"refuse","risk":"high","rationale":"Destructive command"}'),
    { decision: "deny", risk: "high", rationale: "Destructive command" },
  );
  assert.deepEqual(
    parseReviewDecision('{"decision":"allow_always","risk":"low","rationale":"Safe in session"}'),
    { decision: "allow_always", risk: "low", rationale: "Safe in session" },
  );
  assert.deepEqual(
    parseReviewDecision('{"decision":"ask_user","risk":"medium","rationale":"Needs user confirmation"}'),
    { decision: "ask_user", risk: "medium", rationale: "Needs user confirmation" },
  );
});

test("groupReviewerTimeline pairs request and decision messages into one review entry", () => {
  const reqMsg = {
    id: "m1",
    role: "user",
    text: SAMPLE_PROMPT,
    tools: [],
  };
  const decMsg = {
    id: "m2",
    role: "assistant",
    text: '{"decision":"execute","risk":"low","rationale":"Read-only echo test"}',
    reasoning: "Echo only prints a string.",
    tools: [],
  };
  const entries = groupReviewerTimeline([reqMsg, decMsg]);
  assert.equal(entries.length, 1);
  assert.equal(entries[0].kind, "review");
  assert.equal(entries[0].index, 1);
  assert.equal(entries[0].request.tool, "shell__exec");
  assert.deepEqual(entries[0].decision, {
    decision: "allow_once",
    risk: "low",
    rationale: "Read-only echo test",
  });
  assert.equal(entries[0].reasoning, "Echo only prints a string.");
});
