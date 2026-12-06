import assert from "node:assert/strict";
import { test } from "node:test";
import { resolveFastModes } from "../src/components/fastMode.ts";

function config(providers, active = providers[0]?.name ?? "") {
  return { active_provider: active, providers };
}

function provider(name, models) {
  return { name, models };
}

function model(id, fastModes, modelOverride = null) {
  return {
    id,
    model_override: modelOverride,
    resolved: { fast_modes: fastModes },
  };
}

test("fast modes follow the selected route provider instead of the active provider", () => {
  const snapshot = config(
    [
      provider("alpha", [model("shared", ["fast"])]),
      provider("beta", [model("shared", ["ultrafast"])]),
    ],
    "alpha",
  );

  assert.deepEqual(resolveFastModes(snapshot, "beta/shared"), ["ultrafast"]);
  assert.deepEqual(resolveFastModes(snapshot, "alpha/shared"), ["fast"]);
});

test("fast modes match the route key rather than the wire model alias", () => {
  const snapshot = config([
    provider("alpha", [model("route-key", ["fast"], "wire-model")]),
  ]);

  assert.deepEqual(resolveFastModes(snapshot, "alpha/route-key"), ["fast"]);
  assert.deepEqual(resolveFastModes(snapshot, "alpha/wire-model"), []);
});

test("missing or unsupported capability data yields no fast tiers", () => {
  assert.deepEqual(resolveFastModes(null, "alpha/model"), []);
  assert.deepEqual(resolveFastModes(config([provider("alpha", [])]), "alpha/model"), []);
  assert.deepEqual(resolveFastModes(config([provider("alpha", [model("model", [])])]), "alpha/model"), []);
  assert.deepEqual(
    resolveFastModes(
      config([provider("alpha", [{ id: "model", resolved: {} }])]),
      "alpha/model",
    ),
    [],
  );
  assert.deepEqual(
    resolveFastModes(
      config([provider("alpha", [model("model", ["turbo"])])]),
      "alpha/model",
    ),
    [],
  );
  assert.deepEqual(resolveFastModes(config([provider("alpha", [model("model", ["fast"])])]), "model"), []);
});
