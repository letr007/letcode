import assert from "node:assert/strict";
import { test } from "node:test";
import { ApiClientError } from "../src/api.ts";
import { formatConfigError } from "../src/components/configError.ts";
import { setLocale } from "../src/i18n.ts";
import {
  buildModelAdvancedPatch,
  buildProviderAdvancedPatch,
  createModelAdvancedDraft,
  createProviderAdvancedDraft,
  formatKvMap,
  parseKvMap,
} from "../src/components/advancedConfigFields.ts";
import {
  chatGptStatus,
  createReasoningFields,
  providerDisplayName,
  editReasoningFields,
  hasConfiguredModel,
} from "../src/components/providerModelConfig.ts";

test("provider cards show the sign-in of the bound account only", () => {
  const accounts = [
    { id: "first", label: "Personal", signed_in: true },
    { id: "second", label: "Work", signed_in: false },
  ];
  assert.deepEqual(chatGptStatus("first", accounts), { key: "chatgpt.signed_in", label: "Personal" });
  assert.deepEqual(chatGptStatus("second", accounts), { key: "chatgpt.signed_out" });
  assert.equal(chatGptStatus(undefined, accounts), undefined);
  assert.equal(chatGptStatus("first", null).key, "chatgpt.status_unknown");
  assert.equal(providerDisplayName("chatgpt-2"), "ChatGPT-2");
  assert.equal(providerDisplayName("chatgpt-proxy"), "chatgpt-proxy");
});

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

test("buildModelAdvancedPatch diffs only changed fields, clears removed fields, and validates bounds", () => {
  const original = {
    temperature: 0.7,
    cache_enabled: true,
    anthropic_thinking_mode: "budget",
    anthropic_thinking_budget: 4096,
    anthropic_betas: ["beta-a", "beta-b"],
  };
  const draft = createModelAdvancedDraft(original);
  assert.deepEqual(buildModelAdvancedPatch(draft, original, false), {
    ok: true,
    patch: {},
    changed: false,
  });

  const edited = {
    ...draft,
    temperature: "",
    anthropicThinkingBudget: "8192",
    anthropicBetas: "beta-a, beta-c",
    cacheRetention: "extended",
  };
  assert.deepEqual(buildModelAdvancedPatch(edited, original, false), {
    ok: true,
    patch: {
      temperature: null,
      anthropic_thinking_budget: 8192,
      anthropic_betas: ["beta-a", "beta-c"],
      cache_retention: "extended",
    },
    changed: true,
  });

  assert.deepEqual(
    buildModelAdvancedPatch({ ...draft, temperature: "2.5" }, original, false),
    { ok: false, field: "temperature" },
  );
  assert.deepEqual(
    buildModelAdvancedPatch({ ...draft, anthropicThinkingBudget: "512" }, original, false),
    { ok: false, field: "anthropic_thinking_budget" },
  );
});

test("buildProviderAdvancedPatch and kv map helpers roundtrip headers and reject malformed lines", () => {
  const original = {
    connect_timeout_secs: 30,
    headers: { "X-Custom": "one", "X-Env": "dev" },
  };
  assert.equal(formatKvMap(original.headers), "X-Custom: one\nX-Env: dev");
  assert.deepEqual(parseKvMap("a=1\nb: 2"), { ok: true, value: { a: "1", b: "2" } });
  assert.deepEqual(parseKvMap("missing-separator"), { ok: false });

  const draft = createProviderAdvancedDraft(original);
  assert.deepEqual(buildProviderAdvancedPatch(draft, original, false), {
    ok: true,
    patch: {},
    changed: false,
  });

  const updated = buildProviderAdvancedPatch(
    { ...draft, connectTimeoutSecs: "15", headers: "", query: "api-version=2025-01" },
    original,
    false,
  );
  assert.deepEqual(updated, {
    ok: true,
    patch: {
      connect_timeout_secs: 15,
      headers: null,
      query: { "api-version": "2025-01" },
    },
    changed: true,
  });

  assert.deepEqual(
    buildProviderAdvancedPatch({ ...draft, headers: "badline" }, original, false),
    { ok: false, field: "headers" },
  );
});
