import { Show, createSignal, onCleanup, onMount } from "solid-js";
import { Composer } from "./components/Composer";
import { InteractionCards } from "./components/InteractionCards";
import { LoginScreen } from "./components/LoginScreen";
import { MessageList } from "./components/MessageList";
import { SessionSidebar } from "./components/SessionSidebar";
import { SettingsModal } from "./components/SettingsModal";
import {
  clearErrorBanner,
  clearNoticeBanner,
  initApp,
  store,
} from "./store";

function formatTokens(used: number, windowTokens: number): string {
  const fmt = (n: number) =>
    n >= 1000 ? `${(n / 1000).toFixed(1)}k` : String(n);
  return windowTokens > 0 ? `${fmt(used)} / ${fmt(windowTokens)}` : fmt(used);
}

export function App() {
  const [drawerOpen, setDrawerOpen] = createSignal(false);
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const [viewportHeight, setViewportHeight] = createSignal<string>("100dvh");

  onMount(() => {
    void initApp();

    const vv = window.visualViewport;
    if (vv) {
      const syncHeight = () => {
        setViewportHeight(`${Math.round(vv.height)}px`);
      };
      vv.addEventListener("resize", syncHeight);
      onCleanup(() => vv.removeEventListener("resize", syncHeight));
    }
  });

  const connectionColor = () => {
    switch (store.connectionStatus) {
      case "connected":
        return "bg-emerald-400";
      case "connecting":
      case "reconnecting":
        return "bg-amber-400 animate-pulse";
      default:
        return "bg-red-400";
    }
  };

  return (
    <Show
      when={store.authStatus === "authenticated"}
      fallback={
        <Show
          when={store.authStatus === "unauthenticated"}
          fallback={
            <div class="flex h-dvh items-center justify-center bg-[#0f1117] text-xs text-[#8b949e]">
              Connecting to letcode...
            </div>
          }
        >
          <LoginScreen />
        </Show>
      }
    >
      <div
        style={{ height: viewportHeight() }}
        class="flex overflow-hidden bg-[#0f1117] text-[#e6edf3]"
      >
        <aside class="hidden w-72 shrink-0 border-r border-[#1e2433] bg-[#0c0f15] lg:block">
          <SessionSidebar />
        </aside>

        <Show when={drawerOpen()}>
          <div
            class="fixed inset-0 z-40 flex bg-black/60 lg:hidden"
            onClick={(e) => {
              if (e.target === e.currentTarget) {
                setDrawerOpen(false);
              }
            }}
          >
            <div class="h-full w-72 max-w-[85vw] border-r border-[#1e2433] bg-[#0c0f15]">
              <SessionSidebar onCloseMobile={() => setDrawerOpen(false)} />
            </div>
          </div>
        </Show>

        <div class="flex min-w-0 flex-1 flex-col">
          <header class="flex shrink-0 items-center justify-between gap-2 border-b border-[#1e2433] bg-[#11151e] px-3 py-2.5 sm:px-5">
            <div class="flex min-w-0 items-center gap-2.5">
              <button
                type="button"
                onClick={() => setDrawerOpen(true)}
                class="rounded-md p-1.5 text-[#8b949e] hover:bg-[#1b2232] hover:text-[#e6edf3] lg:hidden"
                aria-label="Open sessions"
              >
                <svg viewBox="0 0 20 20" fill="currentColor" class="h-5 w-5">
                  <path
                    fill-rule="evenodd"
                    d="M2 4.75A.75.75 0 0 1 2.75 4h14.5a.75.75 0 0 1 0 1.5H2.75A.75.75 0 0 1 2 4.75ZM2 10a.75.75 0 0 1 .75-.75h14.5a.75.75 0 0 1 0 1.5H2.75A.75.75 0 0 1 2 10Zm0 5.25a.75.75 0 0 1 .75-.75h14.5a.75.75 0 0 1 0 1.5H2.75a.75.75 0 0 1-.75-.75Z"
                    clip-rule="evenodd"
                  />
                </svg>
              </button>

              <span class={`h-2 w-2 shrink-0 rounded-full ${connectionColor()}`} />
              <div class="min-w-0">
                <div class="truncate text-sm font-medium text-[#e6edf3]">
                  {store.snapshot?.session.title ||
                    store.snapshot?.workspace_name ||
                    "letcode"}
                </div>
                <div class="truncate font-mono text-[11px] text-[#8b949e]">
                  {store.snapshot?.settings.model_label ?? ""}
                  <Show when={store.snapshot?.settings.permission_mode}>
                    {(mode) => <span> · {mode()}</span>}
                  </Show>
                </div>
              </div>
            </div>

            <div class="flex shrink-0 items-center gap-2">
              <Show when={store.snapshot?.token_usage}>
                {(usage) => (
                  <span class="hidden rounded border border-[#232a3a] bg-[#141923] px-2 py-1 font-mono text-[11px] text-[#8b949e] sm:inline-block">
                    {formatTokens(
                      usage().used_tokens,
                      usage().context_window_tokens,
                    )}
                  </span>
                )}
              </Show>

              <button
                type="button"
                onClick={() => setSettingsOpen(true)}
                class="rounded-md border border-[#232a3a] bg-[#141923] px-2.5 py-1.5 text-xs text-[#cbd5e1] transition hover:border-[#344058] hover:text-white"
              >
                Settings
              </button>
            </div>
          </header>

          <Show when={store.retryBanner}>
            {(banner) => (
              <div class="border-b border-amber-500/30 bg-amber-950/40 px-4 py-1.5 text-xs text-amber-200">
                {banner()}
              </div>
            )}
          </Show>

          <Show when={store.errorBanner}>
            {(banner) => (
              <div class="flex items-center justify-between gap-2 border-b border-red-500/30 bg-red-950/40 px-4 py-1.5 text-xs text-red-200">
                <span class="break-words">{banner().message}</span>
                <button
                  type="button"
                  onClick={() => clearErrorBanner()}
                  class="shrink-0 font-mono text-[11px] hover:underline"
                >
                  Dismiss
                </button>
              </div>
            )}
          </Show>

          <Show when={store.noticeBanner}>
            {(banner) => (
              <div class="flex items-center justify-between gap-2 border-b border-sky-500/20 bg-sky-950/30 px-4 py-1.5 text-xs text-sky-200">
                <span class="break-words">{banner().message}</span>
                <button
                  type="button"
                  onClick={() => clearNoticeBanner()}
                  class="shrink-0 font-mono text-[11px] hover:underline"
                >
                  Dismiss
                </button>
              </div>
            )}
          </Show>

          <MessageList />
          <InteractionCards />
          <Composer />
        </div>

        <SettingsModal
          open={settingsOpen()}
          onClose={() => setSettingsOpen(false)}
        />
      </div>
    </Show>
  );
}
