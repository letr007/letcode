import { t } from "../i18n";

function presentation(status: string) {
  switch (status.toLowerCase()) {
    case "pending": return { label: t("todo.pending") };
    case "running": return { label: t("tasks.state.running"), color: "text-[var(--text-primary)]" };
    case "in_progress": return { label: t("todo.in_progress"), color: "text-[var(--text-primary)]" };
    case "stopping": return { label: t("tasks.state.stopping") };
    case "blocked": return { label: t("todo.blocked"), color: "text-[var(--warn)]" };
    case "cancelled": return { label: t("todo.cancelled") };
    case "completed":
    case "done":
    case "success":
    case "succeeded": return { label: t("todo.completed") };
    case "timed_out": return { label: t("tool.command.timeout"), color: "text-[var(--danger)]" };
    case "failed":
    case "error": return { label: t("tool.status.failure"), color: "text-[var(--danger)]" };
    default: return { label: status };
  }
}

export function TaskStatus(props: { status: string }) {
  const display = () => presentation(props.status);
  return (
    <span class={`shrink-0 text-meta ${display().color ?? "text-[var(--text-muted)]"}`}>
      {display().label}
    </span>
  );
}
