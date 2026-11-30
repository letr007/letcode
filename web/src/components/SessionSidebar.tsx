import { For, Show, createSignal } from "solid-js";
import {
  compact,
  redo,
  renameCurrentSession,
  startNewSession,
  store,
  switchSession,
  undo,
} from "../store";

interface SessionSidebarProps {
  onCloseMobile?: () => void;
}

function formatSessionTime(ms?: number | null): string {
  if (!ms) {
    return "";
  }
  try {
    return new Date(ms).toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return "";
  }
}

export function SessionSidebar(props: SessionSidebarProps) {
  const [editingTitle, setEditingTitle] = createSignal(false);
  const [titleDraft, setTitleDraft] = createSignal("");
  const [renaming, setRenaming] = createSignal(false);

  const isIdle = () => store.snapshot?.session.status === "idle";
  const currentId = () => store.snapshot?.session.id ?? "";

  function beginRename() {
    setTitleDraft(store.snapshot?.session.title ?? "");
    setEditingTitle(true);
  }

  async function submitRename(e: Event) {
    e.preventDefault();
    const next = titleDraft().trim();
    if (!next || renaming()) {
      setEditingTitle(false);
      return;
    }
    setRenaming(true);
    try {
      const ok = await renameCurrentSession(next);
      if (ok) {
        setEditingTitle(false);
      }
    } finally {
      setRenaming(false);
    }
  }

  return (
    <div class="flex h-full flex-col bg-[#11151e] text-[#e6edf3]">
      <div class="border-b border-[#202736] px-3.5 py-3">
        <div class="flex items-center justify-between gap-2">
          <div class="min-w-0">
            <div class="truncate text-sm font-semibold text-[#f3f6fa]">
              {store.snapshot?.workspace_name ?? "letcode"}
            </div>
            <div
              class="truncate font-mono text-[11px] text-[#6e7681]"
              title={store.snapshot?.workspace_dir}
            >
              {store.snapshot?.workspace_dir ?? ""}
            </div>
          </div>
          <Show when={props.onCloseMobile}>
            <button
              type="button"
              onClick={props.onCloseMobile}
              aria-label="Close sidebar"
              class="rounded p-1 text-[#8b949e] hover:bg-[#1c2230] hover:text-[#e6edf3] lg:hidden"
            >
              <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
              </svg>
            </button>
          </Show>
        </div>

        <button
          type="button"
          disabled={!isIdle()}
          onClick={() => {
            void startNewSession();
            props.onCloseMobile?.();
          }}
          class="mt-3 flex w-full items-center justify-center gap-1.5 rounded-md border border-[#2b3448] bg-[#161c28] px-3 py-1.5 text-xs font-medium text-[#e6edf3] transition hover:border-sky-500/50 hover:bg-[#1a2130] disabled:cursor-not-allowed disabled:opacity-45"
        >
          <span>New session</span>
        </button>

        <div class="mt-2 grid grid-cols-3 gap-1.5">
          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void undo()}
            class="rounded border border-[#232a3a] bg-[#141924] px-2 py-1 text-[11px] text-[#b1bac4] transition hover:border-[#344058] hover:text-[#f3f6fa] disabled:cursor-not-allowed disabled:opacity-40"
          >
            Undo
          </button>
          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void redo()}
            class="rounded border border-[#232a3a] bg-[#141924] px-2 py-1 text-[11px] text-[#b1bac4] transition hover:border-[#344058] hover:text-[#f3f6fa] disabled:cursor-not-allowed disabled:opacity-40"
          >
            Redo
          </button>
          <button
            type="button"
            disabled={!isIdle()}
            onClick={() => void compact()}
            class="rounded border border-[#232a3a] bg-[#141924] px-2 py-1 text-[11px] text-[#b1bac4] transition hover:border-[#344058] hover:text-[#f3f6fa] disabled:cursor-not-allowed disabled:opacity-40"
          >
            Compact
          </button>
        </div>
      </div>

      <div class="flex-1 overflow-y-auto px-2 py-2.5">
        <div class="px-2 pb-1.5 text-[11px] font-medium uppercase tracking-wider text-[#6e7681]">
          Sessions
        </div>

        <Show
          when={store.sessions.length > 0}
          fallback={
            <div class="px-2 py-3 text-xs text-[#6e7681]">No saved sessions</div>
          }
        >
          <div class="space-y-1">
            <For each={store.sessions}>
              {(item) => {
                const isActive = () => item.id === currentId();
                return (
                  <div
                    class={`group rounded-md border px-2.5 py-2 transition ${
                      isActive()
                        ? "border-sky-500/40 bg-[#172030]"
                        : "border-transparent hover:border-[#232b3b] hover:bg-[#161b26]"
                    }`}
                  >
                    <Show
                      when={isActive() && editingTitle()}
                      fallback={
                        <div class="flex items-start justify-between gap-1.5">
                          <button
                            type="button"
                            disabled={!isIdle() && !isActive()}
                            onClick={() => {
                              if (!isActive()) {
                                void switchSession(item.id);
                              }
                              props.onCloseMobile?.();
                            }}
                            class="min-w-0 flex-1 text-left disabled:cursor-not-allowed disabled:opacity-60"
                          >
                            <div class="truncate text-xs font-medium text-[#e6edf3]">
                              {item.title || item.id.slice(0, 12)}
                            </div>
                            <div class="mt-0.5 flex items-center gap-1.5 font-mono text-[10px] text-[#6e7681]">
                              <span class="truncate">{item.id.slice(0, 8)}</span>
                              <Show when={item.updated_at_ms}>
                                <span>·</span>
                                <span class="truncate">
                                  {formatSessionTime(item.updated_at_ms)}
                                </span>
                              </Show>
                              <Show when={item.archived}>
                                <span>· archived</span>
                              </Show>
                            </div>
                          </button>

                          <Show when={isActive()}>
                            <button
                              type="button"
                              onClick={beginRename}
                              title="Rename session"
                              class="shrink-0 rounded p-1 text-[#8b949e] hover:bg-[#222c3f] hover:text-[#e6edf3]"
                            >
                              <svg
                                viewBox="0 0 16 16"
                                fill="currentColor"
                                class="h-3.5 w-3.5"
                              >
                                <path d="M11.013 1.427a1.75 1.75 0 0 1 2.474 0l1.086 1.086a1.75 1.75 0 0 1 0 2.474l-8.61 8.61c-.21.21-.47.364-.756.445l-3.251.93a.75.75 0 0 1-.927-.928l.929-3.25c.081-.286.235-.547.445-.758l8.61-8.61Zm1.414 1.06a.25.25 0 0 0-.354 0L3.463 11.1a.25.25 0 0 0-.064.108l-.631 2.208 2.208-.63a.25.25 0 0 0 .108-.064l8.609-8.61a.25.25 0 0 0 0-.353l-1.086-1.086Z" />
                              </svg>
                            </button>
                          </Show>
                        </div>
                      }
                    >
                      <form onSubmit={submitRename} class="flex items-center gap-1">
                        <input
                          type="text"
                          autofocus
                          value={titleDraft()}
                          onInput={(e) => setTitleDraft(e.currentTarget.value)}
                          onKeyDown={(e) => {
                            if (e.key === "Escape") {
                              setEditingTitle(false);
                            }
                          }}
                          class="min-w-0 flex-1 rounded border border-[#344058] bg-[#0d1017] px-2 py-1 text-xs text-[#e6edf3] focus:border-sky-500 focus:outline-none"
                        />
                        <button
                          type="submit"
                          disabled={renaming()}
                          class="rounded bg-sky-500 px-2 py-1 text-[11px] font-medium text-[#081018] hover:bg-sky-400"
                        >
                          Save
                        </button>
                      </form>
                    </Show>
                  </div>
                );
              }}
            </For>
          </div>
        </Show>
      </div>
    </div>
  );
}
