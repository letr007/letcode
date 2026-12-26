import { Match, Show, Switch, createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { setCommandOrigin } from "./components/commandOrigin";
import { useModalExit } from "./components/useModalExit";
import { AgentsModal } from "./components/AgentsModal";
import { Composer } from "./components/Composer";
import { HelpModal } from "./components/HelpModal";
import { UsageModal } from "./components/UsageModal";
import { HistoryTree } from "./components/HistoryTree";
import { InteractionCards, QuestionPanels } from "./components/InteractionCards";
import { LetcodeLogo } from "./components/LetcodeLogo";
import { LoginScreen } from "./components/LoginScreen";
import { MessageList } from "./components/MessageList";
import { MobileSessions } from "./components/MobileSessions";
import { SessionHeading } from "./components/SessionHeading";
import { SessionSidebar } from "./components/SessionSidebar";
import { SettingsModal, type SettingsTab } from "./components/SettingsModal";
import { SetupScreen } from "./components/SetupScreen";
import { SkillsModal } from "./components/SkillsModal";
import { StatusLine } from "./components/StatusLine";
import { SubagentDrawer } from "./components/SubagentDrawer";
import { QueuedPromptTray } from "./components/QueuedPromptTray";
import { ToastOverlay } from "./components/ToastOverlay";
import { TodoTray } from "./components/TodoTray";
import { TaskTray } from "./components/TaskTray";
import { WorkspaceStage } from "./components/WorkspaceStage";
import { WorkspaceSwitcher } from "./components/WorkspaceSwitcher";
import { initLocale, locale, setLocale, t } from "./i18n";
import { initApp, reconnectNow, store } from "./store";
import { initTheme, resolvedTheme, toggleTheme } from "./theme";

const SIDEBAR_STORAGE_KEY = "letcode.sidebarCollapsed";

interface FirstSendFrame {
  sessionId: string;
  input: HTMLTextAreaElement;
  keyboard: boolean;
  inputRect: DOMRect;
  logoRect: DOMRect;
  statusRect: DOMRect;
}

interface LogoExit {
  rect: DOMRect;
  duration: number;
}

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
  const [drawerKeyboard, setDrawerKeyboard] = createSignal(false);
  let drawerTrigger: HTMLButtonElement | undefined;
  const [settingsOpen, setSettingsOpen] = createSignal(false);
  const [skillsOpen, setSkillsOpen] = createSignal(false);
  const [agentsOpen, setAgentsOpen] = createSignal(false);
  const [subagentsOpen, setSubagentsOpen] = createSignal(false);
  const [subagentInitialId, setSubagentInitialId] = createSignal<string | null>(null);
  const [helpOpen, setHelpOpen] = createSignal(false);
  const [usageOpen, setUsageOpen] = createSignal(false);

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
  const [stageMotion, setStageMotion] = createSignal(false);
  const [logoExit, setLogoExit] = createSignal<LogoExit | null>(null);

  let composerDockRef: HTMLDivElement | undefined;
  let messagesStageRef: HTMLDivElement | undefined;
  let introLogoRef: HTMLDivElement | undefined;
  let statusSlotRef: HTMLDivElement | undefined;
  let pendingFirstSend: FirstSendFrame | null = null;
  let motion: { sessionId: string; token: number } | null = null;
  let motionToken = 0;
  let motionTimer = 0;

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

  onMount(() => {
    void initApp();

    const cancelOnResize = () => clearFirstSendMotion();
    window.addEventListener("resize", cancelOnResize);
    onCleanup(() => window.removeEventListener("resize", cancelOnResize));

    const vv = window.visualViewport;
    if (vv) {
      const syncHeight = () => {
        clearFirstSendMotion();
        setViewportHeight(`${Math.round(vv.height)}px`);
      };
      vv.addEventListener("resize", syncHeight);
      onCleanup(() => vv.removeEventListener("resize", syncHeight));
    }
    onCleanup(() => clearFirstSendMotion());
  });

  const [showSessionProgress, setShowSessionProgress] = createSignal(false);

  createEffect(() => {
    if (!store.sessionTransition && !store.workspaceTransition) {
      setShowSessionProgress(false);
      return;
    }
    const timer = window.setTimeout(() => setShowSessionProgress(true), 200);
    onCleanup(() => window.clearTimeout(timer));
  });

  let composerRecall: ((text: string) => void) | null = null;
  const sessionStatus = () => store.snapshot?.session.status ?? "idle";
  const hasDockedTray = () =>
    (store.snapshot?.pending_permissions.length ?? 0) > 0 ||
    (store.snapshot?.pending_questions.length ?? 0) > 0 ||
    (store.snapshot?.tasks.length ?? 0) > 0 ||
    (store.snapshot?.todos.length ?? 0) > 0 ||
    (store.snapshot?.queued_prompts.length ?? 0) > 0 ||
    todoForceEmpty();
  const dockedTrayExit = useModalExit(hasDockedTray, 210);
  const isEmptySession = () =>
    Boolean(store.snapshot) &&
    !store.sessionTransition &&
    !store.workspaceTransition &&
    store.messages.length === 0 &&
    (store.snapshot?.shells.length ?? 0) === 0 &&
    !store.snapshot?.active_turn &&
    (store.snapshot?.pending_questions.length ?? 0) === 0 &&
    (store.snapshot?.todos.length ?? 0) === 0 &&
    (store.snapshot?.tasks.length ?? 0) === 0 &&
    store.compactionPreview === null;

  function firstSendDuration(keyboard: boolean): number {
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      return 150;
    }
    if (keyboard) return 180;
    return window.matchMedia("(pointer: coarse)").matches ? 360 : 240;
  }

  function clearFirstSendMotion() {
    motionToken += 1;
    window.clearTimeout(motionTimer);
    pendingFirstSend = null;
    motion = null;
    for (const el of [composerDockRef, statusSlotRef, messagesStageRef]) {
      if (!el) continue;
      el.classList.remove("stage-flip", "stage-messages-in");
      el.style.removeProperty("--stage-flip-x");
      el.style.removeProperty("--stage-flip-y");
      el.style.removeProperty("animation-duration");
    }
    setLogoExit(null);
    setStageMotion(false);
  }

  function captureFirstSend(input: HTMLTextAreaElement, keyboard: boolean) {
    clearFirstSendMotion();
    const composer = composerDockRef;
    const logo = introLogoRef;
    const status = statusSlotRef;
    if (!composer || !logo || !status) return;
    pendingFirstSend = {
      sessionId: store.snapshot?.session.id ?? "",
      input,
      keyboard,
      inputRect: input.getBoundingClientRect(),
      logoRect: logo.getBoundingClientRect(),
      statusRect: status.getBoundingClientRect(),
    };
    setStageMotion(true);
  }

  function startFirstSendMotion(frame: FirstSendFrame) {
    pendingFirstSend = null;
    const composer = composerDockRef;
    const status = statusSlotRef;
    const messages = messagesStageRef;
    if (!composer || !status || !messages) {
      setStageMotion(false);
      return;
    }
    const token = ++motionToken;
    motion = { sessionId: frame.sessionId, token };
    const duration = firstSendDuration(frame.keyboard);
    setLogoExit({ rect: frame.logoRect, duration });

    const flip = (el: HTMLElement, from: DOMRect, to: DOMRect) => {
      el.style.setProperty("--stage-flip-x", `${Math.round(from.left - to.left)}px`);
      el.style.setProperty("--stage-flip-y", `${Math.round(from.top - to.top)}px`);
      el.style.animationDuration = `${duration}ms`;
      el.classList.add("stage-flip");
    };
    flip(composer, frame.inputRect, frame.input.getBoundingClientRect());
    flip(status, frame.statusRect, status.getBoundingClientRect());
    messages.style.animationDuration = `${duration}ms`;
    messages.classList.add("stage-messages-in");

    motionTimer = window.setTimeout(() => {
      if (token === motionToken) clearFirstSendMotion();
    }, duration + 40);
  }

  createEffect(() => {
    const empty = isEmptySession();
    const sessionId = store.snapshot?.session.id ?? null;
    const switching = store.sessionTransition !== null;
    if (pendingFirstSend) {
      if (switching || pendingFirstSend.sessionId !== sessionId) {
        pendingFirstSend = null;
        setStageMotion(false);
      } else if (!empty) {
        startFirstSendMotion(pendingFirstSend);
      }
    }
    if (motion && (empty || switching || motion.sessionId !== sessionId)) {
      clearFirstSendMotion();
    }
  });

  const connectionLabel = () => {
    if (!store.snapshot || store.workspaceTransition) {
      return null;
    }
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
      when={store.authStatus === "authenticated" && !store.setupRequired}
      fallback={
        <Switch
          fallback={
            <div class="flex h-dvh flex-col items-center justify-center gap-3 bg-[var(--bg-canvas)] text-sm text-[var(--text-muted)]">
              <div class="h-5 w-5 animate-spin rounded-full border-2 border-[var(--border-strong)] border-t-[var(--accent)]" />
              <span>{t("app.connecting")}</span>
            </div>
          }
        >
          <Match when={store.authStatus === "unauthenticated"}>
            <LoginScreen />
          </Match>
          <Match when={store.authStatus === "authenticated"}>
            <SetupScreen />
          </Match>
        </Switch>
      }
    >
      <div
        style={{ height: viewportHeight() }}
        class="terminal-app flex overflow-hidden bg-[var(--bg-canvas)] text-[var(--text-primary)]"
      >
        <aside
          class={`terminal-sidebar-shell sidebar-shell hidden shrink-0 overflow-hidden bg-[var(--bg-sidebar)] lg:block ${
            sidebarCollapsed()
              ? "w-0 border-r-0 opacity-0"
              : "w-[264px] border-r border-[var(--border-subtle)] opacity-100"
          }`}
        >
          <div class="h-full w-[264px]">
            <SessionSidebar open={!sidebarCollapsed()} onCollapseDesktop={toggleDesktopSidebar} onOpenHistory={openHistory} />
          </div>
        </aside>

        <MobileSessions
          open={drawerOpen()}
          keyboard={drawerKeyboard()}
          trigger={() => drawerTrigger}
          onOpenChange={setDrawerOpen}
        >
          {(close) => <SessionSidebar open={drawerOpen()} onCloseMobile={close} onOpenHistory={openHistory} />}
        </MobileSessions>

        <div class="flex min-w-0 flex-1 flex-col">
          <header class="terminal-topbar flex h-[50px] shrink-0 items-center justify-between gap-3 border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-3.5 sm:px-5">
            <div class="flex min-w-0 items-center gap-2">
              <button
                ref={drawerTrigger}
                type="button"
                onClick={(event) => {
                  setDrawerKeyboard(event.detail === 0);
                  setDrawerOpen(true);
                }}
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

              <div class={sidebarCollapsed() ? "shrink-0" : "shrink-0 lg:hidden"}>
                <WorkspaceSwitcher variant="header" />
              </div>

              <div class="flex min-w-0 items-center gap-2.5">
                <SessionHeading />

                <Show when={connectionLabel()}>
                  {(label) => (
                    <button
                      type="button"
                      onClick={() => reconnectNow()}
                      title={t("app.reconnectNow")}
                      class="press-scale shrink-0 rounded border border-[var(--warn-border)] bg-[var(--warn-soft)] px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--warn)] transition hover:opacity-85"
                    >
                      {label()}
                    </button>
                  )}
                </Show>

                <Show when={sessionStatus() !== "idle"}>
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
                  onClick={(e) => {
                    setCommandOrigin(e.currentTarget.getBoundingClientRect());
                    openSubagents(null);
                  }}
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
                onClick={toggleTheme}
                title={t("app.toggleTheme")}
                aria-label={t("app.toggleTheme")}
                class="press-scale flex h-8 w-8 items-center justify-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
              >
                <Show
                  when={resolvedTheme() === "dark"}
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

          <ToastOverlay />

          <div
            class="terminal-stage relative flex min-h-0 flex-1 flex-col overflow-hidden"
            data-stage-motion={stageMotion() ? "true" : undefined}
          >
            <Show when={showSessionProgress()}>
              <div class="session-progress-track" aria-hidden="true">
                <div class="session-progress-bar" />
              </div>
            </Show>

            <Show when={store.snapshot} fallback={<WorkspaceStage />}>
              <div
                ref={messagesStageRef}
                class="stage-messages flex min-h-0 flex-col overflow-hidden"
                style={{
                  "flex-grow": isEmptySession() ? "0" : "1",
                  "flex-basis": "0px",
                  opacity: isEmptySession() ? "0" : "1",
                }}
              >
                <MessageList onInspectSubagent={openSubagents} />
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
                  <div class="mx-auto flex max-w-[780px] flex-col items-center px-4 pb-7 pt-4 text-center">
                    <div ref={introLogoRef} class={logoExit() ? "stage-logo-out pointer-events-none fixed z-30" : undefined}
                      style={logoExit() ? {
                        left: `${logoExit()!.rect.left}px`, top: `${logoExit()!.rect.top}px`,
                        "animation-duration": `${matchMedia("(prefers-reduced-motion: reduce)").matches ? 150 : logoExit()!.duration * .3}ms`,
                      } : undefined}>
                      <LetcodeLogo class="h-11 w-auto select-none sm:h-16" />
                    </div>
                  </div>
                </div>
              </div>

              <div ref={composerDockRef} class="terminal-composer-dock shrink-0 bg-[var(--bg-canvas)] px-3.5 pb-1 pt-2 sm:px-6">
                <div class="mx-auto w-full max-w-[780px]">
                  <div
                    class="accordion-grid"
                    data-open={hasDockedTray() ? "true" : "false"}
                    inert={!hasDockedTray() ? true : undefined}
                  >
                    <div class="accordion-inner">
                      <Show when={dockedTrayExit.mounted()}>
                        <div class="overflow-hidden rounded-t-xl border border-b-0 border-[var(--border-strong)] bg-[var(--bg-sidebar)]">
                          <div class="divide-y divide-[var(--border-subtle)]">
                            <InteractionCards />
                            <QuestionPanels />
                            <TaskTray onInspectSubagent={openSubagents} />
                            <TodoTray
                              open={todoOpen()}
                              forceShowEmpty={todoForceEmpty()}
                              onToggle={() => setTodoOpen((v) => !v)}
                              onDismissEmpty={() => setTodoForceEmpty(false)}
                            />
                            <QueuedPromptTray onEditQueued={(text) => composerRecall?.(text)} />
                          </div>
                        </div>
                      </Show>
                    </div>
                  </div>

                  <Composer
                    introLayout={isEmptySession()}
                    onFirstSubmit={captureFirstSend}
                    onRegisterRecall={(fn) => {
                      composerRecall = fn;
                    }}
                    dockedTop={dockedTrayExit.mounted()}
                    onOpenHistory={openHistory}
                    onOpenSettings={openSettings}
                    onOpenSkills={() => setSkillsOpen(true)}
                    onOpenAgents={() => setAgentsOpen(true)}
                    onOpenSubagents={() => openSubagents(null)}
                    onToggleTodos={handleToggleTodos}
                    onOpenHelp={() => setHelpOpen(true)}
                    onOpenUsage={() => setUsageOpen(true)}
                  />
                </div>
              </div>

              <div ref={statusSlotRef} class="terminal-status shrink-0">
                <StatusLine
                  onOpenSettings={openSettings}
                  onToggleTodos={handleToggleTodos}
                  onOpenHelp={() => setHelpOpen(true)}
                />
              </div>

              <div
                class="stage-spacer"
                style={{ "flex-grow": isEmptySession() ? "1.35" : "0" }}
              />
            </Show>

          </div>
        </div>

        <Show when={historySessionId()} keyed>
          {(sessionId) => <HistoryTree sessionId={sessionId} onClose={() => setHistorySessionId(null)} />}
        </Show>
        <Show when={store.workspaces.find((ws) => ws.id === store.activeWorkspaceId)?.remote_url ?? "local"} keyed>
          {(_client) => <>
            <SettingsModal
              open={settingsOpen()}
              initialTab={settingsTab()}
              onTabChange={setSettingsTab}
              onOpenAgents={() => setAgentsOpen(true)}
              onClose={() => setSettingsOpen(false)}
            />
            <AgentsModal open={agentsOpen()} onClose={() => setAgentsOpen(false)} />
          </>}
        </Show>
        <SkillsModal open={skillsOpen()} onClose={() => setSkillsOpen(false)} />
        <SubagentDrawer
          open={subagentsOpen()}
          initialChildId={subagentInitialId()}
          onClose={() => setSubagentsOpen(false)}
        />
        <HelpModal open={helpOpen()} onClose={() => setHelpOpen(false)} />
        <UsageModal open={usageOpen()} onClose={() => setUsageOpen(false)} />
      </div>
    </Show>
  );
}
