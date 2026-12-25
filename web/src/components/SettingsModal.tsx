import { For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { useModalExit } from "./useModalExit";
import { ToggleSwitch } from "./ToggleSwitch";
import { useCommandGrow } from "./useCommandGrow";
import { setCommandOrigin } from "./commandOrigin";
import * as api from "../api";
import { type I18nKey, type Locale, locale, setLocale, t } from "../i18n";
import { formatConfigError } from "./configError";
import { rowLabel } from "../session/queue";
import {
  type DiffDisplayMode,
  type ProcessDisplayMode,
  diffMode,
  processMode,
  setDiffMode,
  setProcessMode,
} from "../preferences";
import {
  logout,
  patchSettings,
  setFakeClient,
  showNotice,
  store,
  toggleMcpServer,
  togglePushSubscription,
  toggleRedact,
} from "../store";
import { type ThemeMode, setTheme, theme } from "../theme";
import type { ConfigSnapshotResponse, ModelOptionView } from "../types";
import { ProvidersConfigSection } from "./ProvidersConfigSection";
import { type ConfigField, ConfigFieldsSection } from "./ConfigFieldsSection";
import { type FastModeTier, resolveFastModes } from "./fastMode";
import { createTabIndicator, prefersReducedMotion, TAB_MOTION } from "./createTabIndicator";
import "./SettingsTabs.css";

export type SettingsTab = "model" | "providers" | "agents" | "safety" | "mcp" | "general";

interface SettingsModalProps {
  open: boolean;
  initialTab?: SettingsTab;
  onTabChange?: (tab: SettingsTab) => void;
  onOpenAgents?: () => void;
  onClose: () => void;
}

const PERMISSION_OPTIONS: {
  value: string;
  labelKey: I18nKey;
  descKey: I18nKey;
  danger?: boolean;
}[] = [
  { value: "safe", labelKey: "settings.permission.safe", descKey: "settings.permission.safeDesc" },
  { value: "default", labelKey: "settings.permission.default", descKey: "settings.permission.defaultDesc" },
  { value: "auto", labelKey: "settings.permission.auto", descKey: "settings.permission.autoDesc" },
  { value: "yolo", labelKey: "settings.permission.yolo", descKey: "settings.permission.yoloDesc", danger: true },
];

const FAST_OPTIONS: {
  value: "off" | FastModeTier;
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  { value: "off", labelKey: "settings.fast.off", descKey: "settings.fast.offDesc" },
  { value: "fast", labelKey: "settings.fast.fast", descKey: "settings.fast.fastDesc" },
  { value: "ultrafast", labelKey: "settings.fast.ultrafast", descKey: "settings.fast.ultrafastDesc" },
];

const SUBMIT_WHILE_RUNNING_OPTIONS: {
  value: "insert" | "queue";
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  {
    value: "insert",
    labelKey: "settings.submitWhileRunning.insert",
    descKey: "settings.submitWhileRunning.insertDesc",
  },
  {
    value: "queue",
    labelKey: "settings.submitWhileRunning.queue",
    descKey: "settings.submitWhileRunning.queueDesc",
  },
];

const FAKE_OPTIONS: {
  value: string | null;
  id: string;
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  { value: null, id: "off", labelKey: "settings.fake.off", descKey: "settings.fake.offDesc" },
  { value: "auto", id: "auto", labelKey: "settings.fake.auto", descKey: "settings.fake.autoDesc" },
  { value: "codex", id: "codex", labelKey: "settings.fake.codex", descKey: "settings.fake.codexDesc" },
  { value: "anthropic", id: "anthropic", labelKey: "settings.fake.anthropic", descKey: "settings.fake.anthropicDesc" },
  { value: "antigravity", id: "antigravity", labelKey: "settings.fake.antigravity", descKey: "settings.fake.antigravityDesc" },
];

const THEMES: ThemeMode[] = ["dark", "light", "system"];
const LOCALES: { value: Locale; label: string }[] = [
  { value: "zh-CN", label: "中文" },
  { value: "en", label: "English" },
];

const SWARM_FIELDS: ConfigField[] = [
  {
    path: ["subagents", "max_concurrent"],
    alias: ["subagents", "max_descendants"],
    kind: "integer",
    min: 1,
    label: "settings.swarm.maxConcurrent",
    hint: "settings.swarm.maxConcurrentHint",
  },
  {
    path: ["subagents", "max_depth"],
    kind: "integer",
    min: 1,
    label: "settings.swarm.maxDepth",
    hint: "settings.swarm.maxDepthHint",
  },
  {
    path: ["subagents", "run_timeout_secs"],
    kind: "integer",
    min: 1,
    label: "settings.swarm.runTimeout",
    hint: "settings.swarm.runTimeoutHint",
  },
];

const RETRY_FIELDS: ConfigField[] = [
  { path: ["global", "retry", "enabled"], kind: "bool", label: "settings.retryPolicy.enabled" },
  {
    path: ["global", "retry", "max_attempts"],
    kind: "integer",
    min: 1,
    max: 9000,
    label: "settings.retryPolicy.maxAttempts",
    hint: "settings.retryPolicy.maxAttemptsHint",
  },
  {
    path: ["global", "retry", "max_recovery_attempts"],
    kind: "integer",
    min: 0,
    max: 10,
    label: "settings.retryPolicy.maxRecovery",
    hint: "settings.retryPolicy.maxRecoveryHint",
    advanced: true,
  },
  {
    path: ["global", "retry", "initial_delay_secs"],
    kind: "integer",
    min: 0,
    label: "settings.retryPolicy.initialDelay",
    advanced: true,
  },
  {
    path: ["global", "retry", "exponential_backoff"],
    kind: "bool",
    label: "settings.retryPolicy.exponential",
    advanced: true,
  },
  {
    path: ["global", "retry", "backoff_multiplier"],
    kind: "float",
    min: 1,
    label: "settings.retryPolicy.multiplier",
    advanced: true,
  },
  {
    path: ["global", "retry", "jitter_secs"],
    kind: "integer",
    min: 0,
    label: "settings.retryPolicy.jitter",
    advanced: true,
  },
];

const SUBAGENT_MODE_OPTIONS: {
  value: "expert" | "swarm";
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  {
    value: "expert",
    labelKey: "settings.agents.mode.expert",
    descKey: "settings.agents.mode.expertDesc",
  },
  {
    value: "swarm",
    labelKey: "settings.agents.mode.swarm",
    descKey: "settings.agents.mode.swarmDesc",
  },
];

const TABS: {
  id: SettingsTab;
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  { id: "model", labelKey: "settings.tab.model", descKey: "settings.section.modelDesc" },
  { id: "providers", labelKey: "settings.tab.providers", descKey: "settings.section.providersDesc" },
  { id: "agents", labelKey: "settings.tab.agents", descKey: "settings.section.agentsDesc" },
  { id: "safety", labelKey: "settings.tab.safety", descKey: "settings.section.safetyDesc" },
  { id: "mcp", labelKey: "settings.tab.mcp", descKey: "settings.section.mcpDesc" },
  { id: "general", labelKey: "settings.tab.general", descKey: "settings.section.generalDesc" },
];

const PROCESS_MODES: ProcessDisplayMode[] = ["result", "compact", "standard", "full"];
const DIFF_MODES: DiffDisplayMode[] = ["compact", "standard", "full"];

function formatCtx(tokens?: number | null): string {
  if (!tokens) return "";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
  return `${Math.round(tokens / 1000)}K`;
}

function TabIcon(props: { id: SettingsTab }) {
  switch (props.id) {
    case "model":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
          <rect x="4" y="4" width="8" height="8" rx="1.6" />
          <path stroke-linecap="round" d="M6.2 1.8v2.2M9.8 1.8v2.2M6.2 12v2.2M9.8 12v2.2M1.8 6.2H4M1.8 9.8H4M12 6.2h2.2M12 9.8h2.2" />
        </svg>
      );
    case "providers":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
          <rect x="2.2" y="2.8" width="11.6" height="4.2" rx="1.2" />
          <rect x="2.2" y="9" width="11.6" height="4.2" rx="1.2" />
          <path stroke-linecap="round" d="M4.8 4.9h2M4.8 11.1h2" />
        </svg>
      );
    case "agents":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
          <rect x="2.2" y="2.5" width="4.8" height="4.5" rx="1" />
          <rect x="9" y="9" width="4.8" height="4.5" rx="1" />
          <path stroke-linecap="round" d="M7 4.8h2.5a1.5 1.5 0 0 1 1.5 1.5V9M4.6 7v2.5A1.5 1.5 0 0 0 6.1 11H9" />
        </svg>
      );
    case "safety":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
          <path stroke-linecap="round" stroke-linejoin="round" d="M8 2 3 4v3.8c0 3.1 2.1 5.6 5 6.4 2.9-.8 5-3.3 5-6.4V4L8 2Z" />
        </svg>
      );
    case "mcp":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
          <path stroke-linecap="round" stroke-linejoin="round" d="M6 2.5v3M10 2.5v3M4 5.5h8v2a4 4 0 0 1-8 0v-2ZM8 11.5v2.2" />
        </svg>
      );
    case "general":
      return (
        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
          <path stroke-linecap="round" d="M2.5 4.5h11M2.5 8h11M2.5 11.5h11" />
          <circle cx="5.5" cy="4.5" r="1.4" fill="var(--bg-sidebar)" />
          <circle cx="10.5" cy="8" r="1.4" fill="var(--bg-sidebar)" />
          <circle cx="6.5" cy="11.5" r="1.4" fill="var(--bg-sidebar)" />
        </svg>
      );
  }
}

export function SettingsModal(props: SettingsModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [activeTab, setActiveTab] = createSignal<SettingsTab>(props.initialTab ?? "model");
  const [modelQuery, setModelQuery] = createSignal("");
  const [expandedMcp, setExpandedMcp] = createSignal<Record<string, boolean>>({});
  const [configData, setConfigData] = createSignal<ConfigSnapshotResponse | null>(null);
  const [permissionDefaultBusy, setPermissionDefaultBusy] = createSignal(false);
  const [configLoading, setConfigLoading] = createSignal(false);
  const [configError, setConfigError] = createSignal<string | null>(null);
  const [editModelTarget, setEditModelTarget] = createSignal<{
    provider: string;
    model: string;
  } | null>(null);
  const [subagentModeBusy, setSubagentModeBusy] = createSignal(false);
  const [submitWhileRunningBusy, setSubmitWhileRunningBusy] = createSignal(false);
  const [dirtyMap, setDirtyMap] = createSignal<Record<string, boolean>>({});
  const [pendingDiscard, setPendingDiscard] = createSignal<(() => void) | null>(null);
  let subviewEscapeHandler: (() => boolean) | null = null;

  const setDirtyFlag = (key: string, dirty: boolean) => {
    setDirtyMap((prev) => (prev[key] === dirty ? prev : { ...prev, [key]: dirty }));
  };
  const hasUnsaved = () => Object.values(dirtyMap()).some(Boolean);

  function guardUnsaved(action: () => void) {
    if (hasUnsaved()) {
      setPendingDiscard(() => action);
      return;
    }
    setPendingDiscard(null);
    action();
  }

  function confirmDiscard() {
    const action = pendingDiscard();
    setPendingDiscard(null);
    setDirtyMap({});
    action?.();
  }

  const desktopTabs: (HTMLButtonElement | undefined)[] = [];
  const mobileTabs: (HTMLButtonElement | undefined)[] = [];
  let desktopNav: HTMLElement | undefined;
  let mobileNav: HTMLElement | undefined;
  let contentEl: HTMLDivElement | undefined;
  let contentAnimation: Animation | undefined;
  let pendingKeyboard = false;

  const activeIndex = () => TABS.findIndex((item) => item.id === activeTab());

  const desktopIndicator = createTabIndicator({
    variant: "vertical",
    activeIndex,
    button: (index) => desktopTabs[index],
    container: () => desktopNav,
  });
  const mobileIndicator = createTabIndicator({
    variant: "horizontal",
    activeIndex,
    button: (index) => mobileTabs[index],
    container: () => mobileNav,
  });

  let processGroup: HTMLDivElement | undefined;
  let diffGroup: HTMLDivElement | undefined;
  let localeGroup: HTMLDivElement | undefined;
  const processButtons: HTMLElement[] = [];
  const diffButtons: HTMLElement[] = [];
  const localeButtons: HTMLElement[] = [];

  const segment = (
    activeIndex: () => number,
    button: (index: number) => HTMLElement | undefined,
    container: () => HTMLElement | undefined,
  ) => createTabIndicator({ variant: "segment", activeIndex, button, container });

  const processIndicator = segment(
    () => PROCESS_MODES.indexOf(processMode()),
    (index) => processButtons[index],
    () => processGroup,
  );
  const diffIndicator = segment(
    () => DIFF_MODES.indexOf(diffMode()),
    (index) => diffButtons[index],
    () => diffGroup,
  );
  const localeIndicator = segment(
    () => LOCALES.findIndex((item) => item.value === locale()),
    (index) => localeButtons[index],
    () => localeGroup,
  );

  createEffect(() => {
    processMode();
    diffMode();
    locale();
    queueMicrotask(() => {
      if (!props.open) return;
      processIndicator.sync();
      diffIndicator.sync();
      localeIndicator.sync();
    });
  });

  async function loadConfigSnapshot() {
    setConfigLoading(true);
    setConfigError(null);
    try {
      const snap = await api.fetchConfig();
      setConfigData(snap);
    } catch (err) {
      setConfigError(formatConfigError(err));
    } finally {
      setConfigLoading(false);
    }
  }

  async function updateSubagentsMode(mode: "expert" | "swarm") {
    const config = configData();
    if (!config || subagentModeBusy()) return;
    setSubagentModeBusy(true);
    try {
      const next = await api.updateConfig({ revision: config.revision, subagents_mode: mode });
      setConfigData(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      showNotice(formatConfigError(err));
    } finally {
      setSubagentModeBusy(false);
    }
  }

  const defaultPermissionMode = () =>
    configData()?.entries.find((entry) => entry.path.join(".") === "permissions.mode")?.display ??
    "default";

  const permissionLabel = (mode: string) => {
    const value = mode === "solo" ? "yolo" : mode;
    return t(
      PERMISSION_OPTIONS.find((opt) => opt.value === value)?.labelKey ??
        "settings.permission.default",
    );
  };

  async function setDefaultPermissionMode(mode: string) {
    const config = configData();
    if (!config || permissionDefaultBusy()) return;
    setPermissionDefaultBusy(true);
    try {
      const next = await api.updateConfig({
        revision: config.revision,
        set_entry: { path: ["permissions", "mode"], kind: "text", value: mode },
      });
      setConfigData(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      showNotice(formatConfigError(err));
    } finally {
      setPermissionDefaultBusy(false);
    }
  }

  async function updateSubmitWhileRunning(mode: "insert" | "queue") {
    const config = configData();
    if (!config || submitWhileRunningBusy()) return;
    setSubmitWhileRunningBusy(true);
    try {
      const next = await api.updateConfig({ revision: config.revision, submit_while_running: mode });
      setConfigData(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      showNotice(formatConfigError(err));
    } finally {
      setSubmitWhileRunningBusy(false);
    }
  }

  let previousFocus: HTMLElement | null = null;

  createEffect(() => {
    if (props.open && props.initialTab) {
      setActiveTab(props.initialTab);
    }
    if (props.open) {
      previousFocus =
        document.activeElement instanceof HTMLElement ? document.activeElement : null;
      void loadConfigSnapshot();
      queueMicrotask(() => {
        if (!props.open || !modalRef) return;
        if (!modalRef.contains(document.activeElement)) {
          modalRef.focus({ preventScroll: true });
        }
      });
    } else {
      setModelQuery("");
      setEditModelTarget(null);
      setPendingDiscard(null);
      setDirtyMap({});
      const target = previousFocus;
      previousFocus = null;
      if (target?.isConnected) {
        target.focus({ preventScroll: true });
      }
    }
  });

  createEffect(() => {
    if (!hasUnsaved()) {
      setPendingDiscard(null);
    }
  });

  createEffect(() => {
    if (!props.open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented) {
        e.preventDefault();
        if (pendingDiscard()) {
          setPendingDiscard(null);
          return;
        }
        if (subviewEscapeHandler?.()) {
          return;
        }
        guardUnsaved(props.onClose);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown));
  });

  createEffect(
    on(
      activeTab,
      () => {
        if (!props.open) return;
        const fast = pendingKeyboard;
        pendingKeyboard = false;
        desktopIndicator.sync({ fast });
        mobileIndicator.sync({ fast });
        mobileTabs[activeIndex()]?.scrollIntoView({ inline: "nearest", block: "nearest" });
      },
      { defer: true },
    ),
  );

  createEffect(
    on(
      activeTab,
      (tab, previous) => {
        if (!previous || !contentEl) return;
        const previousIndex = TABS.findIndex((item) => item.id === previous);
        const nextIndex = TABS.findIndex((item) => item.id === tab);
        if (previousIndex === nextIndex) return;
        const direction = nextIndex > previousIndex ? 1 : -1;
        const desktop = window.matchMedia("(min-width: 640px)").matches;
        const reduced = prefersReducedMotion();
        const keyframes: Keyframe[] = reduced
          ? [{ opacity: 0.55 }, { opacity: 1 }]
          : [
              {
                opacity: 0.55,
                transform: desktop
                  ? `translateY(${direction * 4}px)`
                  : `translateX(${direction * 5}px)`,
              },
              { opacity: 1, transform: "translate(0, 0)" },
            ];
        contentAnimation?.cancel();
        contentAnimation = contentEl.animate(keyframes, {
          duration: reduced ? TAB_MOTION.reduced : 190,
          easing: "cubic-bezier(0.16, 1, 0.3, 1)",
        });
      },
      { defer: true },
    ),
  );

  createEffect(() => {
    if (props.open) {
      queueMicrotask(() => {
        if (!props.open) return;
        desktopIndicator.attach();
        mobileIndicator.attach();
        mobileTabs[activeIndex()]?.scrollIntoView({ inline: "nearest", block: "nearest" });
      });
    } else {
      contentAnimation?.cancel();
      contentAnimation = undefined;
      contentEl = undefined;
      desktopIndicator.reset();
      mobileIndicator.reset();
    }
  });

  function selectTab(tab: SettingsTab, viaKeyboard = false) {
    const changed = tab !== activeTab();
    if (!changed) return;
    guardUnsaved(() => {
      pendingKeyboard = viaKeyboard;
      setActiveTab(tab);
      props.onTabChange?.(tab);
    });
  }

  function onTabKeyDown(event: KeyboardEvent, index: number) {
    const desktop = window.matchMedia("(min-width: 640px)").matches;
    let next: number | null = null;
    if (event.key === (desktop ? "ArrowUp" : "ArrowLeft")) {
      next = (index - 1 + TABS.length) % TABS.length;
    } else if (event.key === (desktop ? "ArrowDown" : "ArrowRight")) {
      next = (index + 1) % TABS.length;
    } else if (event.key === "Home") {
      next = 0;
    } else if (event.key === "End") {
      next = TABS.length - 1;
    }
    if (next === null) return;
    event.preventDefault();
    const nav = (event.currentTarget as HTMLElement).closest("[data-settings-tabs]");
    nav?.querySelectorAll<HTMLButtonElement>("[data-settings-tab]")[next]?.focus();
    selectTab(TABS[next].id, true);
  }

  const settings = () => store.snapshot?.settings;
  const settingPending = (key: string) => store.settingsPending.includes(key);
  const queuedSettings = createMemo(() => (store.snapshot?.pending_queue ?? [])
    .filter((item) => item.kind === "setting" || item.kind === "configuration")
    .map(rowLabel));
  const currentTabMeta = createMemo(
    () => TABS.find((item) => item.id === activeTab()) ?? TABS[0],
  );

  const currentModelOption = createMemo(() => {
    const s = settings();
    if (!s) return undefined;
    return s.models.find((m) => m.id === s.model_id);
  });

  const reasoningChoices = createMemo(
    () => currentModelOption()?.reasoning_efforts ?? [],
  );

  const fastModes = createMemo(() => {
    const modelId = settings()?.model_id;
    return modelId ? resolveFastModes(configData(), modelId) : [];
  });

  const fastOptions = createMemo(() =>
    FAST_OPTIONS.filter(
      (option) =>
        option.value === "off" ||
        fastModes().some((mode) => mode === option.value),
    ),
  );

  const groupedModels = createMemo(() => {
    const models = settings()?.models ?? [];
    const q = modelQuery().trim().toLowerCase();
    const filtered = q
      ? models.filter(
          (m) =>
            m.label.toLowerCase().includes(q) || m.id.toLowerCase().includes(q),
        )
      : models;

    const groups = new Map<string, ModelOptionView[]>();
    for (const model of filtered) {
      const slash = model.id.indexOf("/");
      const provider = slash > 0 ? model.id.slice(0, slash) : "default";
      const list = groups.get(provider);
      if (list) list.push(model);
      else groups.set(provider, [model]);
    }
    return Array.from(groups.entries()).map(([provider, items]) => ({
      provider,
      items,
    }));
  });

  const mcpServers = () => settings()?.mcp_servers ?? [];
  const mcpSwitchesLocked = () => store.snapshot?.session.status !== "idle";
  const onlineMcpCount = () =>
    mcpServers().filter((srv) => srv.status === "online").length;

  const themeLabel = (mode: ThemeMode) => {
    switch (mode) {
      case "dark":
        return t("settings.theme.dark");
      case "light":
        return t("settings.theme.light");
      case "system":
        return t("settings.theme.system");
    }
  };

  function onModalKeyDown(event: KeyboardEvent) {
    if (event.key !== "Tab" || !modalRef) return;
    const focusable = Array.from(
      modalRef.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), textarea:not([disabled]), select:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      ),
    ).filter((el) => el.offsetParent !== null && !el.closest("[inert]"));
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && (document.activeElement === first || document.activeElement === modalRef)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-5`}
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            guardUnsaved(props.onClose);
          }
        }}
      >
        <div
          ref={modalRef}
          role="dialog"
          aria-modal="true"
          aria-labelledby="settings-modal-title"
          tabindex="-1"
          onKeyDown={onModalKeyDown}
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex h-[88dvh] w-full max-w-[740px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] outline-none sm:h-[min(600px,84dvh)] sm:flex-row sm:rounded-2xl`}
        >
          <aside class="hidden w-[196px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] p-3.5 sm:flex">
            <div class="mb-3 px-2 pt-0.5">
              <div id="settings-modal-title" class="text-[14.5px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
                {t("settings.title")}
              </div>
              <div class="mt-0.5 truncate font-mono text-[11px] text-[var(--text-muted)]">
                {store.snapshot?.workspace_name ?? "letcode"}
              </div>
            </div>

            <nav
              ref={(el) => {
                desktopNav = el;
              }}
              role="tablist"
              aria-orientation="vertical"
              aria-label={t("settings.title")}
              data-settings-tabs
              class="relative space-y-1"
            >
              <div
                class="settings-tab-indicator"
                data-variant="vertical"
                style={desktopIndicator.style()}
              />
              <For each={TABS}>
                {(tab, index) => {
                  const selected = () => activeTab() === tab.id;
                  return (
                    <button
                      type="button"
                      role="tab"
                      aria-selected={selected()}
                      tabindex={selected() ? 0 : -1}
                      ref={(el) => {
                        desktopTabs[index()] = el;
                      }}
                      data-settings-tab
                      onClick={(event) => selectTab(tab.id, event.detail === 0)}
                      onKeyDown={(event) => onTabKeyDown(event, index())}
                      class={`press-scale relative flex w-full items-center justify-between gap-2 rounded-lg px-2.5 py-2 text-left text-[12.5px] font-medium transition ${
                        selected()
                          ? "text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <span class="flex min-w-0 items-center gap-2.5">
                        <span class={selected() ? "text-[var(--accent)]" : "text-[var(--text-muted)]"}>
                          <TabIcon id={tab.id} />
                        </span>
                        <span class="truncate">{t(tab.labelKey)}</span>
                      </span>

                      <Show when={tab.id === "providers" && (configData()?.providers.length ?? 0) > 0}>
                        <span class="rounded bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                          {configData()!.providers.length}
                        </span>
                      </Show>
                      <Show when={tab.id === "mcp" && mcpServers().length > 0}>
                        <span class="rounded bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                          {onlineMcpCount()}/{mcpServers().length}
                        </span>
                      </Show>
                    </button>
                  );
                }}
              </For>
            </nav>
          </aside>

          <div class="flex min-h-0 min-w-0 flex-1 flex-col">
            <div class="shrink-0 border-b border-[var(--border-subtle)] px-5 py-3.5 sm:px-6 sm:py-4">
              <div class="flex items-start justify-between gap-3">
                <div class="min-w-0">
                  <h2 class="text-[15px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
                    {t(currentTabMeta().labelKey)}
                  </h2>
                  <p class="mt-0.5 text-[12px] text-[var(--text-muted)]">
                    {t(currentTabMeta().descKey)}
                  </p>
                </div>
                <button
                  type="button"
                  onClick={() => guardUnsaved(props.onClose)}
                  aria-label={t("settings.close")}
                  class="press-scale flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                    <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
                  </svg>
                </button>
              </div>

              <div
                ref={(el) => {
                  mobileNav = el;
                }}
                role="tablist"
                aria-orientation="horizontal"
                aria-label={t("settings.title")}
                data-settings-tabs
                class="relative mt-3 flex gap-1.5 overflow-x-auto pb-0.5 [scrollbar-width:none] [&::-webkit-scrollbar]:hidden sm:hidden"
              >
                <div
                  class="settings-tab-indicator"
                  data-variant="horizontal"
                  style={mobileIndicator.style()}
                />
                <For each={TABS}>
                  {(tab, index) => {
                    const selected = () => activeTab() === tab.id;
                    return (
                      <button
                        type="button"
                        role="tab"
                        aria-selected={selected()}
                        tabindex={selected() ? 0 : -1}
                        ref={(el) => {
                          mobileTabs[index()] = el;
                        }}
                        data-settings-tab
                        onClick={(event) => selectTab(tab.id, event.detail === 0)}
                        onKeyDown={(event) => onTabKeyDown(event, index())}
                        class={`press-scale relative inline-flex shrink-0 items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-[12px] font-medium transition ${
                          selected()
                            ? "border-transparent text-[var(--text-primary)]"
                            : "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)]"
                        }`}
                      >
                        <span class="relative z-10 inline-flex items-center gap-1.5">
                          <TabIcon id={tab.id} />
                          <span>{t(tab.labelKey)}</span>
                        </span>
                      </button>
                    );
                  }}
                </For>
              </div>
            </div>

            <div
              ref={(el) => {
                contentEl = el;
              }}
              role="tabpanel"
              aria-label={t(currentTabMeta().labelKey)}
              data-settings-scroll
              class="min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-contain px-5 pt-4 pb-[max(1rem,env(safe-area-inset-bottom))] [scrollbar-gutter:stable] sm:px-6 sm:py-5"
            >
              <div
                class="accordion-grid"
                data-open={pendingDiscard() ? "true" : "false"}
                inert={!pendingDiscard() ? true : undefined}
              >
                <div class="accordion-inner">
                  <div
                    role={pendingDiscard() ? "alert" : undefined}
                    class="mb-4 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-[var(--warn-border)] bg-[var(--warn-soft)] px-3 py-2 text-xs text-[var(--warn)]"
                  >
                    <span>{t("settings.unsavedPrompt")}</span>
                    <div class="flex items-center gap-1.5">
                      <button
                        type="button"
                        onClick={() => setPendingDiscard(null)}
                        class="press-scale rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
                      >
                        {t("settings.keepEditing")}
                      </button>
                      <button
                        type="button"
                        onClick={confirmDiscard}
                        class="press-scale rounded-md bg-[var(--danger)] px-2.5 py-1 text-[11px] font-semibold text-white hover:opacity-90"
                      >
                        {t("settings.discardChanges")}
                      </button>
                    </div>
                  </div>
                </div>
              </div>
              <Show when={configError()}>
                {(error) => (
                  <div role="alert" class="anim-inline-in mb-4 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] p-3 text-xs text-[var(--danger)]">
                    <p>{t("settings.configLoadFailed")} · {error()}</p>
                    <button type="button" disabled={configLoading()} onClick={() => void loadConfigSnapshot()} class="press-scale mt-2 underline disabled:opacity-50">
                      {t("settings.retry")}
                    </button>
                  </div>
                )}
              </Show>
              <Show when={store.settingsPending.length || queuedSettings().length}>
                <div role="status" class="mb-4 max-h-28 space-y-1 overflow-y-auto rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-2 text-xs text-[var(--text-secondary)]">
                  <Show when={store.settingsPending.length}>{t("queue.submitting")}</Show>
                  <For each={queuedSettings()}>
                    {(label) => <div class="break-words">{t("queue.pending")} · {label}</div>}
                  </For>
                </div>
              </Show>
              <Show when={activeTab() === "model" && settings()}>
                {(s) => (
                  <div class="space-y-6">
                    <section>
                      <div class="mb-2 flex items-center justify-between gap-2">
                        <label class="text-[12px] font-semibold text-[var(--text-primary)]">
                          {t("settings.model")}
                        </label>
                        <span class="truncate font-mono text-[11px] text-[var(--text-muted)]">
                          {s().model_label} · {s().model_id}
                        </span>
                      </div>
                      <div class="mb-3 flex flex-wrap items-center justify-between gap-2 text-xs text-[var(--text-muted)]">
                        <p>{t("settings.sessionModelHint")}</p>
                        <button
                          type="button"
                          onClick={() => {
                            const route = s().model_id;
                            const separator = route.indexOf("/");
                            if (separator > 0) {
                              setEditModelTarget({
                                provider: route.slice(0, separator),
                                model: route.slice(separator + 1),
                              });
                            }
                            selectTab("providers", false);
                          }}
                          class="text-[var(--text-primary)] underline"
                        >
                          {t("settings.editModelConfig")}
                        </button>
                      </div>

                      <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
                        <div class="flex items-center gap-2 border-b border-[var(--border-subtle)] px-3 py-2">
                          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]">
                            <circle cx="7.2" cy="7.2" r="4.2" />
                            <path stroke-linecap="round" d="m10.5 10.5 3 3" />
                          </svg>
                          <input
                            type="text"
                            value={modelQuery()}
                            onInput={(e) => setModelQuery(e.currentTarget.value)}
                            placeholder={t("settings.modelSearch")}
                            class="w-full bg-transparent text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
                          />
                        </div>

                        <div class="max-h-[210px] overflow-y-auto p-1.5">
                          <Show
                            when={groupedModels().length > 0}
                            fallback={
                              <div class="px-3 py-5 text-center text-xs text-[var(--text-muted)]">
                                <p>{t(modelQuery().trim() ? "settings.modelNoMatches" : "composer.noModels")}</p>
                                <button type="button" onClick={() => modelQuery().trim() ? setModelQuery("") : selectTab("providers", false)} class="mt-2 text-[var(--text-primary)] underline">
                                  {t(modelQuery().trim() ? "settings.clearSearch" : "settings.manageModels")}
                                </button>
                              </div>
                            }
                          >
                            <For each={groupedModels()}>
                              {(group) => (
                                <div class="mb-1.5 last:mb-0">
                                  <div class="px-2.5 py-1 text-[10.5px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                                    {group.provider}
                                  </div>
                                  <For each={group.items}>
                                    {(model) => {
                                      const active = () => model.id === s().model_id;
                                      const ctx = formatCtx(model.context_window_tokens);
                                      return (
                                        <button
                                          type="button"
                                          aria-pressed={active()}
                                          disabled={settingPending("model_id")}
                                          onClick={() => void patchSettings({ model_id: model.id })}
                                          class={`flex w-full items-center justify-between gap-3 rounded-lg px-2.5 py-1.5 text-left transition disabled:cursor-not-allowed disabled:opacity-50 ${
                                            active()
                                              ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                                              : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                                          }`}
                                        >
                                          <div class="min-w-0">
                                            <div class="truncate text-[12.5px] font-medium">
                                              {model.label}
                                            </div>
                                            <div class="truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                                              {model.id}
                                            </div>
                                          </div>
                                          <div class="flex shrink-0 items-center gap-2">
                                            <Show when={ctx}>
                                              <span class="rounded bg-[var(--bg-canvas)]/70 px-1.5 py-0.5 font-mono text-[10.5px] text-[var(--text-muted)]">
                                                {ctx}
                                              </span>
                                            </Show>
                                            <Show when={active()}>
                                              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" class="h-3.5 w-3.5 text-[var(--text-primary)]">
                                                <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                                              </svg>
                                            </Show>
                                          </div>
                                        </button>
                                      );
                                    }}
                                  </For>
                                </div>
                              )}
                            </For>
                          </Show>
                        </div>
                      </div>
                    </section>

                    <section>
                      <label class="mb-2 block text-[12px] font-semibold text-[var(--text-primary)]">
                        {t("settings.reasoning")}
                      </label>
                      <Show
                        when={reasoningChoices().length > 0}
                        fallback={
                          <div class="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2.5 text-xs text-[var(--text-muted)]">
                            {t("settings.reasoningNone")}
                          </div>
                        }
                      >
                        <div class="flex flex-wrap gap-1.5">
                          <For each={reasoningChoices()}>
                            {(level) => (
                              <button
                                type="button"
                                aria-pressed={s().reasoning_effort === level}
                                disabled={settingPending("reasoning_effort")}
                                onClick={() => void patchSettings({ reasoning_effort: level })}
                                class={`press-scale rounded-lg border px-3 py-1.5 font-mono text-[12px] font-medium transition disabled:cursor-not-allowed disabled:opacity-50 ${
                                  s().reasoning_effort === level
                                    ? "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                                    : "border-[var(--border-subtle)] bg-[var(--bg-surface)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                                }`}
                              >
                                {level}
                              </button>
                            )}
                          </For>
                        </div>
                      </Show>
                    </section>

                    <Show when={fastModes().length > 0}>
                      <section>
                        <label class="mb-2 block text-[12px] font-semibold text-[var(--text-primary)]">
                          {t("settings.fastMode")}
                        </label>
                        <div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
                          <For each={fastOptions()}>
                            {(opt) => {
                              const active = () => (s().fast_mode ?? "off") === opt.value;
                              return (
                                <button
                                  type="button"
                                  aria-pressed={active()}
                                  disabled={settingPending("fast_mode")}
                                  onClick={() =>
                                    void patchSettings({
                                      fast_mode: opt.value === "off" ? null : opt.value,
                                    })
                                  }
                                  class={`press-scale rounded-xl border p-3 text-left transition disabled:cursor-not-allowed disabled:opacity-50 ${
                                    active()
                                      ? "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)]"
                                      : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]"
                                  }`}
                                >
                                  <div
                                    class={`text-[12.5px] font-semibold ${
                                      active() ? "text-[var(--text-primary)]" : "text-[var(--text-secondary)]"
                                    }`}
                                  >
                                    {t(opt.labelKey)}
                                  </div>
                                  <div class="mt-0.5 text-[11px] leading-snug text-[var(--text-muted)]">
                                    {t(opt.descKey)}
                                  </div>
                                </button>
                              );
                            }}
                          </For>
                        </div>
                      </section>
                    </Show>
                  </div>
                )}
              </Show>

              <Show when={activeTab() === "providers"}>
                <ProvidersConfigSection
                  config={configData()}
                  loading={configLoading()}
                  editTarget={editModelTarget()}
                  onEditTargetConsumed={() => setEditModelTarget(null)}
                  onUpdated={(next) => setConfigData(next)}
                  onDirtyChange={(dirty) => setDirtyFlag("providers", dirty)}
                  onRegisterEscape={(handler) => {
                    subviewEscapeHandler = handler;
                  }}
                />
              </Show>

              <Show when={activeTab() === "agents"}>
                <div class="space-y-6">
                  <section>
                    <label class="mb-2 block text-[12px] font-semibold text-[var(--text-primary)]">
                      {t("settings.agents.modeTitle")}
                    </label>
                    <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                      <For each={SUBAGENT_MODE_OPTIONS}>
                        {(opt) => {
                          const active = () =>
                            (configData()?.subagents_mode ?? "expert") === opt.value;
                          return (
                            <button
                              type="button"
                              aria-pressed={active()}
                              disabled={subagentModeBusy()}
                              onClick={() => void updateSubagentsMode(opt.value)}
                              class={`press-scale rounded-xl border p-3 text-left transition ${
                                active()
                                  ? "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)]"
                                  : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]"
                              }`}
                            >
                              <div
                                class={`text-[12.5px] font-semibold ${
                                  active() ? "text-[var(--text-primary)]" : "text-[var(--text-secondary)]"
                                }`}
                              >
                                {t(opt.labelKey)}
                              </div>
                              <div class="mt-0.5 text-[11px] leading-snug text-[var(--text-muted)]">
                                {t(opt.descKey)}
                              </div>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </section>

                  <section class="flex items-center justify-between gap-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3">
                    <div class="min-w-0">
                      <div class="text-[12.5px] font-semibold text-[var(--text-primary)]">
                        {t("agents.title")}
                      </div>
                      <div class="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                        {t("agents.subtitle")}
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={(e) => {
                        setCommandOrigin(e.currentTarget.getBoundingClientRect());
                        props.onClose();
                        props.onOpenAgents?.();
                      }}
                      class="press-scale shrink-0 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-canvas)] px-3 py-1.5 text-[11.5px] font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
                    >
                      {t("settings.agents.openPanel")}
                    </button>
                  </section>

                  <Show when={configData()}>
                    {(cfg) => (
                      <section class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
                        <div class="border-b border-[var(--border-subtle)] px-4 py-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                          {t("settings.submitWhileRunning")}
                        </div>
                        <div class="grid grid-cols-1 gap-2 p-4 sm:grid-cols-2">
                          <For each={SUBMIT_WHILE_RUNNING_OPTIONS}>
                            {(opt) => {
                              const active = () =>
                                (cfg().submit_while_running ?? "insert") === opt.value;
                              return (
                                <button
                                  type="button"
                                  aria-pressed={active()}
                                  disabled={submitWhileRunningBusy()}
                                  onClick={() => void updateSubmitWhileRunning(opt.value)}
                                  class={`press-scale rounded-xl border p-3 text-left transition disabled:opacity-50 ${
                                    active()
                                      ? "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)]"
                                      : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]"
                                  }`}
                                >
                                  <div
                                    class={`text-[12px] font-medium ${
                                      active()
                                        ? "text-[var(--text-primary)]"
                                        : "text-[var(--text-secondary)]"
                                    }`}
                                  >
                                    {t(opt.labelKey)}
                                  </div>
                                  <div class="mt-1 text-[11px] leading-relaxed text-[var(--text-muted)]">
                                    {t(opt.descKey)}
                                  </div>
                                </button>
                              );
                            }}
                          </For>
                        </div>
                      </section>
                    )}
                  </Show>

                  <Show when={configData()?.subagents_mode === "swarm" && configData()}>
                    {(cfg) => (
                      <ConfigFieldsSection
                        title="settings.swarm.title"
                        description="settings.swarm.description"
                        fields={SWARM_FIELDS}
                        config={cfg()}
                        onUpdated={setConfigData}
                        onDirtyChange={(dirty) => setDirtyFlag("swarm", dirty)}
                      />
                    )}
                  </Show>

                  <Show when={configData()}>
                    {(cfg) => (
                      <ConfigFieldsSection
                        title="settings.retryPolicy.title"
                        description="settings.retryPolicy.description"
                        fields={RETRY_FIELDS}
                        config={cfg()}
                        onUpdated={setConfigData}
                        onDirtyChange={(dirty) => setDirtyFlag("retry", dirty)}
                      />
                    )}
                  </Show>
                </div>
              </Show>

              <Show when={activeTab() === "safety" && settings()}>
                {(s) => (
                  <div class="space-y-6">
                    <section>
                      <label class="mb-2 block text-[12px] font-semibold text-[var(--text-primary)]">
                        {t("settings.permissionMode")}
                      </label>
                      <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                        <For each={PERMISSION_OPTIONS}>
                          {(opt) => {
                            const active = () => s().permission_mode === opt.value;
                            return (
                              <button
                                type="button"
                                aria-pressed={active()}
                                onClick={() => void patchSettings({ permission_mode: opt.value })}
                                class={`press-scale rounded-xl border p-3 text-left transition ${
                                  active()
                                    ? opt.danger
                                      ? "border-[var(--warn-border)] bg-[var(--warn-soft)]"
                                      : "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)]"
                                    : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]"
                                }`}
                              >
                                <div class="flex items-center justify-between gap-2">
                                  <span
                                    class={`text-[12.5px] font-semibold ${
                                      active()
                                        ? opt.danger
                                          ? "text-[var(--warn)]"
                                          : "text-[var(--text-primary)]"
                                        : "text-[var(--text-secondary)]"
                                    }`}
                                  >
                                    {t(opt.labelKey)}
                                  </span>
                                  <Show when={active()}>
                                    <svg
                                      viewBox="0 0 16 16"
                                      fill="none"
                                      stroke="currentColor"
                                      stroke-width="2"
                                      class={`h-3.5 w-3.5 shrink-0 ${
                                        opt.danger ? "text-[var(--warn)]" : "text-[var(--text-primary)]"
                                      }`}
                                    >
                                      <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                                    </svg>
                                  </Show>
                                </div>
                                <div class="mt-0.5 text-[11px] leading-snug text-[var(--text-muted)]">
                                  {t(opt.descKey)}
                                </div>
                              </button>
                            );
                          }}
                        </For>
                      </div>
                      <Show when={configData()}>
                        <div class="mt-2 flex flex-wrap items-center justify-between gap-2 text-[11px] text-[var(--text-muted)]">
                          <span>
                            {t("settings.permissionDefault", {
                              mode: permissionLabel(defaultPermissionMode()),
                            })}
                          </span>
                          <Show when={defaultPermissionMode() !== s().permission_mode}>
                            <button
                              type="button"
                              disabled={permissionDefaultBusy()}
                              onClick={() => void setDefaultPermissionMode(s().permission_mode)}
                              class="press-scale rounded-md px-2 py-1 font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-50"
                            >
                              {t("settings.permissionMakeDefault")}
                            </button>
                          </Show>
                        </div>
                      </Show>
                    </section>

                    <section class="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-4">
                      <div class="flex items-start justify-between gap-4">
                        <div class="min-w-0">
                          <div class="flex flex-wrap items-center gap-2">
                            <span class="text-[13px] font-semibold text-[var(--text-primary)]">
                              {t("settings.redactTitle")}
                            </span>
                            <span
                              class={`rounded-full px-2 py-0.5 text-[10.5px] font-medium ${
                                s().redact_enabled
                                  ? "bg-[var(--ok-soft)] text-[var(--ok)]"
                                  : "bg-[var(--bg-input)] text-[var(--text-muted)]"
                              }`}
                            >
                              {s().redact_enabled
                                ? s().redact_status
                                  ? s().redact_status
                                  : t("settings.redactOn")
                                : t("settings.redactOff")}
                            </span>
                          </div>
                          <p class="mt-1 text-[11.5px] leading-relaxed text-[var(--text-muted)]">
                            {t("settings.redactDesc")}
                          </p>
                        </div>
                        <ToggleSwitch
                          checked={Boolean(s().redact_enabled)}
                          onChange={() => void toggleRedact()}
                          ariaLabel={t("settings.redactTitle")}
                        />
                      </div>
                    </section>

                    <section>
                      <div class="mb-2">
                        <div class="text-[12px] font-semibold text-[var(--text-primary)]">
                          {t("settings.fakeTitle")}
                        </div>
                        <div class="mt-0.5 text-[11.5px] text-[var(--text-muted)]">
                          {t("settings.fakeDesc")}
                        </div>
                      </div>
                      <div class="grid grid-cols-1 gap-2 sm:grid-cols-2">
                        <For each={FAKE_OPTIONS}>
                          {(opt) => {
                            const active = () =>
                              (s().fake_client ?? null) === opt.value;
                            return (
                              <button
                                type="button"
                                aria-pressed={active()}
                                disabled={settingPending("fake_client")}
                                onClick={() => void setFakeClient(opt.value)}
                                class={`press-scale rounded-xl border p-3 text-left transition ${
                                  active()
                                    ? "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)]"
                                    : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)]"
                                }`}
                              >
                                <div class="flex items-center justify-between gap-2">
                                  <span
                                    class={`text-[12.5px] font-semibold ${
                                      active() ? "text-[var(--text-primary)]" : "text-[var(--text-secondary)]"
                                    }`}
                                  >
                                    {t(opt.labelKey)}
                                  </span>
                                  <span class="font-mono text-[10.5px] text-[var(--text-muted)]">
                                    {opt.id}
                                  </span>
                                </div>
                                <div class="mt-0.5 text-[11px] leading-snug text-[var(--text-muted)]">
                                  {t(opt.descKey)}
                                </div>
                              </button>
                            );
                          }}
                        </For>
                      </div>
                    </section>
                  </div>
                )}
              </Show>

              <Show when={activeTab() === "mcp"}>
                <div class="space-y-6">
                  <section class="space-y-2.5">
                    <div class="text-[12px] font-semibold text-[var(--text-primary)]">
                      {t("settings.mcpTitle")}
                    </div>
                    <Show
                      when={mcpServers().length > 0}
                      fallback={
                        <div class="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)]/50 px-5 py-6 text-center">
                          <div class="text-[12.5px] font-medium text-[var(--text-primary)]">
                            {t("settings.mcpEmpty")}
                          </div>
                          <p class="mt-1 text-[11.5px] text-[var(--text-muted)]">
                            {t("settings.mcpEmptyHint")}
                          </p>
                        </div>
                      }
                    >
                      <p class="text-[11.5px] text-[var(--text-muted)]">
                        {t(mcpSwitchesLocked() ? "settings.mcpBusyHint" : "settings.mcpRestartHint")}
                      </p>
                      <For each={mcpServers()}>
                        {(srv) => {
                          const statusText = () => {
                            if (srv.updating || settingPending(`mcp:${srv.name}`)) {
                              return t("settings.mcpUpdating");
                            }
                            if (srv.status === "online") {
                              return t("settings.mcpOnline", { count: srv.tool_count });
                            }
                            if (srv.status === "offline") return t("settings.mcpOffline");
                            return t("settings.mcpDisabled");
                          };
                          const statusColor = () => {
                            if (srv.updating || settingPending(`mcp:${srv.name}`)) return "text-[var(--warn)]";
                            if (srv.status === "online") return "text-[var(--text-secondary)]";
                            if (srv.status === "offline") return "text-[var(--danger)]";
                            return "text-[var(--text-muted)]";
                          };
                          const tools = () => srv.tools ?? [];
                          const isExpanded = () => Boolean(expandedMcp()[srv.name]);
                          const canExpand = () => srv.status === "online" && tools().length > 0;
                          return (
                            <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
                              <div class="flex items-start justify-between gap-4 px-4 py-3">
                                <button
                                  type="button"
                                  disabled={!canExpand()}
                                  aria-expanded={canExpand() ? isExpanded() : undefined}
                                  onClick={() =>
                                    setExpandedMcp((prev) => ({
                                      ...prev,
                                      [srv.name]: !prev[srv.name],
                                    }))
                                  }
                                  class="min-w-0 flex-1 text-left disabled:cursor-default"
                                >
                                  <div class="flex items-center gap-2">
                                    <span class="truncate font-mono text-[12.5px] font-semibold text-[var(--text-primary)]">
                                      {srv.name}
                                    </span>
                                    <span class={`font-mono text-[11px] ${statusColor()}`}>
                                      {statusText()}
                                    </span>
                                    <Show when={canExpand()}>
                                      <svg
                                        viewBox="0 0 16 16"
                                        fill="currentColor"
                                        class={`h-3 w-3 text-[var(--text-muted)] transition-transform duration-200 ${
                                          isExpanded() ? "rotate-90" : ""
                                        }`}
                                      >
                                        <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                                      </svg>
                                    </Show>
                                  </div>
                                  <Show when={srv.error}>
                                    {(err) => (
                                      <div class="mt-1 break-words font-mono text-[11px] text-[var(--danger)]">
                                        {err()}
                                      </div>
                                    )}
                                  </Show>
                                </button>
                                <ToggleSwitch
                                  checked={srv.enabled}
                                  disabled={
                                    mcpSwitchesLocked() || srv.updating || settingPending(`mcp:${srv.name}`)
                                  }
                                  onChange={() => void toggleMcpServer(srv.name)}
                                  ariaLabel={srv.name}
                                />
                              </div>
                              <Show when={canExpand()}>
                                <div class="accordion-grid" data-open={isExpanded() ? "true" : "false"}>
                                  <div class="accordion-inner">
                                    <div class="max-h-40 divide-y divide-[var(--border-subtle)]/70 overflow-y-auto border-t border-[var(--border-subtle)] bg-[var(--bg-canvas)]/45 px-4 py-1.5">
                                      <For each={tools()}>
                                        {(tool) => (
                                          <div class="py-1.5">
                                            <div class="font-mono text-[11.5px] font-medium text-[var(--text-primary)]">
                                              {tool.name}
                                            </div>
                                            <Show when={tool.description}>
                                              <div class="mt-0.5 line-clamp-2 text-[11px] text-[var(--text-muted)]">
                                                {tool.description}
                                              </div>
                                            </Show>
                                          </div>
                                        )}
                                      </For>
                                    </div>
                                  </div>
                                </div>
                              </Show>
                            </div>
                          );
                        }}
                      </For>
                    </Show>
                  </section>
                </div>
              </Show>

              <Show when={activeTab() === "general"}>
                <div class="space-y-6">
                  <section>
                    <label class="mb-2 block text-[12px] font-semibold text-[var(--text-primary)]">
                      {t("settings.theme")}
                    </label>
                    <div class="grid grid-cols-3 gap-2">
                      <For each={THEMES}>
                        {(mode) => {
                          const active = () => theme() === mode;
                          return (
                            <button
                              type="button"
                              aria-pressed={active()}
                              onClick={(event) => setTheme(mode, event)}
                              class={`press-scale flex flex-col gap-2 rounded-xl border p-2.5 text-left transition ${
                                active()
                                  ? "border-[var(--text-secondary)] bg-[var(--bg-surface-hover)]"
                                  : "border-[var(--border-subtle)] hover:border-[var(--border-strong)]"
                              }`}
                            >
                              <div class="flex h-7 w-full overflow-hidden rounded-md border border-[var(--border-subtle)]">
                                <Show when={mode === "dark"}>
                                  <div class="w-1/3 bg-[#111111]" />
                                  <div class="w-2/3 bg-[#0b0b0b]" />
                                </Show>
                                <Show when={mode === "light"}>
                                  <div class="w-1/3 bg-[#ededed]" />
                                  <div class="w-2/3 bg-[#f5f5f5]" />
                                </Show>
                                <Show when={mode === "system"}>
                                  <div class="w-1/2 bg-[#0b0b0b]" />
                                  <div class="w-1/2 bg-[#f5f5f5]" />
                                </Show>
                              </div>
                              <span
                                class={`text-[12px] font-medium ${
                                  active() ? "text-[var(--text-primary)]" : "text-[var(--text-secondary)]"
                                }`}
                              >
                                {themeLabel(mode)}
                              </span>
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </section>

                  <section class="flex items-center justify-between gap-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3">
                    <div class="text-[12.5px] font-medium text-[var(--text-primary)]">
                      {t("settings.language")}
                    </div>
                    <div
                      ref={(el) => {
                        localeGroup = el;
                        queueMicrotask(() => {
                          if (el.isConnected) localeIndicator.sync({ instant: true });
                        });
                      }}
                      class="relative grid grid-cols-2 gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] p-0.5"
                    >
                      <div class="settings-tab-indicator" data-variant="segment" style={localeIndicator.style()} />
                      <For each={LOCALES}>
                        {(item, index) => (
                          <button
                            type="button"
                            ref={(el) => {
                              localeButtons[index()] = el;
                            }}
                            onClick={() => setLocale(item.value)}
                            class={`press-scale relative z-10 rounded-md px-3 py-1 text-xs font-medium transition ${
                              locale() === item.value
                                ? "text-[var(--text-primary)]"
                                : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                            }`}
                          >
                            {item.label}
                          </button>
                        )}
                      </For>
                    </div>
                  </section>

                  <section class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
                    <div class="border-b border-[var(--border-subtle)] px-4 py-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                      {t("settings.displayTitle")}
                    </div>
                    <div class="divide-y divide-[var(--border-subtle)]">
                      <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                        <span class="font-medium text-[var(--text-primary)]">
                          {t("settings.processMode")}
                        </span>
                        <div
                          ref={(el) => {
                            processGroup = el;
                            queueMicrotask(() => {
                              if (el.isConnected) processIndicator.sync({ instant: true });
                            });
                          }}
                          class="relative grid grid-cols-2 gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] p-0.5 sm:grid-cols-4"
                        >
                          <div class="settings-tab-indicator" data-variant="segment" style={processIndicator.style()} />
                          {PROCESS_MODES.map((mode, index) => (
                            <button
                              type="button"
                              ref={(el) => {
                                processButtons[index] = el;
                              }}
                              onClick={() => setProcessMode(mode)}
                              class={`press-scale relative z-10 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                                processMode() === mode
                                  ? "text-[var(--text-primary)]"
                                  : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              {t(`settings.process.${mode}`)}
                            </button>
                          ))}
                        </div>
                      </div>
                      <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                        <span class="font-medium text-[var(--text-primary)]">
                          {t("settings.diffMode")}
                        </span>
                        <div
                          ref={(el) => {
                            diffGroup = el;
                            queueMicrotask(() => {
                              if (el.isConnected) diffIndicator.sync({ instant: true });
                            });
                          }}
                          class="relative grid grid-cols-3 gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] p-0.5"
                        >
                          <div class="settings-tab-indicator" data-variant="segment" style={diffIndicator.style()} />
                          {DIFF_MODES.map((mode, index) => (
                            <button
                              type="button"
                              ref={(el) => {
                                diffButtons[index] = el;
                              }}
                              onClick={() => setDiffMode(mode)}
                              class={`press-scale relative z-10 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                                diffMode() === mode
                                  ? "text-[var(--text-primary)]"
                                  : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              {t(`settings.diff.${mode}`)}
                            </button>
                          ))}
                        </div>
                      </div>
                    </div>
                  </section>

                  <section class="flex items-center justify-between gap-4 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-4 py-3">
                    <div class="min-w-0">
                      <div class="text-[12.5px] font-medium text-[var(--text-primary)]">
                        {t("settings.pushTitle")}
                      </div>
                      <div class="mt-0.5 text-[11px] text-[var(--text-muted)]">
                        {store.pushEnabled
                          ? t("settings.pushHint")
                          : t("settings.pushDisabled")}
                      </div>
                    </div>
                    <button
                      type="button"
                      disabled={!store.pushEnabled || store.pushBusy}
                      onClick={() => void togglePushSubscription()}
                      class={`press-scale shrink-0 rounded-lg border px-3 py-1.5 text-xs font-medium disabled:cursor-not-allowed disabled:opacity-40 ${
                        store.pushSubscribed
                          ? "border-[var(--ok-border)] bg-[var(--ok-soft)] text-[var(--ok)]"
                          : "border-[var(--border-strong)] bg-[var(--bg-canvas)] text-[var(--text-primary)] hover:border-[var(--accent-border)]"
                      }`}
                    >
                      {store.pushBusy
                        ? "…"
                        : store.pushSubscribed
                          ? t("settings.pushEnabled")
                          : t("settings.pushEnable")}
                    </button>
                  </section>

                  <section class="flex items-center justify-between gap-4 rounded-xl border border-[var(--danger-border)]/70 bg-[var(--danger-soft)]/40 px-4 py-3">
                    <div class="min-w-0">
                      <div class="text-[12.5px] font-medium text-[var(--text-primary)]">
                        {t("settings.accountTitle")}
                      </div>
                      <div class="mt-0.5 text-[11px] text-[var(--text-muted)]">
                        {t("settings.accountHint")}
                      </div>
                    </div>
                    <button
                      type="button"
                      onClick={() => {
                        props.onClose();
                        void logout();
                      }}
                      class="press-scale shrink-0 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-1.5 text-xs font-medium text-[var(--danger)] hover:opacity-90"
                    >
                      {t("settings.signOut")}
                    </button>
                  </section>
                </div>
              </Show>
            </div>
          </div>
        </div>
      </div>
    </Show>
  );
}
