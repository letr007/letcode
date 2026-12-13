import assert from "node:assert/strict";
import { test } from "node:test";
import { ApiClientError } from "../src/api.ts";
import { formatConfigError } from "../src/components/configError.ts";
import { setLocale } from "../src/i18n.ts";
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

test("formatConfigError localizes structured config binding errors", () => {
  const err = new ApiClientError(400, "config_invalid_binding", "raw fallback", {
    field: "providers.CPA.models.claude-opus-5-5.binding",
    failure_code: "invalid_anthropic_settings",
    detail: "anthropic_thinking.display is not valid for disabled thinking",
  });

  setLocale("zh-CN");
  assert.equal(
    formatConfigError(err),
    "providers.CPA.models.claude-opus-5-5.binding 的思考模式为 disabled，不能设置思考显示。",
  );

  setLocale("en");
  assert.equal(
    formatConfigError(err),
    "Cannot set thinking display on providers.CPA.models.claude-opus-5-5.binding while thinking mode is disabled.",
  );
});
