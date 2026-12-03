import { For, Match, Show, Switch, createEffect, createMemo, createSignal } from "solid-js";
import { type I18nKey, t } from "../i18n";
import { type DiffDisplayMode, diffMode, toolsMode } from "../preferences";
import { ToolOutput } from "./ToolOutput";

const FILE_EDIT_PREVIEW_LIMIT = 20 * 1024;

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

export function ToolCard(props: { tool: ToolCardItem }) {
  const [expanded, setExpanded] = createSignal(toolsMode() === "detailed");
  const [detailHidden, setDetailHidden] = createSignal(toolsMode() !== "detailed");
  const entering = toolEntrance(props.tool);
  const motion: DetailMotion = {};
  let rootRef: HTMLDivElement | undefined;
  let detailRef: HTMLDivElement | undefined;
  let headerRef: HTMLButtonElement | undefined;

  createEffect(() => {
    const open = toolsMode() === "detailed";
    motion.animation?.cancel();
    motion.animation = undefined;
    setExpanded(open);
    setDetailHidden(!open);
  });

  const category = createMemo(() => classifyTool(props.tool.name));
  const argsObj = createMemo(() => parseArgsObject(props.tool.arguments));
  const title = createMemo(() => extractTitle(argsObj()));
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
  const rawOutput = createMemo(() => props.tool.output ?? "");
  const outputIsDiff = createMemo(() =>
    looksLikeDiff(rawOutput().slice(0, FILE_EDIT_PREVIEW_LIMIT)),
  );
  const isFileEdit = createMemo(
    () => category() === "edit" || props.tool.name.startsWith("code__ast_replace"),
  );
  const fileDiff = createMemo(() => {
    const patch = patchText();
    if (patch) return patch;
    return outputIsDiff() ? rawOutput().slice(0, FILE_EDIT_PREVIEW_LIMIT) : null;
  });
  const fileEditError = createMemo(
    () =>
      props.tool.status === "failure" &&
      rawOutput().length > 0 &&
      !outputIsDiff(),
  );
  const meta = createMemo(() => statusMeta(props.tool.status));

  function toggle(event: MouseEvent) {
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

                  <Show when={!sendTool() && !patchText() && formattedArgs()}>
                    <div>
                      <div class="mb-1.5 text-[11px] font-medium text-[var(--text-muted)]">
                        {t("tool.arguments")}
                      </div>
                      <pre class="max-h-56 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                        {formattedArgs()}
                      </pre>
                    </div>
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
                      diff={outputIsDiff() ? (text) => <DiffPreview text={text} /> : undefined}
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
                <div>
                  <div class="mb-1.5 text-[11px] font-medium text-[var(--danger)]">
                    {t("tool.output")}
                  </div>
                  <pre class="max-h-80 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]">
                    {rawOutput().slice(0, FILE_EDIT_PREVIEW_LIMIT)}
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
  );
}

export function ToolGroup(props: { tools: ToolCardItem[] }) {
  const [open, setOpen] = createSignal(false);
  const [detailHidden, setDetailHidden] = createSignal(true);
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

      <div ref={detailRef} hidden={detailHidden()}>
        <div class="space-y-1.5 border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)] p-2">
          <For each={props.tools}>{(tool) => <ToolCard tool={tool} />}</For>
        </div>
      </div>
    </div>
  );
}

export function ToolRow(props: { tool: ToolCardItem }) {
  const entering = toolEntrance(props.tool);
  const category = createMemo(() => classifyTool(props.tool.name));
  const headline = createMemo(() =>
    extractHeadline(props.tool, category(), parseArgsObject(props.tool.arguments)),
  );
  const meta = createMemo(() => statusMeta(props.tool.status));

  return (
    <div
      class={`flex items-center gap-2 rounded-lg px-2.5 py-1.5 text-xs transition hover:bg-[var(--bg-surface-hover)]/60 ${
        entering ? "tool-enter" : ""
      }`}
    >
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
