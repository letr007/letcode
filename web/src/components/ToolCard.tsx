import { For, Show, createEffect, createMemo, createSignal } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { type DiffDisplayMode, diffMode, toolsMode } from "../preferences";

const OUTPUT_PREVIEW_LIMIT = 20 * 1024;

export interface ToolCardItem {
  call_id: string;
  name: string;
  summary: string;
  arguments?: string | null;
  status: string;
  output?: string | null;
}

const TOOL_NAME_KEYS: Record<string, I18nKey> = {
  "fs__list": "tool.name.fs_list",
  "fs__read": "tool.name.fs_read",
  "fs__write": "tool.name.fs_write",
  "fs__append": "tool.name.fs_append",
  "fs__mkdir": "tool.name.fs_mkdir",
  "search__rg": "tool.name.search_rg",
  "shell__exec": "tool.name.shell_exec",
  git: "tool.name.git",
  "edit__apply_patch": "tool.name.edit_apply_patch",
  "code__ast_search": "tool.name.code_ast_search",
  "code__ast_replace_preview": "tool.name.code_ast_replace_preview",
  "web__fetch": "tool.name.web_fetch",
  "skill__resource_list": "tool.name.skill_resource_list",
  "skill__resource_read": "tool.name.skill_resource_read",
  "util__echo": "tool.name.util_echo",
  question: "tool.name.question",
  "workflow__todos": "tool.name.workflow_todos",
  "workflow__auto_continue": "tool.name.workflow_auto_continue",
};

function toolDisplayName(name: string): string {
  const key = TOOL_NAME_KEYS[name];
  if (key) return t(key);
  if (name.startsWith("agent__")) return t("tool.name.agent");
  if (name.startsWith("peer__")) return t("tool.name.peer");
  if (name.startsWith("todo__")) return t("tool.name.todo");
  return name;
}

type ToolCategory = "shell" | "edit" | "read" | "search" | "generic";

function parseArgsObject(raw?: string | null): Record<string, unknown> | null {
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

function classifyTool(name: string): ToolCategory {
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

function extractTitle(args: Record<string, unknown> | null): string | null {
  const raw = args?.title;
  if (typeof raw === "string" && raw.trim()) {
    return raw.trim();
  }
  return null;
}

function extractHeadline(
  tool: ToolCardItem,
  category: ToolCategory,
  args: Record<string, unknown> | null,
): string | null {
  if (category === "shell") {
    const cmd = args?.command ?? args?.cmd;
    if (typeof cmd === "string" && cmd.trim()) {
      return `$ ${cmd.trim()}`;
    }
  }
  const pathVal = args?.path ?? args?.file_path ?? args?.file ?? args?.directory;
  if (typeof pathVal === "string" && pathVal.trim()) {
    return pathVal.trim();
  }
  const queryVal = args?.pattern ?? args?.query;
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

function looksLikeDiff(text: string): boolean {
  const lines = text.split("\n", 40);
  let markers = 0;
  for (const line of lines) {
    if (
      line.startsWith("@@ ") ||
      line.startsWith("*** Update File:") ||
      line.startsWith("+++ ") ||
      line.startsWith("--- ")
    ) {
      return true;
    }
    if (
      (line.startsWith("+") && !line.startsWith("+++")) ||
      (line.startsWith("-") && !line.startsWith("---"))
    ) {
      markers += 1;
    }
  }
  return markers >= 2;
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

function buildFileDiff(
  tool: ToolCardItem,
  args: Record<string, unknown> | null,
): string | null {
  if (!args) return null;
  const rawPatch = args.patch ?? args.input;
  if (typeof rawPatch === "string" && looksLikeDiff(rawPatch)) {
    return rawPatch;
  }
  const path = typeof args.path === "string" ? args.path : "";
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
        `@@ -${findLines.length > 0 ? 1 : 0},${findLines.length} +1,${replaceLines.length} @@`,
      );
      chunks.push(...findLines.map((line) => `-${line}`));
      chunks.push(...replaceLines.map((line) => `+${line}`));
    }
    return chunks.length > 0 ? chunks.join("\n") : null;
  }
  const content = typeof args.content === "string" ? args.content : null;
  if (path && content !== null && (tool.name === "fs__write" || tool.name === "fs__append")) {
    const lines = splitDiffLines(content);
    return [
      `--- a/${path}`,
      `+++ b/${path}`,
      `@@ -0,0 +1,${lines.length} @@`,
      ...lines.map((line) => `+${line}`),
    ].join("\n");
  }
  return null;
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

function DiffPreview(props: { text: string }) {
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
    <div class="max-h-80 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1.5 font-mono text-[11.5px] leading-relaxed">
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
          {t("tool.showFull")} · {rows().length}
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

function StatusIcon(props: { status: string }) {
  switch (props.status) {
    case "running":
      return (
        <span class="h-3.5 w-3.5 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
      );
    case "success":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3.5 w-3.5 shrink-0 text-[var(--text-secondary)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      );
    case "failure":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="h-3.5 w-3.5 shrink-0 text-[var(--danger)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m4.5 4.5 7 7m0-7-7 7" />
        </svg>
      );
    case "cancelled":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" class="h-3.5 w-3.5 shrink-0 text-[var(--warn)]">
          <circle cx="8" cy="8" r="5.5" />
          <path stroke-linecap="round" d="m5.5 10.5 5-5" />
        </svg>
      );
    default:
      return (
        <span class="h-2.5 w-2.5 shrink-0 rounded-[2px] border border-[var(--border-strong)]" />
      );
  }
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

export function ToolCard(props: { tool: ToolCardItem }) {
  const [expanded, setExpanded] = createSignal(toolsMode() === "detailed");
  const [showFullOutput, setShowFullOutput] = createSignal(false);
  const [copiedOutput, setCopiedOutput] = createSignal(false);

  createEffect(() => {
    setExpanded(toolsMode() === "detailed");
  });

  const category = createMemo(() => classifyTool(props.tool.name));
  const argsObj = createMemo(() => parseArgsObject(props.tool.arguments));
  const title = createMemo(() => extractTitle(argsObj()));
  const headline = createMemo(() =>
    extractHeadline(props.tool, category(), argsObj()),
  );
  const patchText = createMemo(() => buildFileDiff(props.tool, argsObj()));

  const formattedArgs = createMemo(() => formatArgs(props.tool.arguments));
  const rawOutput = createMemo(() => props.tool.output ?? "");
  const isTruncated = createMemo(
    () => !showFullOutput() && rawOutput().length > OUTPUT_PREVIEW_LIMIT,
  );
  const visibleOutput = createMemo(() =>
    isTruncated() ? rawOutput().slice(0, OUTPUT_PREVIEW_LIMIT) : rawOutput(),
  );
  const outputIsDiff = createMemo(() => looksLikeDiff(visibleOutput()));
  const isFileEdit = createMemo(
    () => category() === "edit" || props.tool.name.startsWith("code__ast_replace"),
  );
  const fileDiff = createMemo(() => {
    const patch = patchText();
    if (patch) return patch;
    return outputIsDiff() ? visibleOutput() : null;
  });
  const fileEditError = createMemo(
    () =>
      props.tool.status === "failure" &&
      rawOutput().length > 0 &&
      !outputIsDiff(),
  );
  const meta = createMemo(() => statusMeta(props.tool.status));

  function copyOutput() {
    if (!rawOutput()) {
      return;
    }
    void navigator.clipboard?.writeText(rawOutput()).then(() => {
      setCopiedOutput(true);
      window.setTimeout(() => setCopiedOutput(false), 1600);
    });
  }

  return (
    <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]/80 transition-colors hover:border-[var(--border-strong)]">
      <button
        type="button"
        onClick={() => setExpanded((v) => !v)}
        class="flex w-full items-center justify-between gap-2.5 px-3 py-2 text-left text-xs transition hover:bg-[var(--bg-surface-hover)]/70"
      >
        <div class="flex min-w-0 items-center gap-2">
          <StatusIcon status={props.tool.status} />
          <CategoryBadgeIcon category={category()} />
          <Show
            when={title()}
            fallback={
              <>
                <span
                  class="shrink-0 text-[12px] font-medium text-[var(--text-primary)]"
                  title={props.tool.name}
                >
                  {toolDisplayName(props.tool.name)}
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
                      {toolDisplayName(props.tool.name)}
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

      <div class="accordion-grid" data-open={expanded() ? "true" : "false"}>
        <div class="accordion-inner">
          <div class="space-y-3 border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)]/50 px-3.5 py-3 text-xs">
            <Show
              when={isFileEdit()}
              fallback={
                <>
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

                  <Show when={!patchText() && formattedArgs()}>
                    <div>
                      <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                        {t("tool.arguments")}
                      </div>
                      <pre class="max-h-56 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                        {formattedArgs()}
                      </pre>
                    </div>
                  </Show>

                  <Show when={rawOutput()}>
                    <div>
                      <div class="mb-1.5 flex items-center justify-between gap-2 text-[11px] font-medium text-[var(--text-muted)]">
                        <div class="flex items-center gap-2">
                          <span>{t("tool.output")}</span>
                          <Show when={rawOutput().length > OUTPUT_PREVIEW_LIMIT}>
                            <span class="font-mono text-[10.5px]">
                              {Math.round(rawOutput().length / 1024)} KB
                            </span>
                          </Show>
                        </div>
                        <button
                          type="button"
                          onClick={copyOutput}
                          class={`press-scale rounded px-1.5 py-0.5 text-[11px] transition ${
                            copiedOutput()
                              ? "text-[var(--ok)]"
                              : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                          }`}
                        >
                          {copiedOutput() ? t("messages.copied") : t("messages.copy")}
                        </button>
                      </div>

                      <Show
                        when={outputIsDiff()}
                        fallback={
                          <pre class="max-h-80 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                            {visibleOutput()}
                          </pre>
                        }
                      >
                        <DiffPreview text={visibleOutput()} />
                      </Show>

                      <Show when={isTruncated()}>
                        <button
                          type="button"
                          onClick={() => setShowFullOutput(true)}
                          class="press-scale mt-2 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--accent)] hover:border-[var(--accent-border)]"
                        >
                          {t("tool.showFull", { kb: Math.round(rawOutput().length / 1024) })}
                        </button>
                      </Show>
                    </div>
                  </Show>

                  <Show when={!formattedArgs() && !rawOutput()}>
                    <div class="text-[var(--text-muted)]">{t("tool.empty")}</div>
                  </Show>
                </>
              }
            >
              <Show when={fileDiff()}>
                {(diff) => <DiffPreview text={diff()} />}
              </Show>
              <Show when={fileEditError()}>
                <div>
                  <div class="mb-1.5 text-[11px] font-medium text-[var(--danger)]">
                    {t("tool.output")}
                  </div>
                  <pre class="max-h-80 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                    {visibleOutput()}
                  </pre>
                </div>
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

export function ToolGroup(props: { tools: ToolCardItem[] }) {
  const [open, setOpen] = createSignal(false);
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

  return (
    <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]/80 transition-colors hover:border-[var(--border-strong)]">
      <button
        type="button"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open()}
        class="flex w-full items-center justify-between gap-2.5 px-3 py-2 text-left text-xs transition hover:bg-[var(--bg-surface-hover)]/70"
      >
        <div class="flex min-w-0 items-center gap-2">
          <StatusIcon status={status()} />
          <span class="shrink-0 font-medium text-[var(--text-primary)]">
            {t("tool.group", { count: props.tools.length })}
          </span>
          <Show when={latest()}>
            {(tool) => (
              <span class="min-w-0 truncate text-[11px] text-[var(--text-muted)]">
                {toolDisplayName(tool().name)}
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

      <div class="accordion-grid" data-open={open() ? "true" : "false"}>
        <div class="accordion-inner">
          <div class="space-y-1.5 border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)]/50 p-2">
            <For each={props.tools}>{(tool) => <ToolCard tool={tool} />}</For>
          </div>
        </div>
      </div>
    </div>
  );
}

export function ToolRow(props: { tool: ToolCardItem }) {
  const category = createMemo(() => classifyTool(props.tool.name));
  const headline = createMemo(() =>
    extractHeadline(props.tool, category(), parseArgsObject(props.tool.arguments)),
  );
  const meta = createMemo(() => statusMeta(props.tool.status));

  return (
    <div class="flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs transition hover:bg-[var(--bg-surface-hover)]/60">
      <StatusIcon status={props.tool.status} />
      <span
        class="shrink-0 font-medium text-[var(--text-primary)]"
        title={props.tool.name}
      >
        {toolDisplayName(props.tool.name)}
      </span>
      <Show when={headline()}>
        {(line) => (
          <span class="min-w-0 truncate font-mono text-[11px] text-[var(--text-muted)]">
            {line()}
          </span>
        )}
      </Show>
      <span class={`ml-auto shrink-0 text-[11px] font-medium ${meta().color}`}>
        {meta().label}
      </span>
    </div>
  );
}

export function ToolList(props: { tools: ToolCardItem[] }) {
  return (
    <Show
      when={toolsMode() === "compact" && props.tools.length > 1}
      fallback={
        <Show
          when={toolsMode() === "inline"}
          fallback={
            <div class="space-y-1.5">
              <For each={props.tools}>{(tool) => <ToolCard tool={tool} />}</For>
            </div>
          }
        >
          <div class="space-y-0.5">
            <For each={props.tools}>{(tool) => <ToolRow tool={tool} />}</For>
          </div>
        </Show>
      }
    >
      <ToolGroup tools={props.tools} />
    </Show>
  );
}
