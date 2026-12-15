export interface ToolEnvelope {
  ok: boolean;
  tool: string;
  data: Record<string, unknown> | null;
  error: { message: string } | null;
}

export interface ReadView {
  kind: "read";
  path: string;
  content: string;
  startLine: number;
  endLine: number | null;
  linesRead: number;
  hasMore: boolean;
  nextOffset: number | null;
  truncated: boolean;
  contentBytes: number | null;
}

export interface MediaView {
  kind: "media";
  path: string;
  mediaKind: string;
  mime: string | null;
  bytes: number | null;
}

export interface ListEntry {
  name: string;
  path: string;
  kind: string;
  bytes: number | null;
}

export interface ListView {
  kind: "list";
  entries: ListEntry[];
  total: number;
  returned: number;
  truncated: boolean;
  nextOffset: number | null;
}

export interface SearchMatch {
  path: string;
  line: number;
  text: string;
  isContext: boolean;
}

export interface SearchMeta {
  pattern: string | null;
  root: string | null;
  truncated: boolean;
  folded: boolean;
  localPath: string | null;
  stderr: string | null;
}

export interface MatchesView extends SearchMeta {
  kind: "matches";
  matches: SearchMatch[];
  totalMatches: number;
  files: number;
}

export interface FilesView extends SearchMeta {
  kind: "files";
  paths: string[];
  files: number;
}

export interface CountsView extends SearchMeta {
  kind: "counts";
  counts: { path: string; count: number }[];
  files: number;
  totalMatches: number;
}

export type SearchView = MatchesView | FilesView | CountsView;

export interface CommandStream {
  text: string;
  truncated: boolean;
  folded: boolean;
  localPath: string | null;
}

export interface CommandView {
  kind: "command";
  state: "exited" | "killed" | "background" | "timeout";
  command: string | null;
  shell: string | null;
  exitCode: number | null;
  success: boolean | null;
  reason: string | null;
  taskId: string | null;
  outputPath: string | null;
  outputBytes: number | null;
  preview: string | null;
  note: string | null;
  stdout: CommandStream;
  stderr: CommandStream;
}

export interface ShellTaskView {
  kind: "shell_task";
  taskId: string;
  state: string;
  exitCode: number | null;
  reason: string | null;
  windowStart: number;
  nextOffset: number;
  totalBytes: number;
  outputPath: string | null;
  text: string;
}

export interface DiffPreviewView {
  kind: "diff_preview";
  path: string | null;
  language: string | null;
  pattern: string | null;
  rewrite: string | null;
  diff: string;
  truncated: boolean;
  stderr: string | null;
  note: string | null;
}

export interface WebFetchView {
  kind: "web_fetch";
  requestedUrl: string | null;
  finalUrl: string;
  status: number;
  contentType: string | null;
  contentBytes: number | null;
  truncated: boolean;
  folded: boolean;
  localPath: string | null;
  redirects: { status: number | null; from: string; to: string }[];
  content: string;
}

export interface TodoEntry {
  id: string;
  content: string;
  status: string;
}

export interface TodosView {
  kind: "todos";
  items: TodoEntry[];
}

export interface QuestionAnswerPair {
  header: string | null;
  question: string | null;
  answers: string[];
}

export interface QuestionView {
  kind: "question";
  pairs: QuestionAnswerPair[];
  message: string | null;
}

export interface SkillView {
  kind: "skill";
  name: string;
  description: string | null;
  location: string | null;
  path: string | null;
  files: string[];
  content: string;
}

export interface ConfigValidateView {
  kind: "config_validate";
  valid: boolean;
  path: string;
  error: string | null;
  activeRoute: string | null;
  permissionMode: string | null;
  providers: string[];
  mcpServers: string[];
}

export interface MemoryItemView {
  id: string;
  kind: string;
  status: string;
  title: string;
  summary: string;
  paths: string[];
}

export interface MemoryRecallView {
  kind: "memory_recall";
  memories: MemoryItemView[];
  activeMemories: number | null;
}

export interface ContextSearchView {
  kind: "context_search";
  results: { id: string; kind: string; preview: string; sourceIds: string[] }[];
  total: number;
  nextOffset: number | null;
}

export interface TextDocumentView {
  kind: "text";
  title: string | null;
  badge: string | null;
  meta: string | null;
  content: string;
  note: string | null;
}

export interface PeerEntry {
  sessionId: string;
  instanceId: string;
  workspace: string | null;
  title: string | null;
}

export interface PeerDiscoverView {
  kind: "peers";
  peers: PeerEntry[];
}

export interface AgentJobEntry {
  runId: string;
  agentName: string;
  status: string;
  summary: string | null;
  childSessionId: string | null;
  failureKind: string | null;
  background: boolean;
  active: boolean;
}

export interface AgentJobsView {
  kind: "agent_jobs";
  jobs: AgentJobEntry[];
}

export interface McpContentBlock {
  kind: "text" | "json";
  text: string;
}

export interface McpView {
  kind: "mcp";
  server: string;
  tool: string;
  blocks: McpContentBlock[];
}

export interface KeyValueField {
  key: string;
  value: string;
  mono?: boolean;
  multiline?: boolean;
}

export interface KeyValueView {
  kind: "fields";
  fields: KeyValueField[];
}

export interface ErrorView {
  kind: "error";
  message: string;
  details: CommandView | null;
}

export type ToolOutputView =
  | ReadView
  | MediaView
  | ListView
  | SearchView
  | CommandView
  | ShellTaskView
  | DiffPreviewView
  | WebFetchView
  | TodosView
  | QuestionView
  | SkillView
  | ConfigValidateView
  | MemoryRecallView
  | ContextSearchView
  | TextDocumentView
  | PeerDiscoverView
  | AgentJobsView
  | McpView
  | KeyValueView
  | ErrorView;

export type ParsedToolArgs =
  | { kind: "command"; command: string; timeoutSecs: number | null; background: boolean }
  | { kind: "git"; command: string; maxCount: number | null }
  | { kind: "todos"; items: TodoEntry[] }
  | { kind: "questions"; questions: { header: string; question: string; options: string[]; multiple: boolean }[] }
  | { kind: "fields"; fields: KeyValueField[] };

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function readNumber(data: Record<string, unknown>, key: string): number | null {
  const value = data[key];
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function readString(data: Record<string, unknown>, key: string): string | null {
  const value = data[key];
  return typeof value === "string" ? value : null;
}

function readBool(data: Record<string, unknown>, key: string): boolean | null {
  const value = data[key];
  return typeof value === "boolean" ? value : null;
}

function readStringArray(data: Record<string, unknown>, key: string): string[] {
  const value = data[key];
  if (!Array.isArray(value)) return [];
  return value.filter((item): item is string => typeof item === "string");
}

export function looksLikeDiff(text: string): boolean {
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

export function parseEnvelope(raw: string): ToolEnvelope | null {
  const trimmed = raw.trim();
  if (!trimmed.startsWith("{")) return null;
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return null;
  }
  if (!isRecord(parsed) || typeof parsed.ok !== "boolean" || typeof parsed.tool !== "string") {
    return null;
  }
  const error =
    isRecord(parsed.error) && typeof parsed.error.message === "string"
      ? { message: parsed.error.message }
      : null;
  return {
    ok: parsed.ok,
    tool: parsed.tool,
    data: isRecord(parsed.data) ? parsed.data : null,
    error,
  };
}

function formatScalar(value: unknown): { value: string; multiline?: boolean; mono?: boolean } | null {
  if (value === null || value === undefined) return null;
  if (typeof value === "string") {
    if (value.length === 0) return null;
    return { value, multiline: value.includes("\n") || value.length > 100, mono: true };
  }
  if (typeof value === "number" || typeof value === "boolean") {
    return { value: String(value), mono: true };
  }
  if (Array.isArray(value)) {
    if (value.length === 0) return null;
    if (value.every((item) => typeof item === "string" || typeof item === "number" || typeof item === "boolean")) {
      const joined = value.map(String).join(", ");
      return { value: joined, multiline: joined.length > 100, mono: true };
    }
    return { value: JSON.stringify(value, null, 2), multiline: true, mono: true };
  }
  if (isRecord(value)) {
    const entries = Object.entries(value).filter(([, v]) => v !== null && v !== undefined);
    if (entries.length === 0) return null;
    return { value: JSON.stringify(value, null, 2), multiline: true, mono: true };
  }
  return null;
}

function recordToFields(
  record: Record<string, unknown>,
  skipKeys: Set<string> = new Set(),
): KeyValueField[] {
  const fields: KeyValueField[] = [];
  for (const [key, raw] of Object.entries(record)) {
    if (skipKeys.has(key)) continue;
    const formatted = formatScalar(raw);
    if (!formatted) continue;
    fields.push({ key, ...formatted });
  }
  return fields;
}

function parseTodoItems(raw: unknown): TodoEntry[] | null {
  if (!Array.isArray(raw)) return null;
  const items: TodoEntry[] = [];
  for (const entry of raw) {
    if (!isRecord(entry)) return null;
    const id = readString(entry, "id");
    const content = readString(entry, "content");
    const status = readString(entry, "status");
    if (id === null || content === null || status === null) return null;
    items.push({ id, content, status });
  }
  return items;
}

export function formatGitCommand(args: Record<string, unknown>): string | null {
  const action = readString(args, "action")?.trim();
  if (!action) return null;
  const parts = ["git", action];
  if (args.staged === true) parts.push("--cached");
  const ref = readString(args, "ref")?.trim();
  if (ref) parts.push(ref);
  const path = readString(args, "path")?.trim();
  if (path) parts.push("--", path);
  return parts.join(" ");
}

export function parseToolArgs(
  toolName: string,
  args: Record<string, unknown> | null,
): ParsedToolArgs | null {
  if (!args) return null;
  if (toolName === "shell__exec") {
    const command = readString(args, "command")?.trim();
    if (!command) return null;
    return {
      kind: "command",
      command,
      timeoutSecs: readNumber(args, "timeout_secs"),
      background: args.background === true,
    };
  }
  if (toolName === "git") {
    const command = formatGitCommand(args);
    if (!command) return null;
    return {
      kind: "git",
      command,
      maxCount: readNumber(args, "max_count"),
    };
  }
  if (toolName === "workflow__todos") {
    const items = parseTodoItems(args.items);
    if (items) return { kind: "todos", items };
  }
  if (toolName === "question" && Array.isArray(args.questions)) {
    const questions: { header: string; question: string; options: string[]; multiple: boolean }[] =
      [];
    for (const item of args.questions) {
      if (!isRecord(item)) continue;
      const header = readString(item, "header") ?? "";
      const question = readString(item, "question") ?? "";
      const options = Array.isArray(item.options)
        ? item.options
            .map((opt) => (isRecord(opt) ? readString(opt, "label") : null))
            .filter((label): label is string => Boolean(label))
        : [];
      questions.push({
        header,
        question,
        options,
        multiple: item.multiple === true,
      });
    }
    if (questions.length > 0) {
      return { kind: "questions", questions };
    }
  }
  const fields = recordToFields(args, new Set(["title"]));
  if (fields.length === 0) return null;
  return { kind: "fields", fields };
}

function readSearchMeta(data: Record<string, unknown>): SearchMeta {
  return {
    pattern: readString(data, "pattern"),
    root: readString(data, "path"),
    truncated: data.truncated === true,
    folded: data.folded === true,
    localPath: readString(data, "local_path"),
    stderr: readString(data, "stderr")?.trim() || null,
  };
}

function parseReadView(data: Record<string, unknown>): ReadView | MediaView | null {
  const path = readString(data, "path");
  const mediaKind = readString(data, "kind");
  if (path !== null && (mediaKind === "image" || mediaKind === "pdf")) {
    return {
      kind: "media",
      path,
      mediaKind,
      mime: readString(data, "mime"),
      bytes: readNumber(data, "bytes"),
    };
  }
  const content = readString(data, "content");
  const startLine = readNumber(data, "start_line") ?? readNumber(data, "offset");
  if (path === null || content === null || startLine === null) return null;
  return {
    kind: "read",
    path,
    content,
    startLine,
    endLine: readNumber(data, "end_line"),
    linesRead: readNumber(data, "lines_read") ?? 0,
    hasMore: data.has_more === true,
    nextOffset: readNumber(data, "next_offset"),
    truncated: data.truncated === true,
    contentBytes: readNumber(data, "content_bytes"),
  };
}

function parseListView(data: Record<string, unknown>): ListView | null {
  const rawEntries = data.entries;
  if (!Array.isArray(rawEntries)) return null;
  const entries: ListEntry[] = [];
  for (const item of rawEntries) {
    if (!isRecord(item)) return null;
    const name = readString(item, "name");
    const path = readString(item, "path") ?? name;
    const kind = readString(item, "kind") ?? "file";
    if (name === null || path === null) return null;
    entries.push({
      name,
      path,
      kind,
      bytes: readNumber(item, "bytes"),
    });
  }
  return {
    kind: "list",
    entries,
    total: readNumber(data, "total") ?? entries.length,
    returned: readNumber(data, "returned") ?? entries.length,
    truncated: data.truncated === true,
    nextOffset: readNumber(data, "next_offset"),
  };
}

function parseMatchesView(data: Record<string, unknown>, meta: SearchMeta): MatchesView | null {
  const rawMatches = data.matches;
  if (!Array.isArray(rawMatches)) return null;
  const matches: SearchMatch[] = [];
  for (const item of rawMatches) {
    if (!isRecord(item)) return null;
    const path = readString(item, "path");
    const line = readNumber(item, "line");
    const text = readString(item, "text");
    if (path === null || line === null || text === null) return null;
    matches.push({
      path,
      line,
      text,
      isContext: item.is_context === true,
    });
  }
  return {
    kind: "matches",
    ...meta,
    matches,
    totalMatches: readNumber(data, "total_matches") ?? matches.filter((m) => !m.isContext).length,
    files: readNumber(data, "files") ?? new Set(matches.map((m) => m.path)).size,
  };
}

function parseFilesView(data: Record<string, unknown>, meta: SearchMeta): FilesView | null {
  const rawPaths = data.file_paths;
  if (!Array.isArray(rawPaths) || rawPaths.some((item) => typeof item !== "string")) {
    return null;
  }
  return {
    kind: "files",
    ...meta,
    paths: rawPaths as string[],
    files: readNumber(data, "files") ?? rawPaths.length,
  };
}

function parseCountsView(data: Record<string, unknown>, meta: SearchMeta): CountsView | null {
  const rawCounts = data.counts;
  if (!Array.isArray(rawCounts)) return null;
  const counts: { path: string; count: number }[] = [];
  for (const item of rawCounts) {
    if (!isRecord(item)) return null;
    const path = readString(item, "path");
    const count = readNumber(item, "count");
    if (path === null || count === null) return null;
    counts.push({ path, count });
  }
  return {
    kind: "counts",
    ...meta,
    counts,
    files: readNumber(data, "files") ?? counts.length,
    totalMatches: readNumber(data, "total_matches") ?? 0,
  };
}

function parseSearchView(data: Record<string, unknown>): SearchView | null {
  const meta = readSearchMeta(data);
  return parseMatchesView(data, meta) ?? parseFilesView(data, meta) ?? parseCountsView(data, meta);
}

function readStream(data: Record<string, unknown>, key: "stdout" | "stderr"): CommandStream {
  return {
    text: readString(data, key) ?? "",
    truncated: data[`${key}_truncated`] === true,
    folded: data[`${key}_folded`] === true,
    localPath: readString(data, `${key}_local_path`),
  };
}

function parseCommandView(data: Record<string, unknown>): CommandView | null {
  const stateRaw = readString(data, "state");
  const errorReason = readString(data, "error");
  const hasStreams = typeof data.stdout === "string" || typeof data.stderr === "string";
  if (stateRaw === "background") {
    return {
      kind: "command",
      state: "background",
      command: readString(data, "command"),
      shell: readString(data, "shell"),
      exitCode: null,
      success: null,
      reason: null,
      taskId: readString(data, "task_id"),
      outputPath: readString(data, "output_path"),
      outputBytes: readNumber(data, "output_bytes"),
      preview: readString(data, "preview"),
      note: readString(data, "note"),
      stdout: { text: "", truncated: false, folded: false, localPath: null },
      stderr: { text: "", truncated: false, folded: false, localPath: null },
    };
  }
  if (stateRaw === "killed") {
    return {
      kind: "command",
      state: "killed",
      command: readString(data, "command"),
      shell: readString(data, "shell"),
      exitCode: null,
      success: false,
      reason: readString(data, "reason"),
      taskId: null,
      outputPath: null,
      outputBytes: null,
      preview: null,
      note: null,
      stdout: readStream(data, "stdout"),
      stderr: readStream(data, "stderr"),
    };
  }
  if (errorReason && !hasStreams) {
    return {
      kind: "command",
      state: "timeout",
      command: readString(data, "command"),
      shell: readString(data, "shell"),
      exitCode: null,
      success: false,
      reason: errorReason,
      taskId: null,
      outputPath: null,
      outputBytes: null,
      preview: null,
      note: null,
      stdout: { text: "", truncated: false, folded: false, localPath: null },
      stderr: { text: "", truncated: false, folded: false, localPath: null },
    };
  }
  if (stateRaw === "exited" || hasStreams || typeof data.success === "boolean") {
    return {
      kind: "command",
      state: "exited",
      command: readString(data, "command"),
      shell: readString(data, "shell"),
      exitCode: readNumber(data, "status"),
      success: readBool(data, "success"),
      reason: null,
      taskId: null,
      outputPath: null,
      outputBytes: null,
      preview: null,
      note: null,
      stdout: readStream(data, "stdout"),
      stderr: readStream(data, "stderr"),
    };
  }
  return null;
}

function parseShellTaskView(data: Record<string, unknown>): ShellTaskView | null {
  const taskId = readString(data, "task_id");
  const state = readString(data, "state");
  const text = readString(data, "text");
  if (!taskId || !state || text === null) return null;
  return {
    kind: "shell_task",
    taskId,
    state,
    exitCode: readNumber(data, "exit_code"),
    reason: readString(data, "reason"),
    windowStart: readNumber(data, "window_start") ?? 0,
    nextOffset: readNumber(data, "next_offset") ?? 0,
    totalBytes: readNumber(data, "total_bytes") ?? 0,
    outputPath: readString(data, "output_path"),
    text,
  };
}

function parseAstSearchView(data: Record<string, unknown>): MatchesView | null {
  const rawMatches = data.matches;
  if (!Array.isArray(rawMatches)) return null;
  const matches: SearchMatch[] = [];
  for (const item of rawMatches) {
    if (!isRecord(item)) continue;
    const file = readString(item, "file");
    const text = readString(item, "lines") ?? readString(item, "text");
    if (!file || text === null) continue;
    const range = isRecord(item.range) ? item.range : null;
    const start = range && isRecord(range.start) ? range.start : null;
    const zeroBasedLine = start ? readNumber(start, "line") : null;
    matches.push({
      path: file,
      line: zeroBasedLine !== null ? zeroBasedLine + 1 : 1,
      text: text.replace(/\n$/, ""),
      isContext: false,
    });
  }
  const files = new Set(matches.map((m) => m.path)).size;
  return {
    kind: "matches",
    pattern: readString(data, "pattern"),
    root: readString(data, "path"),
    truncated: data.truncated === true,
    folded: false,
    localPath: null,
    stderr: readString(data, "stderr")?.trim() || null,
    matches,
    totalMatches: readNumber(data, "match_count") ?? matches.length,
    files,
  };
}

function parseAstReplacePreviewView(data: Record<string, unknown>): DiffPreviewView | null {
  const diff = readString(data, "diff_preview");
  if (diff === null) return null;
  return {
    kind: "diff_preview",
    path: readString(data, "path"),
    language: readString(data, "language"),
    pattern: readString(data, "pattern"),
    rewrite: readString(data, "rewrite"),
    diff,
    truncated: data.diff_preview_truncated === true,
    stderr: readString(data, "stderr")?.trim() || null,
    note: readString(data, "note"),
  };
}

function parseWebFetchView(data: Record<string, unknown>): WebFetchView | null {
  const finalUrl = readString(data, "final_url") ?? readString(data, "requested_url");
  const status = readNumber(data, "status");
  const content = readString(data, "content");
  if (!finalUrl || status === null || content === null) return null;
  const redirects: { status: number | null; from: string; to: string }[] = [];
  if (Array.isArray(data.redirects)) {
    for (const item of data.redirects) {
      if (!isRecord(item)) continue;
      const from = readString(item, "from");
      const to = readString(item, "to");
      if (from && to) {
        redirects.push({ status: readNumber(item, "status"), from, to });
      }
    }
  }
  return {
    kind: "web_fetch",
    requestedUrl: readString(data, "requested_url"),
    finalUrl,
    status,
    contentType: readString(data, "content_type"),
    contentBytes: readNumber(data, "content_bytes"),
    truncated: data.truncated === true,
    folded: data.folded === true,
    localPath: readString(data, "local_path"),
    redirects,
    content,
  };
}

function parseQuestionView(
  data: Record<string, unknown>,
  args: Record<string, unknown> | null,
): QuestionView | null {
  const rawAnswers = data.answers;
  const message = readString(data, "message");
  if (!Array.isArray(rawAnswers) && !message) return null;
  const questions = Array.isArray(args?.questions) ? args.questions : [];
  const pairs: QuestionAnswerPair[] = [];
  if (Array.isArray(rawAnswers)) {
    rawAnswers.forEach((answerList, index) => {
      const answers = Array.isArray(answerList)
        ? answerList.filter((item): item is string => typeof item === "string")
        : [];
      const q = isRecord(questions[index]) ? (questions[index] as Record<string, unknown>) : null;
      pairs.push({
        header: q ? readString(q, "header") : null,
        question: q ? readString(q, "question") : null,
        answers,
      });
    });
  }
  return { kind: "question", pairs, message };
}

function parseSkillView(data: Record<string, unknown>): SkillView | null {
  const name = readString(data, "name");
  const content = readString(data, "content");
  if (!name || content === null) return null;
  return {
    kind: "skill",
    name,
    description: readString(data, "description"),
    location: readString(data, "location"),
    path: readString(data, "path"),
    files: readStringArray(data, "files"),
    content,
  };
}

function parseConfigValidateView(data: Record<string, unknown>): ConfigValidateView | null {
  const valid = readBool(data, "valid");
  const path = readString(data, "path");
  if (valid === null || !path) return null;
  return {
    kind: "config_validate",
    valid,
    path,
    error: readString(data, "error"),
    activeRoute: readString(data, "active_route"),
    permissionMode: readString(data, "permission_mode"),
    providers: readStringArray(data, "providers"),
    mcpServers: readStringArray(data, "mcp_servers"),
  };
}

function parseMemoryRecallView(data: Record<string, unknown>): MemoryRecallView | null {
  if (!Array.isArray(data.memories)) return null;
  const memories: MemoryItemView[] = [];
  for (const item of data.memories) {
    if (!isRecord(item)) continue;
    const id = readString(item, "id");
    const title = readString(item, "title") ?? "";
    const summary = readString(item, "summary") ?? "";
    if (!id) continue;
    memories.push({
      id,
      kind: readString(item, "kind") ?? "",
      status: readString(item, "status") ?? "",
      title,
      summary,
      paths: readStringArray(item, "paths"),
    });
  }
  const status = isRecord(data.status) ? data.status : null;
  return {
    kind: "memory_recall",
    memories,
    activeMemories: status ? readNumber(status, "active_memories") : null,
  };
}

function parseContextSearchView(data: Record<string, unknown>): ContextSearchView | null {
  if (!Array.isArray(data.results)) return null;
  const results: { id: string; kind: string; preview: string; sourceIds: string[] }[] = [];
  for (const item of data.results) {
    if (!isRecord(item)) continue;
    const id = readString(item, "id");
    const preview = readString(item, "preview");
    if (!id || preview === null) continue;
    results.push({
      id,
      kind: readString(item, "kind") ?? "",
      preview,
      sourceIds: readStringArray(item, "source_ids"),
    });
  }
  return {
    kind: "context_search",
    results,
    total: readNumber(data, "total") ?? results.length,
    nextOffset: readNumber(data, "next_offset"),
  };
}

function parsePeerDiscoverView(data: Record<string, unknown>): PeerDiscoverView | null {
  if (!Array.isArray(data.peers)) return null;
  const peers: PeerEntry[] = [];
  for (const item of data.peers) {
    if (!isRecord(item)) continue;
    const address = isRecord(item.address) ? item.address : null;
    const sessionId = address ? readString(address, "session_id") : null;
    const instanceId = address ? readString(address, "instance_id") : null;
    if (!sessionId || !instanceId) continue;
    peers.push({
      sessionId,
      instanceId,
      workspace: readString(item, "workspace"),
      title: readString(item, "title"),
    });
  }
  return { kind: "peers", peers };
}

function parseAgentJobEntry(record: Record<string, unknown>): AgentJobEntry | null {
  const runId = readString(record, "run_id");
  const status = readString(record, "status");
  if (!runId || !status) return null;
  return {
    runId,
    agentName: readString(record, "agent_name") ?? "",
    status,
    summary: readString(record, "summary"),
    childSessionId: readString(record, "child_session_id"),
    failureKind: readString(record, "failure_kind"),
    background: record.background === true,
    active: record.active === true,
  };
}

function parseAgentJobsView(data: Record<string, unknown>): AgentJobsView | null {
  if (Array.isArray(data.jobs)) {
    const jobs: AgentJobEntry[] = [];
    for (const item of data.jobs) {
      if (!isRecord(item)) continue;
      const entry = parseAgentJobEntry(item);
      if (entry) jobs.push(entry);
    }
    return { kind: "agent_jobs", jobs };
  }
  const single = parseAgentJobEntry(data);
  if (single) return { kind: "agent_jobs", jobs: [single] };
  return null;
}

function parseMcpView(data: Record<string, unknown>): McpView | null {
  const server = readString(data, "server");
  const tool = readString(data, "tool");
  if (!server || !tool || !Array.isArray(data.content)) return null;
  const blocks: McpContentBlock[] = [];
  for (const item of data.content) {
    if (isRecord(item) && item.type === "text" && typeof item.text === "string") {
      blocks.push({ kind: "text", text: item.text });
    } else if (isRecord(item) && typeof item.text === "string") {
      blocks.push({ kind: "text", text: item.text });
    } else if (item !== null && item !== undefined) {
      blocks.push({ kind: "json", text: JSON.stringify(item, null, 2) });
    }
  }
  if (data.structuredContent !== undefined && data.structuredContent !== null) {
    blocks.push({ kind: "json", text: JSON.stringify(data.structuredContent, null, 2) });
  }
  return { kind: "mcp", server, tool, blocks };
}

export function parseToolOutput(
  toolName: string,
  raw: string,
  argsObj?: Record<string, unknown> | null,
): ToolOutputView | null {
  const envelope = parseEnvelope(raw);
  if (!envelope) return null;
  const tool = envelope.tool || toolName;
  if (!envelope.ok) {
    if (!envelope.error) return null;
    const details =
      envelope.data && (tool === "shell__exec" || tool === "git")
        ? parseCommandView(envelope.data)
        : null;
    return { kind: "error", message: envelope.error.message, details };
  }
  const data = envelope.data;
  if (!data) return null;

  switch (tool) {
    case "fs__read":
      return parseReadView(data);
    case "fs__list":
      return parseListView(data);
    case "search__rg":
      return parseSearchView(data);
    case "shell__exec":
    case "git":
      return parseCommandView(data);
    case "shell__output":
    case "shell__wait":
      return parseShellTaskView(data);
    case "code__ast_search":
      return parseAstSearchView(data);
    case "code__ast_replace_preview":
      return parseAstReplacePreviewView(data);
    case "web__fetch":
      return parseWebFetchView(data);
    case "workflow__todos": {
      const items = parseTodoItems(data.items);
      return items ? { kind: "todos", items } : null;
    }
    case "question":
      return parseQuestionView(data, argsObj ?? null);
    case "skill":
      return parseSkillView(data);
    case "skill__resource_list": {
      const files = readStringArray(data, "files");
      return {
        kind: "files",
        pattern: null,
        root: readString(data, "name"),
        truncated: false,
        folded: false,
        localPath: null,
        stderr: null,
        paths: files,
        files: files.length,
      };
    }
    case "skill__resource_read": {
      const content = readString(data, "content");
      const name = readString(data, "name");
      const path = readString(data, "path");
      if (content === null || !path) return null;
      const lines = content ? content.replace(/\n$/, "").split("\n").length : 0;
      return {
        kind: "read",
        path: name ? `${name}/${path}` : path,
        content,
        startLine: 1,
        endLine: lines > 0 ? lines : null,
        linesRead: lines,
        hasMore: false,
        nextOffset: null,
        truncated: false,
        contentBytes: null,
      };
    }
    case "config__validate":
      return parseConfigValidateView(data);
    case "memory__recall":
      return parseMemoryRecallView(data);
    case "context__search":
      return parseContextSearchView(data);
    case "context__expand": {
      const content = readString(data, "content");
      if (content === null) return null;
      const totalChars = readNumber(data, "total_chars");
      const nextOffset = readNumber(data, "next_offset");
      return {
        kind: "text",
        title: readString(data, "id"),
        badge: readString(data, "kind"),
        meta: totalChars !== null ? `${totalChars} chars` : null,
        content,
        note: nextOffset !== null ? `next_offset=${nextOffset}` : null,
      };
    }
    case "peer__discover":
      return parsePeerDiscoverView(data);
    case "util__echo": {
      const result = readString(data, "result");
      if (result === null) return null;
      return {
        kind: "text",
        title: null,
        badge: null,
        meta: null,
        content: result,
        note: null,
      };
    }
    default:
      break;
  }

  if (tool.startsWith("agent__")) {
    const agentView = parseAgentJobsView(data);
    if (agentView) return agentView;
  }

  const mcpView = parseMcpView(data);
  if (mcpView) return mcpView;

  const fields = recordToFields(data);
  if (fields.length > 0) {
    return { kind: "fields", fields };
  }
  return null;
}
