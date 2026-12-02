import { For, Show, type JSX, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { useModalExit } from "./useModalExit";
import { useCommandGrow } from "./useCommandGrow";
import { setCommandOrigin } from "./commandOrigin";
import * as api from "../api";
import { type I18nKey, type Locale, locale, setLocale, t } from "../i18n";
import {
  type DiffDisplayMode,
  type ThoughtsDisplayMode,
  type ToolsDisplayMode,
  diffMode,
  setDiffMode,
  setThoughtsMode,
  setToolsMode,
  thoughtsMode,
  toolsMode,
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
import { AdvancedConfigSection, ProvidersConfigSection } from "./ProvidersConfigSection";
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
  value: "off" | "fast" | "ultrafast";
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  { value: "off", labelKey: "settings.fast.off", descKey: "settings.fast.offDesc" },
  { value: "fast", labelKey: "settings.fast.fast", descKey: "settings.fast.fastDesc" },
  { value: "ultrafast", labelKey: "settings.fast.ultrafast", descKey: "settings.fast.ultrafastDesc" },
];

const ULTRAFAST_MODELS = new Set([
  "gpt-6.2-astra",
  "gpt-6.2-sol",
  "gpt-6-astra",
  "gpt-6.1-sol",
]);

function routeModelId(route: string): string {
  const separator = route.indexOf("/");
  return (separator < 0 ? route : route.slice(separator + 1)).trim().toLowerCase();
}

function isFastCapableModel(modelId: string): boolean {
  const id = routeModelId(modelId);
  return id.startsWith("gpt-") && !id.startsWith("gpt-image");
}

function fastOptionsForModel(modelId: string) {
  return FAST_OPTIONS.filter(
    (option) =>
      option.value !== "ultrafast" ||
      ULTRAFAST_MODELS.has(routeModelId(modelId)),
  );
}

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

type SettingsTabVariant = "vertical" | "horizontal" | "segment";

interface TabGeometry {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface TabFrame extends TabGeometry {
  scaleX: number;
  scaleY: number;
}

const TAB_MOTION = {
  vertical: 280,
  horizontal: 420,
  segment: 200,
  keyboard: 180,
  reduced: 150,
} as const;

const THOUGHTS_MODES: ThoughtsDisplayMode[] = ["compact", "titles", "scroll", "full"];
const TOOLS_MODES: ToolsDisplayMode[] = ["compact", "inline", "detailed"];
const DIFF_MODES: DiffDisplayMode[] = ["compact", "standard", "full"];

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function easeInOutCubic(p: number): number {
  return p < 0.5 ? 4 * p * p * p : 1 - Math.pow(-2 * p + 2, 3) / 2;
}

function createTabIndicator(options: {
  variant: SettingsTabVariant;
  activeIndex: () => number;
  button: (index: number) => HTMLElement | undefined;
  container: () => HTMLElement | undefined;
}) {
  const [style, setStyle] = createSignal<JSX.CSSProperties>({
    width: "0px",
    height: "0px",
    opacity: 0,
    transform: "translate3d(0px, 0px, 0px) scale(1, 1)",
  });

  let frame: TabFrame = { x: 0, y: 0, width: 0, height: 0, scaleX: 1, scaleY: 1 };
  let opacity = 0;
  let visible = false;
  let raf = 0;
  let observer: ResizeObserver | undefined;
  let move: {
    from: TabFrame;
    to: TabFrame;
    start: number;
    duration: number;
    stretch: number;
  } | null = null;
  let fade: { from: number; to: number; start: number; duration: number } | null = null;

  const paint = () => {
    setStyle({
      width: `${frame.width}px`,
      height: `${frame.height}px`,
      opacity,
      transform: `translate3d(${frame.x}px, ${frame.y}px, 0) scale(${frame.scaleX}, ${frame.scaleY})`,
    });
  };

  const measure = (): TabGeometry | null => {
    const button = options.button(options.activeIndex());
    if (!button) return null;
    const width = button.offsetWidth;
    const height = button.offsetHeight;
    if (!width || !height) return null;
    return { x: button.offsetLeft, y: button.offsetTop, width, height };
  };

  const tick = (now: number) => {
    if (move) {
      const progress = Math.min(1, (now - move.start) / move.duration);
      const eased = easeInOutCubic(progress);
      const bump = Math.sin(Math.PI * progress) * move.stretch;
      const scaleX = move.from.scaleX + (move.to.scaleX - move.from.scaleX) * eased;
      const scaleY = move.from.scaleY + (move.to.scaleY - move.from.scaleY) * eased;
      const alongX = options.variant !== "vertical";
      frame = {
        x: move.from.x + (move.to.x - move.from.x) * eased,
        y: move.from.y + (move.to.y - move.from.y) * eased,
        width: move.to.width,
        height: move.to.height,
        scaleX: scaleX * (alongX ? 1 + bump : 1),
        scaleY: scaleY * (alongX ? 1 : 1 + bump),
      };
      if (progress >= 1) move = null;
    }
    if (fade) {
      const progress = Math.min(1, (now - fade.start) / fade.duration);
      opacity = fade.from + (fade.to - fade.from) * progress;
      if (progress >= 1) fade = null;
    }
    paint();
    raf = move || fade ? requestAnimationFrame(tick) : 0;
  };

  const start = () => {
    if (!raf) raf = requestAnimationFrame(tick);
  };

  const sync = (opts: { instant?: boolean; fast?: boolean } = {}) => {
    const target = measure();
    if (!target) return;

    if (opts.instant) {
      if (raf) cancelAnimationFrame(raf);
      raf = 0;
      move = null;
      fade = null;
      frame = { ...target, scaleX: 1, scaleY: 1 };
      opacity = 1;
      visible = true;
      paint();
      return;
    }

    if (!visible) {
      frame = { ...target, scaleX: 1, scaleY: 1 };
      visible = true;
      move = null;
      opacity = 0;
      fade = { from: 0, to: 1, start: performance.now(), duration: TAB_MOTION.reduced };
      paint();
      start();
      return;
    }

    if (prefersReducedMotion()) {
      move = null;
      frame = { ...target, scaleX: 1, scaleY: 1 };
      opacity = 0;
      fade = { from: 0, to: 1, start: performance.now(), duration: TAB_MOTION.reduced };
      paint();
      start();
      return;
    }

    const visualWidth = frame.width * frame.scaleX;
    const visualHeight = frame.height * frame.scaleY;
    const distance =
      options.variant === "vertical" ? Math.abs(target.y - frame.y) : Math.abs(target.x - frame.x);
    const axisSize = options.variant === "vertical" ? target.height : target.width;
    const stretch = Math.min(0.2, (distance / Math.max(1, axisSize)) * 0.16);
    const from: TabFrame = {
      x: frame.x,
      y: frame.y,
      width: target.width,
      height: target.height,
      scaleX: visualWidth / target.width,
      scaleY: visualHeight / target.height,
    };
    const to: TabFrame = { ...target, scaleX: 1, scaleY: 1 };

    frame = from;
    opacity = 1;
    fade = null;
    move = {
      from,
      to,
      start: performance.now(),
      duration: opts.fast ? TAB_MOTION.keyboard : TAB_MOTION[options.variant],
      stretch,
    };
    paint();
    start();
  };

  const attach = () => {
    observer?.disconnect();
    observer = new ResizeObserver(() => sync({ instant: true }));
    const container = options.container();
    if (container) observer.observe(container);
    for (let index = 0; index < TABS.length; index += 1) {
      const button = options.button(index);
      if (button) observer.observe(button);
    }
    sync({ instant: true });
  };

  const reset = () => {
    observer?.disconnect();
    observer = undefined;
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
    move = null;
    fade = null;
    visible = false;
    opacity = 0;
    frame = { x: 0, y: 0, width: 0, height: 0, scaleX: 1, scaleY: 1 };
    paint();
  };

  return { style, sync, attach, reset };
}

function formatCtx(tokens?: number | null): string {
  if (!tokens) return "";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
  return `${Math.round(tokens / 1000)}k`;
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

function ToggleSwitch(props: {
  checked: boolean;
  disabled?: boolean;
  onChange: () => void;
  ariaLabel: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={props.checked}
      aria-label={props.ariaLabel}
      disabled={props.disabled}
      onClick={() => props.onChange()}
      class={`relative inline-flex h-5 w-9 shrink-0 items-center rounded-full border transition-colors duration-[180ms] ease-[cubic-bezier(.32,.72,0,1)] disabled:cursor-not-allowed disabled:opacity-45 ${
        props.checked
          ? "border-[var(--accent)] bg-[var(--accent)]"
          : "border-[var(--border-strong)] bg-[var(--bg-input)]"
      }`}
    >
      <span
        class={`inline-block h-3.5 w-3.5 rounded-full shadow-sm transition-transform duration-[180ms] ease-[cubic-bezier(.32,.72,0,1)] ${
          props.checked
            ? "translate-x-[17px] bg-[var(--accent-ink)]"
            : "translate-x-[2px] bg-[var(--text-muted)]"
        }`}
      />
    </button>
  );
}

export function SettingsModal(props: SettingsModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [activeTab, setActiveTab] = createSignal<SettingsTab>(props.initialTab ?? "model");
  const [modelQuery, setModelQuery] = createSignal("");
  const [expandedMcp, setExpandedMcp] = createSignal<Record<string, boolean>>({});
  const [copiedField, setCopiedField] = createSignal<string | null>(null);
  const [configData, setConfigData] = createSignal<ConfigSnapshotResponse | null>(null);
  const [configLoading, setConfigLoading] = createSignal(false);
  const [configError, setConfigError] = createSignal<string | null>(null);
  const [editModelTarget, setEditModelTarget] = createSignal<{
    provider: string;
    model: string;
  } | null>(null);
  const [subagentModeBusy, setSubagentModeBusy] = createSignal(false);
  const [submitWhileRunningBusy, setSubmitWhileRunningBusy] = createSignal(false);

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

  let thoughtsGroup: HTMLDivElement | undefined;
  let toolsGroup: HTMLDivElement | undefined;
  let diffGroup: HTMLDivElement | undefined;
  let localeGroup: HTMLDivElement | undefined;
  const thoughtsButtons: HTMLElement[] = [];
  const toolsButtons: HTMLElement[] = [];
  const diffButtons: HTMLElement[] = [];
  const localeButtons: HTMLElement[] = [];

  const segment = (
    activeIndex: () => number,
    button: (index: number) => HTMLElement | undefined,
    container: () => HTMLElement | undefined,
  ) => createTabIndicator({ variant: "segment", activeIndex, button, container });

  const thoughtsIndicator = segment(
    () => THOUGHTS_MODES.indexOf(thoughtsMode()),
    (index) => thoughtsButtons[index],
    () => thoughtsGroup,
  );
  const toolsIndicator = segment(
    () => TOOLS_MODES.indexOf(toolsMode()),
    (index) => toolsButtons[index],
    () => toolsGroup,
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
    thoughtsMode();
    toolsMode();
    diffMode();
    locale();
    queueMicrotask(() => {
      if (!props.open) return;
      thoughtsIndicator.sync();
      toolsIndicator.sync();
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
      setConfigError(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setConfigLoading(false);
    }
  }

  async function updateSubagentsMode(mode: "expert" | "swarm") {
    if (subagentModeBusy()) return;
    setSubagentModeBusy(true);
    try {
      const next = await api.updateConfig({ subagents_mode: mode });
      setConfigData(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      showNotice(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setSubagentModeBusy(false);
    }
  }

  async function updateSubmitWhileRunning(mode: "insert" | "queue") {
    if (submitWhileRunningBusy()) return;
    setSubmitWhileRunningBusy(true);
    try {
      const next = await api.updateConfig({ submit_while_running: mode });
      setConfigData(next);
      showNotice(t("settings.providers.saved"));
    } catch (err) {
      showNotice(err instanceof Error ? err.message : t("store.unexpectedError"));
    } finally {
      setSubmitWhileRunningBusy(false);
    }
  }

  createEffect(() => {
    if (props.open && props.initialTab) {
      setActiveTab(props.initialTab);
    }
    if (props.open) {
      void loadConfigSnapshot();
    } else {
      setModelQuery("");
      setEditModelTarget(null);
    }
  });

  createEffect(() => {
    if (!props.open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        props.onClose();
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
    pendingKeyboard = changed && viaKeyboard;
    setActiveTab(tab);
    props.onTabChange?.(tab);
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
  const onlineMcpCount = () =>
    mcpServers().filter((srv) => srv.status === "online").length;

  function copyMeta(key: string, value: string) {
    if (!value) return;
    void navigator.clipboard?.writeText(value).then(() => {
      setCopiedField(key);
      window.setTimeout(() => setCopiedField(null), 1400);
    });
  }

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

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-5`}
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            props.onClose();
          }
        }}
      >
        <div ref={modalRef} class={`${closing() ? "anim-modal-out" : "anim-modal"} flex h-[88dvh] w-full max-w-[740px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:h-[min(600px,84dvh)] sm:flex-row sm:rounded-2xl`}>
          <aside class="hidden w-[196px] shrink-0 flex-col border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] p-3.5 sm:flex">
            <div class="mb-3 px-2 pt-0.5">
              <div class="text-[14.5px] font-semibold tracking-[-0.015em] text-[var(--text-primary)]">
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

          <div class="flex min-h-0 flex-1 flex-col">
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
                  onClick={() => props.onClose()}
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
              class="flex-1 overflow-y-auto px-5 py-4 sm:px-6 sm:py-5"
            >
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

                    <Show when={isFastCapableModel(s().model_id)}>
                      <section>
                        <label class="mb-2 block text-[12px] font-semibold text-[var(--text-primary)]">
                          {t("settings.fastMode")}
                        </label>
                        <div class="grid grid-cols-1 gap-2 sm:grid-cols-3">
                          <For each={fastOptionsForModel(s().model_id)}>
                            {(opt) => {
                              const active = () => (s().fast_mode ?? "off") === opt.value;
                              return (
                                <button
                                  type="button"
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
                                  disabled={srv.updating || settingPending(`mcp:${srv.name}`)}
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
                              onClick={() => setTheme(mode)}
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
                          {t("settings.thoughtsMode")}
                        </span>
                        <div
                          ref={(el) => {
                            thoughtsGroup = el;
                            queueMicrotask(() => {
                              if (el.isConnected) thoughtsIndicator.sync({ instant: true });
                            });
                          }}
                          class="relative grid grid-cols-2 gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] p-0.5 sm:grid-cols-4"
                        >
                          <div class="settings-tab-indicator" data-variant="segment" style={thoughtsIndicator.style()} />
                          {THOUGHTS_MODES.map((mode, index) => (
                            <button
                              type="button"
                              ref={(el) => {
                                thoughtsButtons[index] = el;
                              }}
                              onClick={() => setThoughtsMode(mode)}
                              class={`press-scale relative z-10 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                                thoughtsMode() === mode
                                  ? "text-[var(--text-primary)]"
                                  : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              {t(`settings.thoughts.${mode}`)}
                            </button>
                          ))}
                        </div>
                      </div>
                      <div class="flex flex-wrap items-center justify-between gap-3 px-4 py-2.5">
                        <span class="font-medium text-[var(--text-primary)]">
                          {t("settings.toolsMode")}
                        </span>
                        <div
                          ref={(el) => {
                            toolsGroup = el;
                            queueMicrotask(() => {
                              if (el.isConnected) toolsIndicator.sync({ instant: true });
                            });
                          }}
                          class="relative grid grid-cols-3 gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] p-0.5"
                        >
                          <div class="settings-tab-indicator" data-variant="segment" style={toolsIndicator.style()} />
                          {TOOLS_MODES.map((mode, index) => (
                            <button
                              type="button"
                              ref={(el) => {
                                toolsButtons[index] = el;
                              }}
                              onClick={() => setToolsMode(mode)}
                              class={`press-scale relative z-10 rounded-md px-2.5 py-1 text-[11px] font-medium transition ${
                                toolsMode() === mode
                                  ? "text-[var(--text-primary)]"
                                  : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              {t(`settings.tools.${mode}`)}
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

                  <Show when={store.snapshot}>
                    {(snap) => (
                      <section class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] text-xs">
                        <div class="border-b border-[var(--border-subtle)] px-4 py-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                          {t("settings.workspaceTitle")}
                        </div>
                        <div class="divide-y divide-[var(--border-subtle)]">
                          <div class="flex items-center justify-between gap-3 px-4 py-2.5">
                            <span class="shrink-0 text-[var(--text-muted)]">
                              {t("settings.workspacePath")}
                            </span>
                            <button
                              type="button"
                              onClick={() => copyMeta("path", snap().workspace_dir)}
                              class="truncate font-mono text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                              title={snap().workspace_dir}
                            >
                              {copiedField() === "path" ? t("messages.copied") : snap().workspace_dir}
                            </button>
                          </div>
                          <Show when={snap().git_branch}>
                            {(branch) => (
                              <div class="flex items-center justify-between gap-3 px-4 py-2.5">
                                <span class="shrink-0 text-[var(--text-muted)]">
                                  {t("settings.workspaceBranch")}
                                </span>
                                <span class="truncate font-mono text-[11.5px] text-[var(--text-secondary)]">
                                  {branch()}
                                </span>
                              </div>
                            )}
                          </Show>
                          <div class="flex items-center justify-between gap-3 px-4 py-2.5">
                            <span class="shrink-0 text-[var(--text-muted)]">
                              {t("settings.workspaceSession")}
                            </span>
                            <button
                              type="button"
                              onClick={() => copyMeta("session", snap().session.id)}
                              class="truncate font-mono text-[11.5px] text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                              title={snap().session.id}
                            >
                              {copiedField() === "session" ? t("messages.copied") : snap().session.id}
                            </button>
                          </div>
                        </div>
                      </section>
                    )}
                  </Show>

                  <Show when={configData()}>
                    {(cfg) => (
                      <AdvancedConfigSection
                        entries={cfg().entries}
                        onUpdated={(next) => setConfigData(next)}
                      />
                    )}
                  </Show>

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
