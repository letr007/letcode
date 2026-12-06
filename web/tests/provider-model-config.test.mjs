import assert from "node:assert/strict";
import { test } from "node:test";
import {
  createReasoningFields,
  editReasoningFields,
  hasConfiguredModel,
} from "../src/components/providerModelConfig.ts";

test("editing an already-disabled model leaves explicit reasoning settings untouched", () => {
  assert.deepEqual(
    editReasoningFields(
      {
        supports_reasoning: false,
        reasoning_effort: "omit",
        reasoning_efforts: ["low", "high"],
      },
      { supportsReasoning: "false", reasoningEffort: "omit", reasoningEfforts: "low, high" },
    ),
    { changed: false },
  );
  assert.deepEqual(
    editReasoningFields(
      { supports_reasoning: false, reasoning_effort: "high", reasoning_efforts: [] },
      { supportsReasoning: "false", reasoningEffort: "high", reasoningEfforts: "" },
    ),
    { changed: false },
  );
});

test("disabling reasoning suppresses a provider-inherited effort list", () => {
  assert.deepEqual(
    editReasoningFields(
      {
        supports_reasoning: "auto",
        reasoning_effort: null,
        reasoning_efforts: [],
      },
      { supportsReasoning: "false", reasoningEffort: "", reasoningEfforts: "" },
    ),
    { changed: true, reasoning_effort: "omit", reasoning_efforts: [] },
  );
});

test("re-enabling reasoning clears the explicit disable overrides", () => {
  assert.deepEqual(
    editReasoningFields(
      {
        supports_reasoning: false,
        reasoning_effort: "omit",
        reasoning_efforts: [],
      },
      { supportsReasoning: "auto", reasoningEffort: "", reasoningEfforts: "" },
    ),
    { changed: true, reasoning_effort: null, reasoning_efforts: null },
  );
});

test("creating a disabled model writes explicit omit and suppresses inherited efforts", () => {
  assert.deepEqual(
    createReasoningFields({
      supportsReasoning: "false",
      reasoningEffort: "high",
      reasoningEfforts: "low, high",
    }),
    { reasoning_effort: "omit", reasoning_efforts: [] },
  );
  assert.deepEqual(
    createReasoningFields({
      supportsReasoning: "auto",
      reasoningEffort: "",
      reasoningEfforts: "",
    }),
    { reasoning_effort: null, reasoning_efforts: null },
  );
  assert.deepEqual(
    createReasoningFields({
      supportsReasoning: "true",
      reasoningEffort: "low",
      reasoningEfforts: "low, high",
    }),
    { reasoning_effort: "low", reasoning_efforts: ["low", "high"] },
  );
});

test("new model ids are matched within the provider and by route key", () => {
  const config = {
    providers: [
      { name: "alpha", models: [{ id: "shared", model_override: "wire" }] },
      { name: "beta", models: [{ id: "shared" }] },
    ],
  };

  assert.equal(hasConfiguredModel(config, "alpha", "shared"), true);
  assert.equal(hasConfiguredModel(config, "beta", "shared"), true);
  assert.equal(hasConfiguredModel(config, "alpha", "other"), false);
  assert.equal(hasConfiguredModel(config, "alpha", "wire"), false);
  assert.equal(hasConfiguredModel(null, "alpha", "shared"), false);
});
