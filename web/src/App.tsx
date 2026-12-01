import { For, Show, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { Composer } from "./components/Composer";
import { HelpModal } from "./components/HelpModal";
import { HistoryTree } from "./components/HistoryTree";
import { InteractionCards } from "./components/InteractionCards";
import { LoginScreen } from "./components/LoginScreen";
import { MessageList } from "./components/MessageList";
import { SessionSidebar } from "./components/SessionSidebar";
import { SettingsModal, type SettingsTab } from "./components/SettingsModal";
import { SkillsModal } from "./components/SkillsModal";
import { StatusLine } from "./components/StatusLine";
import { SubagentDrawer } from "./components/SubagentDrawer";
import { TodoTray } from "./components/TodoTray";
import { TaskTray } from "./components/TaskTray";
import { initLocale, locale, setLocale, t } from "./i18n";
import {
  clearErrorBanner,
  clearNoticeBanner,
  initApp,
  store,
} from "./store";
import { initTheme, setTheme, theme } from "./theme";

const SIDEBAR_STORAGE_KEY = "letcode.sidebarCollapsed";

const WELCOME_ART_ROWS: readonly [string, string][] = [
  ["▄          ▄  ", "             ▄     "],
  ["█    █▀▀█ ▀█▀▀", "█▀▀▀ █▀▀█ █▀▀█ █▀▀█"],
  ["█    █▀▀▀  █  ", "█    █  █ █  █ █▀▀▀"],
  ["▀▀▀▀ ▀▀▀▀  ▀▀▀", "▀▀▀▀ ▀▀▀▀ ▀▀▀▀ ▀▀▀▀"],
];

function readSidebarCollapsed(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_STORAGE_KEY) === "1";
  } catch {
    return false;
  }
}

export function App() {
  const [sidebarCollapsed, setSidebarCollapsed] = createSignal(readSidebarCollapsed());
  const [drawerOpen, setDrawerOpen] = createSignal(false);
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const [skillsOpen, setSkillsOpen] = createSignal(false);
  const [subagentsOpen, setSubagentsOpen] = createSignal(false);
  const [subagentInitialId, setSubagentInitialId] = createSignal<string | null>(null);
  const [helpOpen, setHelpOpen] = createSignal(false);

  function openSubagents(childSessionId?: string | null) {
    setSubagentInitialId(childSessionId ?? null);
    setSubagentsOpen(true);
  }
  const [historySessionId, setHistorySessionId] = createSignal<string | null>(null);
  const openHistory = () => {
    const id = store.snapshot?.session.id;
    if (id) setHistorySessionId(id);
  };
  createEffect(() => {
    if (store.snapshot?.session.id !== historySessionId() || store.snapshot?.session.status !== "idle") {
      setHistorySessionId(null);
    }
  });
  const [settingsTab, setSettingsTab] = createSignal<SettingsTab>("model");
  const [todoOpen, setTodoOpen] = createSignal(false);
  const [todoForceEmpty, setTodoForceEmpty] = createSignal(false);
  const [viewportHeight, setViewportHeight] = createSignal<string>("100dvh");

  function openSettings(tab?: SettingsTab) {
    if (tab) {
      setSettingsTab(tab);
    }
    setSettingsOpen(true);
  }

  function handleToggleTodos() {
    const hasTodos = (store.snapshot?.todos.length ?? 0) > 0;
    if (hasTodos) {
      setTodoForceEmpty(false);
      setTodoOpen((v) => !v);
    } else {
      setTodoForceEmpty((v) => !v);
    }
  }

  initLocale();
  initTheme();

  function toggleDesktopSidebar() {
    const next = !sidebarCollapsed();
    setSidebarCollapsed(next);
    try {
      window.localStorage.setItem(SIDEBAR_STORAGE_KEY, next ? "1" : "0");
    } catch {
      // Ignore storage errors
    }
  }

  function toggleThemeQuick() {
    const current = document.documentElement.dataset.theme;
    setTheme(current === "dark" ? "light" : "dark");
  }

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

  const isDarkResolved = () => {
    const mode = theme();
    if (mode === "dark") return true;
    if (mode === "light") return false;
    return (
      typeof window !== "undefined" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches
    );
  };

  const sessionStatus = () => store.snapshot?.session.status ?? "idle";
  const hasDockedTray = () =>
    (store.snapshot?.tasks.length ?? 0) > 0 ||
    (store.snapshot?.todos.length ?? 0) > 0 ||
    todoForceEmpty();
  const isEmptySession = () =>
    store.messages.length === 0 &&
    !store.snapshot?.active_turn &&
    (store.snapshot?.todos.length ?? 0) === 0 &&
    (store.snapshot?.tasks.length ?? 0) === 0 &&
    store.compactionPreview === null;

  const connectionLabel = () => {
    switch (store.connectionStatus) {
      case "connected":
        return null;
      case "connecting":
        return t("app.status.connecting");
      case "reconnecting":
        return t("app.status.reconnecting");
      default:
        return t("app.status.disconnected");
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
        <aside
          class={`sidebar-shell hidden shrink-0 overflow-hidden bg-[var(--bg-sidebar)] lg:block ${
            sidebarCollapsed()
              ? "w-0 border-r-0 opacity-0"
              : "w-[264px] border-r border-[var(--border-subtle)] opacity-100"
          }`}
        >
          <div class="h-full w-[264px]">
            <SessionSidebar onCollapseDesktop={toggleDesktopSidebar} onOpenHistory={openHistory} />
          </div>
        </aside>

        <Show when={drawerOpen()}>
          <div
            class="anim-backdrop fixed inset-0 z-40 flex bg-black/55 backdrop-blur-[2px] lg:hidden"
            onClick={(e) => {
              if (e.target === e.currentTarget) {
                setDrawerOpen(false);
              }
            }}
          >
            <div class="anim-drawer h-full w-[280px] max-w-[85vw] border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] shadow-[var(--shadow-elevated)]">
              <SessionSidebar onCloseMobile={() => setDrawerOpen(false)} onOpenHistory={openHistory} />
            </div>
          </div>
        </Show>

        <div class="flex min-w-0 flex-1 flex-col">
          <header class="flex h-[50px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)]/95 px-3.5 sm:px-5">
            <div class="flex min-w-0 items-center gap-2">
              <button
                type="button"
                onClick={() => setDrawerOpen(true)}
                class="press-scale flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] lg:hidden"
                aria-label={t("app.openSessions")}
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-[18px] w-[18px]">
                  <rect x="2.75" y="3.75" width="14.5" height="12.5" rx="2.5" />
                  <path d="M7.5 3.75v12.5" />
                </svg>
              </button>

              <Show when={sidebarCollapsed()}>
                <button
                  type="button"
                  onClick={toggleDesktopSidebar}
                  class="press-scale hidden h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] lg:flex"
                  title={t("app.toggleSidebar")}
                  aria-label={t("app.toggleSidebar")}
                >
                  <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-[18px] w-[18px]">
                    <rect x="2.75" y="3.75" width="14.5" height="12.5" rx="2.5" />
                    <path d="M7.5 3.75v12.5" />
                  </svg>
                </button>
              </Show>

              <div class="flex min-w-0 items-center gap-2.5">
                <h1 class="truncate text-[13.5px] font-semibold tracking-[-0.012em] text-[var(--text-primary)]">
                  {store.snapshot?.session.title ||
                    store.snapshot?.workspace_name ||
                    "letcode"}
                </h1>

                <Show when={connectionLabel()}>
                  {(label) => (
                    <span class="shrink-0 rounded border border-[var(--warn-border)] bg-[var(--warn-soft)] px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--warn)]">
                      {label()}
                    </span>
                  )}
                </Show>

                <Show when={!connectionLabel() && sessionStatus() !== "idle"}>
                  <span class="inline-flex shrink-0 items-center gap-1.5 font-mono text-[11px] text-[var(--text-muted)]">
                    <span class="h-2.5 w-2.5 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                    <span>
                      {sessionStatus() === "compacting"
                        ? t("app.status.compacting")
                        : t("app.status.running")}
                    </span>
                  </span>
                </Show>
              </div>
            </div>

            <div class="flex shrink-0 items-center gap-1">
              <Show when={store.childSessions.length > 0}>
                <button
                  type="button"
                  onClick={() => openSubagents(null)}
                  title={t("subagents.title")}
                  class="press-scale inline-flex h-8 items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 text-[11.5px] font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                >
                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0">
                    <rect x="2.2" y="2.5" width="4.8" height="4.5" rx="1" />
                    <rect x="9" y="9" width="4.8" height="4.5" rx="1" />
                    <path stroke-linecap="round" d="M7 4.8h2.5a1.5 1.5 0 0 1 1.5 1.5V9M4.6 7v2.5A1.5 1.5 0 0 0 6.1 11H9" />
                  </svg>
                  <span class="hidden sm:inline">{t("subagents.title")}</span>
                  <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
                    {store.childSessions.length}
                  </span>
                </button>
              </Show>
              <button
                type="button"
                onClick={toggleThemeQuick}
                title={t("app.toggleTheme")}
                aria-label={t("app.toggleTheme")}
                class="press-scale flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <Show
                  when={isDarkResolved()}
                  fallback={
                    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4">
                      <path stroke-linecap="round" stroke-linejoin="round" d="M16.2 12.6A6.5 6.5 0 0 1 7.4 3.8a6.8 6.8 0 1 0 8.8 8.8Z" />
                    </svg>
                  }
                >
                  <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4">
                    <circle cx="10" cy="10" r="3.2" />
                    <path stroke-linecap="round" d="M10 2.8v1.5M10 15.7v1.5M4.9 4.9l1.1 1.1M14 14l1.1 1.1M2.8 10h1.5M15.7 10h1.5M4.9 15.1 6 14M14 6l1.1-1.1" />
                  </svg>
                </Show>
              </button>

              <button
                type="button"
                onClick={() => setLocale(locale() === "zh-CN" ? "en" : "zh-CN")}
                class="press-scale flex h-8 items-center justify-center rounded-lg px-2 text-[12px] font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                title={t("settings.language")}
              >
                {locale() === "zh-CN" ? "EN" : "中文"}
              </button>

              <button
                type="button"
                onClick={() => openSettings("model")}
                class="press-scale flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                title={t("app.settings")}
                aria-label={t("app.settings")}
              >
                <svg
                  viewBox="0 0 20 20"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                  class="h-[17px] w-[17px]"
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
              </button>
            </div>
          </header>

          <Show when={store.retryBanner}>
            {(banner) => (
              <div class="anim-fade-up flex items-center gap-2 border-b border-[var(--warn-border)] bg-[var(--warn-soft)] px-4 py-2 font-mono text-xs text-[var(--warn)]">
                <span>{banner()}</span>
              </div>
            )}
          </Show>

          <Show when={store.errorBanner}>
            {(banner) => (
              <div class="anim-fade-up flex items-center justify-between gap-3 border-b border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-2 text-xs text-[var(--danger)]">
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
              <div class="anim-fade-up flex items-center justify-between gap-3 border-b border-[var(--accent-border)] bg-[var(--accent-soft)] px-4 py-2 text-xs text-[var(--text-primary)]">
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

          <div class="flex min-h-0 flex-1 flex-col overflow-hidden">
            <div
              class="stage-messages flex min-h-0 flex-col overflow-hidden"
              style={{
                "flex-grow": isEmptySession() ? "0" : "1",
                "flex-basis": "0px",
                opacity: isEmptySession() ? "0" : "1",
              }}
            >
              <MessageList />
            </div>

            <div
              class="stage-spacer"
              style={{ "flex-grow": isEmptySession() ? "1" : "0" }}
            />

            <div
              class="accordion-grid shrink-0"
              data-open={isEmptySession() ? "true" : "false"}
            >
              <div class="accordion-inner">
                <div class="mx-auto flex max-w-[780px] flex-col items-center px-4 pb-6 pt-4 text-center">
                  <pre
                    aria-label="letcode"
                    class="select-none font-mono text-[10.5px] leading-[1.14] sm:text-[13.5px]"
                  >
                    <For each={WELCOME_ART_ROWS}>
                      {([left, right]) => (
                        <div>
                          <span class="text-[var(--text-muted)]">{left} </span>
                          <span class="font-bold text-[var(--text-primary)]">{right}</span>
                        </div>
                      )}
                    </For>
                  </pre>
                  <div class="mt-3 font-mono text-[11.5px] text-[var(--text-muted)]">
                    {store.snapshot?.workspace_name ?? "letcode"}
                  </div>
                </div>
              </div>
            </div>

            <InteractionCards />

            <div class="shrink-0 bg-[var(--bg-canvas)] px-3.5 pb-1 pt-2 sm:px-6">
              <div class="mx-auto w-full max-w-[780px]">
                <Show when={hasDockedTray()}>
                  <div class="overflow-hidden rounded-t-xl border border-b-0 border-[var(--border-strong)] bg-[var(--bg-sidebar)] divide-y divide-[var(--border-subtle)]">
                    <TaskTray onInspectSubagent={openSubagents} />
                    <TodoTray
                      open={todoOpen()}
                      forceShowEmpty={todoForceEmpty()}
                      onToggle={() => setTodoOpen((v) => !v)}
                      onDismissEmpty={() => setTodoForceEmpty(false)}
                    />
                  </div>
                </Show>

                <Composer
                  dockedTop={hasDockedTray()}
                  onOpenHistory={openHistory}
                  onOpenSettings={openSettings}
                  onOpenSkills={() => setSkillsOpen(true)}
                  onOpenSubagents={() => openSubagents(null)}
                  onToggleTodos={handleToggleTodos}
                  onOpenHelp={() => setHelpOpen(true)}
                />
              </div>
            </div>

            <StatusLine
              onOpenSettings={openSettings}
              onToggleTodos={handleToggleTodos}
              onOpenHelp={() => setHelpOpen(true)}
            />

            <div
              class="stage-spacer"
              style={{ "flex-grow": isEmptySession() ? "1.35" : "0" }}
            />
          </div>
        </div>

        <Show when={historySessionId()} keyed>
          {(sessionId) => <HistoryTree sessionId={sessionId} onClose={() => setHistorySessionId(null)} />}
        </Show>
        <SettingsModal
          open={settingsOpen()}
          initialTab={settingsTab()}
          onTabChange={setSettingsTab}
          onClose={() => setSettingsOpen(false)}
        />
        <SkillsModal open={skillsOpen()} onClose={() => setSkillsOpen(false)} />
        <SubagentDrawer
          open={subagentsOpen()}
          initialChildId={subagentInitialId()}
          onClose={() => setSubagentsOpen(false)}
        />
        <HelpModal open={helpOpen()} onClose={() => setHelpOpen(false)} />
      </div>
    </Show>
  );
}
