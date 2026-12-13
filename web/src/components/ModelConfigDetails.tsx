import { For } from "solid-js";
import { t, type I18nKey } from "../i18n";
import type { ProviderConfigView, ProviderModelConfigView } from "../types";

const sourceLabels: Record<string, I18nKey> = {
  model: "settings.providers.source.model",
  provider: "settings.providers.source.provider",
  "models.dev": "settings.providers.source.catalog",
  letcode: "settings.providers.source.builtin",
};

interface ValueRow {
  label: I18nKey;
  key: string;
  value: number | string | boolean | null | undefined;
  sourceOverride?: string;
}

export function ModelConfigDetails(props: {
  provider: ProviderConfigView;
  model: ProviderModelConfigView;
}) {
  const rows = (): ValueRow[] => {
    const m = props.model;
    const r = m.resolved;
    const protocolSource = m.protocol
      ? "model"
      : props.provider.protocol
        ? "provider"
        : "letcode";
    const list: ValueRow[] = [
      {
        label: "settings.providers.protocol",
        key: "protocol",
        value: m.protocol ?? props.provider.protocol ?? "completions",
        sourceOverride: protocolSource,
      },
    ];
    if (m.model_override && m.model_override !== m.id) {
      list.push({
        label: "settings.providers.upstreamId",
        key: "model",
        value: m.model_override,
        sourceOverride: "model",
      });
    }
    if (r.metadata_model && r.metadata_model !== m.id) {
      list.push({
        label: "settings.providers.catalogRecord",
        key: "metadata_model",
        value: r.metadata_model,
        sourceOverride: m.advanced?.metadata_model ? "model" : "models.dev",
      });
    }
    list.push({
      label: "settings.providers.window",
      key: "context_window",
      value: r.context_window,
    });
    if (r.input_limit != null) {
      list.push({
        label: "settings.providers.inputLimit",
        key: "input_limit",
        value: r.input_limit,
      });
    }
    if (r.output_limit != null) {
      list.push({
        label: "settings.providers.outputLimit",
        key: "output_limit",
        value: r.output_limit,
      });
    }
    list.push(
      { label: "settings.providers.output", key: "generation.max_output_tokens", value: r.max_output_tokens },
      { label: "settings.providers.reasoningEffort", key: "generation.reasoning_effort", value: r.reasoning_effort },
      { label: "settings.providers.supportsTools", key: "capabilities.tools", value: r.supports_tools },
      { label: "settings.providers.parallelToolCalls", key: "capabilities.parallel_tool_calls", value: r.parallel_tool_calls },
      { label: "settings.providers.supportsInputImages", key: "capabilities.input_images", value: r.supports_input_images },
      { label: "settings.providers.supportsInputPdf", key: "capabilities.input_pdf", value: r.supports_input_pdf },
      { label: "settings.providers.supportsReasoning", key: "capabilities.reasoning", value: r.supports_reasoning },
    );
    if (r.reasoning_efforts && r.reasoning_efforts.length > 0) {
      list.push({
        label: "settings.providers.reasoningEffortsShort",
        key: "generation.reasoning_efforts",
        value: r.reasoning_efforts.join(", "),
      });
    }
    if (r.service_tier) {
      list.push({
        label: "settings.providers.serviceTier",
        key: "generation.service_tier",
        value: r.service_tier,
      });
    }
    if (m.thinking_display) {
      list.push({
        label: "settings.providers.thinkingDisplay",
        key: "protocol_settings.anthropic.anthropic_thinking.display",
        value: m.thinking_display,
        sourceOverride: "model",
      });
    }
    return list;
  };

  function display(row: ValueRow) {
    if (typeof row.value === "number") return row.value.toLocaleString();
    if (typeof row.value === "boolean") {
      return t(row.value ? "settings.providers.capabilityOn" : "settings.providers.capabilityOff");
    }
    if (row.value != null) return row.value;
    if (
      (row.key === "generation.reasoning_effort" && props.model.reasoning_effort === "omit") ||
      (row.key === "generation.max_output_tokens" && props.model.max_output_tokens === "omit")
    ) {
      return "omit";
    }
    return t("settings.providers.notSet");
  }

  function source(row: ValueRow) {
    const origin = props.model.resolved.metadata_sources?.[row.key] ?? row.sourceOverride;
    const label = origin && Object.hasOwn(sourceLabels, origin) && sourceLabels[origin];
    return label ? t(label) : "—";
  }

  return (
    <section class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
      <div class="border-b border-[var(--border-subtle)] px-4 py-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
        {t("settings.providers.effective")}
      </div>
      <table class="w-full table-fixed border-collapse text-left text-xs">
        <thead class="border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)]/40 text-[11px] text-[var(--text-muted)]">
          <tr>
            <th class="w-[42%] py-2 ps-4 pe-2 font-medium" scope="col">
              {t("settings.providers.field")}
            </th>
            <th class="w-[28%] py-2 pe-2 font-medium" scope="col">
              {t("settings.providers.value")}
            </th>
            <th class="py-2 pe-4 font-medium" scope="col">
              {t("settings.providers.source")}
            </th>
          </tr>
        </thead>
        <tbody class="divide-y divide-[var(--border-subtle)]">
          <For each={rows()}>
            {(row) => (
              <tr>
                <th
                  scope="row"
                  class="py-2 ps-4 pe-2 font-normal text-[var(--text-secondary)]"
                >
                  {t(row.label)}
                </th>
                <td class="break-words py-2 pe-2 font-mono text-[var(--text-primary)] [overflow-wrap:anywhere]">
                  {display(row)}
                </td>
                <td class="break-words py-2 pe-4 text-[var(--text-secondary)]">
                  {source(row)}
                </td>
              </tr>
            )}
          </For>
        </tbody>
      </table>
    </section>
  );
}
