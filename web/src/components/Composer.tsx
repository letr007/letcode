import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import * as api from "../api";
import { type I18nKey, t } from "../i18n";
import { applyComposerInput, composerShellKeyAction } from "./shellMode";
import {
  type ComposerSnapshot,
  type ComposerUndoGroup,
  ComposerUndoHistory,
  classifyInputUndoGroup,
  composerEditShortcut,
  deleteToEnd,
  deleteToStart,
} from "./composerEdit";
import { useLeavingList } from "./useLeavingList";
import { setCommandOrigin } from "./commandOrigin";
import { animateParentHeight } from "./heightMotion";
import {
  type ProcessDisplayMode,
  setDiffMode,
  setProcessMode,
} from "../preferences";
import {
  attachSkill,
  clearAttachedSkills,
  compact,
  detachSkill,
  interrupt,
  patchSettings,
  redo,
  runShell,
  sendPrompt,
  setFakeClient,
  showNotice,
  startNewSession,
  store,
  toggleRedact,
  undo,
} from "../store";
import {
  type ComposerAttachment,
  composerDraftKey,
  composerDrafts,
} from "../composerDrafts";
import {
  type PromptLibraryEntry,
  insertPromptAtSelection,
  isPromptLibraryStorageKey,
  promptLibrary,
} from "../promptLibrary";
import type { ModelOptionView } from "../types";
import type { SettingsTab } from "./SettingsModal";

interface ComposerProps {
  introLayout?: boolean;
  onFirstSubmit?: (input: HTMLTextAreaElement, keyboard: boolean) => void;
  onOpenSettings?: (tab?: SettingsTab) => void;
  onOpenSkills?: () => void;
  onOpenAgents?: () => void;
  onOpenSubagents?: () => void;
  onToggleTodos?: () => void;
  onOpenHistory: () => void;
  onOpenHelp?: () => void;
  onOpenUsage?: () => void;
  onRegisterRecall?: (fn: ((text: string) => void) | null) => void;
  dockedTop?: boolean;
}

const IMAGE_EXTENSIONS = new Set([
  "png",
  "jpg",
  "jpeg",
  "webp",
  "gif",
  "svg",
  "heic",
]);

const BLOCKED_BINARY_EXTENSIONS = new Set([
  "mp3",
  "wav",
  "ogg",
  "m4a",
  "flac",
  "aac",
  "mp4",
  "webm",
  "mov",
  "avi",
  "mkv",
  "doc",
  "docx",
  "xls",
  "xlsx",
  "ppt",
  "pptx",
  "odt",
  "ods",
  "odp",
  "zip",
  "tar",
  "gz",
  "tgz",
  "bz2",
  "xz",
  "7z",
  "rar",
  "exe",
  "dll",
  "so",
  "dylib",
  "dmg",
  "iso",
  "wasm",
  "bin",
  "o",
  "a",
  "class",
  "pyc",
  "ttf",
  "otf",
  "woff",
  "woff2",
  "sqlite",
  "db",
]);

const MAX_TEXT_ATTACHMENT_BYTES = 512 * 1024;
const TEXT_SNIFF_BYTES = 8 * 1024;

const TEXT_MIMES = new Set([
  "application/json",
  "application/xml",
  "application/javascript",
  "application/typescript",
  "application/x-yaml",
  "application/yaml",
  "application/toml",
]);

type AttachmentKind = "image" | "pdf" | "text";

function isBlockedBinaryMime(mime: string): boolean {
  return (
    mime.startsWith("audio/") ||
    mime.startsWith("video/") ||
    mime.startsWith("font/") ||
    mime.startsWith("application/vnd.") ||
    mime === "application/zip" ||
    mime === "application/x-zip-compressed" ||
    mime === "application/gzip" ||
    mime === "application/x-gzip" ||
    mime === "application/x-tar" ||
    mime === "application/x-7z-compressed" ||
    mime === "application/x-rar-compressed" ||
    mime === "application/msword" ||
    mime === "application/rtf" ||
    mime === "application/wasm"
  );
}

async function looksLikeUtf8Text(file: File): Promise<boolean> {
  if (file.size === 0 || file.size > MAX_TEXT_ATTACHMENT_BYTES) return false;
  const sample = new Uint8Array(await file.slice(0, TEXT_SNIFF_BYTES).arrayBuffer());
  for (let i = 0; i < sample.length; i += 1) {
    const b = sample[i];
    if (
      (b <= 0x08) ||
      b === 0x0b ||
      (b >= 0x0e && b <= 0x1a) ||
      (b >= 0x1c && b <= 0x1f) ||
      b === 0x7f
    ) {
      return false;
    }
  }
  try {
    // Trim up to 3 trailing bytes if the slice cut a multi-byte UTF-8 sequence.
    let end = sample.length;
    if (file.size > TEXT_SNIFF_BYTES) {
      while (end > 0 && (sample[end - 1] & 0xc0) === 0x80) end -= 1;
      if (end > 0 && sample[end - 1] >= 0xc0) end -= 1;
    }
    new TextDecoder("utf-8", { fatal: true }).decode(sample.subarray(0, end));
    return true;
  } catch {
    return false;
  }
}

async function classifyAttachmentFile(file: File): Promise<AttachmentKind | null> {
  const mime = (file.type || "").split(";")[0].trim().toLowerCase();
  if (mime.startsWith("image/")) return "image";
  if (mime === "application/pdf") return "pdf";
  if (isBlockedBinaryMime(mime)) return null;
  const dot = file.name.lastIndexOf(".");
  if (dot > 0) {
    const ext = file.name.slice(dot + 1).toLowerCase();
    if (IMAGE_EXTENSIONS.has(ext)) return "image";
    if (ext === "pdf") return "pdf";
    if (BLOCKED_BINARY_EXTENSIONS.has(ext)) return null;
  }
  if (await looksLikeUtf8Text(file)) return "text";
  return null;
}

function formatFileSize(bytes: number): string {
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  if (bytes >= 1024) return `${Math.max(1, Math.round(bytes / 1024))} KB`;
  return `${bytes} B`;
}

function mediaBadgeLabel(mime: string): string {
  if (mime === "application/pdf") return "PDF";
  if (mime.startsWith("text/") || TEXT_MIMES.has(mime)) return "TEXT";
  return "FILE";
}

type PopoverKind = "model" | "reasoning" | "permission" | "prompt" | null;
type PromptScope = "global" | "workspace";

const PERMISSION_OPTIONS: {
  value: string;
  labelKey: I18nKey;
  descKey: I18nKey;
}[] = [
  { value: "safe", labelKey: "settings.permission.safe", descKey: "settings.permission.safeDesc" },
  { value: "default", labelKey: "settings.permission.default", descKey: "settings.permission.defaultDesc" },
  { value: "auto", labelKey: "settings.permission.auto", descKey: "settings.permission.autoDesc" },
  { value: "yolo", labelKey: "settings.permission.yolo", descKey: "settings.permission.yoloDesc" },
];

interface SlashCommand {
  name: string;
  descKey: I18nKey;
  requiresIdle: boolean;
  run: () => void;
}

function formatCtx(tokens?: number | null): string {
  if (!tokens) return "";
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1)}M`;
  return `${Math.round(tokens / 1000)}K`;
}

export function Composer(props: ComposerProps) {
  const draftKey = createMemo(() =>
    composerDraftKey(
      store.activeWorkspaceId ?? store.snapshot?.workspace_dir,
      store.snapshot?.session.id,
    ),
  );
  const initialKey = draftKey();
  const initialDraft = composerDrafts.get(initialKey);
  const [text, setTextSignal] = createSignal(initialDraft.text);
  const [shellMode, setShellModeSignal] = createSignal(initialDraft.shellMode);
  const [attachments, setAttachmentsSignal] = createSignal<ComposerAttachment[]>(
    composerDrafts.getAttachments(initialKey),
  );
  const setText = (next: string | ((prev: string) => string)) => {
    const resolved = setTextSignal(next);
    composerDrafts.patch(draftKey(), { text: resolved });
    return resolved;
  };
  const setShellMode = (next: boolean | ((prev: boolean) => boolean)) => {
    const resolved = setShellModeSignal(next);
    composerDrafts.patch(draftKey(), { shellMode: resolved });
    return resolved;
  };
  const setAttachments = (
    next: ComposerAttachment[] | ((prev: ComposerAttachment[]) => ComposerAttachment[]),
  ) => {
    const resolved = setAttachmentsSignal(next);
    composerDrafts.setAttachments(draftKey(), resolved);
    return resolved;
  };
  const attachmentItems = useLeavingList(attachments, (att) => att.attachment_id);
  const skillItems = useLeavingList(() => store.attachedSkills, (skill) => skill);
  const [uploading, setUploading] = createSignal(false);
  const [uploadingCount, setUploadingCount] = createSignal(0);
  const [sending, setSending] = createSignal(false);
  const [stopping, setStopping] = createSignal(false);
  const [dragging, setDragging] = createSignal(false);
  const [uploadError, setUploadError] = createSignal<string | null>(null);
  const [openPopover, setOpenPopover] = createSignal<PopoverKind>(null);
  const [modelFilter, setModelFilter] = createSignal("");
  const [mountedPopover, setMountedPopover] = createSignal<PopoverKind>(null);
  const [slashIndex, setSlashIndex] = createSignal(0);
  const [slashMounted, setSlashMounted] = createSignal(false);
  const [slashRows, setSlashRows] = createSignal<SlashCommand[]>([]);
  let slashPanel: HTMLDivElement | undefined;
  let slashScroll: HTMLDivElement | undefined;
  let slashHighlight: HTMLDivElement | undefined;
  let slashTimer: number | undefined;
  let slashChange = 0;
  const [promptHistory, setPromptHistory] = createSignal<string[]>([]);
  const [historyCursor, setHistoryCursor] = createSignal<number | null>(null);
  const [historyDraft, setHistoryDraft] = createSignal("");
  const [shellHistory, setShellHistory] = createSignal<string[]>([]);
  const [promptQuery, setPromptQuery] = createSignal("");
  const [promptTitle, setPromptTitle] = createSignal("");
  const [promptScope, setPromptScope] = createSignal<PromptScope>("workspace");
  const [promptRevision, setPromptRevision] = createSignal(0);
  if (typeof window !== "undefined") {
    const refreshPrompts = (event: StorageEvent) => {
      if (isPromptLibraryStorageKey(event.key)) {
        setPromptRevision((value) => value + 1);
      }
    };
    window.addEventListener("storage", refreshPrompts);
    onCleanup(() => window.removeEventListener("storage", refreshPrompts));
  }
  const undoHistory = new ComposerUndoHistory();
  let pendingBeforeInput: { snapshot: ComposerSnapshot; group: ComposerUndoGroup } | null = null;
  let composing = false;
  let compositionSnapshot: ComposerSnapshot | null = null;

  let uploadGeneration = 0;
  let fileInputRef: HTMLInputElement | undefined;
  let textareaRef: HTMLTextAreaElement | undefined;
  let rootRef: HTMLDivElement | undefined;
  let modelSearch: HTMLInputElement | undefined;
  let modelList: HTMLDivElement | undefined;
  let modelHighlight: HTMLDivElement | undefined;
  let promptSearch: HTMLInputElement | undefined;
  let popoverChange = 0;
  let resetModelFilter = false;

  function finishPopoverClose() {
    const closing = mountedPopover();
    setMountedPopover(null);
    if (resetModelFilter) setModelFilter("");
    if (closing === "prompt") {
      setPromptQuery("");
      setPromptTitle("");
    }
    resetModelFilter = false;
  }

  function positionPicker(panel: HTMLElement, trigger: HTMLElement) {
    const parent = panel.offsetParent;
    if (!(parent instanceof HTMLElement)) return;
    const bounds = parent.getBoundingClientRect();
    const anchor = trigger.getBoundingClientRect();
    const left = Math.max(0, Math.min(anchor.left - bounds.left - parent.clientLeft, parent.clientWidth - panel.offsetWidth));
    panel.style.left = `${left}px`;
    panel.style.bottom = `${bounds.bottom - anchor.top + 8}px`;
  }

  function applyPickerGeometry(
    kind: PopoverKind,
    trigger: HTMLElement,
    open: boolean,
    keyboard: boolean,
    touch: boolean,
    change: number,
  ) {
    const panel = rootRef?.querySelector<HTMLElement>(`[data-picker="${kind}"]`);
    const surface = panel?.querySelector<HTMLElement>(".model-picker-surface");
    if (!panel || !surface) {
      if (!open && change === popoverChange) finishPopoverClose();
      return;
    }
    positionPicker(panel, trigger);
    if (open && keyboard && kind !== "model") {
      (panel.querySelector<HTMLElement>('button[aria-pressed="true"]') ?? panel.querySelector('button'))?.focus({ preventScroll: true });
    }
    const from = trigger.getBoundingClientRect();
    const to = panel.getBoundingClientRect();
    if (!from.width || !from.height || !to.width || !to.height) {
      panel.dataset.expanded = String(open);
      if (!open) finishPopoverClose();
      return;
    }
    const duration = keyboard ? 180 : touch ? 390 : 260;
    panel.style.setProperty("--picker-time", `${duration}ms`);
    panel.style.setProperty("--picker-from", `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`);
    const radius = parseFloat(getComputedStyle(trigger).borderTopLeftRadius);
    panel.style.setProperty("--picker-radius", `${radius * to.width / from.width}px / ${radius * to.height / from.height}px`);
    if (open && kind === "model" && modelList) {
      const bounds = modelList.getBoundingClientRect();
      let index = 0;
      for (const row of modelList.querySelectorAll<HTMLElement>("[data-model-option]")) {
        const rect = row.getBoundingClientRect();
        if (rect.top >= bounds.bottom) break;
        if (rect.bottom > bounds.top) {
          row.style.setProperty("--picker-stagger", `${index++ * 25}ms`);
        }
      }
    }
    // Commit the measured starting style before asking CSS to transition to its other endpoint.
    void getComputedStyle(surface).transform;
    delete panel.dataset.instant;
    panel.dataset.expanded = String(open);
    if (!open) {
      const transitions = [...surface.getAnimations(), ...panel.getAnimations()];
      void Promise.allSettled(transitions.map((motion) => motion.finished)).then(() => {
        if (change === popoverChange) finishPopoverClose();
      });
    }
  }

  function setPickerOpen(
    kind: PopoverKind,
    open: boolean,
    event?: MouseEvent | KeyboardEvent,
    returnFocus = false,
  ) {
    const trigger = rootRef?.querySelector<HTMLElement>(`[data-picker-trigger="${kind}"]`);
    if (!trigger) return;
    const change = ++popoverChange;
    const keyboard =
      event instanceof KeyboardEvent || (event instanceof MouseEvent && event.detail === 0);
    const touch =
      event && "pointerType" in event
        ? (event as PointerEvent).pointerType === "touch"
        : matchMedia("(pointer: coarse)").matches;
    if (open) {
      if (kind === "model" && resetModelFilter) setModelFilter("");
      resetModelFilter = false;
      setMountedPopover(kind);
    }
    setOpenPopover(open ? kind : null);
    if (returnFocus) trigger.focus({ preventScroll: true });
    if (open && kind === "model" && (keyboard || !touch)) {
      modelSearch?.focus({ preventScroll: true });
    }
    if (open && kind === "prompt" && (keyboard || !touch)) {
      promptSearch?.focus({ preventScroll: true });
    }
    applyPickerGeometry(kind, trigger, open, keyboard, touch, change);
    if (open && !rootRef?.querySelector(`[data-picker="${kind}"]`)) {
      requestAnimationFrame(() => {
        if (change === popoverChange && openPopover() === kind) {
          applyPickerGeometry(kind, trigger, open, keyboard, touch, change);
        }
      });
    }
  }

  function highlightSlashRow(index: number) {
    if (!slashScroll || !slashHighlight) return;
    const row = slashScroll.querySelector<HTMLElement>(`[data-slash-index="${index}"]`);
    if (!row) return;
    const list = slashScroll.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    const marker = slashHighlight;
    marker.style.width = `${rect.width}px`;
    marker.style.height = `${rect.height}px`;
    marker.style.transform = `translate(${rect.left - list.left}px, ${rect.top - list.top + slashScroll.scrollTop}px)`;
    marker.hidden = false;
  }

  function highlightModel(row: HTMLButtonElement) {
    if (!modelList || !modelHighlight) return;
    const list = modelList.getBoundingClientRect();
    const rect = row.getBoundingClientRect();
    const marker = modelHighlight;
    marker.style.width = `${rect.width}px`;
    marker.style.height = `${rect.height}px`;
    marker.style.transform = `translate(${rect.left - list.left}px, ${rect.top - list.top + modelList.scrollTop}px)`;
    marker.hidden = false;
  }

  const isRunning = () => store.snapshot?.session.status === "running";
  const isIdle = () => store.snapshot?.session.status === "idle";
  const settings = () => store.snapshot?.settings;
  const settingPending = (key: string) => store.settingsPending.includes(key);

  const currentModelOption = createMemo(() => {
    const s = settings();
    if (!s) return undefined;
    return s.models.find((m) => m.id === s.model_id);
  });

  const promptWorkspaceId = createMemo(
    () => store.activeWorkspaceId ?? store.snapshot?.workspace_dir ?? null,
  );
  const promptEntries = createMemo(() => {
    promptRevision();
    return promptLibrary.list({
      workspaceId: promptWorkspaceId(),
      query: promptQuery(),
    });
  });

  createEffect(() => {
    if (!promptWorkspaceId()) setPromptScope("global");
  });

  const reasoningChoices = createMemo(
    () => currentModelOption()?.reasoning_efforts ?? [],
  );

  const groupedModels = createMemo(() => {
    const models = settings()?.models ?? [];
    const q = modelFilter().trim().toLowerCase();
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
      const existing = groups.get(provider);
      if (existing) {
        existing.push(model);
      } else {
        groups.set(provider, [model]);
      }
    }
    return Array.from(groups.entries()).map(([provider, items]) => ({
      provider,
      items,
    }));
  });

  const slashCommands: SlashCommand[] = [
    {
      name: "/new",
      descKey: "composer.slash.new",
      requiresIdle: true,
      run: () => void startNewSession(),
    },
    {
      name: "/compact",
      descKey: "composer.slash.compact",
      requiresIdle: true,
      run: () => void compact(),
    },
    {
      name: "/undo",
      descKey: "composer.slash.undo",
      requiresIdle: true,
      run: () => void undo(),
    },
    {
      name: "/redo",
      descKey: "composer.slash.redo",
      requiresIdle: true,
      run: () => void redo(),
    },
    {
      name: "/tree",
      descKey: "history.title",
      requiresIdle: true,
      run: () => props.onOpenHistory(),
    },
    {
      name: "/todo",
      descKey: "composer.slash.todo",
      requiresIdle: false,
      run: () => props.onToggleTodos?.(),
    },
    {
      name: "/fake",
      descKey: "composer.slash.fake",
      requiresIdle: false,
      run: () => props.onOpenSettings?.("safety"),
    },
    {
      name: "/redact",
      descKey: "composer.slash.redact",
      requiresIdle: false,
      run: () => void toggleRedact(),
    },
    {
      name: "/skills",
      descKey: "composer.slash.skills",
      requiresIdle: false,
      run: () => props.onOpenSkills?.(),
    },
    {
      name: "/prompts",
      descKey: "composer.slash.prompts",
      requiresIdle: false,
      run: () => setPickerOpen("prompt", true),
    },
    {
      name: "/agents",
      descKey: "composer.slash.agents",
      requiresIdle: false,
      run: () => props.onOpenAgents?.(),
    },
    {
      name: "/subagents",
      descKey: "composer.slash.subagents",
      requiresIdle: false,
      run: () => props.onOpenSubagents?.(),
    },
    {
      name: "/display",
      descKey: "composer.slash.display",
      requiresIdle: false,
      run: () => props.onOpenSettings?.("general"),
    },
    {
      name: "/diff",
      descKey: "composer.slash.diff",
      requiresIdle: false,
      run: () => props.onOpenSettings?.("general"),
    },
    {
      name: "/help",
      descKey: "composer.slash.help",
      requiresIdle: false,
      run: () => props.onOpenHelp?.(),
    },
    {
      name: "/settings",
      descKey: "composer.slash.settings",
      requiresIdle: false,
      run: () => props.onOpenSettings?.(),
    },
    {
      name: "/status",
      descKey: "composer.slash.status",
      requiresIdle: false,
      run: () => props.onOpenUsage?.(),
    },
  ];

  const panelCommands = new Set([
    "/skills",
    "/prompts",
    "/agents",
    "/subagents",
    "/display",
    "/diff",
    "/help",
    "/settings",
    "/status",
  ]);

  const matchingSlashCommands = createMemo(() => {
    const raw = text();
    if (!raw.startsWith("/") || raw.includes("\n") || raw.includes(" ")) {
      return [];
    }
    const lower = raw.toLowerCase();
    return slashCommands.filter((cmd) => cmd.name.startsWith(lower));
  });

  const showSlashMenu = () => !shellMode() && matchingSlashCommands().length > 0;

  createEffect(() => {
    const items = matchingSlashCommands();
    if (showSlashMenu()) setSlashRows(items);
  });

  createEffect(() => {
    const index = slashIndex();
    const rows = slashRows();
    if (!slashMounted() || rows.length === 0) return;
    requestAnimationFrame(() => highlightSlashRow(index % rows.length));
  });

  createEffect(() => {
    if (mountedPopover() !== "prompt" || openPopover() !== "prompt") return;
    requestAnimationFrame(() => promptSearch?.focus({ preventScroll: true }));
  });

  createEffect(
    on(
      showSlashMenu,
      (open) => {
        window.clearTimeout(slashTimer);
        const change = ++slashChange;
        if (open) {
          setSlashRows(matchingSlashCommands());
          setSlashMounted(true);
          queueMicrotask(() => {
            if (change !== slashChange || !slashPanel || !textareaRef || !showSlashMenu()) return;
            const from = textareaRef.getBoundingClientRect();
            const to = slashPanel.getBoundingClientRect();
            if (!from.width || !from.height || !to.width || !to.height) {
              slashPanel.dataset.expanded = "true";
              return;
            }
            const duration = 220;
            slashPanel.style.setProperty("--picker-time", `${duration}ms`);
            slashPanel.style.setProperty(
              "--picker-from",
              `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / to.width}, ${from.height / to.height})`,
            );
            const radius = parseFloat(getComputedStyle(textareaRef).borderTopLeftRadius) || 12;
            slashPanel.style.setProperty(
              "--picker-radius",
              `${(radius * to.width) / from.width}px / ${(radius * to.height) / from.height}px`,
            );
            const surface = slashPanel.querySelector<HTMLElement>(".model-picker-surface");
            if (surface) void getComputedStyle(surface).transform;
            delete slashPanel.dataset.instant;
            slashPanel.dataset.expanded = "true";
          });
          return;
        }
        if (!slashMounted()) return;
        if (slashPanel) slashPanel.dataset.expanded = "false";
        slashTimer = window.setTimeout(() => {
          if (change !== slashChange) return;
          setSlashMounted(false);
        }, 180);
      },
      { defer: true },
    ),
  );

  onMount(() => {
    if (text()) {
      resizeTextarea();
      requestAnimationFrame(() => resizeTextarea());
    }
    const onDocPointerDown = (e: PointerEvent) => {
      const current = openPopover();
      if (current && rootRef && !rootRef.contains(e.target as Node)) {
        setPickerOpen(current, false, e);
      }
    };
    const onDocKeyDown = (e: KeyboardEvent) => {
      const current = openPopover();
      if (e.key === "Escape" && current) {
        setPickerOpen(current, false, e, true);
      }
    };
    const settleModel = () => {
      const kind = mountedPopover();
      const panel = kind
        ? rootRef?.querySelector<HTMLElement>(`[data-picker="${kind}"]`)
        : null;
      if (!panel) return;
      panel.dataset.instant = "";
      if (openPopover() !== kind) finishPopoverClose();
      else {
        const trigger = rootRef?.querySelector<HTMLElement>(`[data-picker-trigger="${kind}"]`);
        if (trigger) positionPicker(panel, trigger);
      }
    };
    window.addEventListener("resize", settleModel);
    document.addEventListener("pointerdown", onDocPointerDown);
    document.addEventListener("keydown", onDocKeyDown);
    onCleanup(() => {
      uploadGeneration += 1;
      ++popoverChange;
      window.removeEventListener("resize", settleModel);
      document.removeEventListener("pointerdown", onDocPointerDown);
      document.removeEventListener("keydown", onDocKeyDown);
    });
  });

  createEffect(
    on(
      draftKey,
      (nextKey) => {
        uploadGeneration += 1;
        setUploading(false);
        setUploadError(null);
        setHistoryCursor(null);
        setHistoryDraft("");
        setSlashIndex(0);
        clearUndoState();
        const restored = composerDrafts.get(nextKey);
        setTextSignal(restored.text);
        setShellModeSignal(restored.shellMode);
        setAttachmentsSignal(composerDrafts.getAttachments(nextKey));
        requestAnimationFrame(() => resizeTextarea());
      },
      { defer: true },
    ),
  );

  createEffect(
    on(
      () => store.workspaces.find((item) => item.id === store.activeWorkspaceId)?.status,
      (status) => {
        if (status && status !== "running" && store.activeWorkspaceId) {
          uploadGeneration += 1;
          setUploading(false);
          setUploadError(null);
          composerDrafts.clearWorkspaceAttachments(store.activeWorkspaceId);
          setAttachmentsSignal([]);
        }
      },
      { defer: true },
    ),
  );

  function resizeTextarea() {
    if (!textareaRef) {
      return;
    }
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(textareaRef.scrollHeight, 180)}px`;
  }

  function currentComposerSnapshot(): ComposerSnapshot {
    const value = text();
    const start = textareaRef?.selectionStart ?? value.length;
    const end = textareaRef?.selectionEnd ?? start;
    return {
      text: value,
      selectionStart: start,
      selectionEnd: end,
      shellMode: shellMode(),
    };
  }

  function clearUndoState() {
    undoHistory.clear();
    pendingBeforeInput = null;
    compositionSnapshot = null;
  }

  function applyComposerSnapshot(snapshot: ComposerSnapshot) {
    pendingBeforeInput = null;
    compositionSnapshot = null;
    setShellMode(snapshot.shellMode);
    setText(snapshot.text);
    setHistoryCursor(null);
    setHistoryDraft("");
    setSlashIndex(0);
    if (textareaRef) {
      if (textareaRef.value !== snapshot.text) {
        textareaRef.value = snapshot.text;
      }
      textareaRef.setSelectionRange(snapshot.selectionStart, snapshot.selectionEnd);
      resizeTextarea();
    }
  }

  function insertSavedPrompt(entry: PromptLibraryEntry) {
    const snapshot = currentComposerSnapshot();
    const insertion = insertPromptAtSelection(
      snapshot.text,
      snapshot.selectionStart,
      snapshot.selectionEnd,
      entry.prompt,
    );
    undoHistory.record(snapshot, "discrete", insertion.selectionStart);
    setShellMode(false);
    setText(insertion.text);
    setHistoryCursor(null);
    setHistoryDraft("");
    promptLibrary.markUsed(entry.id);
    setPromptRevision((value) => value + 1);
    setPickerOpen("prompt", false);
    requestAnimationFrame(() => {
      resizeTextarea();
      textareaRef?.focus({ preventScroll: true });
      textareaRef?.setSelectionRange(insertion.selectionStart, insertion.selectionEnd);
    });
  }

  function saveCurrentPrompt() {
    const prompt = text().trim();
    if (!prompt) return;
    const workspaceId =
      promptScope() === "workspace" ? promptWorkspaceId() : null;
    const title =
      promptTitle().trim() || prompt.split("\n", 1)[0].slice(0, 80);
    const visibleEntries = promptLibrary.list({ workspaceId });
    if (visibleEntries.some((entry) => entry.title.toLocaleLowerCase() === title.toLocaleLowerCase())) {
      showNotice(t("composer.promptsDuplicate"));
      return;
    }
    const saved = promptLibrary.save({ title, prompt, workspaceId });
    if (!saved) {
      showNotice(t("composer.promptsStorageUnavailable"));
      return;
    }
    setPromptRevision((value) => value + 1);
    setPromptTitle("");
    showNotice(t("composer.promptsSaved"));
  }

  function executeSlashCommand(cmd: SlashCommand) {
    if (cmd.requiresIdle && !isIdle()) {
      showNotice(t("composer.slashRequiresIdle", { cmd: cmd.name }));
      return;
    }
    if (panelCommands.has(cmd.name)) {
      setCommandOrigin(textareaRef?.getBoundingClientRect() ?? null);
    }
    clearUndoState();
    setText("");
    if (textareaRef) {
      textareaRef.style.height = "auto";
    }
    cmd.run();
  }

  const activeModelOption = createMemo(() => {
    const s = settings();
    return s?.models.find((m) => m.id === s.model_id);
  });
  const modelSupportsImages = () => activeModelOption()?.supports_input_images ?? false;
  const modelSupportsPdf = () => activeModelOption()?.supports_input_pdf ?? false;

  async function uploadFiles(files: File[]) {
    const allowed: File[] = [];
    let rejection: string | null = null;
    for (const file of files) {
      const kind = await classifyAttachmentFile(file);
      if (kind === null) {
        rejection ??= t("composer.unsupportedMedia");
        continue;
      }
      if (kind === "image" && !modelSupportsImages()) {
        rejection ??= t("composer.modelNoImages");
        continue;
      }
      if (kind === "pdf" && !modelSupportsPdf()) {
        rejection ??= t("composer.modelNoPdf");
        continue;
      }
      allowed.push(file);
    }
    if (allowed.length === 0) {
      if (rejection) setUploadError(rejection);
      if (fileInputRef) fileInputRef.value = "";
      return;
    }
    setUploadError(rejection);
    setUploading(true);
    setUploadingCount(allowed.length);
    const generation = ++uploadGeneration;
    try {
      for (const file of allowed) {
        const uploaded = await api.uploadAttachment(file);
        if (generation !== uploadGeneration) return;
        const previewUrl =
          uploaded.mime.startsWith("image/") || file.type.startsWith("image/")
            ? URL.createObjectURL(file)
            : undefined;
        setAttachments((prev) => [...prev, { ...uploaded, previewUrl }]);
        setUploadingCount((n) => Math.max(0, n - 1));
      }
    } catch (err) {
      if (generation === uploadGeneration) {
        setUploadError(err instanceof Error ? err.message : t("composer.uploadFailed"));
      }
    } finally {
      if (generation === uploadGeneration) {
        setUploading(false);
        setUploadingCount(0);
        if (fileInputRef) {
          fileInputRef.value = "";
        }
      }
    }
  }

  function handlePaste(e: ClipboardEvent) {
    const items = e.clipboardData?.items;
    if (!items) {
      return;
    }
    const files: File[] = [];
    for (const item of Array.from(items)) {
      if (item.kind === "file") {
        const file = item.getAsFile();
        if (file) {
          files.push(file);
        }
      }
    }
    if (files.length > 0) {
      e.preventDefault();
      void uploadFiles(files);
    }
  }

  function handleDrop(e: DragEvent) {
    e.preventDefault();
    setDragging(false);
    const files = e.dataTransfer?.files;
    if (files && files.length > 0) {
      void uploadFiles(Array.from(files));
    }
  }

  function removeAttachment(id: string) {
    setUploadError(null);
    setAttachments((prev) => {
      const target = prev.find((item) => item.attachment_id === id);
      if (target?.previewUrl) {
        URL.revokeObjectURL(target.previewUrl);
      }
      return prev.filter((item) => item.attachment_id !== id);
    });
  }

  createEffect(() => {
    props.onRegisterRecall?.((recalled: string) => {
      undoHistory.record(currentComposerSnapshot(), "discrete", recalled.length);
      setShellMode(false);
      setText((prev) => (prev.trim() ? `${recalled}\n${prev}` : recalled));
      requestAnimationFrame(() => {
        resizeTextarea();
        textareaRef?.focus();
      });
    });
    onCleanup(() => props.onRegisterRecall?.(null));
  });

  async function handleShellSubmit() {
    const command = text().trim();
    if (!command || sending() || uploading()) return;
    if (attachments().length > 0 || store.attachedSkills.length > 0) {
      showNotice(t("composer.shellBlocked"));
      return;
    }
    const submitKey = draftKey();
    setSending(true);
    clearUndoState();
    setText("");
    setShellMode(false);
    if (textareaRef) textareaRef.style.height = "auto";
    setHistoryCursor(null);
    setHistoryDraft("");
    try {
      const ok = await runShell(command);
      if (ok) {
        setShellHistory((prev) => prev[prev.length - 1] === command ? prev : [...prev.slice(-49), command]);
      }
      if (!ok && draftKey() === submitKey && text().trim().length === 0) {
        setText(command);
        setShellMode(true);
        requestAnimationFrame(() => resizeTextarea());
      }
    } finally {
      setSending(false);
    }
  }

  async function handleSubmit(keyboard: boolean) {
    if (store.sessionTransition || store.messageActionPending) return;
    if (shellMode()) {
      await handleShellSubmit();
      return;
    }
    const trimmed = text().trim();
    if (attachments().length === 0) {
      const lower = trimmed.toLowerCase();
      if (lower.startsWith("/fake ")) {
        const arg = lower.slice(6).trim();
        clearUndoState();
        setText("");
        if (textareaRef) {
          textareaRef.style.height = "auto";
        }
        if (arg === "off" || arg === "none") {
          void setFakeClient(null);
        } else if (
          arg === "auto" ||
          arg === "codex" ||
          arg === "anthropic" ||
          arg === "antigravity"
        ) {
          void setFakeClient(arg);
        } else {
          showNotice(t("settings.fakeInvalid", { value: arg }));
        }
        return;
      }
      if (
        lower.startsWith("/display ") ||
        lower.startsWith("/thoughts ") ||
        lower.startsWith("/tools ")
      ) {
        const arg = lower.slice(lower.indexOf(" ") + 1).trim();
        clearUndoState();
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
        let mode: ProcessDisplayMode | null = null;
        if (arg === "result" || arg === "0" || arg === "minimal" || arg === "live") {
          mode = "result";
        } else if (arg === "compact" || arg === "1" || arg === "collapse" || arg === "collapsed") {
          mode = "compact";
        } else if (
          arg === "standard" ||
          arg === "normal" ||
          arg === "inline" ||
          arg === "titles" ||
          arg === "scroll" ||
          arg === "2"
        ) {
          mode = "standard";
        } else if (arg === "full" || arg === "detailed" || arg === "expanded" || arg === "expand" || arg === "3" || arg === "4") {
          mode = "full";
        }
        if (mode) {
          setProcessMode(mode);
          showNotice(t("composer.processSet", { mode: t(`settings.process.${mode}`) }));
        } else {
          showNotice(t("composer.displayInvalid", { value: arg }));
        }
        return;
      }
      if (lower.startsWith("/diff ")) {
        const arg = lower.slice(6).trim();
        clearUndoState();
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
        if (arg === "compact" || arg === "1" || arg === "brief") {
          setDiffMode("compact");
          showNotice(t("composer.diffSet", { mode: t("settings.diff.compact") }));
        } else if (arg === "standard" || arg === "2" || arg === "normal") {
          setDiffMode("standard");
          showNotice(t("composer.diffSet", { mode: t("settings.diff.standard") }));
        } else if (arg === "full" || arg === "3" || arg === "all") {
          setDiffMode("full");
          showNotice(t("composer.diffSet", { mode: t("settings.diff.full") }));
        } else {
          showNotice(t("composer.diffInvalid", { value: arg }));
        }
        return;
      }
      const exactCmd = slashCommands.find((cmd) => cmd.name === lower);
      if (exactCmd) {
        executeSlashCommand(exactCmd);
        return;
      }
    }

    const currentAttachments = attachments();
    if ((!trimmed && currentAttachments.length === 0) || sending() || uploading()) {
      return;
    }
    const submitKey = draftKey();
    const skills = [...store.attachedSkills];
    if (props.introLayout && store.snapshot && textareaRef) {
      props.onFirstSubmit?.(textareaRef, keyboard);
    }
    setSending(true);
    clearUndoState();
    setText("");
    setAttachments([]);
    clearAttachedSkills();
    setHistoryCursor(null);
    setHistoryDraft("");
    if (textareaRef) {
      textareaRef.style.height = "auto";
    }
    try {
      const ids = currentAttachments.map((item) => item.attachment_id);
      const ok = await sendPrompt(trimmed, ids, skills);
      if (ok) {
        setUploadError(null);
        if (trimmed) {
          setPromptHistory((prev) =>
            prev[prev.length - 1] === trimmed ? prev : [...prev.slice(-49), trimmed],
          );
        }
        for (const item of currentAttachments) {
          if (item.previewUrl) {
            URL.revokeObjectURL(item.previewUrl);
          }
        }
        return;
      }
      if (draftKey() !== submitKey) {
        for (const item of currentAttachments) {
          if (item.previewUrl) {
            URL.revokeObjectURL(item.previewUrl);
          }
        }
        return;
      }
      setText((prev) => (trimmed && prev.trim().length === 0 ? trimmed : prev));
      setAttachments((prev) => {
        const restoredIds = new Set(currentAttachments.map((item) => item.attachment_id));
        return [...currentAttachments, ...prev.filter((item) => !restoredIds.has(item.attachment_id))];
      });
      for (const skill of skills) {
        attachSkill(skill);
      }
    } finally {
      setSending(false);
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    const shortcut = composerEditShortcut(e);
    if (shortcut) {
      e.preventDefault();
      const snapshot = currentComposerSnapshot();
      if (shortcut === "undo") {
        const previous = undoHistory.undo(snapshot);
        if (previous) applyComposerSnapshot(previous);
        return;
      }
      if (shortcut === "redo") {
        const next = undoHistory.redo(snapshot);
        if (next) applyComposerSnapshot(next);
        return;
      }
      const edited =
        shortcut === "delete-to-start"
          ? deleteToStart(snapshot.text, snapshot.selectionStart, snapshot.selectionEnd)
          : deleteToEnd(snapshot.text, snapshot.selectionStart, snapshot.selectionEnd);
      if (edited) {
        undoHistory.record(snapshot, "discrete", edited.selectionStart);
        applyComposerSnapshot({ ...edited, shellMode: snapshot.shellMode });
      }
      return;
    }

    const shellKey = composerShellKeyAction(shellMode(), e.key, text());
    if (shellKey === "exit") {
      e.preventDefault();
      undoHistory.record(currentComposerSnapshot(), "discrete", 0);
      setShellMode(false);
      setText("");
      setHistoryCursor(null);
      setHistoryDraft("");
      resizeTextarea();
      return;
    }

    if (showSlashMenu()) {
      const list = matchingSlashCommands();
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSlashIndex((i) => (i + 1) % list.length);
        return;
      }
      if (e.key === "ArrowUp") {
        e.preventDefault();
        setSlashIndex((i) => (i - 1 + list.length) % list.length);
        return;
      }
      if (e.key === "Tab" || (e.key === "Enter" && !e.shiftKey && !e.isComposing)) {
        const picked = list[slashIndex() % list.length];
        if (picked) {
          e.preventDefault();
          executeSlashCommand(picked);
          return;
        }
      }
      if (e.key === "Escape") {
        e.preventDefault();
        if (text().length > 0) {
          undoHistory.record(currentComposerSnapshot(), "discrete", 0);
        }
        setText("");
        return;
      }
    }

    if (
      (e.key === "ArrowUp" || e.key === "ArrowDown") &&
      !e.shiftKey &&
      !e.metaKey &&
      !e.ctrlKey &&
      !e.altKey &&
      !e.isComposing
    ) {
      const hist = shellMode() ? shellHistory() : promptHistory();
      const ta = textareaRef;
      const singleLine = !text().includes("\n");
      if (hist.length > 0 && singleLine && ta) {
        if (
          e.key === "ArrowUp" &&
          (text().length === 0 || historyCursor() !== null || ta.selectionStart === 0)
        ) {
          e.preventDefault();
          const cur = historyCursor();
          if (cur === null) {
            const nextText = hist[hist.length - 1];
            undoHistory.record(currentComposerSnapshot(), "discrete", nextText.length);
            setHistoryDraft(text());
            setHistoryCursor(hist.length - 1);
            setText(nextText);
          } else if (cur > 0) {
            const next = cur - 1;
            const nextText = hist[next];
            undoHistory.record(currentComposerSnapshot(), "discrete", nextText.length);
            setHistoryCursor(next);
            setText(nextText);
          }
          requestAnimationFrame(() => resizeTextarea());
          return;
        }
        if (e.key === "ArrowDown" && historyCursor() !== null) {
          e.preventDefault();
          const cur = historyCursor()!;
          if (cur < hist.length - 1) {
            const next = cur + 1;
            const nextText = hist[next];
            undoHistory.record(currentComposerSnapshot(), "discrete", nextText.length);
            setHistoryCursor(next);
            setText(nextText);
          } else {
            const nextText = historyDraft();
            undoHistory.record(currentComposerSnapshot(), "discrete", nextText.length);
            setHistoryCursor(null);
            setText(nextText);
          }
          requestAnimationFrame(() => resizeTextarea());
          return;
        }
      }
    }

    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void handleSubmit(true);
    }
  }

  const permissionLabel = (mode?: string) => {
    const found = PERMISSION_OPTIONS.find((item) => item.value === mode);
    return found ? t(found.labelKey) : (mode ?? "");
  };

  const shellBlocked = () =>
    shellMode() && (attachments().length > 0 || store.attachedSkills.length > 0);
  const hasInput = () => text().trim().length > 0 || attachments().length > 0;
  const canSend = () =>
    !sending() &&
    !uploading() &&
    !store.sessionTransition &&
    !store.messageActionPending &&
    (shellMode() ? text().trim().length > 0 && !shellBlocked() : hasInput());
  const showStop = () => isRunning();

  async function handleInterrupt() {
    if (stopping()) return;
    setStopping(true);
    try {
      await interrupt();
    } finally {
      setStopping(false);
    }
  }

  return (
    <div
      ref={rootRef}
      class={props.dockedTop ? "relative" : "relative"}
    >
      <div class="relative space-y-2">
        <Show when={uploadError()}>
          {(err) => (
            <div class="anim-fade-up flex items-center justify-between gap-2 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-1.5 text-xs text-[var(--danger)]">
              <span class="min-w-0 flex-1">{err()}</span>
              <button
                type="button"
                onClick={() => setUploadError(null)}
                aria-label={t("app.dismiss")}
                class="shrink-0 rounded p-0.5 text-[var(--danger)] opacity-75 transition hover:opacity-100"
              >
                <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                  <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                </svg>
              </button>
            </div>
          )}
        </Show>

        <Show when={slashMounted()}>
          <div
            ref={slashPanel}
            data-picker="slash"
            data-expanded="false"
            data-instant=""
            class="model-picker absolute bottom-full left-0 right-0 z-30 mb-2 overflow-hidden rounded-2xl border border-transparent"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div
              ref={slashScroll}
              class="relative max-h-72 overflow-y-auto p-1.5"
              onPointerLeave={() => {
                if (slashHighlight) slashHighlight.hidden = true;
              }}
            >
              <div
                ref={slashHighlight}
                hidden
                aria-hidden="true"
                class="model-picker-highlight pointer-events-none absolute left-0 top-0 rounded-xl bg-[var(--bg-surface-hover)]"
              />
            <For each={slashRows()}>
              {(cmd, idx) => {
                const disabled = () => cmd.requiresIdle && !isIdle();
                const selected = () => idx() === slashIndex() % Math.max(1, slashRows().length);
                return (
                  <button
                    type="button"
                    disabled={disabled()}
                    data-slash-index={idx()}
                    style={`--picker-stagger:${idx() * 25}ms`}
                    onPointerEnter={() => {
                      setSlashIndex(idx());
                      highlightSlashRow(idx());
                    }}
                    onClick={() => executeSlashCommand(cmd)}
                    class={`model-picker-detail relative flex w-full items-center justify-between gap-3 rounded-xl px-3 py-2 text-left text-xs transition disabled:cursor-not-allowed disabled:opacity-40 ${
                      selected()
                        ? "text-[var(--text-primary)]"
                        : "text-[var(--text-secondary)]"
                    }`}
                  >
                    <span class="font-mono font-semibold text-[var(--accent)]">
                      {cmd.name}
                    </span>
                    <span class="truncate text-[var(--text-muted)]">
                      {t(cmd.descKey)}
                    </span>
                  </button>
                );
              }}
            </For>
            </div>
          </div>
        </Show>

        <Show when={mountedPopover() === "prompt"}>
          <div
            role="dialog"
            aria-label={t("composer.promptsTitle")}
            inert={openPopover() !== "prompt"}
            data-picker="prompt"
            data-expanded="false"
            data-instant=""
            class="model-picker absolute bottom-[52px] z-30 w-[360px] max-w-[calc(100vw-2rem)] rounded-2xl border border-transparent"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div class="model-picker-detail border-b border-[var(--border-subtle)] p-2">
              <div class="mb-1 flex items-center justify-between gap-2 px-1">
                <span class="text-xs font-semibold text-[var(--text-primary)]">
                  {t("composer.promptsTitle")}
                </span>
                <button
                  type="button"
                  onClick={(e) => setPickerOpen("prompt", false, e, true)}
                  aria-label={t("settings.close")}
                  class="rounded p-1 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                    <path d="M4.22 3.16a.75.75 0 0 1 1.06 0L8 5.88l2.72-2.72a.75.75 0 1 1 1.06 1.06L9.06 6.94l2.72 2.72a.75.75 0 1 1-1.06 1.06L8 8l-2.72 2.72a.75.75 0 0 1-1.06-1.06l2.72-2.72-2.72-2.72a.75.75 0 0 1 0-1.06Z" />
                  </svg>
                </button>
              </div>
              <input
                ref={promptSearch}
                type="search"
                value={promptQuery()}
                onInput={(e) => setPromptQuery(e.currentTarget.value)}
                placeholder={t("composer.promptsSearch")}
                class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
              />
            </div>

            <div class="model-picker-detail max-h-64 overflow-y-auto p-1.5">
              <Show
                when={promptEntries().length > 0}
                fallback={
                  <div class="px-3 py-5 text-center text-xs text-[var(--text-muted)]">
                    {promptQuery().trim()
                      ? t("composer.promptsNoMatches")
                      : t("composer.promptsEmpty")}
                  </div>
                }
              >
                <For each={promptEntries()}>
                  {(entry) => (
                    <div class="group flex items-start gap-1 rounded-xl px-1 py-0.5 hover:bg-[var(--bg-surface-hover)]">
                      <button
                        type="button"
                        onClick={() => insertSavedPrompt(entry)}
                        title={t("composer.promptsInsert")}
                        class="min-w-0 flex-1 rounded-lg px-2 py-1.5 text-left"
                      >
                        <div class="flex items-center gap-2">
                          <span class="min-w-0 flex-1 truncate text-xs font-medium text-[var(--text-primary)]">
                            {entry.title}
                          </span>
                          <span class="shrink-0 font-mono text-[9px] uppercase tracking-wide text-[var(--text-muted)]">
                            {entry.workspaceId === null
                              ? t("composer.promptsGlobal")
                              : t("composer.promptsWorkspace")}
                          </span>
                        </div>
                        <div class="mt-0.5 max-h-9 overflow-hidden whitespace-pre-wrap text-[11px] leading-snug text-[var(--text-muted)]">
                          {entry.prompt}
                        </div>
                      </button>
                      <button
                        type="button"
                        onClick={() => {
                          if (promptLibrary.remove(entry.id)) {
                            setPromptRevision((value) => value + 1);
                          } else if (promptLibrary.get(entry.id)) {
                            showNotice(t("composer.promptsDeleteUnavailable"));
                          }
                        }}
                        aria-label={t("composer.promptsDelete")}
                        class="mt-1 rounded p-1 text-[var(--text-muted)] opacity-0 transition hover:bg-[var(--danger-soft)] hover:text-[var(--danger)] group-hover:opacity-100 focus:opacity-100"
                      >
                        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" class="h-3.5 w-3.5">
                          <path stroke-linecap="round" d="M3.5 4.5h9M6 4.5V3.2h4v1.3M5 6.2v5.6m3-5.6v5.6m3-5.6v5.6M4.5 4.5l.6 9h5.8l.6-9" />
                        </svg>
                      </button>
                    </div>
                  )}
                </For>
              </Show>
            </div>

            <div class="model-picker-detail border-t border-[var(--border-subtle)] p-2">
              <div class="mb-1 text-[10.5px] text-[var(--text-muted)]">
                {t("composer.promptsCurrentDraft")}
              </div>
              <div class="flex items-center gap-1.5">
                <input
                  type="text"
                  value={promptTitle()}
                  onInput={(e) => setPromptTitle(e.currentTarget.value)}
                  placeholder={t("composer.promptsSavePlaceholder")}
                  class="min-w-0 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                />
                <button
                  type="button"
                  disabled={!text().trim()}
                  onClick={saveCurrentPrompt}
                  title={t("composer.promptsSaveTitle")}
                  class="shrink-0 rounded-lg bg-[var(--btn-primary-bg)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--btn-primary-fg)] transition hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
                >
                  {t("composer.promptsSave")}
                </button>
              </div>
              <div class="mt-1.5 flex items-center gap-1 text-[10px] text-[var(--text-muted)]">
                <span>{t("composer.promptsGlobal")} / {t("composer.promptsWorkspace")}</span>
                <button
                  type="button"
                  disabled={!promptWorkspaceId()}
                  aria-pressed={promptScope() === "workspace"}
                  onClick={() => setPromptScope("workspace")}
                  class={`rounded px-1.5 py-0.5 transition ${promptScope() === "workspace" ? "bg-[var(--accent-soft)] text-[var(--accent)]" : "hover:bg-[var(--bg-surface-hover)]"}`}
                >
                  {t("composer.promptsWorkspace")}
                </button>
                <button
                  type="button"
                  aria-pressed={promptScope() === "global"}
                  onClick={() => setPromptScope("global")}
                  class={`rounded px-1.5 py-0.5 transition ${promptScope() === "global" ? "bg-[var(--accent-soft)] text-[var(--accent)]" : "hover:bg-[var(--bg-surface-hover)]"}`}
                >
                  {t("composer.promptsGlobal")}
                </button>
              </div>
            </div>
          </div>
        </Show>

        <Show when={mountedPopover() === "model" && settings()}>
          {(s) => (
            <div
              role="dialog"
              aria-label={t("composer.modelSearch")}
              inert={openPopover() !== "model"}
              data-picker="model"
              data-expanded="false"
              data-instant=""
              class="model-picker absolute bottom-[52px] z-30 w-[320px] max-w-[calc(100vw-2rem)] rounded-2xl border border-transparent"
            >
              <div class="model-picker-surface" aria-hidden="true" />
              <div class="model-picker-detail relative border-b border-[var(--border-subtle)] p-2">
                <input
                  type="text"
                  ref={modelSearch}
                  value={modelFilter()}
                  onInput={(e) => {
                    if (modelHighlight) modelHighlight.hidden = true;
                    setModelFilter(e.currentTarget.value);
                  }}
                  placeholder={t("composer.modelSearch")}
                  class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                />
              </div>
              <div ref={modelList} class="relative max-h-72 overflow-y-auto rounded-b-[inherit] p-1.5" onPointerLeave={() => { if (modelHighlight) modelHighlight.hidden = true; }}>
                <div ref={modelHighlight} hidden aria-hidden="true" class="model-picker-highlight pointer-events-none absolute left-0 top-0 rounded-xl bg-[var(--bg-surface-hover)]" />
                <div ref={animateParentHeight}>
                <Show
                  when={groupedModels().length > 0}
                  fallback={
                    <div class="model-picker-detail px-3 py-4 text-center text-xs text-[var(--text-muted)]">
                      {t("composer.noModels")}
                    </div>
                  }
                >
                  <For each={groupedModels()}>
                    {(group) => (
                      <div class="mb-1.5 last:mb-0">
                        <div class="model-picker-detail px-2.5 py-1 font-mono text-[10px] uppercase tracking-wider text-[var(--text-muted)]">
                          {group.provider}
                        </div>
                        <For each={group.items}>
                          {(model) => {
                            const active = () => model.id === s().model_id;
                            return (
                              <button
                                type="button"
                                data-model-option
                                onPointerMove={(e) => highlightModel(e.currentTarget)}
                                onFocus={(e) => { if (e.currentTarget.matches(":focus-visible")) highlightModel(e.currentTarget); }}
                                onBlur={() => { if (modelHighlight) modelHighlight.hidden = true; }}
                                onClick={(e) => {
                                  resetModelFilter = true;
                                  void patchSettings({ model_id: model.id });
                                  setPickerOpen("model", false, e, true);
                                }}
                                class={`model-picker-detail relative flex w-full items-center justify-between gap-2 rounded-xl px-2.5 py-2 text-left text-xs ${
                                  active()
                                    ? "text-[var(--text-primary)]"
                                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                                }`}
                              >
                                <div class="min-w-0">
                                  <div class="truncate font-medium text-[var(--text-primary)]">
                                    {model.label}
                                  </div>
                                  <div class="truncate font-mono text-[10.5px] text-[var(--text-muted)]">
                                    {model.id}
                                  </div>
                                </div>
                                <div class="flex shrink-0 items-center gap-1.5">
                                  <Show when={model.context_window_tokens}>
                                    <span class="rounded bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                                      {formatCtx(model.context_window_tokens)}
                                    </span>
                                  </Show>
                                  <Show when={active()}>
                                    <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" class="h-3.5 w-3.5 text-[var(--accent)]">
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
            </div>
          )}
        </Show>

        <Show when={mountedPopover() === "reasoning" && reasoningChoices().length > 0}>
          <div
            role="dialog"
            aria-label={t("settings.reasoning")}
            inert={openPopover() !== "reasoning"}
            data-picker="reasoning"
            data-expanded="false"
            data-instant=""
            class="model-picker absolute z-30 w-48 max-w-full rounded-2xl border border-transparent p-1"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div class="model-picker-detail px-2.5 py-1 text-[10.5px] font-medium text-[var(--text-muted)]">
              {t("settings.reasoning")}
            </div>
            <For each={reasoningChoices()}>
              {(level, index) => {
                const active = () => settings()?.reasoning_effort === level;
                return (
                  <button
                    type="button"
                    aria-pressed={active()}
                    style={`--picker-stagger:${index() * 25}ms`}
                    onClick={(e) => {
                      setPickerOpen("reasoning", false, e, true);
                      void patchSettings({ reasoning_effort: level });
                    }}
                    class={`flex w-full items-center justify-between rounded-xl px-2.5 py-1.5 font-mono text-xs transition ${
                      active()
                        ? "text-[var(--text-primary)] font-semibold"
                        : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                    }`}
                  >
                    <span>{level}</span>
                    <Show when={active()}>
                      <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" class="h-3.5 w-3.5">
                        <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                      </svg>
                    </Show>
                  </button>
                );
              }}
            </For>
          </div>
        </Show>

        <Show when={mountedPopover() === "permission"}>
          <div
            role="dialog"
            aria-label={t("settings.permissionMode")}
            inert={openPopover() !== "permission"}
            data-picker="permission"
            data-expanded="false"
            data-instant=""
            class="model-picker absolute z-30 w-[17rem] max-w-full rounded-2xl border border-transparent p-1"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div class="model-picker-detail px-2.5 py-1 text-[10.5px] font-medium text-[var(--text-muted)]">
              {t("settings.permissionMode")}
            </div>
            <For each={PERMISSION_OPTIONS}>
              {(opt, index) => {
                const active = () => settings()?.permission_mode === opt.value;
                return (
                  <button
                    type="button"
                    aria-pressed={active()}
                    style={`--picker-stagger:${index() * 25}ms`}
                    onClick={(e) => {
                      setPickerOpen("permission", false, e, true);
                      void patchSettings({ permission_mode: opt.value });
                    }}
                    class={`flex w-full items-start justify-between gap-2 rounded-xl px-2.5 py-2 text-left transition ${
                      active()
                        ? ""
                        : "hover:bg-[var(--bg-surface-hover)]"
                    }`}
                  >
                    <div class="min-w-0">
                      <div
                        class={`text-xs font-medium ${
                          active()
                            ? "text-[var(--text-primary)] font-semibold"
                            : "text-[var(--text-secondary)]"
                        }`}
                      >
                        {t(opt.labelKey)}
                      </div>
                      <div class="mt-0.5 text-[11px] leading-snug text-[var(--text-muted)]">
                        {t(opt.descKey)}
                      </div>
                    </div>
                    <Show when={active()}>
                      <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" class="mt-0.5 h-3.5 w-3.5 shrink-0 text-[var(--accent)]">
                        <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                      </svg>
                    </Show>
                  </button>
                );
              }}
            </For>
          </div>
        </Show>

        <div
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={handleDrop}
          class={`relative border bg-[var(--bg-surface)] shadow-[var(--shadow-composer)] transition-[border-color,border-radius,background-color] duration-200 ${
            props.dockedTop ? "rounded-b-xl rounded-t-none border-t-[var(--border-subtle)]" : "rounded-xl"
          } ${
            dragging()
              ? "border-dashed border-[var(--accent)] bg-[var(--accent-soft)]"
              : props.dockedTop
                ? "border-[var(--border-strong)]"
                : "border-[var(--border-strong)] focus-within:border-[var(--accent)]"
          }`}
        >
          <Show when={dragging()}>
            <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-2xl bg-[var(--bg-canvas)]/75 text-xs font-medium text-[var(--accent)] backdrop-blur-[1px]">
              {t("composer.dropHint")}
            </div>
          </Show>

          <Show when={attachmentItems().length > 0 || skillItems().length > 0 || uploadingCount() > 0}>
            <div class="flex flex-wrap items-center gap-2 px-3.5 pt-3">
              <For each={skillItems()}>
                {(skill) => (
                  <div
                    class={`${skillItems.isLeaving(skill) ? "list-item-leaving" : "anim-fade-up"} inline-flex items-center gap-1.5 rounded-lg border border-[var(--accent-border)] bg-[var(--accent-soft)] px-2.5 py-1 text-xs text-[var(--accent)]`}
                  >
                    <span class="font-mono text-[11px] font-medium">
                      ${skill}
                    </span>
                    <button
                      type="button"
                      onClick={() => detachSkill(skill)}
                      aria-label={t("composer.skillRemove")}
                      class="rounded p-0.5 opacity-75 transition hover:opacity-100"
                    >
                      <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3">
                        <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                      </svg>
                    </button>
                  </div>
                )}
              </For>
              <For each={attachmentItems()}>
                {(att) => (
                  <Show
                    when={att.previewUrl}
                    fallback={
                      <div class={`${attachmentItems.isLeaving(att) ? "list-item-leaving" : "anim-fade-up"} relative inline-flex h-14 max-w-[208px] items-center gap-2.5 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 pr-3`}>
                        <div class="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-[var(--accent-soft)] text-[var(--accent)]">
                          <Show
                            when={att.mime.startsWith("audio/")}
                            fallback={
                              <Show
                                when={att.mime.startsWith("video/")}
                                fallback={
                                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" class="h-4 w-4">
                                    <path stroke-linecap="round" stroke-linejoin="round" d="M4 2.5h5.2L12.5 5.8V13.5H4V2.5Z" />
                                    <path stroke-linecap="round" stroke-linejoin="round" d="M9 2.5V6h3.5" />
                                  </svg>
                                }
                              >
                                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" class="h-4 w-4">
                                  <rect x="2" y="3.5" width="8.5" height="9" rx="1.5" />
                                  <path stroke-linecap="round" stroke-linejoin="round" d="m10.5 6.5 3.5-2v7l-3.5-2" />
                                </svg>
                              </Show>
                            }
                          >
                            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
                              <path stroke-linecap="round" d="M3 7v2M5.5 4.8v6.4M8 3.2v9.6M10.5 5.2v5.6M13 7v2" />
                            </svg>
                          </Show>
                        </div>
                        <div class="min-w-0">
                          <div class="truncate text-[11.5px] font-medium text-[var(--text-primary)]" title={att.label}>
                            {att.label}
                          </div>
                          <div class="mt-0.5 flex items-center gap-1.5 font-mono text-[10px] text-[var(--text-muted)]">
                            <span>{mediaBadgeLabel(att.mime)}</span>
                            <span>·</span>
                            <span>{formatFileSize(att.size_bytes)}</span>
                          </div>
                        </div>
                        <button
                          type="button"
                          onClick={() => removeAttachment(att.attachment_id)}
                          aria-label={t("composer.removeAttachment")}
                          class="press-scale absolute -right-1.5 -top-1.5 flex h-[18px] w-[18px] items-center justify-center rounded-full border border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] shadow-sm transition hover:border-[var(--danger)] hover:bg-[var(--danger)] hover:text-white"
                        >
                          <svg viewBox="0 0 16 16" fill="currentColor" class="h-2.5 w-2.5">
                            <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                          </svg>
                        </button>
                      </div>
                    }
                  >
                    {(url) => (
                      <div class={`${attachmentItems.isLeaving(att) ? "list-item-leaving" : "anim-fade-up"} relative h-14 w-14 shrink-0`}>
                        <img
                          src={url()}
                          alt={att.label}
                          title={att.label}
                          class="h-full w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] object-cover"
                        />
                        <button
                          type="button"
                          onClick={() => removeAttachment(att.attachment_id)}
                          aria-label={t("composer.removeAttachment")}
                          class="press-scale absolute -right-1.5 -top-1.5 flex h-[18px] w-[18px] items-center justify-center rounded-full border border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-secondary)] shadow-sm transition hover:border-[var(--danger)] hover:bg-[var(--danger)] hover:text-white"
                        >
                          <svg viewBox="0 0 16 16" fill="currentColor" class="h-2.5 w-2.5">
                            <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                          </svg>
                        </button>
                      </div>
                    )}
                  </Show>
                )}
              </For>
              <Show when={uploadingCount() > 0}>
                <div class="anim-fade-up inline-flex h-14 items-center gap-2 rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-input)] px-3 text-[11.5px] text-[var(--text-muted)]">
                  <span class="h-3.5 w-3.5 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--accent)]" />
                  <span>{t("composer.uploading")}</span>
                </div>
              </Show>
            </div>
          </Show>

          <Show when={shellMode()}>
            <div class="flex items-center gap-2 px-4 pt-2 font-mono text-[10.5px] text-[var(--text-muted)]">
              <span class="text-[var(--accent)]">$</span>
              <span>{t("composer.shellMode")}</span>
            </div>
          </Show>
          <Show when={shellBlocked()}>
            <div class="px-4 pt-2 text-[11px] text-[var(--danger)]">
              {t("composer.shellBlocked")}
            </div>
          </Show>

          <textarea
            ref={textareaRef}
            rows={1}
            value={text()}
            onBeforeInput={(e) => {
              if (e.inputType === "historyUndo") {
                e.preventDefault();
                const previous = undoHistory.undo(currentComposerSnapshot());
                if (previous) applyComposerSnapshot(previous);
                return;
              }
              if (e.inputType === "historyRedo") {
                e.preventDefault();
                const next = undoHistory.redo(currentComposerSnapshot());
                if (next) applyComposerSnapshot(next);
                return;
              }
              if (composing || e.isComposing) {
                return;
              }
              const snapshot = currentComposerSnapshot();
              pendingBeforeInput = {
                snapshot,
                group: classifyInputUndoGroup(
                  e.inputType,
                  e.data,
                  snapshot.selectionStart,
                  snapshot.selectionEnd,
                ),
              };
            }}
            onCompositionStart={() => {
              composing = true;
              compositionSnapshot = currentComposerSnapshot();
              pendingBeforeInput = null;
            }}
            onCompositionEnd={() => {
              composing = false;
              if (
                compositionSnapshot &&
                (text() !== compositionSnapshot.text ||
                  shellMode() !== compositionSnapshot.shellMode)
              ) {
                undoHistory.record(
                  compositionSnapshot,
                  "discrete",
                  textareaRef?.selectionStart ?? text().length,
                );
                compositionSnapshot = null;
              }
            }}
            onInput={(e) => {
              const prevText = text();
              const prevShellMode = shellMode();
              const rawValue = e.currentTarget.value;
              const next = applyComposerInput(prevShellMode, rawValue);
              if (next.shellMode !== prevShellMode) {
                setHistoryCursor(null);
                setHistoryDraft("");
              }
              if (next.text !== rawValue) {
                const rawCursor = e.currentTarget.selectionStart ?? rawValue.length;
                const cursor = Math.max(0, rawCursor - (rawValue.length - next.text.length));
                e.currentTarget.value = next.text;
                e.currentTarget.setSelectionRange(cursor, cursor);
              }
              const afterCursor = e.currentTarget.selectionStart ?? next.text.length;
              if (!composing && (next.text !== prevText || next.shellMode !== prevShellMode)) {
                const before: ComposerSnapshot =
                  compositionSnapshot ??
                  pendingBeforeInput?.snapshot ?? {
                    text: prevText,
                    selectionStart: prevText.length,
                    selectionEnd: prevText.length,
                    shellMode: prevShellMode,
                  };
                const group: ComposerUndoGroup =
                  compositionSnapshot !== null || next.shellMode !== prevShellMode
                    ? "discrete"
                    : (pendingBeforeInput?.group ?? "discrete");
                undoHistory.record(before, group, afterCursor);
                compositionSnapshot = null;
              }
              pendingBeforeInput = null;
              setShellMode(next.shellMode);
              setText(next.text);
              setSlashIndex(0);
              resizeTextarea();
            }}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            placeholder={
              shellMode()
                ? t("composer.shellPlaceholder")
                : isRunning()
                  ? t("composer.placeholderRunning")
                  : t("composer.placeholder")
            }
            class={`block max-h-44 w-full resize-none bg-transparent px-4 pb-2 ${shellMode() ? "pt-2 font-mono text-[13px]" : "pt-3.5 text-[14.5px]"} leading-relaxed text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none`}
          />

          <div class="flex items-center justify-between gap-2 px-2.5 pb-2.5 pt-1">
            <div onScroll={() => {
              const kind = openPopover();
              if (!kind) return;
              const panel = rootRef?.querySelector<HTMLElement>(`[data-picker="${kind}"]`);
              const trigger = rootRef?.querySelector<HTMLElement>(`[data-picker-trigger="${kind}"]`);
              if (panel && trigger) positionPicker(panel, trigger);
            }} class="flex min-w-0 flex-nowrap items-center gap-1 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
              <input
                ref={fileInputRef}
                type="file"
                multiple
                class="hidden"
                onChange={(e) => {
                  const files = e.currentTarget.files;
                  if (files && files.length > 0) {
                    void uploadFiles(Array.from(files));
                  }
                }}
              />
              <button
                type="button"
                disabled={uploading()}
                onClick={() => fileInputRef?.click()}
                title={t("composer.attach")}
                aria-label={t("composer.attach")}
                class="press-scale flex h-7 w-7 shrink-0 items-center justify-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--text-muted)] hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" class="h-4 w-4">
                  <path stroke-linecap="round" d="M10 4.5v11M4.5 10h11" />
                </svg>
              </button>

              <button
                type="button"
                data-picker-trigger="prompt"
                data-picker-active={mountedPopover() === "prompt" ? "" : undefined}
                aria-haspopup="dialog"
                aria-expanded={openPopover() === "prompt"}
                onClick={(e) => {
                  const current = openPopover();
                  if (current === "prompt") {
                    setPickerOpen("prompt", false, e, true);
                  } else {
                    if (current) setPickerOpen(current, false, e);
                    setPickerOpen("prompt", true, e);
                  }
                }}
                title={t("composer.promptsButton")}
                aria-label={t("composer.promptsButton")}
                class={`press-scale inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 font-mono text-[11px] font-medium transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] ${
                  openPopover() === "prompt"
                    ? "border-[var(--border-strong)] text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                }`}
              >
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.4" class="h-3.5 w-3.5 shrink-0">
                  <path stroke-linecap="round" stroke-linejoin="round" d="M8 2.3 9.2 6l3.7 1.2-3.7 1.2L8 12.1 6.8 8.4 3.1 7.2 6.8 6 8 2.3Z" />
                  <path stroke-linecap="round" d="m12.8 10.2.4 1.2 1.2.4-1.2.4-.4 1.2-.4-1.2-1.2-.4 1.2-.4.4-1.2Z" />
                </svg>
                <span class="hidden sm:inline">{t("composer.promptsButton")}</span>
              </button>

              <button
                type="button"
                onClick={() => props.onOpenSkills?.()}
                title={t("skills.title")}
                aria-label={t("skills.title")}
                class={`press-scale inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 font-mono text-[11px] font-medium transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] ${
                  store.attachedSkills.length > 0
                    ? "text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                }`}
              >
                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5 shrink-0">
                  <path stroke-linecap="round" stroke-linejoin="round" d="M8 2.2 9.4 6l3.8 1.4-3.8 1.4L8 12.6 6.6 8.8 2.8 7.4 6.6 6 8 2.2Z" />
                </svg>
                <span class="hidden sm:inline">{t("composer.skillsButton")}</span>
                <Show when={store.attachedSkills.length > 0}>
                  <span class="font-mono text-[10.5px]">{store.attachedSkills.length}</span>
                </Show>
              </button>

              <Show when={settings()}>
                {(s) => (
                  <>
                    <button
                      type="button"
                      data-model-trigger
                      data-picker-trigger="model"
                      data-picker-active={mountedPopover() === "model" ? "" : undefined}
                      aria-busy={settingPending("model_id")}
                      aria-haspopup="dialog"
                      aria-expanded={openPopover() === "model"}
                      onClick={(e) => setPickerOpen("model", openPopover() !== "model", e, openPopover() === "model")}
                      class={`press-scale inline-flex h-7 max-w-[118px] shrink-0 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 font-mono text-[11px] font-medium transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] sm:max-w-[190px] ${
                        openPopover() === "model"
                          ? "border-[var(--border-strong)] text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <span class="truncate font-mono">{s().model_label}</span>
                    </button>

                    <Show when={reasoningChoices().length > 0}>
                      <button
                        type="button"
                        aria-busy={settingPending("reasoning_effort")}
                        data-picker-trigger="reasoning"
                        data-picker-active={mountedPopover() === "reasoning" ? "" : undefined}
                        aria-haspopup="dialog"
                        aria-expanded={openPopover() === "reasoning"}
                        aria-label={`${t("settings.reasoning")}: ${s().reasoning_effort ?? ""}`}
                        onClick={(e) => {
                          const current = openPopover();
                          if (current === "reasoning") {
                            setPickerOpen("reasoning", false, e, true);
                          } else {
                            if (current) setPickerOpen(current, false, e);
                            setPickerOpen("reasoning", true, e);
                          }
                        }}
                        class={`press-scale inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 font-mono text-[11px] font-medium transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] ${
                          openPopover() === "reasoning" ||
                          (s().reasoning_effort &&
                            s().reasoning_effort !== "none" &&
                            s().reasoning_effort !== "off")
                            ? "text-[var(--text-primary)]"
                            : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
                          <path stroke-linecap="round" stroke-linejoin="round" d="M8 2.2v2M8 11.8v2M3.9 3.9l1.4 1.4M10.7 10.7l1.4 1.4M2.2 8h2M11.8 8h2M3.9 12.1l1.4-1.4M10.7 5.3l1.4-1.4" />
                        </svg>
                        <span class="hidden sm:inline">{t("composer.reasoningLabel")}</span>
                        <Show when={s().reasoning_effort}>
                          {(effort) => (
                            <span class="font-mono text-[11px]">{effort()}</span>
                          )}
                        </Show>
                      </button>
                    </Show>

                    <button
                      type="button"
                      aria-busy={settingPending("permission_mode")}
                      data-picker-trigger="permission"
                      data-picker-active={mountedPopover() === "permission" ? "" : undefined}
                      aria-haspopup="dialog"
                      aria-expanded={openPopover() === "permission"}
                      onClick={(e) => {
                        const current = openPopover();
                        if (current === "permission") {
                          setPickerOpen("permission", false, e, true);
                        } else {
                          if (current) setPickerOpen(current, false, e);
                          setPickerOpen("permission", true, e);
                        }
                      }}
                      class={`press-scale inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-2 font-mono text-[11px] font-medium transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] ${
                        openPopover() === "permission"
                          ? "border-[var(--border-strong)] text-[var(--text-primary)]"
                          : s().permission_mode === "yolo"
                            ? "border-[var(--warn-border)] bg-[var(--warn-soft)] text-[var(--warn)]"
                            : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
                        <path stroke-linecap="round" stroke-linejoin="round" d="M8 2.2 12.8 4v3.8c0 2.8-1.9 4.8-4.8 5.7-2.9-.9-4.8-2.9-4.8-5.7V4L8 2.2Z" />
                      </svg>
                      <span>{permissionLabel(s().permission_mode)}</span>
                    </button>
                  </>
                )}
              </Show>
            </div>

            <div class="flex shrink-0 items-center">
              <Show
                when={showStop()}
                fallback={
                  <button
                    type="button"
                    disabled={!canSend()}
                    onClick={(e) => void handleSubmit(e.detail === 0)}
                    title={t("composer.send")}
                    aria-label={t("composer.send")}
                    class="press-scale flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)] hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-25"
                  >
                    <Show
                      when={sending()}
                      fallback={
                        <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                          <path
                            fill-rule="evenodd"
                            d="M10 17a.75.75 0 0 1-.75-.75V5.612L5.29 9.77a.75.75 0 0 1-1.08-1.04l5.25-5.5a.75.75 0 0 1 1.08 0l5.25 5.5a.75.75 0 1 1-1.08 1.04l-3.96-4.158V16.25A.75.75 0 0 1 10 17Z"
                            clip-rule="evenodd"
                          />
                        </svg>
                      }
                    >
                      <span class="h-3.5 w-3.5 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
                    </Show>
                  </button>
                }
              >
                <button
                  type="button"
                  disabled={stopping()}
                  onClick={() => void handleInterrupt()}
                  title={t("composer.stop")}
                  aria-label={t("composer.stop")}
                  class="press-scale flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--danger)] text-white hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-50"
                >
                  <Show
                    when={stopping()}
                    fallback={<span class="h-2.5 w-2.5 rounded-[2px] bg-current" />}
                  >
                    <span class="h-3.5 w-3.5 animate-spin rounded-full border-[1.5px] border-current border-t-transparent" />
                  </Show>
                </button>
              </Show>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
