import { Show, createSignal, onCleanup, onMount } from "solid-js";
import { Composer } from "./components/Composer";
import { InteractionCards } from "./components/InteractionCards";
import { LoginScreen } from "./components/LoginScreen";
import { MessageList } from "./components/MessageList";
import { SessionSidebar } from "./components/SessionSidebar";
import { SettingsModal } from "./components/SettingsModal";
import { initLocale, locale, setLocale, t } from "./i18n";
import {
  clearErrorBanner,
  clearNoticeBanner,
  initApp,
  store,
} from "./store";
import { initTheme } from "./theme";

function formatTokens(n: number): string {
  if (n >= 1_000_000) {
    return `${(n / 1_000_000).toFixed(1)}M`;
  }
  if (n >= 1000) {
    return `${(n / 1000).toFixed(1)}k`;
  }
  return String(n);
}

export function App() {
  const [drawerOpen, setDrawerOpen] = createSignal(false);
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const [viewportHeight, setViewportHeight] = createSignal<string>("100dvh");

  initLocale();
  initTheme();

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

  const connectionMeta = () => {
    switch (store.connectionStatus) {
      case "connected":
        return {
          dot: "bg-[var(--ok)]",
          label: t("app.status.connected"),
          showBadge: false,
        };
      case "connecting":
        return {
          dot: "bg-[var(--warn)] animate-pulse",
          label: t("app.status.connecting"),
          showBadge: true,
        };
      case "reconnecting":
        return {
          dot: "bg-[var(--warn)] animate-pulse",
          label: t("app.status.reconnecting"),
          showBadge: true,
        };
      default:
        return {
          dot: "bg-[var(--danger)]",
          label: t("app.status.disconnected"),
          showBadge: true,
        };
    }
  };

  const tokenRatio = () => {
    const usage = store.snapshot?.token_usage;
    if (!usage || !usage.context_window_tokens) {
      return 0;
    }
    return Math.min(100, Math.round((usage.used_tokens / usage.context_window_tokens) * 100));
  };

  const permissionLabel = (mode: string) => {
    switch (mode) {
      case "safe":
        return t("settings.permission.safe");
      case "default":
        return t("settings.permission.default");
      case "auto":
        return t("settings.permission.auto");
      case "yolo":
        return t("settings.permission.yolo");
      default:
        return mode;
    }
  };

  return (
    <Show
      when={store.authStatus === "authenticated"}
      fallback={
        <Show
          when={store.authStatus === "unauthenticated"}
          fallback={
            <div class="flex h-dvh flex-col items-center justify-center gap-3 bg-[var(--bg-canvas)] text-sm text-[var(--text-muted)]">
              <div class="h-5 w-5 animate-spin rounded-full border-2 border-[var(--border-strong)] border-t-[var(--accent)]" />
              <span>{t("app.connecting")}</span>
            </div>
          }
        >
          <LoginScreen />
        </Show>
      }
    >
      <div
        style={{ height: viewportHeight() }}
        class="flex overflow-hidden bg-[var(--bg-canvas)] text-[var(--text-primary)]"
      >
        <aside class="hidden w-[272px] shrink-0 border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] lg:block">
          <SessionSidebar />
        </aside>

        <Show when={drawerOpen()}>
          <div
            class="fixed inset-0 z-40 flex bg-black/55 backdrop-blur-[1px] lg:hidden"
            onClick={(e) => {
              if (e.target === e.currentTarget) {
                setDrawerOpen(false);
              }
            }}
          >
            <div class="h-full w-[280px] max-w-[85vw] border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] shadow-[var(--shadow-elevated)]">
              <SessionSidebar onCloseMobile={() => setDrawerOpen(false)} />
            </div>
          </div>
        </Show>

        <div class="flex min-w-0 flex-1 flex-col">
          <header class="flex h-[54px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)]/95 px-3.5 sm:px-5">
            <div class="flex min-w-0 items-center gap-2.5">
              <button
                type="button"
                onClick={() => setDrawerOpen(true)}
                class="flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] lg:hidden"
                aria-label={t("app.openSessions")}
              >
                <svg viewBox="0 0 20 20" fill="currentColor" class="h-5 w-5">
                  <path
                    fill-rule="evenodd"
                    d="M2.75 4.75a.75.75 0 0 1 .75-.75h13a.75.75 0 0 1 0 1.5h-13a.75.75 0 0 1-.75-.75Zm0 5.25a.75.75 0 0 1 .75-.75h13a.75.75 0 0 1 0 1.5h-13a.75.75 0 0 1-.75-.75Zm0 5.25a.75.75 0 0 1 .75-.75h13a.75.75 0 0 1 0 1.5h-13a.75.75 0 0 1-.75-.75Z"
                    clip-rule="evenodd"
                  />
                </svg>
              </button>

              <span
                class={`h-2 w-2 shrink-0 rounded-full ${connectionMeta().dot}`}
                title={connectionMeta().label}
              />

              <div class="flex min-w-0 items-center gap-2.5">
                <h1 class="truncate text-[14px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
                  {store.snapshot?.session.title ||
                    store.snapshot?.workspace_name ||
                    "letcode"}
                </h1>

                <Show when={connectionMeta().showBadge}>
                  <span class="shrink-0 rounded-full border border-[var(--warn-border)] bg-[var(--warn-soft)] px-2 py-0.5 text-[11px] font-medium text-[var(--warn)]">
                    {connectionMeta().label}
                  </span>
                </Show>
              </div>
            </div>

            <div class="flex shrink-0 items-center gap-2">
              <Show when={store.snapshot?.settings.model_label}>
                {(label) => (
                  <button
                    type="button"
                    onClick={() => setSettingsOpen(true)}
                    class="hidden max-w-[260px] items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1 text-xs text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] md:inline-flex"
                  >
                    <span class="truncate font-mono text-[11.5px]">{label()}</span>
                    <Show when={store.snapshot?.settings.permission_mode}>
                      {(mode) => (
                        <>
                          <span class="text-[var(--text-muted)]">/</span>
                          <span class="shrink-0 text-[11px] text-[var(--text-muted)]">
                            {permissionLabel(mode())}
                          </span>
                        </>
                      )}
                    </Show>
                  </button>
                )}
              </Show>

              <Show when={store.snapshot?.token_usage}>
                {(usage) => (
                  <div
                    class="hidden items-center gap-2 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1 sm:flex"
                    title={t("app.tokensTooltip", {
                      used: formatTokens(usage().used_tokens),
                      window: formatTokens(usage().context_window_tokens),
                    })}
                  >
                    <Show when={usage().context_window_tokens > 0}>
                      <div class="h-1.5 w-10 overflow-hidden rounded-full bg-[var(--border-subtle)]">
                        <div
                          class="h-full rounded-full bg-[var(--accent)] transition-all"
                          style={{ width: `${tokenRatio()}%` }}
                        />
                      </div>
                    </Show>
                    <span class="font-mono text-[11px] text-[var(--text-muted)]">
                      {formatTokens(usage().used_tokens)}
                      <Show when={usage().context_window_tokens > 0}>
                        /{formatTokens(usage().context_window_tokens)}
                      </Show>
                    </span>
                  </div>
                )}
              </Show>

              <button
                type="button"
                onClick={() => setLocale(locale() === "zh-CN" ? "en" : "zh-CN")}
                class="flex h-8 items-center justify-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2 text-[11.5px] font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                title={t("settings.language")}
              >
                {locale() === "zh-CN" ? "EN" : "中文"}
              </button>

              <button
                type="button"
                onClick={() => setSettingsOpen(true)}
                class="flex h-8 items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-xs font-medium text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                aria-label={t("app.settings")}
              >
                <svg
                  viewBox="0 0 20 20"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                  class="h-4 w-4"
                >
                  <path
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    d="M10 12.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5Z"
                  />
                  <path
                    stroke-linecap="round"
                    stroke-linejoin="round"
                    d="M16.17 12.14a1.38 1.38 0 0 0 .28 1.52l.05.05a1.67 1.67 0 1 1-2.36 2.36l-.05-.05a1.38 1.38 0 0 0-1.52-.28 1.38 1.38 0 0 0-.84 1.26v.14a1.67 1.67 0 1 1-3.34 0v-.07a1.38 1.38 0 0 0-.9-1.26 1.38 1.38 0 0 0-1.52.28l-.05.05a1.67 1.67 0 1 1-2.36-2.36l.05-.05a1.38 1.38 0 0 0 .28-1.52 1.38 1.38 0 0 0-1.26-.84h-.14a1.67 1.67 0 1 1 0-3.34h.07a1.38 1.38 0 0 0 1.26-.9 1.38 1.38 0 0 0-.28-1.52l-.05-.05a1.67 1.67 0 1 1 2.36-2.36l.05.05a1.38 1.38 0 0 0 1.52.28h.06a1.38 1.38 0 0 0 .84-1.26v-.14a1.67 1.67 0 1 1 3.34 0v.07a1.38 1.38 0 0 0 .84 1.26 1.38 1.38 0 0 0 1.52-.28l.05-.05a1.67 1.67 0 1 1 2.36 2.36l-.05.05a1.38 1.38 0 0 0-.28 1.52v.06a1.38 1.38 0 0 0 1.26.84h.14a1.67 1.67 0 1 1 0 3.34h-.07a1.38 1.38 0 0 0-1.26.84Z"
                  />
                </svg>
                <span class="hidden sm:inline">{t("app.settings")}</span>
              </button>
            </div>
          </header>

          <Show when={store.retryBanner}>
            {(banner) => (
              <div class="flex items-center gap-2 border-b border-[var(--warn-border)] bg-[var(--warn-soft)] px-4 py-2 text-xs text-[var(--warn)]">
                <span class="h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-[var(--warn)]" />
                <span>{banner()}</span>
              </div>
            )}
          </Show>

          <Show when={store.errorBanner}>
            {(banner) => (
              <div class="flex items-center justify-between gap-3 border-b border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-2 text-xs text-[var(--danger)]">
                <span class="break-words">{banner().message}</span>
                <button
                  type="button"
                  onClick={() => clearErrorBanner()}
                  class="shrink-0 rounded px-1.5 py-0.5 text-[11px] font-medium transition hover:bg-black/10"
                >
                  {t("app.dismiss")}
                </button>
              </div>
            )}
          </Show>

          <Show when={store.noticeBanner}>
            {(banner) => (
              <div class="flex items-center justify-between gap-3 border-b border-[var(--accent-border)] bg-[var(--accent-soft)] px-4 py-2 text-xs text-[var(--text-primary)]">
                <span class="break-words">{banner().message}</span>
                <button
                  type="button"
                  onClick={() => clearNoticeBanner()}
                  class="shrink-0 rounded px-1.5 py-0.5 text-[11px] font-medium text-[var(--text-secondary)] transition hover:text-[var(--text-primary)]"
                >
                  {t("app.dismiss")}
                </button>
              </div>
            )}
          </Show>

          <MessageList />
          <InteractionCards />
          <Composer onOpenSettings={() => setSettingsOpen(true)} />
        </div>

        <SettingsModal
          open={settingsOpen()}
          onClose={() => setSettingsOpen(false)}
        />
      </div>
    </Show>
  );
}
