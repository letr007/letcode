import { t } from "../i18n";
import type { QueueItemView, QueuedPromptView, QueuedSettingView } from "../types";

type QueueRow = QueuedPromptView | Exclude<QueueItemView, { kind: "prompt" }>;

export function queueRows(queue: QueueItemView[], prompts: QueuedPromptView[]): QueueRow[] {
  const byId = new Map(prompts.map((prompt) => [prompt.submission_id, prompt]));
  const rows: QueueRow[] = [];
  for (const item of queue) {
    if (item.kind !== "prompt") {
      rows.push(item);
      continue;
    }
    const prompt = byId.get(item.submission_id);
    if (prompt) {
      rows.push(prompt);
      byId.delete(item.submission_id);
    }
  }
  rows.push(...byId.values());
  return rows;
}

export function settingLabel(value: QueuedSettingView): string {
  if ("model_id" in value) return `${t("settings.model")} · ${value.model_id}`;
  if ("permission_mode" in value) {
    return `${t("settings.permissionMode")} · ${t(`settings.permission.${value.permission_mode}`)}`;
  }
  if ("reasoning_effort" in value) return `${t("settings.reasoning")} · ${value.reasoning_effort}`;
  if ("fast_mode" in value) return `${t("settings.fastMode")} · ${value.fast_mode ?? t("settings.fast.off")}`;
  if ("fake_client" in value) return `${t("settings.fakeTitle")} · ${value.fake_client ?? t("settings.fake.off")}`;
  if ("toggle_fast_mode" in value) return t("queue.toggleFast");
  if ("toggle_mcp_server" in value) return t("queue.toggleMcp", { server: value.toggle_mcp_server });
  const { agent_name, model_ids, follow_main } = value.expert_allowed_models;
  return [t("queue.expert", { agent: agent_name }), ...(follow_main ? [t("agents.followingMain")] : model_ids)].join(" · ");
}

export function rowLabel(row: QueueRow): string {
  if ("submission_id" in row) {
    const skills = (row.selected_skills ?? []).map((name) => "[Skill: " + name + "]");
    return [row.text, ...skills].filter(Boolean).join(" ") || t("queue.attachmentsOnly");
  }
  if (row.kind === "peer") return t("queue.peer", { session: row.from_session_id });
  if (row.kind === "configuration") return t("queue.configuration");
  return settingLabel(row.setting);
}
