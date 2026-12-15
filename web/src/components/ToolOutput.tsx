import { For, Match, Show, Switch, createEffect, createMemo, createSignal, type JSX } from "solid-js";
import { t } from "../i18n";
import { copyText } from "../clipboard";
import {
  type AgentJobsView,
  type CommandStream,
  type CommandView,
  type ConfigValidateView,
  type ContextSearchView,
  type DiffPreviewView,
  type ErrorView,
  type KeyValueField,
  type ListView,
  type MatchesView,
  type McpView,
  type MediaView,
  type MemoryRecallView,
  type PeerDiscoverView,
  type QuestionView,
  type ReadView,
  type SearchMatch,
  type SearchView,
  type ShellTaskView,
  type SkillView,
  type TextDocumentView,
  type TodoEntry,
  type TodosView,
  type WebFetchView,
  looksLikeDiff,
  parseToolOutput,
} from "./toolFormat";

const RAW_PREVIEW_LIMIT = 20 * 1024;
const FORMAT_ROW_LIMIT = 400;
const TEXT_PREVIEW_LIMIT = 20 * 1024;

function splitLines(text: string): string[] {
  if (!text) return [];
  const lines = text.split("\n");
  if (lines[lines.length - 1] === "") lines.pop();
  return lines;
}

export function formatBytes(bytes: number): string {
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

function Badge(props: { tone?: "ok" | "danger" | "warn" | "accent" | "muted"; children: string }) {
  const toneClass = () => {
    switch (props.tone) {
      case "ok":
        return "border-[var(--ok)]/30 bg-[var(--ok)]/10 text-[var(--ok)]";
      case "danger":
        return "border-[var(--danger)]/30 bg-[var(--danger)]/10 text-[var(--danger)]";
      case "warn":
        return "border-[var(--warn)]/30 bg-[var(--warn)]/10 text-[var(--warn)]";
      case "accent":
        return "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]";
      default:
        return "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-muted)]";
    }
  };
  return (
    <span class={`inline-flex items-center rounded border px-1.5 py-0.5 font-mono text-[10.5px] leading-none ${toneClass()}`}>
      {props.children}
    </span>
  );
}

function ScrollableText(props: { text: string; tone?: "default" | "warn" | "danger" }) {
  const [showAll, setShowAll] = createSignal(false);
  const visible = createMemo(() =>
    showAll() || props.text.length <= TEXT_PREVIEW_LIMIT
      ? props.text
      : props.text.slice(0, TEXT_PREVIEW_LIMIT),
  );
  const clipped = createMemo(() => !showAll() && props.text.length > TEXT_PREVIEW_LIMIT);
  const textClass = () => {
    if (props.tone === "danger") return "text-[var(--danger)]";
    if (props.tone === "warn") return "text-[var(--warn)]";
    return "text-[var(--text-secondary)]";
  };

  return (
    <>
      <pre
        class={`max-h-80 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed ${textClass()}`}
      >
        {visible()}
      </pre>
      <Show when={clipped()}>
        <button
          type="button"
          onClick={() => setShowAll(true)}
          class="press-scale mt-1.5 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] font-medium text-[var(--accent)] hover:border-[var(--accent-border)]"
        >
          {t("tool.showFull", { kb: Math.round(props.text.length / 1024) })}
        </button>
      </Show>
    </>
  );
}

export function FieldsList(props: { fields: KeyValueField[] }) {
  return (
    <div class="space-y-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 text-[11.5px]">
      <For each={props.fields}>
        {(field) => (
          <Show
            when={field.multiline}
            fallback={
              <div class="flex items-baseline gap-2.5">
                <span class="shrink-0 font-mono text-[11px] text-[var(--text-muted)]">
                  {field.key}
                </span>
                <span
                  class={`min-w-0 break-all text-[var(--text-secondary)] ${
                    field.mono !== false ? "font-mono" : ""
                  }`}
                >
                  {field.value}
                </span>
              </div>
            }
          >
            <div class="space-y-1">
              <div class="font-mono text-[11px] text-[var(--text-muted)]">{field.key}</div>
              <pre class="max-h-48 overflow-auto whitespace-pre-wrap break-words rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2 font-mono text-[11px] leading-relaxed text-[var(--text-secondary)]">
                {field.value}
              </pre>
            </div>
          </Show>
        )}
      </For>
    </div>
  );
}

function TodoStatusDot(props: { status: string }) {
  switch (props.status) {
    case "completed":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" class="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--ok)]">
          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
        </svg>
      );
    case "in_progress":
      return <span class="mt-1.5 h-2 w-2 shrink-0 rounded-full bg-[var(--accent)]" />;
    case "blocked":
      return <span class="mt-1.5 h-2 w-2 shrink-0 rounded-full bg-[var(--warn)]" />;
    case "cancelled":
      return <span class="mt-1.5 h-2 w-2 shrink-0 rounded-full bg-[var(--text-muted)] opacity-50" />;
    default:
      return <span class="mt-1.5 h-2 w-2 shrink-0 rounded-full border border-[var(--border-strong)]" />;
  }
}

export function TodosList(props: { items: TodoEntry[] }) {
  return (
    <Show
      when={props.items.length > 0}
      fallback={
        <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]">
          {t("tool.todos.empty")}
        </div>
      }
    >
      <div class="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
        <For each={props.items}>
          {(item) => (
            <div class="flex items-start gap-2 px-2.5 py-1.5 text-[11.5px] leading-relaxed">
              <TodoStatusDot status={item.status} />
              <span
                class={`min-w-0 flex-1 break-words ${
                  item.status === "cancelled"
                    ? "text-[var(--text-muted)] line-through"
                    : item.status === "completed"
                      ? "text-[var(--text-muted)]"
                      : "text-[var(--text-secondary)]"
                }`}
              >
                {item.content}
              </span>
              <span class="shrink-0 font-mono text-[10px] text-[var(--text-muted)]">
                {item.status}
              </span>
            </div>
          )}
        </For>
      </div>
    </Show>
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

function ReadViewBlock(props: { view: ReadView }) {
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

function MediaViewBlock(props: { view: MediaView }) {
  return (
    <div
      data-testid="tool-output-formatted"
      class="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-3 py-2 text-[11.5px]"
    >
      <Badge tone="accent">{props.view.mediaKind}</Badge>
      <span class="truncate font-mono text-[var(--text-secondary)]">{props.view.path}</span>
      <Show when={props.view.mime}>{(mime) => <span class="font-mono text-[11px] text-[var(--text-muted)]">{mime()}</span>}</Show>
      <Show when={props.view.bytes !== null}>
        <span class="font-mono text-[11px] text-[var(--text-muted)]">{formatBytes(props.view.bytes ?? 0)}</span>
      </Show>
    </div>
  );
}

function ListViewBlock(props: { view: ListView }) {
  const [showAll, setShowAll] = createSignal(false);
  const visible = createMemo(() =>
    showAll() ? props.view.entries : props.view.entries.slice(0, FORMAT_ROW_LIMIT),
  );
  return (
    <div data-testid="tool-output-formatted">
      <div class="mb-1.5 text-[11px] text-[var(--text-muted)]">
        {props.view.returned < props.view.total
          ? t("tool.list.summary", { returned: props.view.returned, total: props.view.total })
          : t("tool.list.summaryAll", { total: props.view.total })}
      </div>
      <Show
        when={props.view.entries.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]">
            {t("tool.list.empty")}
          </div>
        }
      >
        <div class="max-h-80 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1 font-mono text-[11.5px] leading-relaxed">
          <For each={visible()}>
            {(entry) => (
              <div class="flex items-center justify-between gap-3 px-2.5 py-0.5 hover:bg-[var(--bg-surface-hover)]/40">
                <span
                  class={`truncate ${
                    entry.kind === "dir"
                      ? "font-medium text-[var(--text-primary)]"
                      : "text-[var(--text-secondary)]"
                  }`}
                >
                  {entry.name}
                  {entry.kind === "dir" ? "/" : entry.kind === "symlink" ? "@" : ""}
                </span>
                <span class="shrink-0 text-[10.5px] text-[var(--text-muted)]">
                  {entry.kind === "dir"
                    ? "dir"
                    : entry.bytes !== null
                      ? formatBytes(entry.bytes)
                      : entry.kind}
                </span>
              </div>
            )}
          </For>
          <Show when={visible().length < props.view.entries.length}>
            <button
              type="button"
              onClick={() => setShowAll(true)}
              class="sticky bottom-0 w-full border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
            >
              {t("tool.output.expand", { count: props.view.entries.length })}
            </button>
          </Show>
        </div>
      </Show>
      <Show when={props.view.truncated && props.view.nextOffset !== null}>
        <MetaNote tone="warn">{t("tool.list.more", { offset: props.view.nextOffset ?? 0 })}</MetaNote>
      </Show>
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
  const visible = createMemo(() => (showAll() ? rows() : rows().slice(0, FORMAT_ROW_LIMIT)));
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

function SearchViewBlock(props: { view: SearchView }) {
  const [showAll, setShowAll] = createSignal(false);
  const entries = createMemo(() => {
    const view = props.view;
    return view.kind === "files"
      ? view.paths.map((path) => ({ path, count: null }))
      : view.kind === "counts"
        ? view.counts
        : [];
  });
  const visibleEntries = createMemo(() =>
    showAll() ? entries() : entries().slice(0, FORMAT_ROW_LIMIT),
  );
  return (
    <div data-testid="tool-output-formatted">
      <SearchSummary view={props.view} />
      <Show when={props.view.kind === "matches" && props.view}>
        {(view) => <MatchesBody view={view()} />}
      </Show>
      <Show when={props.view.kind !== "matches"}>
        <div class="max-h-80 overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] py-1 font-mono text-[11.5px] leading-relaxed">
          <Show
            when={entries().length > 0}
            fallback={
              <div data-testid="tool-search-none" class="px-2.5 py-1 text-[var(--text-muted)]">
                {t("tool.search.none")}
              </div>
            }
          >
            <For each={visibleEntries()}>
              {(entry) => (
                <div
                  data-testid={entry.count === null ? "tool-search-file-path" : "tool-search-count"}
                  class="flex min-w-max py-0.5"
                >
                  <Show when={entry.count !== null}>
                    <span class="w-11 shrink-0 select-none px-1.5 text-right text-[10px] text-[var(--text-muted)]">
                      {entry.count}
                    </span>
                  </Show>
                  <span class="whitespace-pre px-2.5 text-[var(--text-secondary)]">
                    {entry.path}
                  </span>
                </div>
              )}
            </For>
            <Show when={visibleEntries().length < entries().length}>
              <button
                type="button"
                onClick={() => setShowAll(true)}
                class="sticky bottom-0 w-full border-t border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
              >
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

function StreamNotes(props: { stream: CommandStream }) {
  return (
    <>
      <Show when={props.stream.folded && props.stream.localPath}>
        <MetaNote>{t("tool.search.folded", { path: props.stream.localPath ?? "" })}</MetaNote>
      </Show>
      <Show when={props.stream.truncated && !props.stream.folded}>
        <MetaNote tone="warn">{t("tool.command.truncated")}</MetaNote>
      </Show>
    </>
  );
}

function CommandViewBlock(props: {
  view: CommandView;
  diff?: (text: string) => JSX.Element;
}) {
  const hasStdout = () => props.view.stdout.text.length > 0;
  const hasStderr = () => props.view.stderr.text.length > 0;
  const stdoutAsDiff = () =>
    Boolean(props.diff) && hasStdout() && looksLikeDiff(props.view.stdout.text.slice(0, TEXT_PREVIEW_LIMIT));

  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
        <Switch>
          <Match when={props.view.state === "background"}>
            <Badge tone="accent">{t("tool.command.background")}</Badge>
          </Match>
          <Match when={props.view.state === "killed"}>
            <Badge tone="warn">{t("tool.command.killed")}</Badge>
          </Match>
          <Match when={props.view.state === "timeout"}>
            <Badge tone="danger">{t("tool.command.timeout")}</Badge>
          </Match>
          <Match when={props.view.exitCode !== null}>
            <Badge tone={props.view.success ? "ok" : "danger"}>
              {t("tool.command.exit", { code: props.view.exitCode ?? 0 })}
            </Badge>
          </Match>
        </Switch>
        <Show when={props.view.taskId}>
          {(id) => <span class="font-mono text-[10.5px] text-[var(--text-muted)]">{id()}</span>}
        </Show>
        <Show when={props.view.outputBytes !== null}>
          <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
            {formatBytes(props.view.outputBytes ?? 0)}
          </span>
        </Show>
        <Show when={props.view.reason}>
          {(reason) => <span class="text-[11px] text-[var(--warn)]">{reason()}</span>}
        </Show>
      </div>

      <Show when={props.view.state === "background"}>
        <Show when={props.view.preview}>
          {(preview) => <ScrollableText text={preview()} />}
        </Show>
        <Show when={props.view.outputPath}>
          {(path) => <MetaNote>{t("tool.command.outputPath", { path: path() })}</MetaNote>}
        </Show>
      </Show>

      <Show when={hasStdout()}>
        <div>
          <Show
            when={stdoutAsDiff() && props.diff}
            fallback={<ScrollableText text={props.view.stdout.text} />}
          >
            {(renderDiff) => renderDiff()(props.view.stdout.text)}
          </Show>
          <StreamNotes stream={props.view.stdout} />
        </div>
      </Show>

      <Show when={hasStderr()}>
        <div>
          <div class="mb-1 font-mono text-[10.5px] text-[var(--warn)]">
            {t("tool.command.stderr")}
          </div>
          <ScrollableText text={props.view.stderr.text} tone="warn" />
          <StreamNotes stream={props.view.stderr} />
        </div>
      </Show>

      <Show when={props.view.state !== "background" && props.view.state !== "timeout" && !hasStdout() && !hasStderr()}>
        <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)]">
          {t("tool.command.noOutput")}
        </div>
      </Show>
    </div>
  );
}

function ShellTaskViewBlock(props: { view: ShellTaskView }) {
  const tone = () =>
    props.view.state === "running"
      ? "accent"
      : props.view.state === "killed"
        ? "warn"
        : props.view.exitCode === 0
          ? "ok"
          : "danger";
  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
        <Badge tone={tone()}>
          {props.view.exitCode !== null
            ? t("tool.command.exit", { code: props.view.exitCode })
            : props.view.state}
        </Badge>
        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">{props.view.taskId}</span>
        <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
          {formatBytes(props.view.nextOffset)} / {formatBytes(props.view.totalBytes)}
        </span>
        <Show when={props.view.reason}>
          {(reason) => <span class="text-[11px] text-[var(--warn)]">{reason()}</span>}
        </Show>
      </div>
      <Show
        when={props.view.text.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)]">
            {t("tool.command.noOutput")}
          </div>
        }
      >
        <ScrollableText text={props.view.text} />
      </Show>
      <Show when={props.view.outputPath}>
        {(path) => <MetaNote>{t("tool.command.outputPath", { path: path() })}</MetaNote>}
      </Show>
    </div>
  );
}

function DiffPreviewViewBlock(props: {
  view: DiffPreviewView;
  diff?: (text: string) => JSX.Element;
}) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px] text-[var(--text-muted)]">
        <Show when={props.view.language}>{(lang) => <Badge>{lang()}</Badge>}</Show>
        <Show when={props.view.path}>
          {(path) => <span class="font-mono text-[var(--text-secondary)]">{path()}</span>}
        </Show>
      </div>
      <Show
        when={props.view.diff.trim().length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)]">
            {t("tool.diff.empty")}
          </div>
        }
      >
        <Show when={props.diff} fallback={<ScrollableText text={props.view.diff} />}>
          {(renderDiff) => renderDiff()(props.view.diff)}
        </Show>
      </Show>
      <Show when={props.view.truncated}>
        <MetaNote tone="warn">{t("tool.command.truncated")}</MetaNote>
      </Show>
      <Show when={props.view.stderr}>{(stderr) => <MetaNote tone="warn">{stderr()}</MetaNote>}</Show>
    </div>
  );
}

function WebFetchViewBlock(props: { view: WebFetchView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
        <Badge tone={props.view.status >= 200 && props.view.status < 300 ? "ok" : "warn"}>
          {`HTTP ${props.view.status}`}
        </Badge>
        <span class="truncate font-mono text-[var(--text-secondary)]" title={props.view.finalUrl}>
          {props.view.finalUrl}
        </span>
        <Show when={props.view.contentType}>
          {(ct) => <span class="font-mono text-[10.5px] text-[var(--text-muted)]">{ct()}</span>}
        </Show>
        <Show when={props.view.contentBytes !== null}>
          <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
            {formatBytes(props.view.contentBytes ?? 0)}
          </span>
        </Show>
        <Show when={props.view.redirects.length > 0}>
          <Badge>{t("tool.web.redirects", { count: props.view.redirects.length })}</Badge>
        </Show>
      </div>
      <ScrollableText text={props.view.content} />
      <Show when={props.view.folded && props.view.localPath}>
        <MetaNote>{t("tool.search.folded", { path: props.view.localPath ?? "" })}</MetaNote>
      </Show>
      <Show when={props.view.truncated && !props.view.folded}>
        <MetaNote tone="warn">{t("tool.command.truncated")}</MetaNote>
      </Show>
    </div>
  );
}

function QuestionViewBlock(props: { view: QuestionView }) {
  return (
    <div data-testid="tool-output-formatted">
      <Show
        when={props.view.pairs.length > 0}
        fallback={<ScrollableText text={props.view.message ?? ""} />}
      >
        <div class="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
          <For each={props.view.pairs}>
            {(pair, index) => (
              <div class="space-y-1 px-2.5 py-2 text-[11.5px]">
                <div class="flex items-baseline gap-2">
                  <Show when={pair.header}>
                    {(header) => <Badge tone="accent">{header()}</Badge>}
                  </Show>
                  <span class="text-[var(--text-muted)]">
                    {pair.question ?? `#${index() + 1}`}
                  </span>
                </div>
                <div class="font-medium text-[var(--text-primary)]">
                  {pair.answers.join(", ") || "—"}
                </div>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function SkillViewBlock(props: { view: SkillView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
        <Badge tone="accent">{props.view.name}</Badge>
        <Show when={props.view.location}>{(loc) => <Badge>{loc()}</Badge>}</Show>
        <Show when={props.view.path}>
          {(path) => <span class="truncate font-mono text-[var(--text-muted)]">{path()}</span>}
        </Show>
      </div>
      <Show when={props.view.description}>
        {(desc) => <div class="text-[11.5px] text-[var(--text-secondary)]">{desc()}</div>}
      </Show>
      <ScrollableText text={props.view.content} />
    </div>
  );
}

function ConfigValidateViewBlock(props: { view: ConfigValidateView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
        <Badge tone={props.view.valid ? "ok" : "danger"}>
          {props.view.valid ? t("tool.config.valid") : t("tool.config.invalid")}
        </Badge>
        <span class="truncate font-mono text-[var(--text-secondary)]">{props.view.path}</span>
      </div>
      <Show when={props.view.error}>
        {(error) => <ErrorViewBlock message={error()} details={null} />}
      </Show>
      <Show when={props.view.valid}>
        <FieldsList
          fields={[
            ...(props.view.activeRoute ? [{ key: "route", value: props.view.activeRoute }] : []),
            ...(props.view.permissionMode
              ? [{ key: "permission", value: props.view.permissionMode }]
              : []),
            ...(props.view.providers.length > 0
              ? [{ key: "providers", value: props.view.providers.join(", ") }]
              : []),
            ...(props.view.mcpServers.length > 0
              ? [{ key: "mcp", value: props.view.mcpServers.join(", ") }]
              : []),
          ]}
        />
      </Show>
    </div>
  );
}

function MemoryRecallViewBlock(props: { view: MemoryRecallView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-1.5">
      <div class="text-[11px] text-[var(--text-muted)]">
        {t("tool.memory.summary", { count: props.view.memories.length })}
      </div>
      <Show
        when={props.view.memories.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]">
            {t("tool.memory.empty")}
          </div>
        }
      >
        <div class="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
          <For each={props.view.memories}>
            {(item) => (
              <div class="space-y-1 px-2.5 py-2 text-[11.5px]">
                <div class="flex flex-wrap items-center gap-1.5">
                  <span class="font-medium text-[var(--text-primary)]">{item.title || item.id}</span>
                  <Show when={item.kind}>{(kind) => <Badge>{kind()}</Badge>}</Show>
                  <Show when={item.status}>{(status) => <Badge>{status()}</Badge>}</Show>
                </div>
                <Show when={item.summary}>
                  {(summary) => (
                    <div class="whitespace-pre-wrap break-words text-[var(--text-secondary)]">
                      {summary()}
                    </div>
                  )}
                </Show>
                <Show when={item.paths.length > 0}>
                  <div class="truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                    {item.paths.join(", ")}
                  </div>
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function ContextSearchViewBlock(props: { view: ContextSearchView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-1.5">
      <div class="text-[11px] text-[var(--text-muted)]">
        {t("tool.context.summary", {
          count: props.view.results.length,
          total: props.view.total,
        })}
      </div>
      <Show
        when={props.view.results.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]">
            {t("tool.context.empty")}
          </div>
        }
      >
        <div class="max-h-80 divide-y divide-[var(--border-subtle)] overflow-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
          <For each={props.view.results}>
            {(item) => (
              <div class="space-y-1 px-2.5 py-2 text-[11.5px]">
                <div class="flex items-center gap-1.5">
                  <span class="font-mono text-[11px] text-[var(--text-primary)]">{item.id}</span>
                  <Show when={item.kind}>{(kind) => <Badge>{kind()}</Badge>}</Show>
                </div>
                <div class="whitespace-pre-wrap break-words font-mono text-[11px] text-[var(--text-secondary)]">
                  {item.preview}
                </div>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function TextDocumentViewBlock(props: { view: TextDocumentView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-1.5">
      <Show when={props.view.title || props.view.badge || props.view.meta}>
        <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
          <Show when={props.view.title}>
            {(title) => <span class="font-mono text-[var(--text-secondary)]">{title()}</span>}
          </Show>
          <Show when={props.view.badge}>{(badge) => <Badge>{badge()}</Badge>}</Show>
          <Show when={props.view.meta}>
            {(meta) => <span class="text-[var(--text-muted)]">{meta()}</span>}
          </Show>
        </div>
      </Show>
      <ScrollableText text={props.view.content} />
      <Show when={props.view.note}>{(note) => <MetaNote>{note()}</MetaNote>}</Show>
    </div>
  );
}

function PeerDiscoverViewBlock(props: { view: PeerDiscoverView }) {
  return (
    <div data-testid="tool-output-formatted">
      <Show
        when={props.view.peers.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]">
            {t("tool.peers.empty")}
          </div>
        }
      >
        <div class="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
          <For each={props.view.peers}>
            {(peer) => (
              <div class="space-y-0.5 px-2.5 py-2 text-[11.5px]">
                <div class="flex items-center justify-between gap-2">
                  <span class="truncate font-medium text-[var(--text-primary)]">
                    {peer.title || peer.sessionId}
                  </span>
                  <span class="shrink-0 font-mono text-[10.5px] text-[var(--text-muted)]">
                    {peer.sessionId}
                  </span>
                </div>
                <Show when={peer.workspace}>
                  {(ws) => <div class="truncate font-mono text-[10.5px] text-[var(--text-muted)]">{ws()}</div>}
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function AgentJobsViewBlock(props: { view: AgentJobsView }) {
  const statusTone = (status: string) => {
    if (status === "completed" || status === "succeeded") return "ok";
    if (status === "failed" || status === "error") return "danger";
    if (status === "running" || status === "pending") return "accent";
    return "muted";
  };
  return (
    <div data-testid="tool-output-formatted">
      <Show
        when={props.view.jobs.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 text-[11.5px] text-[var(--text-muted)]">
            {t("tool.agents.empty")}
          </div>
        }
      >
        <div class="divide-y divide-[var(--border-subtle)] rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)]">
          <For each={props.view.jobs}>
            {(job) => (
              <div class="space-y-1 px-2.5 py-2 text-[11.5px]">
                <div class="flex flex-wrap items-center gap-1.5">
                  <Badge tone={statusTone(job.status)}>{job.status}</Badge>
                  <Show when={job.agentName}>
                    <span class="font-mono font-medium text-[var(--text-primary)]">{job.agentName}</span>
                  </Show>
                  <span class="font-mono text-[10.5px] text-[var(--text-muted)]">{job.runId}</span>
                  <Show when={job.background}>
                    <Badge>{t("tool.command.background")}</Badge>
                  </Show>
                </div>
                <Show when={job.summary}>
                  {(summary) => (
                    <div class="whitespace-pre-wrap break-words text-[var(--text-secondary)]">
                      {summary()}
                    </div>
                  )}
                </Show>
              </div>
            )}
          </For>
        </div>
      </Show>
    </div>
  );
}

function McpViewBlock(props: { view: McpView }) {
  return (
    <div data-testid="tool-output-formatted" class="space-y-2">
      <div class="flex flex-wrap items-center gap-1.5 text-[11px]">
        <Badge tone="accent">{props.view.server}</Badge>
        <span class="font-mono text-[var(--text-secondary)]">{props.view.tool}</span>
      </div>
      <Show
        when={props.view.blocks.length > 0}
        fallback={
          <div class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-1.5 text-[11px] text-[var(--text-muted)]">
            {t("tool.command.noOutput")}
          </div>
        }
      >
        <div class="space-y-1.5">
          <For each={props.view.blocks}>{(block) => <ScrollableText text={block.text} />}</For>
        </div>
      </Show>
    </div>
  );
}

function ErrorViewBlock(props: {
  message: string;
  details: CommandView | null;
  diff?: (text: string) => JSX.Element;
}) {
  return (
    <div class="space-y-2">
      <div
        data-testid="tool-output-error"
        class="rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] px-2.5 py-2 font-mono text-[11.5px] leading-relaxed text-[var(--danger)]"
      >
        {props.message}
      </div>
      <Show when={props.details}>
        {(details) => <CommandViewBlock view={details()} diff={props.diff} />}
      </Show>
    </div>
  );
}

export function ToolOutput(props: {
  toolName: string;
  output: string;
  argsObj?: Record<string, unknown> | null;
  diff?: (text: string) => JSX.Element;
}) {
  const [mode, setMode] = createSignal<"formatted" | "raw">("formatted");
  const [showFull, setShowFull] = createSignal(false);
  const [copied, setCopied] = createSignal(false);

  const view = createMemo(() => parseToolOutput(props.toolName, props.output, props.argsObj));
  const rawVisible = createMemo(() =>
    showFull() || props.output.length <= RAW_PREVIEW_LIMIT
      ? props.output
      : props.output.slice(0, RAW_PREVIEW_LIMIT),
  );
  const rawTruncated = createMemo(
    () => !showFull() && props.output.length > RAW_PREVIEW_LIMIT,
  );
  const rawAsDiff = createMemo(
    () => Boolean(props.diff) && looksLikeDiff(rawVisible()),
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
            <span class="font-mono text-[10.5px]">{formatBytes(props.output.length)}</span>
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
        <Show
          when={rawAsDiff() && props.diff}
          fallback={
            <pre
              data-testid="tool-output-raw"
              class="max-h-80 overflow-auto whitespace-pre-wrap break-words rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-code)] p-2.5 font-mono text-[11.5px] leading-relaxed text-[var(--text-secondary)]"
            >
              {rawVisible()}
            </pre>
          }
        >
          {(render) => render()(rawVisible())}
        </Show>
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
            <Match when={formatted().kind === "read"}>
              <ReadViewBlock view={formatted() as ReadView} />
            </Match>
            <Match when={formatted().kind === "media"}>
              <MediaViewBlock view={formatted() as MediaView} />
            </Match>
            <Match when={formatted().kind === "list"}>
              <ListViewBlock view={formatted() as ListView} />
            </Match>
            <Match
              when={
                formatted().kind === "matches" ||
                formatted().kind === "files" ||
                formatted().kind === "counts"
              }
            >
              <SearchViewBlock view={formatted() as SearchView} />
            </Match>
            <Match when={formatted().kind === "command"}>
              <CommandViewBlock view={formatted() as CommandView} diff={props.diff} />
            </Match>
            <Match when={formatted().kind === "shell_task"}>
              <ShellTaskViewBlock view={formatted() as ShellTaskView} />
            </Match>
            <Match when={formatted().kind === "diff_preview"}>
              <DiffPreviewViewBlock view={formatted() as DiffPreviewView} diff={props.diff} />
            </Match>
            <Match when={formatted().kind === "web_fetch"}>
              <WebFetchViewBlock view={formatted() as WebFetchView} />
            </Match>
            <Match when={formatted().kind === "todos"}>
              <div data-testid="tool-output-formatted">
                <TodosList items={(formatted() as TodosView).items} />
              </div>
            </Match>
            <Match when={formatted().kind === "question"}>
              <QuestionViewBlock view={formatted() as QuestionView} />
            </Match>
            <Match when={formatted().kind === "skill"}>
              <SkillViewBlock view={formatted() as SkillView} />
            </Match>
            <Match when={formatted().kind === "config_validate"}>
              <ConfigValidateViewBlock view={formatted() as ConfigValidateView} />
            </Match>
            <Match when={formatted().kind === "memory_recall"}>
              <MemoryRecallViewBlock view={formatted() as MemoryRecallView} />
            </Match>
            <Match when={formatted().kind === "context_search"}>
              <ContextSearchViewBlock view={formatted() as ContextSearchView} />
            </Match>
            <Match when={formatted().kind === "text"}>
              <TextDocumentViewBlock view={formatted() as TextDocumentView} />
            </Match>
            <Match when={formatted().kind === "peers"}>
              <PeerDiscoverViewBlock view={formatted() as PeerDiscoverView} />
            </Match>
            <Match when={formatted().kind === "agent_jobs"}>
              <AgentJobsViewBlock view={formatted() as AgentJobsView} />
            </Match>
            <Match when={formatted().kind === "mcp"}>
              <McpViewBlock view={formatted() as McpView} />
            </Match>
            <Match when={formatted().kind === "fields"}>
              <div data-testid="tool-output-formatted">
                <FieldsList fields={(formatted() as { fields: KeyValueField[] }).fields} />
              </div>
            </Match>
            <Match when={formatted().kind === "error"}>
              <ErrorViewBlock
                message={(formatted() as ErrorView).message}
                details={(formatted() as ErrorView).details}
                diff={props.diff}
              />
            </Match>
          </Switch>
        )}
      </Show>
    </div>
  );
}
