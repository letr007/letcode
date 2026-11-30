import { Show, createMemo, createSignal } from "solid-js";

const OUTPUT_PREVIEW_LIMIT = 20 * 1024;

export interface ToolCardItem {
  call_id: string;
  name: string;
  summary: string;
  arguments?: string | null;
  status: string;
  output?: string | null;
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

function statusStyles(status: string): { dot: string; label: string } {
  switch (status) {
    case "running":
      return { dot: "bg-sky-400 animate-pulse", label: "text-sky-300" };
    case "success":
      return { dot: "bg-emerald-400", label: "text-emerald-300" };
    case "failure":
      return { dot: "bg-red-400", label: "text-red-300" };
    case "cancelled":
      return { dot: "bg-amber-400", label: "text-amber-300" };
    default:
      return { dot: "bg-slate-400", label: "text-slate-300" };
  }
}

export function ToolCard(props: { tool: ToolCardItem }) {
  const [expanded, setExpanded] = createSignal(false);
  const [showFullOutput, setShowFullOutput] = createSignal(false);

  const formattedArgs = createMemo(() => formatArgs(props.tool.arguments));
  const rawOutput = createMemo(() => props.tool.output ?? "");
  const isTruncated = createMemo(
    () => !showFullOutput() && rawOutput().length > OUTPUT_PREVIEW_LIMIT,
  );
  const visibleOutput = createMemo(() =>
    isTruncated() ? rawOutput().slice(0, OUTPUT_PREVIEW_LIMIT) : rawOutput(),
  );
  const style = createMemo(() => statusStyles(props.tool.status));

  return (
    <div class="rounded-md border border-[#232a3a] bg-[#121620]">
      <button
        type="button"
        onClick={() => setExpanded((v) => !v)}
        class="flex w-full items-center justify-between gap-2 px-3 py-2 text-left text-xs transition hover:bg-[#171c29]"
      >
        <div class="flex min-w-0 items-center gap-2">
          <span class={`h-2 w-2 shrink-0 rounded-full ${style().dot}`} />
          <span class="shrink-0 font-mono font-medium text-[#e6edf3]">
            {props.tool.name}
          </span>
          <Show when={props.tool.summary && props.tool.summary !== props.tool.name}>
            <span class="truncate text-[#8b949e]">{props.tool.summary}</span>
          </Show>
        </div>

        <div class="flex shrink-0 items-center gap-2">
          <span class={`font-mono text-[11px] ${style().label}`}>
            {props.tool.status}
          </span>
          <svg
            viewBox="0 0 16 16"
            fill="currentColor"
            class={`h-3.5 w-3.5 text-[#6e7681] transition-transform ${
              expanded() ? "rotate-90" : ""
            }`}
          >
            <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
          </svg>
        </div>
      </button>

      <Show when={expanded()}>
        <div class="space-y-2.5 border-t border-[#1e2433] px-3 py-2.5 text-xs">
          <Show when={formattedArgs()}>
            <div>
              <div class="mb-1 font-mono text-[11px] uppercase tracking-wider text-[#6e7681]">
                Arguments
              </div>
              <pre class="max-h-56 overflow-auto rounded border border-[#1f2636] bg-[#0b0e14] p-2 font-mono text-[11px] leading-relaxed text-[#cbd5e1]">
                {formattedArgs()}
              </pre>
            </div>
          </Show>

          <Show when={rawOutput()}>
            <div>
              <div class="mb-1 flex items-center justify-between font-mono text-[11px] uppercase tracking-wider text-[#6e7681]">
                <span>Output</span>
                <Show when={rawOutput().length > OUTPUT_PREVIEW_LIMIT}>
                  <span class="normal-case text-[#8b949e]">
                    {Math.round(rawOutput().length / 1024)} KB
                  </span>
                </Show>
              </div>
              <pre class="max-h-80 overflow-auto whitespace-pre-wrap break-words rounded border border-[#1f2636] bg-[#0b0e14] p-2 font-mono text-[11px] leading-relaxed text-[#cbd5e1]">
                {visibleOutput()}
              </pre>
              <Show when={isTruncated()}>
                <button
                  type="button"
                  onClick={() => setShowFullOutput(true)}
                  class="mt-1.5 rounded border border-[#2b3448] bg-[#161b26] px-2 py-1 text-[11px] text-sky-300 transition hover:border-sky-500/50 hover:text-sky-200"
                >
                  Show full output ({Math.round(rawOutput().length / 1024)} KB)
                </button>
              </Show>
            </div>
          </Show>

          <Show when={!formattedArgs() && !rawOutput()}>
            <div class="text-[#6e7681]">No arguments or output recorded.</div>
          </Show>
        </div>
      </Show>
    </div>
  );
}
