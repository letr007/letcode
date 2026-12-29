import { For, Show, createMemo, createSignal } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { copyText } from "../clipboard";
import { store } from "../store";
import type { ChildSessionView, HistoryMessageView } from "../types";
import { MarkdownBlock } from "./MarkdownBlock";
import { parseAgentMessage } from "./agentActivity";

interface AgentActivityCardProps {
  message: HistoryMessageView;
  currentSessionId?: string;
  onInspectSubagent?: (id: string) => void;
}

const STRUCTURED_SECTIONS: { field: string; label: I18nKey }[] = [
  { field: "blockers", label: "activity.blockers" },
  { field: "findings", label: "activity.findings" },
  { field: "next_steps", label: "activity.nextSteps" },
  { field: "validation", label: "activity.validation" },
  { field: "files_changed", label: "activity.filesChanged" },
  { field: "files_read", label: "activity.filesRead" },
  { field: "commands_run", label: "activity.commandsRun" },
];

function childLabel(child: ChildSessionView): string {
  return child.pool_ordinal > 0
    ? `${child.agent_name}#${child.pool_ordinal}`
    : child.agent_name;
}

function stringList(value: unknown): string[] {
  if (typeof value === "string") {
    const text = value.trim();
    return text ? [text] : [];
  }
  if (!Array.isArray(value)) return [];
  const items: string[] = [];
  for (const entry of value) {
    if (typeof entry === "string" && entry.trim()) items.push(entry.trim());
  }
  return items;
}

function summaryLine(text: string, limit = 140): string {
  const line = text.split("\n").find((entry) => entry.trim().length > 0)?.trim() ?? "";
  return line.length > limit ? `${line.slice(0, limit)}…` : line;
}

function statusClass(status: string): string {
  const lower = status.toLowerCase();
  if (lower === "running" || lower === "in_progress") {
    return "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]";
  }
  if (lower === "failed" || lower === "error" || lower === "timed_out") {
    return "border-[var(--danger-border)] bg-[var(--danger-soft)] text-[var(--danger)]";
  }
  return "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-muted)]";
}

function CopyFullButton(props: { text: string }) {
  const [copied, setCopied] = createSignal(false);

  function copy() {
    if (!props.text) return;
    void copyText(props.text).then((copied) => {
      if (!copied) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    });
  }

  return (
    <button
      type="button"
      onClick={copy}
      title={t("activity.copyFull")}
      class={`press-scale inline-flex items-center gap-1 rounded-md px-1.5 py-1 text-meta transition ${
        copied()
          ? "text-[var(--ok)]"
          : "text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
      }`}
    >
      <Show
        when={copied()}
        fallback={
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
            <rect x="5.2" y="5.2" width="8.3" height="8.3" rx="1.6" />
            <path stroke-linecap="round" d="M3.5 10.8H3a1.5 1.5 0 0 1-1.5-1.5V3A1.5 1.5 0 0 1 3 1.5h6.3A1.5 1.5 0 0 1 10.8 3v.5" />
          </svg>
        }
      >
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3.5 w-3.5">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      </Show>
      <span>{copied() ? t("activity.copied") : t("activity.copy")}</span>
    </button>
  );
}

export function AgentActivityCard(props: AgentActivityCardProps) {
  const [open, setOpen] = createSignal(false);
  const currentSessionId = () =>
    props.currentSessionId || store.snapshot?.session.id || "";
  const result = () => props.message.subagent_result ?? null;
  const activity = createMemo(() =>
    props.message.subagent_result
      ? null
      : parseAgentMessage(props.message.text ?? ""),
  );
  const structured = () => result()?.structured_result ?? {};

  function identity(id: string): string {
    if (!id) return "";
    const child = store.childSessions.find((entry) => entry.child_session_id === id);
    if (child) return childLabel(child);
    if (id === currentSessionId()) return t("activity.root");
    return id;
  }

  function knownChild(id: string | undefined): string | undefined {
    if (!id) return undefined;
    return store.childSessions.some((entry) => entry.child_session_id === id)
      ? id
      : undefined;
  }

  const fromId = () => activity()?.from ?? "";
  const toId = () => activity()?.to || currentSessionId();
  const route = () => {
    const message = activity();
    if (!message) return "";
    const from =
      message.kind === "peer"
        ? `${t("activity.peer")} · ${message.instance_id ? `${message.instance_id}/` : ""}${message.from}`
        : identity(message.from);
    return `${from} → ${identity(toId())}`;
  };

  const resultIdentity = () => {
    const value = result();
    if (!value) return "";
    const child = store.childSessions.find(
      (entry) => entry.child_session_id === value.child_session_id,
    );
    if (child) return childLabel(child);
    return value.agent_name || value.child_session_id;
  };
  const explicitSummary = () => {
    const value = result();
    if (value?.summary?.trim()) return value.summary.trim();
    const summary = structured().summary;
    if (typeof summary === "string" && summary.trim()) return summary.trim();
    return "";
  };
  const resultSummary = () =>
    explicitSummary() || summaryLine(props.message.text ?? "");
  const fullResultText = () => (props.message.text ?? "").trim();
  const extraResultText = () => {
    const raw = fullResultText();
    const summary = explicitSummary();
    if (!raw || raw === summary) return "";
    return summary ? raw : "";
  };
  const expandedPrimaryText = () => explicitSummary() || fullResultText();
  const inspectId = () =>
    knownChild(result()?.child_session_id) ??
    (activity()?.kind === "swarm" ? knownChild(fromId()) : undefined);
  const preview = () =>
    activity() ? summaryLine(activity()?.body ?? "") : resultSummary();

  const copyText = () => {
    const value = result();
    if (!value) return props.message.text ?? "";
    const parts: string[] = [];
    const header = [value.agent_name, value.status].filter(Boolean).join(" · ");
    if (header) parts.push(header);
    const summary = value.summary?.trim();
    if (summary) parts.push(summary);
    const raw = (props.message.text ?? "").trim();
    if (raw && raw !== summary) parts.push(raw);
    const structuredText = JSON.stringify(value.structured_result ?? {}, null, 2);
    if (structuredText && structuredText !== "{}") parts.push(structuredText);
    return parts.join("\n\n");
  };

  const sections = createMemo(() =>
    STRUCTURED_SECTIONS.map((section) => ({
      ...section,
      items: stringList(structured()[section.field]),
    })).filter((section) => section.items.length > 0),
  );

  return (
    <div
      data-tool-flip
      data-activity-id={props.message.id}
      data-agent-activity={result() ? "completion" : "message"}
      class="anim-fade-up overflow-hidden rounded-xl bg-[var(--bg-surface)]"
    >
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open()}
        class="flex min-h-11 w-full items-center gap-2 px-3 py-2 text-left transition hover:bg-[var(--bg-surface-hover)] focus-visible:-outline-offset-2 sm:min-h-9"
      >
        <svg
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="1.5"
          class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
        >
          <Show
            when={result()}
            fallback={
              <>
                <path stroke-linecap="round" stroke-linejoin="round" d="M2.5 4.5h11v7h-11z" />
                <path stroke-linecap="round" stroke-linejoin="round" d="m3 5 5 3.6L13 5" />
              </>
            }
          >
            <path stroke-linecap="round" stroke-linejoin="round" d="M2.8 8h7.4M7.4 4.8 10.6 8l-3.2 3.2" />
            <path stroke-linecap="round" d="M13 3.2v9.6" />
          </Show>
        </svg>
        <span class="max-w-[45%] shrink-0 truncate text-ui font-semibold text-[var(--text-primary)]">
          {result() ? t("activity.completed") : t("activity.received")}
        </span>
        <span class="min-w-0 truncate font-mono text-meta text-[var(--text-muted)]">
          {result() ? resultIdentity() : route()}
        </span>
        <span class="ml-auto flex shrink-0 items-center gap-1.5">
          <Show when={result()}>
            {(value) => (
              <span
                class={`rounded border px-1.5 py-0.5 font-mono text-[11px] ${statusClass(value().status)}`}
              >
                {value().status}
              </span>
            )}
          </Show>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform duration-200 motion-reduce:transition-none ${open() ? "rotate-90" : ""}`}
          >
            <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
          </svg>
        </span>
      </button>

      <Show when={!open() && preview()}>
        <div class="px-3 pb-2 text-[11.5px] leading-snug text-[var(--text-muted)]">
          <div class="line-clamp-2 break-words">{preview()}</div>
        </div>
      </Show>

      <div
        class="accordion-grid"
        data-open={open() ? "true" : "false"}
        inert={!open() ? true : undefined}
      >
        <div class="accordion-inner">
          <div class="space-y-2.5 border-t border-[var(--border-subtle)] px-3.5 py-2.5 text-xs">
            <Show
              when={activity()}
              fallback={
                <>
                  <Show when={expandedPrimaryText()}>
                    {(body) => (
                      <div class="max-h-96 overflow-auto text-[12px] leading-relaxed text-[var(--text-primary)]">
                        <MarkdownBlock content={body()} />
                      </div>
                    )}
                  </Show>
                  <Show when={extraResultText()}>
                    {(raw) => (
                      <div class="max-h-96 overflow-auto border-t border-[var(--border-subtle)] pt-2 text-[12px] leading-relaxed text-[var(--text-secondary)]">
                        <MarkdownBlock content={raw()} />
                      </div>
                    )}
                  </Show>
                  <Show when={result()?.child_session_id}>
                    {(id) => (
                      <div class="break-all font-mono text-[10.5px] text-[var(--text-muted)]">
                        {id()}
                      </div>
                    )}
                  </Show>
                  <For each={sections()}>
                    {(section) => (
                      <div>
                        <div class="mb-1 text-meta font-medium text-[var(--text-muted)]">
                          {t(section.label)}
                        </div>
                        <div class="space-y-1">
                          <For each={section.items}>
                            {(item) => (
                              <div class="whitespace-pre-wrap break-words text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                                {item}
                              </div>
                            )}
                          </For>
                        </div>
                      </div>
                    )}
                  </For>
                </>
              }
            >
              {(message) => (
                <div class="max-h-80 overflow-auto text-[12px] leading-relaxed text-[var(--text-primary)]">
                  <MarkdownBlock content={message().body} />
                </div>
              )}
            </Show>

            <div class="flex items-center justify-between gap-2">
              <Show when={props.onInspectSubagent ? inspectId() : undefined}>
                {(id) => (
                  <button
                    type="button"
                    onClick={() => props.onInspectSubagent?.(id())}
                    class="press-scale rounded-md px-1.5 py-1 text-meta text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                  >
                    {t("activity.openSession")}
                  </button>
                )}
              </Show>
              <div class="ml-auto">
                <CopyFullButton text={copyText()} />
              </div>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
