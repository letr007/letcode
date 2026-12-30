import { Show } from "solid-js";
import { t } from "../i18n";
import { cancelShell } from "../store";
import type { ShellView } from "../types";

const OUTPUT_LIMIT = 20 * 1024;

function capped(text: string, truncated: boolean): { text: string; truncated: boolean } {
  if (text.length <= OUTPUT_LIMIT) {
    return { text, truncated };
  }
  return { text: text.slice(0, OUTPUT_LIMIT), truncated: true };
}

function statusLabel(shell: ShellView): string {
  switch (shell.status) {
    case "running":
      return t("shell.running");
    case "cancelled":
      return t("shell.cancelled");
    case "error":
      return t("shell.error");
    default:
      return t("shell.finished");
  }
}

export function ShellBlock(props: { shell: ShellView }) {
  const stdout = () => capped(props.shell.stdout ?? "", props.shell.stdout_truncated);
  const stderr = () => capped(props.shell.stderr ?? "", props.shell.stderr_truncated);
  const status = () => props.shell.status ?? "running";

  return (
    <div class="anim-fade-up overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
      <div class="flex min-w-0 items-center gap-2 border-b border-[var(--border-subtle)] px-4 py-2">
        <span class="shrink-0 font-mono text-meta text-[var(--text-muted)]">$</span>
        <span class="min-w-0 flex-1 truncate font-mono text-meta text-[var(--text-primary)]" title={props.shell.command}>
          {props.shell.command}
        </span>
        <span
          class={`shrink-0 font-mono text-meta ${
            status() === "running"
              ? "text-[var(--accent)]"
              : status() === "error"
                ? "text-[var(--danger)]"
                : "text-[var(--text-muted)]"
          }`}
        >
          {statusLabel(props.shell)}
          <Show when={props.shell.status === "finished" && props.shell.exit_code != null}>
            {" "}· {t("shell.exitCode", { code: String(props.shell.exit_code) })}
          </Show>
        </span>
        <Show when={status() === "running"}>
          <button
            type="button"
            onClick={() => void cancelShell(props.shell.id)}
            class="press-scale shrink-0 rounded border border-[var(--border-subtle)] px-2 py-1 font-mono text-meta text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
          >
            {t("shell.cancel")}
          </button>
        </Show>
      </div>

      <Show when={props.shell.error}>
        {(error) => (
          <pre class="whitespace-pre-wrap break-words px-4 py-2 font-mono text-meta leading-5 text-[var(--danger)]">
            {error()}
          </pre>
        )}
      </Show>

      <Show when={stdout().text}>
        <pre class="max-h-64 overflow-auto whitespace-pre-wrap break-words px-4 py-2 font-mono text-meta leading-5 text-[var(--text-secondary)]">
          {stdout().text}
        </pre>
      </Show>

      <Show when={stderr().text}>
        <pre class="max-h-64 overflow-auto whitespace-pre-wrap break-words border-t border-[var(--border-subtle)] px-4 py-2 font-mono text-meta leading-5 text-[var(--text-muted)]">
          {stderr().text}
        </pre>
      </Show>

      <Show when={stdout().truncated || stderr().truncated}>
        <div class="border-t border-[var(--border-subtle)] px-4 py-2 font-mono text-meta text-[var(--text-muted)]">
          {t("shell.outputTruncated")}
        </div>
      </Show>
    </div>
  );
}
