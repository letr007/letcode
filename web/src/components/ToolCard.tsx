import { For, Match, Show, Switch, createEffect, createMemo, createSignal, on } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { type DiffDisplayMode, diffMode, processMode } from "../preferences";
import { FieldsList, TodosList, ToolOutput } from "./ToolOutput";
import {
  type ParsedToolArgs,
  formatGitCommand,
  hostedWebAction,
  looksLikeDiff,
  parseToolArgs,
} from "./toolFormat";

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

export interface ToolCardItem {
  call_id: string;
  name: string;
  summary: string;
  arguments?: string | null;
  status: string;
  output?: string | null;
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
  const pathVal = args?.path ?? args?.file_path ?? args?.file ?? args?.directory;
  if (typeof pathVal === "string" && pathVal.trim()) {
    return pathVal.trim();
  }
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
      <div class="mb-1.5 flex items-center justify-between gap-2 text-[11px] font-medium text-[var(--text-muted)]">
        <span>{t("tool.arguments")}</span>
        <Show when={props.parsed}>
          <div class="flex overflow-hidden rounded border border-[var(--border-subtle)]">
            <button
              type="button"
              aria-pressed={mode() === "formatted"}
              onClick={() => setMode("formatted")}
              class={`px-1.5 py-0.5 text-[10.5px] transition ${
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
              class={`px-1.5 py-0.5 text-[10.5px] transition ${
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
          <pre class="max-h-56 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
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
                    <pre class="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-primary)]">
                      $ {cmd().command}
                    </pre>
                    <Show when={cmd().background || cmd().timeoutSecs !== null}>
                      <div class="flex flex-wrap items-center gap-1.5 font-mono text-[10.5px] text-[var(--text-muted)]">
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
                  <div class="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 font-mono text-[11.5px] text-[var(--text-primary)]">
                    <span>$ {git().command}</span>
                    <Show when={git().maxCount !== null}>
                      <span class="text-[10.5px] text-[var(--text-muted)]">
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
                    <div class="space-y-1 px-2.5 py-2 text-[11.5px]">
                      <div class="flex flex-wrap items-baseline gap-2">
                        <Show when={q.header}>
                          <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-secondary)]">
                            {q.header}
                          </span>
                        </Show>
                        <span class="text-[var(--text-primary)]">{q.question}</span>
                      </div>
                      <Show when={q.options.length > 0}>
                        <div class="flex flex-wrap gap-1">
                          <For each={q.options}>
                            {(opt) => (
                              <span class="rounded border border-[var(--border-subtle)] px-1.5 py-0.5 text-[10.5px] text-[var(--text-muted)]">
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

interface DiffRow {
  kind: "add" | "del" | "hunk" | "meta" | "context";
  text: string;
  oldLine: number | null;
  newLine: number | null;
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
      chunks.push(
        `@@ -${findLines.length > 0 ? 1 : 0},${findLines.length} +${replaceLines.length > 0 ? 1 : 0},${replaceLines.length} @@`,
      );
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
    chunks.push(
      `@@ -${findLines.length > 0 ? 1 : 0},${findLines.length} +${replaceLines.length > 0 ? 1 : 0},${replaceLines.length} @@`,
    );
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

export function diffStats(text: string): { added: number; removed: number; lines: number } {
  let added = 0;
  let removed = 0;
  const rows = parseDiffRows(text);
  for (const row of rows) {
    if (row.kind === "add") added += 1;
    else if (row.kind === "del") removed += 1;
  }
  return { added, removed, lines: rows.length };
}

function parseDiffRows(text: string): DiffRow[] {
  const rows: DiffRow[] = [];
  let oldLine = 0;
  let newLine = 0;
  for (const line of text.split("\n")) {
    if (line.startsWith("@@")) {
      const match = line.match(/^@@ -(\d+)(?:,\d+)? \+(\d+)(?:,\d+)? @@/);
      if (match) {
        oldLine = Number(match[1]);
        newLine = Number(match[2]);
      } else {
        oldLine = 0;
        newLine = 1;
      }
      rows.push({ kind: "hunk", text: line, oldLine: null, newLine: null });
      continue;
    }
    if (
      line.startsWith("+++") ||
      line.startsWith("---") ||
      line.startsWith("*** ") ||
      line.startsWith("diff --git")
    ) {
      rows.push({ kind: "meta", text: line, oldLine: null, newLine: null });
      continue;
    }
    if (line.startsWith("+")) {
      rows.push({ kind: "add", text: line.slice(1), oldLine: null, newLine: newLine || null });
      newLine += 1;
      continue;
    }
    if (line.startsWith("-")) {
      rows.push({ kind: "del", text: line.slice(1), oldLine: oldLine || null, newLine: null });
      oldLine += 1;
      continue;
    }
    rows.push({
      kind: "context",
      text: line.startsWith(" ") ? line.slice(1) : line,
      oldLine: oldLine || null,
      newLine: newLine || null,
    });
    oldLine += 1;
    newLine += 1;
  }
  return rows;
}

function diffRowClass(kind: DiffRow["kind"]): string {
  switch (kind) {
    case "hunk":
      return "diff-line-hunk";
    case "add":
      return "diff-line-add";
    case "del":
      return "diff-line-del";
    case "meta":
      return "text-[var(--text-muted)]";
    default:
      return "text-[var(--text-secondary)]";
  }
}

const DIFF_LIMITS: Record<DiffDisplayMode, number> = {
  compact: 40,
  standard: 120,
  full: Infinity,
};

export function DiffPreview(props: { text: string; maxHeightClass?: string }) {
  const [showAll, setShowAll] = createSignal(false);
  const rows = createMemo(() => parseDiffRows(props.text));
  const visibleRows = createMemo(() => {
    const all = rows();
    return showAll() ? all : all.slice(0, DIFF_LIMITS[diffMode()]);
  });
  const clipped = createMemo(() => visibleRows().length < rows().length);

  createEffect(() => {
    props.text;
    diffMode();
    setShowAll(false);
  });

  return (
    <div class={`${props.maxHeightClass ?? "max-h-80"} overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1.5 font-mono text-[11.5px] leading-relaxed`}>
      <For each={visibleRows()}>
        {(row) => (
          <div class={`flex min-w-max ${diffRowClass(row.kind)}`}>
            <span class="w-9 shrink-0 select-none px-1.5 text-right text-[10px] text-[var(--text-muted)]">
              {row.oldLine ?? ""}
            </span>
            <span class="w-9 shrink-0 select-none px-1.5 text-right text-[10px] text-[var(--text-muted)]">
              {row.newLine ?? ""}
            </span>
            <span
              class={`w-3 shrink-0 select-none text-center ${
                row.kind === "add"
                  ? "text-[var(--ok)]"
                  : row.kind === "del"
                    ? "text-[var(--danger)]"
                    : "text-[var(--text-muted)]"
              }`}
            >
              {row.kind === "add" ? "+" : row.kind === "del" ? "-" : " "}
            </span>
            <span class="whitespace-pre px-2">{row.text || " "}</span>
          </div>
        )}
      </For>
      <Show when={clipped()}>
        <button
          type="button"
          onClick={() => setShowAll(true)}
          class="sticky bottom-0 flex w-full items-center justify-center border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
        >
          {t("tool.output.expand", { count: rows().length })}
        </button>
      </Show>
    </div>
  );
}

function CategoryBadgeIcon(props: { category: ToolCategory }) {
  switch (props.category) {
    case "shell":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 5 3 3-3 3M8 11h4.5" />
        </svg>
      );
    case "edit":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m11.2 2.8 2 2-7.4 7.4-2.6.6.6-2.6 7.4-7.4Z" />
        </svg>
      );
    case "search":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]">
          <circle cx="7.2" cy="7.2" r="4.2" />
          <path stroke-linecap="round" d="m10.5 10.5 3 3" />
        </svg>
      );
    case "read":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="M4 2.5h5.2l2.8 2.8v8.2a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1v-10a1 1 0 0 1 1-1Z" />
        </svg>
      );
    default:
      return null;
  }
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
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3.5 w-3.5 shrink-0 text-[var(--text-secondary)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      </Match>
      <Match when={props.status === "failure"}>
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3.5 w-3.5 shrink-0 text-[var(--danger)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m4.5 4.5 7 7m0-7-7 7" />
        </svg>
      </Match>
      <Match when={props.status === "cancelled"}>
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" class="h-3.5 w-3.5 shrink-0 text-[var(--warn)]">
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

const TOUCH_DURATION_MS = 300;
const MOUSE_DURATION_MS = 200;
const KEY_DURATION_MS = 140;
const REDUCED_DURATION_MS = 150;
const EXIT_FADE_RATIO = 0.3;
const FLIP_EASING = "cubic-bezier(0.2, 0, 0, 1)";
const flipAnimations = new WeakMap<HTMLElement, Animation>();

function motionReduced(): boolean {
  return window.matchMedia("(prefers-reduced-motion: reduce)").matches;
}

function actionDuration(event: MouseEvent): number {
  if (motionReduced()) return REDUCED_DURATION_MS;
  if (event.detail === 0) return KEY_DURATION_MS;
  const pointerType = (event as PointerEvent).pointerType;
  if (pointerType === "touch" || pointerType === "pen") return TOUCH_DURATION_MS;
  return MOUSE_DURATION_MS;
}

function flipScope(node: HTMLElement): HTMLElement {
  return node.closest<HTMLElement>("[data-tool-flip-scope]") ?? node.parentElement ?? node;
}

function viewportBounds(node: HTMLElement): { top: number; bottom: number } {
  let parent = node.parentElement;
  while (parent) {
    const overflowY = window.getComputedStyle(parent).overflowY;
    if (overflowY === "auto" || overflowY === "scroll" || overflowY === "overlay") {
      const rect = parent.getBoundingClientRect();
      return { top: rect.top, bottom: rect.bottom };
    }
    parent = parent.parentElement;
  }
  return { top: 0, bottom: window.innerHeight };
}

interface FlipSnapshot {
  scope: HTMLElement;
  bounds: { top: number; bottom: number };
  rects: [HTMLElement, { top: number; bottom: number }][];
}

function captureFlip(scope: HTMLElement): FlipSnapshot {
  const bounds = viewportBounds(scope);
  const nodes = Array.from(scope.querySelectorAll<HTMLElement>("[data-tool-flip]"));
  const rects: FlipSnapshot["rects"] = [];
  for (const node of nodes) {
    const rect = node.getBoundingClientRect();
    if (rect.width === 0 && rect.height === 0) continue;
    rects.push([node, { top: rect.top, bottom: rect.bottom }]);
  }
  for (const node of nodes) {
    flipAnimations.get(node)?.cancel();
    flipAnimations.delete(node);
  }
  return { scope, bounds, rects };
}

function settleFlip(snapshot: FlipSnapshot, duration: number): void {
  if (motionReduced()) return;
  const moves: [HTMLElement, number, { top: number; bottom: number }, { top: number; bottom: number }][] =
    [];
  for (const [node, before] of snapshot.rects) {
    const after = node.getBoundingClientRect();
    if (after.width === 0 && after.height === 0) continue;
    const delta = before.top - after.top;
    if (Math.abs(delta) >= 0.5) {
      moves.push([node, delta, before, { top: after.top, bottom: after.bottom }]);
    }
  }
  const moving = new Set(moves.map(([node]) => node));
  for (const [node, delta, before, after] of moves) {
    let parent = node.parentElement;
    while (parent && parent !== snapshot.scope && !moving.has(parent)) {
      parent = parent.parentElement;
    }
    if (parent && parent !== snapshot.scope) continue;
    const wasVisible =
      before.bottom > snapshot.bounds.top && before.top < snapshot.bounds.bottom;
    const isVisible =
      after.bottom > snapshot.bounds.top && after.top < snapshot.bounds.bottom;
    if (!wasVisible && !isVisible) continue;
    const animation = node.animate(
      [{ transform: `translateY(${delta}px)` }, { transform: "translateY(0)" }],
      { duration, easing: FLIP_EASING, fill: "none" },
    );
    flipAnimations.set(node, animation);
    animation.onfinish = () => {
      if (flipAnimations.get(node) === animation) flipAnimations.delete(node);
    };
  }
}

interface DetailMotion {
  animation?: Animation;
}

function detailOpacity(node: HTMLElement): number {
  const value = Number.parseFloat(window.getComputedStyle(node).opacity);
  return Number.isFinite(value) ? value : 1;
}

function fadeDetailIn(
  detail: HTMLElement,
  duration: number,
  from: number,
  resuming: boolean,
): Animation {
  if (motionReduced()) {
    return detail.animate([{ opacity: from }, { opacity: 1 }], {
      duration: REDUCED_DURATION_MS,
      easing: "ease-out",
    });
  }
  if (resuming) {
    return detail.animate([{ opacity: from }, { opacity: 1 }], {
      duration: Math.max(duration * 0.5, 80),
      easing: "ease-out",
    });
  }
  return detail.animate(
    [
      { opacity: 0, transform: "translateY(-4px)", offset: 0 },
      { opacity: 0, transform: "translateY(-4px)", offset: 0.5 },
      { opacity: 1, transform: "translateY(0)", offset: 1 },
    ],
    { duration, easing: "ease-out" },
  );
}

function fadeDetailOut(detail: HTMLElement, duration: number, from: number): Animation {
  const exitMs = motionReduced() ? REDUCED_DURATION_MS : duration * EXIT_FADE_RATIO;
  return detail.animate([{ opacity: from }, { opacity: 0 }], {
    duration: exitMs,
    easing: "ease-out",
    fill: "forwards",
  });
}

function toggleDetail(
  root: HTMLElement | undefined,
  detail: HTMLElement | undefined,
  header: HTMLButtonElement | undefined,
  motion: DetailMotion,
  hidden: boolean,
  open: boolean,
  duration: number,
  setOpen: (open: boolean) => void,
  setHidden: (hidden: boolean) => void,
): void {
  const next = !open;
  setOpen(next);

  if (!detail) {
    setHidden(!next);
    return;
  }

  if (next) {
    const resuming = !hidden;
    const from = resuming ? detailOpacity(detail) : 0;
    motion.animation?.cancel();
    motion.animation = undefined;
    if (!resuming) {
      const snapshot = root ? captureFlip(flipScope(root)) : null;
      setHidden(false);
      if (root && snapshot) {
        root.dispatchEvent(new CustomEvent("toolcard:layout", { bubbles: true }));
        settleFlip(snapshot, duration);
      }
    }
    motion.animation = fadeDetailIn(detail, duration, from, resuming);
    return;
  }

  const from = detailOpacity(detail);
  motion.animation?.cancel();
  const animation = fadeDetailOut(detail, duration, from);
  motion.animation = animation;
  if (header && detail.contains(document.activeElement)) {
    header.focus();
  }
  animation.onfinish = () => {
    if (motion.animation !== animation) return;
    motion.animation = undefined;
    animation.cancel();
    if (!root) {
      setHidden(true);
      return;
    }
    const snapshot = captureFlip(flipScope(root));
    setHidden(true);
    root.dispatchEvent(new CustomEvent("toolcard:layout", { bubbles: true }));
    settleFlip(snapshot, duration);
  };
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
  const [detailHidden, setDetailHidden] = createSignal(!initialExpanded());
  const entering = toolEntrance(props.tool);
  const motion: DetailMotion = {};
  let rootRef: HTMLDivElement | undefined;
  let detailRef: HTMLDivElement | undefined;
  let headerRef: HTMLButtonElement | undefined;

  createEffect(
    on(
      () => props.tool.status,
      (status) => {
        if (status === "failure" && !toolOpenCache.has(props.tool.call_id)) {
          setExpanded(true);
          setDetailHidden(false);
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
        const open = defaultExpanded();
        motion.animation?.cancel();
        motion.animation = undefined;
        setExpanded(open);
        setDetailHidden(!open);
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
    return outputIsDiff() ? rawOutput().slice(0, FILE_EDIT_PREVIEW_LIMIT) : null;
  });
  const fileEditError = createMemo(
    () =>
      props.tool.status === "failure" &&
      rawOutput().length > 0,
  );
  const meta = createMemo(() => statusMeta(props.tool.status));

  function toggle(event: MouseEvent) {
    const next = !expanded();
    rememberToolOpen(props.tool.call_id, next);
    toggleDetail(
      rootRef,
      detailRef,
      headerRef,
      motion,
      detailHidden(),
      expanded(),
      actionDuration(event),
      setExpanded,
      setDetailHidden,
    );
  }

  return (
    <div
      ref={rootRef}
      data-tool-flip
      class={`overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] transition-colors hover:border-[var(--border-strong)] ${
        entering ? "tool-enter" : ""
      }`}
    >
      <button
        ref={headerRef}
        type="button"
        onClick={toggle}
        aria-expanded={expanded()}
        class="flex w-full items-center justify-between gap-2.5 px-3 py-2 text-left text-xs transition hover:bg-[var(--bg-surface-hover)]"
      >
        <div class="flex min-w-0 items-center gap-2">
          <StatusIcon status={props.tool.status} />
          <CategoryBadgeIcon category={category()} />
          <Show
            when={title()}
            fallback={
              <>
                <span
                  class="shrink-0 font-mono text-[11.5px] font-semibold text-[var(--text-primary)]"
                  title={props.tool.name}
                >
                  {displayName()}
                </span>
                <Show when={headline()}>
                  {(line) => (
                    <span class="truncate font-mono text-[11.5px] text-[var(--text-muted)]">
                      {line()}
                    </span>
                  )}
                </Show>
              </>
            }
          >
            {(label) => (
              <>
                <span class="truncate text-[12.5px] font-medium text-[var(--text-primary)]">
                  {label()}
                </span>
                <Show
                  when={headline()}
                  fallback={
                    <span
                      class="hidden shrink-0 text-[11px] text-[var(--text-muted)] sm:inline"
                      title={props.tool.name}
                    >
                      {displayName()}
                    </span>
                  }
                >
                  {(line) => (
                    <span class="hidden max-w-[40%] shrink truncate font-mono text-[11px] text-[var(--text-muted)] sm:inline">
                      {line()}
                    </span>
                  )}
                </Show>
              </>
            )}
          </Show>
        </div>

        <div class="flex shrink-0 items-center gap-2">
          <span class={`text-[11px] font-medium ${meta().color}`}>
            {meta().label}
          </span>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform duration-200 ${
              expanded() ? "rotate-90" : ""
            }`}
          >
            <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
          </svg>
        </div>
      </button>

      <div ref={detailRef} hidden={detailHidden()}>
        <div class="space-y-3 border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-3.5 py-3 text-xs">
            <Show
              when={isFileEdit()}
              fallback={
                <>
                  <Show when={sendTool()}>
                    <Show when={sendTo()}>
                      <div>
                        <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                          {t("tool.sendTo")}
                        </div>
                        <div class="break-all font-mono text-[11.5px] text-[var(--text-secondary)]">
                          {sendTo()}
                        </div>
                      </div>
                    </Show>
                    <div>
                      <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                        {t("tool.sendMessage")}
                      </div>
                      <pre class="max-h-56 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                        {sendBody()}
                      </pre>
                    </div>
                    <Show when={sendOutcome()}>
                      <div>
                        <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                          {t("tool.sendResult")}
                        </div>
                        <div
                          class={`whitespace-pre-wrap break-words font-mono text-[11.5px] ${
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
                        <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                          {t("tool.arguments")}
                        </div>
                        <DiffPreview text={patch()} />
                      </div>
                    )}
                  </Show>

                  <Show when={!sendTool() && !patchText() && !skipDuplicateArgs() && formattedArgs()}>
                    <ToolArgsBlock parsed={parsedArgs()} raw={formattedArgs()} />
                  </Show>

                  <Show when={sendTool() && rawOutput()}>
                    <details>
                      <summary class="cursor-pointer text-[11px] text-[var(--text-muted)]">{t("tool.output.raw")}</summary>
                      <div class="mt-2"><ToolOutput toolName={props.tool.name} output={rawOutput()} /></div>
                    </details>
                  </Show>
                  <Show when={!sendTool() && rawOutput()}>
                    <ToolOutput
                      toolName={props.tool.name}
                      output={rawOutput()}
                      argsObj={argsObj()}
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
  const [detailHidden, setDetailHidden] = createSignal(!initialOpen());
  let enteringGroup = false;
  for (const tool of props.tools) {
    if (toolEntrance(tool)) enteringGroup = true;
  }
  const entering = enteringGroup;
  const motion: DetailMotion = {};
  let rootRef: HTMLDivElement | undefined;
  let detailRef: HTMLDivElement | undefined;
  let headerRef: HTMLButtonElement | undefined;
  const latest = () => props.tools[props.tools.length - 1];
  const active = () =>
    props.tools.some((tool) => tool.status === "running" || tool.status === "pending");
  const failed = () => props.tools.filter((tool) => tool.status === "failure").length;
  const cancelled = () => props.tools.filter((tool) => tool.status === "cancelled").length;
  const status = () =>
    active() ? "running" : failed() > 0 ? "failure" : cancelled() > 0 ? "cancelled" : "success";
  const latestHeadline = () => {
    const tool = latest();
    if (!tool) return "";
    return extractHeadline(tool, classifyTool(tool.name), parseArgsObject(tool.arguments)) ?? "";
  };

  function toggle(event: MouseEvent) {
    rememberToolOpen(groupKey(), !open());
    toggleDetail(
      rootRef,
      detailRef,
      headerRef,
      motion,
      detailHidden(),
      open(),
      actionDuration(event),
      setOpen,
      setDetailHidden,
    );
  }

  return (
    <div
      ref={rootRef}
      data-tool-flip
      class={`overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] transition-colors hover:border-[var(--border-strong)] ${
        entering ? "tool-enter" : ""
      }`}
    >
      <button
        ref={headerRef}
        type="button"
        onClick={toggle}
        aria-expanded={open()}
        class="flex w-full items-center justify-between gap-2.5 px-3 py-2 text-left text-xs transition hover:bg-[var(--bg-surface-hover)]"
      >
        <div class="flex min-w-0 items-center gap-2">
          <StatusIcon status={status()} />
          <span class="shrink-0 font-mono text-[11.5px] font-semibold text-[var(--text-primary)]">
            {t("tool.group", { count: props.tools.length })}
          </span>
          <Show when={latest()}>
            {(tool) => (
              <span class="min-w-0 truncate text-[11px] text-[var(--text-muted)]">
                {toolDisplayName(tool().name, parseArgsObject(tool().arguments))}
                <Show when={latestHeadline()}>{(line) => <> {line()}</>}</Show>
              </span>
            )}
          </Show>
        </div>
        <div class="flex shrink-0 items-center gap-2">
          <Show when={failed() > 0}>
            <span class="text-[11px] font-medium text-[var(--danger)]">
              {t("tool.groupFailed", { count: failed() })}
            </span>
          </Show>
          <Show when={cancelled() > 0}>
            <span class="text-[11px] font-medium text-[var(--warn)]">
              {t("tool.groupCancelled", { count: cancelled() })}
            </span>
          </Show>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3.5 w-3.5 text-[var(--text-muted)] transition-transform duration-200 ${
              open() ? "rotate-90" : ""
            }`}
          >
            <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
          </svg>
        </div>
      </button>

      <div ref={detailRef} hidden={detailHidden()}>
        <div class="space-y-1.5 border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2">
          <For each={props.tools}>
            {(tool) => <ToolCard tool={tool} onInspectSubagent={props.onInspectSubagent} />}
          </For>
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
        <div class="space-y-1.5">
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
