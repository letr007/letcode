import { For, type JSX, Match, Show, Switch, createEffect, createMemo, createSignal, on } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { processMode } from "../preferences";
import { DiffPreview } from "./DiffPreview";
import { FieldsList, TodosList, ToolOutput } from "./ToolOutput";
import { ToolTime } from "./TimingLabel";
import type { HistoryToolView } from "../types";
import {
  type ParsedToolArgs,
  formatGitCommand,
  hostedWebAction,
  looksLikeDiff,
  parseToolArgs,
} from "./toolFormat";
import "./ToolCard.css";

const FILE_EDIT_PREVIEW_LIMIT = 20 * 1024;
const toolOpenCache = new Map<string, boolean>();

function rememberToolOpen(key: string | undefined, open: boolean) {
  if (!key) return;
  toolOpenCache.set(key, open);
  if (toolOpenCache.size > 500) {
    const first = toolOpenCache.keys().next().value;
    if (first !== undefined) toolOpenCache.delete(first);
  }
}

export interface ToolCardItem extends HistoryToolView {
  live?: boolean;
}

const enteredTools = new WeakSet<ToolCardItem>();

function toolEntrance(tool: ToolCardItem): boolean {
  if (!tool.live || enteredTools.has(tool)) return false;
  enteredTools.add(tool);
  return true;
}

const TOOL_NAME_KEYS: Record<string, I18nKey> = {
  "fs__list": "tool.name.fs_list",
  "fs__read": "tool.name.fs_read",
  "fs__write": "tool.name.fs_write",
  "fs__append": "tool.name.fs_append",
  "fs__mkdir": "tool.name.fs_mkdir",
  "search__rg": "tool.name.search_rg",
  "shell__exec": "tool.name.shell_exec",
  "shell__output": "tool.name.shell_output",
  "shell__wait": "tool.name.shell_wait",
  "shell__cancel": "tool.name.shell_cancel",
  git: "tool.name.git",
  "edit__apply_patch": "tool.name.edit_apply_patch",
  "code__ast_search": "tool.name.code_ast_search",
  "code__ast_replace_preview": "tool.name.code_ast_replace_preview",
  "web__fetch": "tool.name.web_fetch",
  web_search: "tool.name.web_search",
  skill: "tool.name.skill",
  "skill__resource_list": "tool.name.skill_resource_list",
  "skill__resource_read": "tool.name.skill_resource_read",
  "util__echo": "tool.name.util_echo",
  question: "tool.name.question",
  "workflow__todos": "tool.name.workflow_todos",
  "memory__edit": "tool.name.memory_edit",
  "memory__read": "tool.name.memory_read",
  "context__search": "tool.name.context_search",
  "context__expand": "tool.name.context_expand",
  "config__validate": "tool.name.config_validate",
  "peer__discover": "tool.name.peer_discover",
  "agent__jobs": "tool.name.agent_jobs",
  "agent__status": "tool.name.agent_status",
  "agent__wait": "tool.name.agent_wait",
  "agent__cancel": "tool.name.agent_cancel",
};

export function toolDisplayName(name: string, args?: Record<string, unknown> | null): string {
  if (name === "web_search") {
    if (args?.type === "open_page") return t("tool.name.web_open_page");
    if (args?.type === "find_in_page") return t("tool.name.web_find_in_page");
  }
  const key = TOOL_NAME_KEYS[name];
  if (key) return t(key);
  if (name.startsWith("agent__")) return t("tool.name.agent");
  if (name.startsWith("peer__")) return t("tool.name.peer");
  if (name.startsWith("todo__")) return t("tool.name.todo");
  return name;
}

type ToolCategory = "shell" | "edit" | "read" | "search" | "generic";

export function parseArgsObject(raw?: string | null): Record<string, unknown> | null {
  if (!raw) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    return parsed && typeof parsed === "object" && !Array.isArray(parsed)
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

export function classifyTool(name: string): ToolCategory {
  const lower = name.toLowerCase();
  if (lower.includes("shell") || lower.includes("bash") || lower.includes("exec")) {
    return "shell";
  }
  if (
    lower.includes("patch") ||
    lower.includes("edit") ||
    lower.includes("write") ||
    lower.includes("append")
  ) {
    return "edit";
  }
  if (lower.includes("grep") || lower.includes("glob") || lower.includes("search")) {
    return "search";
  }
  if (lower.includes("read") || lower.includes("list")) {
    return "read";
  }
  return "generic";
}

export function extractTitle(args: Record<string, unknown> | null): string | null {
  const raw = args?.title;
  if (typeof raw === "string" && raw.trim()) {
    return raw.trim();
  }
  return null;
}

function toolPath(args: Record<string, unknown> | null) {
  const path = args?.path ?? args?.file_path ?? args?.file ?? args?.directory;
  return typeof path === "string" ? path.trim() : "";
}

export function extractHeadline(
  tool: ToolCardItem,
  category: ToolCategory,
  args: Record<string, unknown> | null,
): string | null {
  if (tool.name === "web_search") return hostedWebAction(args)?.detail || null;
  if (isSendTool(tool.name)) {
    const message = sendMessage(args);
    const line = message.split("\n").find((entry) => entry.trim().length > 0)?.trim();
    if (line) return line;
  }
  if (category === "shell") {
    const cmd = args?.command ?? args?.cmd;
    if (typeof cmd === "string" && cmd.trim()) {
      return `$ ${cmd.trim()}`;
    }
    const taskId = args?.task_id;
    if (typeof taskId === "string" && taskId.trim()) {
      return taskId.trim();
    }
  }
  if (tool.name === "git" && args) {
    const gitCmd = formatGitCommand(args);
    if (gitCmd) return gitCmd;
  }
  if (tool.name === "skill" || tool.name === "skill__resource_list" || tool.name === "skill__resource_read") {
    const name = typeof args?.name === "string" ? args.name.trim() : "";
    const path = typeof args?.path === "string" ? args.path.trim() : "";
    if (name && path) return `${name}/${path}`;
    if (name) return name;
  }
  if (tool.name === "workflow__todos" && Array.isArray(args?.items)) {
    return t("tool.todos.summary", { count: args.items.length });
  }
  if (tool.name === "question" && Array.isArray(args?.questions) && args.questions.length > 0) {
    const first = args.questions[0] as Record<string, unknown> | null;
    const label =
      (typeof first?.header === "string" && first.header.trim()) ||
      (typeof first?.question === "string" && first.question.trim()) ||
      "";
    if (label) {
      return args.questions.length > 1 ? `${label} (+${args.questions.length - 1})` : label;
    }
  }
  const path = toolPath(args);
  if (path) return path;
  const queryVal = args?.pattern ?? args?.query ?? args?.text ?? args?.id ?? args?.run_id;
  if (typeof queryVal === "string" && queryVal.trim()) {
    return queryVal.trim();
  }
  const urlVal = args?.url;
  if (typeof urlVal === "string" && urlVal.trim()) {
    return urlVal.trim();
  }
  if (Array.isArray(args?.urls) && typeof args.urls[0] === "string" && args.urls[0].trim()) {
    return args.urls.length > 1
      ? `${args.urls[0].trim()} (+${args.urls.length - 1})`
      : args.urls[0].trim();
  }
  if (tool.summary && tool.summary !== tool.name) {
    return tool.summary;
  }
  return null;
}

const SEND_TOOL_NAMES = new Set(["agent__send", "peer__send"]);

function isSendTool(name: string): boolean {
  return SEND_TOOL_NAMES.has(name);
}

function sendMessage(args: Record<string, unknown> | null): string {
  const message = args?.message;
  return typeof message === "string" ? message : "";
}

function sendTarget(args: Record<string, unknown> | null): string {
  if (!args) return "";
  if (typeof args.session_id === "string") return args.session_id;
  const to = args.to;
  if (to && typeof to === "object") {
    const address = to as Record<string, unknown>;
    if (typeof address.session_id === "string") return address.session_id;
    if (typeof address.instance_id === "string") return address.instance_id;
  }
  return "";
}

interface SendOutcome {
  ok: boolean;
  error: string | null;
}

function parseSendOutcome(raw: string): SendOutcome | null {
  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object") return null;
    const record = value as Record<string, unknown>;
    const error = record.error;
    const message =
      error && typeof error === "object"
        ? (error as Record<string, unknown>).message
        : null;
    return {
      ok: record.ok === true,
      error: typeof message === "string" ? message : null,
    };
  } catch {
    return null;
  }
}

function formatArgs(raw?: string | null): string {
  if (!raw) {
    return "";
  }
  try {
    return JSON.stringify(JSON.parse(raw), null, 2);
  } catch {
    return raw;
  }
}

function ToolArgsBlock(props: { parsed: ParsedToolArgs | null; raw: string }) {
  const [mode, setMode] = createSignal<"formatted" | "raw">("formatted");

  createEffect(() => {
    props.raw;
    setMode("formatted");
  });

  return (
    <div>
      <div class="mb-1 flex flex-wrap items-center justify-between gap-x-2 font-medium text-[var(--text-muted)]">
        <span>{t("tool.arguments")}</span>
        <Show when={props.parsed}>
          <div class="flex gap-1">
            <button
              type="button"
              aria-pressed={mode() === "formatted"}
              onClick={() => setMode("formatted")}
              class={`rounded px-1.5 py-0.5 transition ${
                mode() === "formatted"
                  ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                  : "text-[var(--text-muted)] hover:text-[var(--text-secondary)]"
              }`}
            >
              {t("tool.output.formatted")}
            </button>
            <button
              type="button"
              aria-pressed={mode() === "raw"}
              onClick={() => setMode("raw")}
              class={`rounded px-1.5 py-0.5 transition ${
                mode() === "raw"
                  ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                  : "text-[var(--text-muted)] hover:text-[var(--text-secondary)]"
              }`}
            >
              {t("tool.output.raw")}
            </button>
          </div>
        </Show>
      </div>

      <Show
        when={mode() === "formatted" && props.parsed}
        fallback={
          <pre class="max-h-56 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono leading-relaxed text-[var(--text-secondary)]">
            {props.raw}
          </pre>
        }
      >
        {(args) => (
          <Switch>
            <Match when={args().kind === "command"}>
              {(() => {
                const cmd = () => args() as Extract<ParsedToolArgs, { kind: "command" }>;
                return (
                  <div class="space-y-1.5">
                    <pre class="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono leading-relaxed text-[var(--text-primary)]">
                      $ {cmd().command}
                    </pre>
                    <Show when={cmd().background || cmd().timeoutSecs !== null}>
                      <div class="flex flex-wrap items-center gap-1.5 font-mono text-[var(--text-muted)]">
                        <Show when={cmd().background}>
                          <span class="rounded border border-[var(--accent-border)] bg-[var(--accent-soft)] px-1.5 py-0.5 text-[var(--accent)]">
                            {t("tool.command.background")}
                          </span>
                        </Show>
                        <Show when={cmd().timeoutSecs !== null}>
                          <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5">
                            timeout {cmd().timeoutSecs}s
                          </span>
                        </Show>
                      </div>
                    </Show>
                  </div>
                );
              })()}
            </Match>
            <Match when={args().kind === "git"}>
              {(() => {
                const git = () => args() as Extract<ParsedToolArgs, { kind: "git" }>;
                return (
                  <div class="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 font-mono text-[var(--text-primary)]">
                    <span>$ {git().command}</span>
                    <Show when={git().maxCount !== null}>
                      <span class="text-[var(--text-muted)]">
                        --max-count={git().maxCount}
                      </span>
                    </Show>
                  </div>
                );
              })()}
            </Match>
            <Match when={args().kind === "todos"}>
              <TodosList items={(args() as Extract<ParsedToolArgs, { kind: "todos" }>).items} />
            </Match>
            <Match when={args().kind === "questions"}>
              <div class="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
                <For each={(args() as Extract<ParsedToolArgs, { kind: "questions" }>).questions}>
                  {(q) => (
                    <div class="space-y-1 px-2.5 py-2">
                      <div class="flex flex-wrap items-baseline gap-2">
                        <Show when={q.header}>
                          <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[var(--text-secondary)]">
                            {q.header}
                          </span>
                        </Show>
                        <span class="text-[var(--text-primary)]">{q.question}</span>
                      </div>
                      <Show when={q.options.length > 0}>
                        <div class="flex flex-wrap gap-1">
                          <For each={q.options}>
                            {(opt) => (
                              <span class="rounded border border-[var(--border-subtle)] px-1.5 py-0.5 text-[var(--text-muted)]">
                                {opt}
                              </span>
                            )}
                          </For>
                        </div>
                      </Show>
                    </div>
                  )}
                </For>
              </div>
            </Match>
            <Match when={args().kind === "fields"}>
              <FieldsList fields={(args() as Extract<ParsedToolArgs, { kind: "fields" }>).fields} />
            </Match>
          </Switch>
        )}
      </Show>
    </div>
  );
}

function splitDiffLines(text: string): string[] {
  if (!text) return [];
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

function diffLineHunk(findLines: string[], replaceLines: string[]): string[] {
  if (findLines.length === 0) return replaceLines.map((line) => `+${line}`);
  if (replaceLines.length === 0) return findLines.map((line) => `-${line}`);

  let prefix = 0;
  const minLen = Math.min(findLines.length, replaceLines.length);
  while (prefix < minLen && findLines[prefix] === replaceLines[prefix]) {
    prefix += 1;
  }

  let suffix = 0;
  while (
    suffix < minLen - prefix &&
    findLines[findLines.length - 1 - suffix] === replaceLines[replaceLines.length - 1 - suffix]
  ) {
    suffix += 1;
  }

  const out: string[] = [];
  for (let i = 0; i < prefix; i += 1) {
    out.push(` ${findLines[i]}`);
  }

  const a = findLines.slice(prefix, findLines.length - suffix);
  const b = replaceLines.slice(prefix, replaceLines.length - suffix);

  if (a.length === 0) {
    for (const line of b) out.push(`+${line}`);
  } else if (b.length === 0) {
    for (const line of a) out.push(`-${line}`);
  } else if (a.length * b.length <= 10_000) {
    const m = a.length;
    const n = b.length;
    const dp = new Uint16Array((m + 1) * (n + 1));
    const stride = n + 1;
    for (let i = m - 1; i >= 0; i -= 1) {
      for (let j = n - 1; j >= 0; j -= 1) {
        dp[i * stride + j] =
          a[i] === b[j]
            ? dp[(i + 1) * stride + (j + 1)] + 1
            : Math.max(dp[(i + 1) * stride + j], dp[i * stride + (j + 1)]);
      }
    }
    let i = 0;
    let j = 0;
    while (i < m && j < n) {
      if (a[i] === b[j]) {
        out.push(` ${a[i]}`);
        i += 1;
        j += 1;
      } else if (dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)]) {
        out.push(`-${a[i]}`);
        i += 1;
      } else {
        out.push(`+${b[j]}`);
        j += 1;
      }
    }
    while (i < m) {
      out.push(`-${a[i]}`);
      i += 1;
    }
    while (j < n) {
      out.push(`+${b[j]}`);
      j += 1;
    }
  } else {
    for (const line of a) out.push(`-${line}`);
    for (const line of b) out.push(`+${line}`);
  }

  for (let i = findLines.length - suffix; i < findLines.length; i += 1) {
    out.push(` ${findLines[i]}`);
  }
  return out;
}

export function buildFileDiff(
  tool: Pick<ToolCardItem, "name">,
  args: Record<string, unknown> | null,
): string | null {
  if (!args) return null;
  const rawPatch = args.patch ?? args.input;
  if (typeof rawPatch === "string" && looksLikeDiff(rawPatch)) {
    return rawPatch;
  }
  if (tool.name === "memory__edit" && args.scope !== "user") return null;
  const path =
    tool.name === "memory__edit"
      ? t("tool.memory.userScope")
      : typeof args.path === "string"
        ? args.path
        : typeof args.file_path === "string"
          ? args.file_path
          : "";
  if (Array.isArray(args.edits)) {
    const chunks: string[] = [];
    for (const raw of args.edits) {
      if (!raw || typeof raw !== "object") continue;
      const edit = raw as { path?: string; find?: string; replace?: string };
      const editPath = edit.path ?? path;
      const findLines = splitDiffLines(edit.find ?? "");
      const replaceLines = splitDiffLines(edit.replace ?? "");
      chunks.push(`--- a/${editPath}`, `+++ b/${editPath}`);
      chunks.push("@@");
      chunks.push(...diffLineHunk(findLines, replaceLines));
    }
    return chunks.length > 0 ? chunks.join("\n") : null;
  }
  const oldStr = typeof args.old_str === "string" ? args.old_str : null;
  const newStr = typeof args.new_str === "string" ? args.new_str : null;
  if (oldStr !== null || newStr !== null) {
    const findLines = splitDiffLines(oldStr ?? "");
    const replaceLines = splitDiffLines(newStr ?? "");
    const chunks: string[] = [];
    if (path) chunks.push(`--- a/${path}`, `+++ b/${path}`);
    chunks.push("@@");
    chunks.push(...diffLineHunk(findLines, replaceLines));
    return chunks.join("\n");
  }
  const content = typeof args.content === "string" ? args.content : null;
  if (path && content !== null && (tool.name === "fs__write" || tool.name === "fs__append")) {
    const lines = splitDiffLines(content);
    const label = tool.name === "fs__append" ? "append" : "write";
    return [
      `@@ ${label} ${path} (${lines.length}) @@`,
      ...lines.map((line) => `+${line}`),
    ].join("\n");
  }
  return null;
}

function ToolStepHeading(props: {
  status: string;
  label: string;
  toolName?: string;
  detail: string | null;
  isPath: boolean;
  children?: JSX.Element;
}) {
  const pathSplit = createMemo(() => {
    const text = props.detail ?? "";
    const path = text.replace(/[\\/]+$/, "");
    return Math.max(path.lastIndexOf("/"), path.lastIndexOf("\\")) + 1;
  });
  return (
    <>
      <span class="grid w-5 shrink-0 place-items-center" aria-hidden="true">
        <StatusIcon status={props.status} />
      </span>
      <span class="tool-step-heading flex min-w-0 flex-1 items-baseline gap-2">
        <span
          class="tool-step-label truncate font-medium text-[var(--text-primary)]"
          data-status={props.status}
          title={props.toolName && props.label !== props.toolName ? `${props.label} · ${props.toolName}` : props.label}
        >
          {props.label}
        </span>
        <Show when={props.detail}>
          {(line) => (
            <span
              class="min-w-0 flex-1 truncate text-left font-mono text-meta text-[var(--text-muted)]"
              dir={props.isPath ? "rtl" : undefined}
              title={line()}
            >
              <Show when={props.isPath} fallback={<bdi>{line()}</bdi>}>
                <bdi dir="ltr"><span class="tool-path-dir">{line().slice(0, pathSplit())}</span>{line().slice(pathSplit())}</bdi>
              </Show>
            </span>
          )}
        </Show>
      </span>
      {props.children}
      <svg
        aria-hidden="true"
        viewBox="0 0 16 16"
        fill="currentColor"
        class="tool-step-arrow h-3.5 w-3.5 shrink-0 text-[var(--text-muted)] transition-transform duration-200"
      >
        <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
      </svg>
    </>
  );
}

export function StatusIcon(props: { status: string }) {
  return (
    <Switch
      fallback={
        <span class="h-2.5 w-2.5 shrink-0 rounded-[2px] border border-[var(--border-strong)]" />
      }
    >
      <Match when={props.status === "running"}>
        <span class="h-3.5 w-3.5 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
      </Match>
      <Match when={props.status === "success"}>
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-4 w-4 shrink-0 text-[var(--ok)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      </Match>
      <Match when={props.status === "failure"}>
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-4 w-4 shrink-0 text-[var(--danger)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m4.5 4.5 7 7m0-7-7 7" />
        </svg>
      </Match>
      <Match when={props.status === "cancelled"}>
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4 shrink-0 text-[var(--warn)]">
          <circle cx="8" cy="8" r="5.5" />
          <path stroke-linecap="round" d="m5.5 10.5 5-5" />
        </svg>
      </Match>
    </Switch>
  );
}

function statusMeta(status: string): { label: string; color: string } {
  switch (status) {
    case "pending":
      return { label: t("tool.status.pending"), color: "text-[var(--text-muted)]" };
    case "running":
      return { label: t("tool.status.running"), color: "text-[var(--accent)]" };
    case "success":
      return { label: t("tool.status.success"), color: "text-[var(--text-muted)]" };
    case "failure":
      return { label: t("tool.status.failure"), color: "text-[var(--danger)]" };
    case "cancelled":
      return { label: t("tool.status.cancelled"), color: "text-[var(--warn)]" };
    default:
      return { label: status, color: "text-[var(--text-muted)]" };
  }
}

function prepareToggle(header: HTMLButtonElement, open: boolean) {
  const panel = header.nextElementSibling;
  if (open && panel?.contains(document.activeElement)) header.focus({ preventScroll: true });
  panel?.dispatchEvent(new CustomEvent("toolcard:layout", { bubbles: true }));
}

function isFileChange(tool: ToolCardItem): boolean {
  return tool.name === "edit__apply_patch" || tool.name === "fs__write" || tool.name === "fs__append";
}

export function ToolCard(props: {
  tool: ToolCardItem;
  onInspectSubagent?: (id: string) => void;
}) {
  const defaultExpanded = () =>
    processMode() === "full" || props.tool.status === "failure" ||
    (processMode() === "result" && isFileChange(props.tool));
  const initialExpanded = () => toolOpenCache.get(props.tool.call_id) ?? defaultExpanded();
  const [expanded, setExpanded] = createSignal(initialExpanded());
  const entering = toolEntrance(props.tool);

  createEffect(
    on(
      () => props.tool.status,
      (status) => {
        if (status === "failure" && !toolOpenCache.has(props.tool.call_id)) {
          setExpanded(true);
        }
      },
      { defer: true },
    ),
  );

  createEffect(
    on(
      processMode,
      () => {
        toolOpenCache.delete(props.tool.call_id);
        setExpanded(defaultExpanded());
      },
      { defer: true },
    ),
  );

  const category = createMemo(() => classifyTool(props.tool.name));
  const argsObj = createMemo(() => parseArgsObject(props.tool.arguments));
  const title = createMemo(() => props.tool.name === "web_search" ? null : extractTitle(argsObj()));
  const displayName = () => toolDisplayName(props.tool.name, argsObj());
  const headline = createMemo(() =>
    extractHeadline(props.tool, category(), argsObj()),
  );
  const patchText = createMemo(() => buildFileDiff(props.tool, argsObj()));
  const sendTool = createMemo(() => isSendTool(props.tool.name));
  const sendBody = createMemo(() => sendMessage(argsObj()));
  const sendTo = createMemo(() => sendTarget(argsObj()));
  const sendOutcome = createMemo(() => {
    if (!sendTool()) return null;
    const status = props.tool.status;
    if (status !== "success" && status !== "failure" && status !== "cancelled") return null;
    const parsed = parseSendOutcome(props.tool.output ?? "");
    if (status !== "success" || !parsed?.ok) return parsed?.error ?? props.tool.output ?? "";
    return props.tool.name === "peer__send" ? t("tool.sendWritten") : t("tool.sendQueued");
  });

  const formattedArgs = createMemo(() => formatArgs(props.tool.arguments));
  const parsedArgs = createMemo(() => parseToolArgs(props.tool.name, argsObj()));
  const rawOutput = createMemo(() => props.tool.output ?? "");
  const inlineArgs = () =>
    props.tool.status === "success" && rawOutput() &&
    (category() === "read" || category() === "search") && !patchText()
      ? formattedArgs()
      : "";
  const skipDuplicateArgs = createMemo(
    () =>
      rawOutput().length > 0 &&
      (props.tool.name === "workflow__todos" || props.tool.name === "question"),
  );
  const outputIsDiff = createMemo(() =>
    looksLikeDiff(rawOutput().slice(0, FILE_EDIT_PREVIEW_LIMIT)),
  );
  const isFileEdit = createMemo(
    () =>
      category() === "edit" &&
      (props.tool.name !== "memory__edit" || argsObj()?.scope === "user"),
  );
  const fileDiff = createMemo(() => {
    const patch = patchText();
    if (patch) return patch;
    if (props.tool.status === "failure") return null;
    return outputIsDiff() ? rawOutput() : null;
  });
  const fileEditError = createMemo(
    () =>
      props.tool.status === "failure" &&
      rawOutput().length > 0,
  );
  const meta = createMemo(() => statusMeta(props.tool.status));

  function toggle(event: MouseEvent) {
    prepareToggle(event.currentTarget as HTMLButtonElement, expanded());
    rememberToolOpen(props.tool.call_id, !expanded());
    setExpanded(!expanded());
  }

  return (
    <div class={`tool-step ${entering ? "tool-enter" : ""}`}>
      <button
        type="button"
        onClick={toggle}
        aria-expanded={expanded()}
        class="tool-step-trigger text-ui"
      >
        <ToolStepHeading
          status={props.tool.status}
          label={title() ?? displayName()}
          toolName={props.tool.name}
          detail={headline() || (title() ? displayName() : null)}
          isPath={headline() === toolPath(argsObj())}
        >
          <span class={props.tool.status === "success" ? "sr-only" : `shrink-0 text-meta font-medium ${meta().color}`}>
            {meta().label}
          </span>
          <ToolTime tools={[props.tool]} />
        </ToolStepHeading>
      </button>

      <div class="accordion-grid tool-disclosure" data-open={expanded()} inert={!expanded()}>
        <div class="accordion-inner min-w-0">
          <div class="tool-step-body space-y-2.5 text-meta">
              <Show when={headline() === toolPath(argsObj()) && /[\\/]/.test(headline() ?? "") && !isFileEdit()}>
                <div class="break-all font-mono text-[var(--text-muted)] sm:hidden">{headline()}</div>
              </Show>
              <Show
                when={isFileEdit()}
                fallback={
                  <>
                    <Show when={sendTool()}>
                      <Show when={sendTo()}>
                        <div>
                          <div class="mb-1.5 font-medium text-[var(--text-muted)]">
                            {t("tool.sendTo")}
                          </div>
                          <div class="break-all font-mono text-[var(--text-secondary)]">
                            {sendTo()}
                          </div>
                        </div>
                      </Show>
                      <div>
                        <div class="mb-1.5 font-medium text-[var(--text-muted)]">
                          {t("tool.sendMessage")}
                        </div>
                        <pre class="max-h-56 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono leading-relaxed text-[var(--text-secondary)]">
                          {sendBody()}
                        </pre>
                      </div>
                      <Show when={sendOutcome()}>
                        <div>
                          <div class="mb-1.5 font-medium text-[var(--text-muted)]">
                            {t("tool.sendResult")}
                          </div>
                          <div
                            class={`whitespace-pre-wrap break-words font-mono ${
                              props.tool.status === "failure"
                                ? "text-[var(--danger)]"
                                : "text-[var(--text-secondary)]"
                            }`}
                          >
                            {sendOutcome()}
                          </div>
                        </div>
                      </Show>
                    </Show>

                    <Show when={patchText()}>
                      {(patch) => (
                        <div>
                          <div class="mb-1.5 font-medium text-[var(--text-muted)]">
                            {t("tool.arguments")}
                          </div>
                          <DiffPreview text={patch()} />
                        </div>
                      )}
                    </Show>

                    <Show when={!sendTool() && !patchText() && !inlineArgs() && !skipDuplicateArgs() && formattedArgs()}>
                      <ToolArgsBlock parsed={parsedArgs()} raw={formattedArgs()} />
                    </Show>

                    <Show when={sendTool() && rawOutput()}>
                      <details>
                        <summary class="cursor-pointer text-[var(--text-muted)]">{t("tool.output.raw")}</summary>
                        <div class="mt-2"><ToolOutput toolName={props.tool.name} output={rawOutput()} /></div>
                      </details>
                    </Show>
                    <Show when={!sendTool() && rawOutput()}>
                      <ToolOutput
                        toolName={props.tool.name}
                        output={rawOutput()}
                        argsObj={argsObj()}
                        argumentsText={inlineArgs()}
                        headline={headline()}
                        diff={(text) => <DiffPreview text={text} />}
                        onInspectSubagent={props.onInspectSubagent}
                      />
                    </Show>

                    <Show when={!sendTool() && !formattedArgs() && !rawOutput()}>
                      <div class="text-[var(--text-muted)]">{t("tool.empty")}</div>
                    </Show>
                  </>
                }
              >
                <Show when={fileDiff()}>
                  {(diff) => <DiffPreview text={diff()} />}
                </Show>
                <Show when={fileEditError()}>
                  <ToolOutput toolName={props.tool.name} output={rawOutput()} />
                </Show>
                <Show when={!fileDiff() && !fileEditError()}>
                  <div class="text-[var(--text-muted)]">{t("tool.empty")}</div>
                </Show>
              </Show>
          </div>
        </div>
      </div>
    </div>
  );
}

export function ToolGroup(props: {
  tools: ToolCardItem[];
  onInspectSubagent?: (id: string) => void;
}) {
  const groupKey = () =>
    props.tools[0]?.call_id ? `group:${props.tools[0].call_id}` : undefined;
  const initialOpen = () => {
    const key = groupKey();
    return key ? (toolOpenCache.get(key) ?? false) : false;
  };
  const [open, setOpen] = createSignal(initialOpen());
  let enteringGroup = false;
  for (const tool of props.tools) {
    if (toolEntrance(tool)) enteringGroup = true;
  }
  const entering = enteringGroup;
  const latest = () => props.tools[props.tools.length - 1];
  const active = () =>
    props.tools.some((tool) => tool.status === "running" || tool.status === "pending");
  const failed = () => props.tools.filter((tool) => tool.status === "failure").length;
  const cancelled = () => props.tools.filter((tool) => tool.status === "cancelled").length;
  const status = () =>
    active() ? "running" : failed() > 0 ? "failure" : cancelled() > 0 ? "cancelled" : "success";
  const latestDetail = createMemo(() => {
    const tool = latest();
    if (!tool) return null;
    const args = parseArgsObject(tool.arguments);
    const name = toolDisplayName(tool.name, args);
    const line = extractHeadline(tool, classifyTool(tool.name), args);
    const isPath = line === toolPath(args);
    return { text: isPath ? line : line ? `${name} ${line}` : name, isPath };
  });

  function toggle(event: MouseEvent) {
    prepareToggle(event.currentTarget as HTMLButtonElement, open());
    rememberToolOpen(groupKey(), !open());
    setOpen(!open());
  }

  return (
    <div class={`tool-step ${entering ? "tool-enter" : ""}`}>
      <button
        type="button"
        onClick={toggle}
        aria-expanded={open()}
        class="tool-step-trigger text-ui"
      >
        <ToolStepHeading
          status={status()}
          label={t("tool.group", { count: props.tools.length })}
          detail={latestDetail()?.text ?? null}
          isPath={latestDetail()?.isPath ?? false}
        >
          <span class="sr-only">{statusMeta(status()).label}</span>
          <Show when={failed() || cancelled()}>
            <span class="flex max-w-[45%] shrink-0 flex-wrap justify-end gap-x-2 text-meta font-medium">
              <Show when={failed() > 0}>
                <span class="text-[var(--danger)]">{t("tool.groupFailed", { count: failed() })}</span>
              </Show>
              <Show when={cancelled() > 0}>
                <span class="text-[var(--warn)]">{t("tool.groupCancelled", { count: cancelled() })}</span>
              </Show>
            </span>
          </Show>
          <ToolTime tools={props.tools} />
        </ToolStepHeading>
      </button>

      <div class="accordion-grid tool-disclosure" data-open={open()} inert={!open()}>
        <div class="accordion-inner min-w-0">
          <div class="tool-trace tool-step-nested">
            <For each={props.tools}>
              {(tool) => <ToolCard tool={tool} onInspectSubagent={props.onInspectSubagent} />}
            </For>
          </div>
        </div>
      </div>
    </div>
  );
}

export function ToolList(props: {
  tools: ToolCardItem[];
  onInspectSubagent?: (id: string) => void;
}) {
  return (
    <Show
      when={props.tools.length > 1 && (processMode() === "compact" ||
        (processMode() === "result" && !props.tools.some(isFileChange)))}
      fallback={
        <div class="tool-trace">
          <For each={props.tools}>
            {(tool) => <ToolCard tool={tool} onInspectSubagent={props.onInspectSubagent} />}
          </For>
        </div>
      }
    >
      <ToolGroup tools={props.tools} onInspectSubagent={props.onInspectSubagent} />
    </Show>
  );
}
