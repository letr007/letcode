import { For, Match, Show, Switch, createEffect, createMemo, createSignal, type JSX } from "solid-js";
import { t } from "../i18n";
import { copyText } from "../clipboard";

const RAW_PREVIEW_LIMIT = 20 * 1024;
const FORMAT_ROW_LIMIT = 400;

interface ToolEnvelope {
  ok: boolean;
  tool: string;
  data: Record<string, unknown> | null;
  error: { message: string } | null;
}

interface ReadView {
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

interface SearchMatch {
  path: string;
  line: number;
  text: string;
  isContext: boolean;
}

interface SearchMeta {
  pattern: string | null;
  root: string | null;
  truncated: boolean;
  folded: boolean;
  localPath: string | null;
  stderr: string | null;
}

interface MatchesView extends SearchMeta {
  kind: "matches";
  matches: SearchMatch[];
  totalMatches: number;
  files: number;
}

interface FilesView extends SearchMeta {
  kind: "files";
  paths: string[];
  files: number;
}

interface CountsView extends SearchMeta {
  kind: "counts";
  counts: { path: string; count: number }[];
  files: number;
  totalMatches: number;
}

type SearchView = MatchesView | FilesView | CountsView;
type OutputView = ReadView | SearchView;

interface ErrorView {
  kind: "error";
  message: string;
}

type FormattedView = OutputView | ErrorView;

function isRecord(value: unknown): value is Record<string, unknown> {
  return Boolean(value) && typeof value === "object" && !Array.isArray(value);
}

function parseEnvelope(raw: string): ToolEnvelope | null {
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
  const error = isRecord(parsed.error) && typeof parsed.error.message === "string"
    ? { message: parsed.error.message }
    : null;
  return {
    ok: parsed.ok,
    tool: parsed.tool,
    data: isRecord(parsed.data) ? parsed.data : null,
    error,
  };
}

function readNumber(data: Record<string, unknown>, key: string): number | null {
  const value = data[key];
  return typeof value === "number" && Number.isFinite(value) ? value : null;
}

function readString(data: Record<string, unknown>, key: string): string | null {
  const value = data[key];
  return typeof value === "string" ? value : null;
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

function parseReadView(data: Record<string, unknown>): ReadView | null {
  const path = readString(data, "path");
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
  return (
    parseMatchesView(data, meta) ?? parseFilesView(data, meta) ?? parseCountsView(data, meta)
  );
}

function parseView(toolName: string, raw: string): FormattedView | null {
  const envelope = parseEnvelope(raw);
  if (!envelope) return null;
  const tool = envelope.tool || toolName;
  if (tool !== "fs__read" && tool !== "search__rg") return null;
  if (!envelope.ok) {
    if (!envelope.error) return null;
    return { kind: "error", message: envelope.error.message };
  }
  if (!envelope.data) return null;
  if (tool === "fs__read") return parseReadView(envelope.data);
  return parseSearchView(envelope.data);
}

function splitLines(text: string): string[] {
  if (!text) return [];
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function noteText(view: SearchView, key: "truncated" | "folded"): string | null {
  if (key === "truncated" && !view.truncated) return null;
  if (key === "folded" && (!view.folded || !view.localPath)) return null;
  return t(key === "truncated" ? "tool.search.truncated" : "tool.search.folded", {
    path: view.localPath ?? "",
  });
}

function MetaNote(props: { tone?: "warn" | "muted"; children: string }) {
  return (
    <div
      data-testid="tool-output-note"
      class={`mt-1.5 break-all font-mono text-[10.5px] ${
        props.tone === "warn" ? "text-[var(--warn)]" : "text-[var(--text-muted)]"
      }`}
    >
      {props.children}
    </div>
  );
}

function ReadRows(props: { view: ReadView; showAll: boolean; onExpand: () => void }) {
  const lines = createMemo(() => splitLines(props.view.content));
  const visible = createMemo(() =>
    props.showAll ? lines() : lines().slice(0, FORMAT_ROW_LIMIT),
  );
  return (
    <>
      <div class="max-h-80 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1.5 font-mono text-[11.5px] leading-relaxed">
        <For each={visible()}>
          {(line, index) => (
            <div class="flex min-w-max">
              <span class="w-11 shrink-0 select-none px-1.5 text-right text-[10px] text-[var(--text-muted)]">
                {props.view.startLine + index()}
              </span>
              <span data-testid="tool-read-line" class="whitespace-pre px-2 text-[var(--text-secondary)]">
                {line || " "}
              </span>
            </div>
          )}
        </For>
        <Show when={visible().length < lines().length}>
          <button
            type="button"
            onClick={props.onExpand}
            class="sticky bottom-0 flex w-full items-center justify-center border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
          >
            {t("tool.output.expand", { count: lines().length })}
          </button>
        </Show>
      </div>
      <Show when={props.view.hasMore && props.view.nextOffset !== null}>
        <MetaNote tone="warn">
          {t("tool.read.more", { offset: props.view.nextOffset ?? 0 })}
        </MetaNote>
      </Show>
      <Show when={props.view.truncated && !props.view.hasMore}>
        <MetaNote tone="warn">
          {t("tool.read.byteTruncated", {
            bytes: formatBytes(props.view.contentBytes ?? 0),
          })}
        </MetaNote>
      </Show>
    </>
  );
}

function ReadView(props: { view: ReadView }) {
  const [showAll, setShowAll] = createSignal(false);
  const range = createMemo(() => {
    const end = props.view.endLine ?? props.view.startLine + props.view.linesRead - 1;
    return `${props.view.startLine}–${end}`;
  });
  return (
    <div data-testid="tool-output-formatted">
      <div class="mb-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px]">
        <span class="truncate font-mono text-[var(--text-secondary)]" title={props.view.path}>
          {props.view.path}
        </span>
        <span class="text-[var(--text-muted)]">
          {props.view.linesRead > 0
            ? t("tool.read.summary", { range: range(), lines: props.view.linesRead })
            : t("tool.read.empty")}
        </span>
      </div>
      <ReadRows view={props.view} showAll={showAll()} onExpand={() => setShowAll(true)} />
    </div>
  );
}

type SearchRow =
  | { kind: "file"; path: string; count: number }
  | { kind: "match"; match: SearchMatch };

function MatchesBody(props: { view: MatchesView }) {
  const [showAll, setShowAll] = createSignal(false);
  const rows = createMemo<SearchRow[]>(() => {
    const groups = new Map<string, SearchRow[]>();
    const counts = new Map<string, number>();
    for (const match of props.view.matches) {
      const list = groups.get(match.path) ?? [];
      list.push({ kind: "match", match });
      groups.set(match.path, list);
      if (!match.isContext) counts.set(match.path, (counts.get(match.path) ?? 0) + 1);
    }
    const flat: SearchRow[] = [];
    for (const [path, list] of groups) {
      flat.push({ kind: "file", path, count: counts.get(path) ?? 0 });
      flat.push(...list);
    }
    return flat;
  });
  const visible = createMemo(() =>
    showAll() ? rows() : rows().slice(0, FORMAT_ROW_LIMIT),
  );
  return (
    <>
      <Show
        when={props.view.matches.length > 0}
        fallback={
          <div
            data-testid="tool-search-none"
            class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]"
          >
            {t("tool.search.none")}
          </div>
        }
      >
        <div class="max-h-80 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1 font-mono text-[11.5px] leading-relaxed">
          <For each={visible()}>
            {(row) => (
              <Switch>
                <Match when={row.kind === "file" && row}>
                  {(file) => (
                    <div
                      data-testid="tool-search-file"
                      class="sticky top-0 flex min-w-max items-center gap-2 bg-[var(--bg-code-header)] px-2.5 py-1 text-[11px] text-[var(--text-secondary)]"
                    >
                      <span class="truncate">{file().path}</span>
                      <span class="shrink-0 text-[10px] text-[var(--text-muted)]">
                        {t("tool.search.fileCount", { count: file().count })}
                      </span>
                    </div>
                  )}
                </Match>
                <Match when={row.kind === "match" && row}>
                  {(entry) => (
                    <div class="flex min-w-max">
                      <span class="w-11 shrink-0 select-none px-1.5 text-right text-[10px] text-[var(--text-muted)]">
                        {entry().match.line}
                      </span>
                      <span
                        data-testid={entry().match.isContext ? "tool-search-context" : "tool-search-match"}
                        class={`whitespace-pre px-2 ${
                          entry().match.isContext
                            ? "text-[var(--text-muted)]"
                            : "text-[var(--text-secondary)]"
                        }`}
                      >
                        {entry().match.text || " "}
                      </span>
                    </div>
                  )}
                </Match>
              </Switch>
            )}
          </For>
        </div>
        <Show when={visible().length < rows().length}>
          <button
            type="button"
            onClick={() => setShowAll(true)}
            class="mt-1.5 w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
          >
            {t("tool.output.expand", { count: rows().length })}
          </button>
        </Show>
      </Show>
    </>
  );
}

function SearchSummary(props: { view: SearchView }) {
  const summary = createMemo(() => {
    if (props.view.kind === "matches") {
      return t("tool.search.summary", {
        matches: props.view.totalMatches,
        files: props.view.files,
      });
    }
    if (props.view.kind === "files") {
      return t("tool.search.filesSummary", { files: props.view.files });
    }
    return t("tool.search.countSummary", {
      files: props.view.files,
      matches: props.view.totalMatches,
    });
  });
  return (
    <div
      data-testid="tool-output-meta"
      class="mb-1.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-[11px] text-[var(--text-muted)]"
    >
      <Show when={props.view.pattern}>
        {(pattern) => (
          <span class="truncate font-mono text-[var(--text-secondary)]" title={pattern()}>
            {pattern()}
          </span>
        )}
      </Show>
      <Show when={props.view.root}>
        {(root) => <span class="truncate font-mono">{root()}</span>}
      </Show>
      <span>{summary()}</span>
    </div>
  );
}

function SearchView(props: { view: SearchView }) {
  const [showAll, setShowAll] = createSignal(false);
  const entries = createMemo(() => {
    const view = props.view;
    return view.kind === "files"
      ? view.paths.map((path) => ({ path, count: null }))
      : view.kind === "counts" ? view.counts : [];
  });
  const visibleEntries = createMemo(() => showAll() ? entries() : entries().slice(0, FORMAT_ROW_LIMIT));
  return (
    <div data-testid="tool-output-formatted">
      <SearchSummary view={props.view} />
      <Show when={props.view.kind === "matches" && props.view}>
        {(view) => <MatchesBody view={view()} />}
      </Show>
      <Show when={props.view.kind !== "matches"}>
        <div class="max-h-80 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1 font-mono text-[11.5px] leading-relaxed">
          <Show when={entries().length > 0} fallback={
            <div data-testid="tool-search-none" class="px-2.5 py-1 text-[var(--text-muted)]">{t("tool.search.none")}</div>
          }>
            <For each={visibleEntries()}>
              {(entry) => (
                <div data-testid={entry.count === null ? "tool-search-file-path" : "tool-search-count"} class="flex min-w-max py-0.5">
                  <Show when={entry.count !== null}>
                    <span class="w-11 shrink-0 select-none px-1.5 text-right text-[10px] text-[var(--text-muted)]">{entry.count}</span>
                  </Show>
                  <span class="whitespace-pre px-2.5 text-[var(--text-secondary)]">{entry.path}</span>
                </div>
              )}
            </For>
            <Show when={visibleEntries().length < entries().length}>
              <button type="button" onClick={() => setShowAll(true)} class="sticky bottom-0 w-full border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)]">
                {t("tool.output.expand", { count: entries().length })}
              </button>
            </Show>
          </Show>
        </div>
      </Show>
      <Show when={noteText(props.view, "truncated")}>
        {(note) => <MetaNote tone="warn">{note()}</MetaNote>}
      </Show>
      <Show when={noteText(props.view, "folded")}>
        {(note) => <MetaNote>{note()}</MetaNote>}
      </Show>
      <Show when={props.view.stderr}>
        {(stderr) => <MetaNote tone="warn">{stderr()}</MetaNote>}
      </Show>
    </div>
  );
}

function ErrorView(props: { message: string }) {
  return (
    <div
      data-testid="tool-output-error"
      class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 font-mono text-[11.5px] leading-relaxed text-[var(--danger)]"
    >
      {props.message}
    </div>
  );
}

export function ToolOutput(props: { toolName: string; output: string; diff?: (text: string) => JSX.Element }) {
  const [mode, setMode] = createSignal<"formatted" | "raw">("formatted");
  const [showFull, setShowFull] = createSignal(false);
  const [copied, setCopied] = createSignal(false);

  const view = createMemo(() => parseView(props.toolName, props.output));
  const rawVisible = createMemo(() =>
    showFull() || props.output.length <= RAW_PREVIEW_LIMIT
      ? props.output
      : props.output.slice(0, RAW_PREVIEW_LIMIT),
  );
  const rawTruncated = createMemo(
    () => !showFull() && props.output.length > RAW_PREVIEW_LIMIT,
  );

  createEffect(() => {
    props.toolName;
    setMode("formatted");
    setShowFull(false);
    setCopied(false);
  });

  function copy() {
    if (!props.output) return;
    void copyText(props.output).then((copied) => {
      if (!copied) return;
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1600);
    });
  }

  return (
    <div data-testid="tool-output">
      <div class="mb-1.5 flex flex-wrap items-center justify-between gap-2 text-[11px] font-medium text-[var(--text-muted)]">
        <div class="flex items-center gap-2">
          <span>{t("tool.output")}</span>
          <Show when={props.output.length > RAW_PREVIEW_LIMIT}>
            <span class="font-mono text-[10.5px]">
              {formatBytes(props.output.length)}
            </span>
          </Show>
        </div>
        <div class="flex items-center gap-1.5">
          <Show when={view()}>
            <div class="flex overflow-hidden rounded border border-[var(--border-subtle)]">
              <button
                type="button"
                data-testid="tool-output-formatted-toggle"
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
                data-testid="tool-output-raw-toggle"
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
          <button
            type="button"
            onClick={copy}
            class={`press-scale rounded px-1.5 py-0.5 text-[11px] transition ${
              copied()
                ? "text-[var(--ok)]"
                : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            }`}
          >
            {copied() ? t("messages.copied") : t("messages.copy")}
          </button>
        </div>
      </div>

      <Show when={mode() === "raw" || !view()}>
        <Show when={props.diff} fallback={
        <pre
          data-testid="tool-output-raw"
          class="max-h-80 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]"
        >
          {rawVisible()}
        </pre>
        }>{(render) => render()(rawVisible())}</Show>
        <Show when={rawTruncated()}>
          <button
            type="button"
            onClick={() => setShowFull(true)}
            class="press-scale mt-2 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11.5px] font-medium text-[var(--accent)] hover:border-[var(--accent-border)]"
          >
            {t("tool.showFull", { kb: Math.round(props.output.length / 1024) })}
          </button>
        </Show>
      </Show>

      <Show when={mode() === "formatted" && view()}>
        {(formatted) => (
          <Switch>
            <Match when={formatted().kind === "read" && formatted()}>
              {(read) => <ReadView view={read() as ReadView} />}
            </Match>
            <Match when={formatted().kind === "error" && formatted()}>
              {(error) => <ErrorView message={(error() as ErrorView).message} />}
            </Match>
            <Match when={formatted().kind !== "read" && formatted().kind !== "error"}>
              <SearchView view={formatted() as SearchView} />
            </Match>
          </Switch>
        )}
      </Show>
    </div>
  );
}
