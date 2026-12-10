import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildQuestionAnswers,
  createQuestionDraft,
  selectQuestionOption,
  updateQuestionCustomText,
} from "../src/components/questionDraft.ts";

test("single-select questions keep option selection and custom text mutually exclusive", () => {
  const specs = [{ multiple: false }];
  let draft = createQuestionDraft(1);

  draft = selectQuestionOption(draft, 0, "Option A", false);
  assert.deepEqual(draft.selected, [["Option A"]]);
  assert.deepEqual(draft.customText, [""]);
  assert.deepEqual(buildQuestionAnswers(specs, draft), [["Option A"]]);

  draft = updateQuestionCustomText(draft, 0, "Custom reply", false);
  assert.deepEqual(draft.selected, [[]]);
  assert.deepEqual(draft.customText, ["Custom reply"]);
  assert.deepEqual(buildQuestionAnswers(specs, draft), [["Custom reply"]]);

  draft = selectQuestionOption(draft, 0, "Option B", false);
  assert.deepEqual(draft.selected, [["Option B"]]);
  assert.deepEqual(draft.customText, [""]);
  assert.deepEqual(buildQuestionAnswers(specs, draft), [["Option B"]]);

  draft = updateQuestionCustomText(draft, 0, "   ", false);
  assert.deepEqual(draft.selected, [["Option B"]]);
  assert.deepEqual(buildQuestionAnswers(specs, draft), [["Option B"]]);
});

test("multi-select questions allow combining options with custom text", () => {
  const specs = [{ multiple: true }];
  let draft = createQuestionDraft(1);

  draft = selectQuestionOption(draft, 0, "Option A", true);
  draft = selectQuestionOption(draft, 0, "Option B", true);
  draft = updateQuestionCustomText(draft, 0, "Extra detail", true);
  assert.deepEqual(draft.selected, [["Option A", "Option B"]]);
  assert.deepEqual(draft.customText, ["Extra detail"]);
  assert.deepEqual(buildQuestionAnswers(specs, draft), [
    ["Option A", "Option B", "Extra detail"],
  ]);

  draft = selectQuestionOption(draft, 0, "Option A", true);
  assert.deepEqual(buildQuestionAnswers(specs, draft), [
    ["Option B", "Extra detail"],
  ]);
});
