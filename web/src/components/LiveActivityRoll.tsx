import { Show, createMemo } from "solid-js";
import { t } from "../i18n";
import { processMode } from "../preferences";
import type { ActiveTurnStepView } from "../types";
import { latestLiveActivity } from "./reasoning";
import {
  classifyTool,
  extractHeadline,
  extractTitle,
  parseArgsObject,
  toolDisplayName,
} from "./ToolCard";

export function LiveActivityRoll(props: { steps: readonly ActiveTurnStepView[] }) {
  const current = createMemo(() => {
    if (processMode() !== "result") return null;
    return latestLiveActivity(props.steps);
  });

  const detail = createMemo(() => {
    const item = current();
    if (!item || item.kind === "idle") return "";
    if (item.kind === "thought") return item.title;
    const args = parseArgsObject(item.arguments);
    const title = extractTitle(args);
    if (title) return title;
    const label = toolDisplayName(item.name);
    const headline = extractHeadline(
      {
        call_id: item.callId,
        name: item.name,
        summary: item.summary,
        arguments: item.arguments,
        status: item.status,
      },
      classifyTool(item.name),
      args,
    );
    return headline ? `${label} ${headline}` : label;
  });

  return (
    <Show when={current()}>
      <div
        data-testid="live-activity-roll"
        class="flex min-w-0 items-center gap-2 py-0.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-muted)]"
      >
        <span class="tui-scanner inline-flex shrink-0 items-center gap-[2px]" aria-hidden="true">
          <span class="tui-scanner-cell" style={{ "--i": "0" }} />
          <span class="tui-scanner-cell" style={{ "--i": "1" }} />
          <span class="tui-scanner-cell" style={{ "--i": "2" }} />
          <span class="tui-scanner-cell" style={{ "--i": "3" }} />
        </span>
        <span class="shimmer-text shrink-0">{t("messages.working")}</span>
        <Show when={detail()}>
          {(text) => <span class="min-w-0 truncate">{text()}</span>}
        </Show>
      </div>
    </Show>
  );
}
