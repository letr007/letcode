import { For, Show, createEffect, createMemo, createSignal, on, onCleanup, onMount } from "solid-js";
import * as api from "../api";
import { providerDisplayName } from "./providerModelConfig";
import { type I18nKey, t } from "../i18n";
import { applyComposerInput, composerShellKeyAction } from "./shellMode";
import {
  type ComposerSnapshot,
  type ComposerUndoGroup,
  ComposerUndoHistory,
  hasComposerInput,
  historyDraftSnapshot,
  classifyInputUndoGroup,
  composerEditShortcut,
  deleteToEnd,
  deleteToStart,
} from "./composerEdit";
import { useLeavingList } from "./useLeavingList";
import { setCommandOrigin } from "./commandOrigin";
import { animateParentHeight } from "./heightMotion";
import { pickerDuration, setPickerMotion } from "./pickerMotion";
import {
  type ProcessDisplayMode,
  setDiffMode,
  setProcessMode,
} from "../preferences";
import {
  clearAttachedSkills,
  compact,
  detachSkill,
  discardUnsent,
  interrupt,
  patchSettings,
  redo,
  retryUnsent,
  runShell,
  sendPrompt,
  setAttachedSkills,
  setFakeClient,
  showNotice,
  startNewSession,
  store,
  takeUnsent,
  toggleRedact,
  undo,
  unsentMessages,
} from "../store";
import {
  type ComposerAttachment,
  composerDraftKey,
  composerDrafts,
} from "../composerDrafts";
import type { HistoryDraft, ModelOptionView, QueuedPromptView } from "../types";
import type { UnsentMessage } from "../session/submissions";
import type { SettingsTab } from "./SettingsModal";
import "./Composer.css";

export type ComposerRecall = (content: QueuedPromptView | HistoryDraft) => void;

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
  onRegisterRecall?: (fn: ComposerRecall | null) => void;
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

type PopoverKind = "model" | "reasoning" | "permission" | null;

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

function DismissIcon() {
  return (
    <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
      <path stroke-linecap="round" d="m4 4 8 8m0-8-8 8" />
    </svg>
  );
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
  const [sendingTo, setSendingTo] = createSignal<string | null>(null);
  const [stoppingAt, setStoppingAt] = createSignal<string | null>(null);
  const sending = () => sendingTo() === store.snapshot?.instance_id;
  const stopping = () => stoppingAt() === store.snapshot?.instance_id;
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
  let popoverChange = 0;
  let resetModelFilter = false;

  function finishPopoverClose() {
    setMountedPopover(null);
    if (resetModelFilter) setModelFilter("");
    resetModelFilter = false;
  }

  function pickerRoom(anchorTop: number) {
    const stageTop = rootRef?.closest(".session-stage")?.getBoundingClientRect().top ?? 0;
    return `${Math.max(0, anchorTop - stageTop - 16)}px`;
  }

  function positionPicker(panel: HTMLElement, trigger: HTMLElement) {
    const parent = panel.offsetParent;
    if (!(parent instanceof HTMLElement)) return;
    const bounds = parent.getBoundingClientRect();
    const anchor = trigger.getBoundingClientRect();
    const left = Math.max(0, Math.min(anchor.left - bounds.left - parent.clientLeft, parent.clientWidth - panel.offsetWidth));
    panel.style.left = `${left}px`;
    panel.style.bottom = `${bounds.bottom - anchor.top + 8}px`;
    panel.style.setProperty("--picker-room", pickerRoom(anchor.top));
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
      const option = panel.querySelector<HTMLElement>('button[aria-pressed="true"]') ?? panel.querySelector('button');
      option?.focus({ preventScroll: true });
      option?.scrollIntoView({ block: "nearest" });
    }
    const duration = pickerDuration(open, keyboard, touch);
    if (!setPickerMotion(panel, trigger, duration, open)) {
      panel.dataset.expanded = String(open);
      if (!open) finishPopoverClose();
      return;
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
    applyPickerGeometry(kind, trigger, open, keyboard, touch, change);
    if (open && !rootRef?.querySelector(`[data-picker="${kind}"]`)) {
      requestAnimationFrame(() => {
        if (change === popoverChange && openPopover() === kind) {
          applyPickerGeometry(kind, trigger, open, keyboard, touch, change);
        }
      });
    }
  }

  function highlightSlashRow(index: number, reveal = false) {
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
    if (reveal) {
      if (rect.top < list.top) slashScroll.scrollTop -= list.top - rect.top;
      else if (rect.bottom > list.bottom) slashScroll.scrollTop += rect.bottom - list.bottom;
    }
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

  const panelCommands = new Set(["/skills", "/agents", "/subagents", "/display", "/diff", "/help", "/settings", "/status"]);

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
    requestAnimationFrame(() => highlightSlashRow(index % rows.length, true));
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
            if (change !== slashChange || !slashPanel || !textareaRef || !rootRef || !showSlashMenu()) return;
            const from = textareaRef.getBoundingClientRect();
            slashPanel.style.setProperty("--picker-room", pickerRoom(rootRef.getBoundingClientRect().top));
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
      if (slashPanel?.isConnected && rootRef) {
        slashPanel.style.setProperty("--picker-room", pickerRoom(rootRef.getBoundingClientRect().top));
      }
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
    window.visualViewport?.addEventListener("resize", settleModel);
    document.addEventListener("pointerdown", onDocPointerDown);
    document.addEventListener("keydown", onDocKeyDown);
    onCleanup(() => {
      uploadGeneration += 1;
      clearUndoState();
      ++popoverChange;
      window.removeEventListener("resize", settleModel);
      window.visualViewport?.removeEventListener("resize", settleModel);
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
          clearUndoState();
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
    textareaRef.style.height = `${textareaRef.scrollHeight}px`;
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

  function currentDraftSnapshot() {
    return {
      ...currentComposerSnapshot(),
      resources: {
        attachments: attachments(),
        skills: [...store.attachedSkills],
        historySkills: composerDrafts.get(draftKey()).historySkills,
      },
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
    if (snapshot.resources) {
      uploadGeneration += 1;
      setUploading(false);
      setUploadingCount(0);
      setUploadError(null);
      setAttachments(snapshot.resources.attachments);
      setAttachedSkills(snapshot.resources.skills, snapshot.resources.historySkills ?? null);
    }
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
    props.onRegisterRecall?.((recalled) => {
      if ("submission_id" in recalled && !recalled.selected_skills?.length) {
        undoHistory.record(currentComposerSnapshot(), "discrete", recalled.text.length);
        setShellMode(false);
        setText((prev) => (prev.trim() ? `${recalled.text}\n${prev}` : recalled.text));
      } else {
        undoHistory.record(currentDraftSnapshot(), "discrete", recalled.text.length);
        applyComposerSnapshot(historyDraftSnapshot(recalled));
      }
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
    const instanceId = store.snapshot?.instance_id;
    if (!instanceId) return;
    setSendingTo(instanceId);
    clearUndoState();
    setText("");
    setShellMode(false);
    if (textareaRef) textareaRef.style.height = "auto";
    setHistoryCursor(null);
    setHistoryDraft("");
    try {
      const ok = await runShell(command);
      if (instanceId !== store.snapshot?.instance_id) return;
      if (ok) {
        setShellHistory((prev) => prev[prev.length - 1] === command ? prev : [...prev.slice(-49), command]);
      }
      if (!ok && draftKey() === submitKey && text().trim().length === 0) {
        setText(command);
        setShellMode(true);
        requestAnimationFrame(() => resizeTextarea());
      }
    } finally {
      if (sendingTo() === instanceId) setSendingTo(null);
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

    const instanceId = store.snapshot?.instance_id;
    if (!instanceId || !hasInput() || sending() || uploading()) return;
    const submitted = currentDraftSnapshot();
    const { attachments: files, skills, historySkills } = submitted.resources;
    const pending = sendPrompt(submitted.text, files, skills, historySkills, () => {
      if (uploading() || text() || shellMode() || hasInput()) return false;
      applyComposerSnapshot(submitted);
      return true;
    });
    if (props.introLayout && store.snapshot && textareaRef) {
      props.onFirstSubmit?.(textareaRef, keyboard);
    }
    setSendingTo(instanceId);
    clearUndoState();
    setText("");
    setAttachments([]);
    clearAttachedSkills();
    setHistoryCursor(null);
    setHistoryDraft("");
    if (textareaRef) textareaRef.style.height = "auto";
    try {
      if (await pending && instanceId === store.snapshot?.instance_id && trimmed) {
        setPromptHistory((prev) =>
          prev[prev.length - 1] === trimmed ? prev : [...prev.slice(-49), trimmed],
        );
      }
    } finally {
      if (sendingTo() === instanceId) setSendingTo(null);
    }
  }

  function restoreUnsent(item: UnsentMessage) {
    const draft = takeUnsent(item);
    if (!draft) return;
    undoHistory.record(currentDraftSnapshot(), "discrete", draft.text.length);
    applyComposerSnapshot({
      text: draft.text,
      shellMode: false,
      selectionStart: draft.text.length,
      selectionEnd: draft.text.length,
      resources: draft,
    });
    textareaRef?.focus();
  }

  function handleKeyDown(e: KeyboardEvent) {
    const shortcut = composerEditShortcut(e);
    if (shortcut) {
      e.preventDefault();
      if (shortcut === "undo") {
        const previous = undoHistory.undo(currentDraftSnapshot());
        if (previous) applyComposerSnapshot(previous);
        return;
      }
      if (shortcut === "redo") {
        const next = undoHistory.redo(currentDraftSnapshot());
        if (next) applyComposerSnapshot(next);
        return;
      }
      const snapshot = currentComposerSnapshot();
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
  const hasInput = () => hasComposerInput(text(), attachments(), store.attachedSkills);
  const canSend = () =>
    !sending() &&
    !uploading() &&
    !store.sessionTransition &&
    !store.messageActionPending &&
    (shellMode() ? text().trim().length > 0 && !shellBlocked() : hasInput());
  const showStop = () => isRunning();

  async function handleInterrupt() {
    const instanceId = store.snapshot?.instance_id;
    if (!instanceId || stopping()) return;
    setStoppingAt(instanceId);
    try {
      await interrupt();
    } finally {
      if (stoppingAt() === instanceId) setStoppingAt(null);
    }
  }

  return (
    <div ref={rootRef} class="composer relative shrink-0">
      <div class="relative flex flex-col gap-2">
        <div class="max-h-[min(9rem,24cqh)] space-y-1 overflow-y-auto empty:hidden" aria-live="polite">
          <For each={unsentMessages()}>
            {(entry) => {
              const message = entry.message;
              const label = message.kind === "retry"
                ? message.text ?? message.original
                : message.text.trim() || message.skills.join(", ") || message.attachments.map((file) => file.label).join(", ");
              return (
                <div class="flex flex-wrap items-center gap-2 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-sidebar)] px-3 py-2 text-ui">
                  <div class="min-w-0 flex-1">
                    <div class="truncate text-[var(--text-primary)]">{label || t("composer.unsent")}</div>
                    <div class="text-meta text-[var(--text-secondary)] [overflow-wrap:anywhere]">{entry.reason}</div>
                  </div>
                  <button
                    class="shrink-0 rounded-lg px-2 py-1 font-medium enabled:hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
                    disabled={!!store.sessionTransition || uploading() || (message.kind === "retry"
                      ? !isIdle() || !!store.messageActionPending
                      : !hasComposerInput(message.text, message.attachments, message.skills))}
                    onClick={() => message.kind === "retry" ? void retryUnsent(entry) : restoreUnsent(entry)}
                    type="button"
                  >
                    {t(message.kind === "retry" ? "composer.retryUnsent" : "composer.restoreUnsent")}
                  </button>
                  <button
                    type="button"
                    aria-label={t("composer.discardUnsent")}
                    onClick={() => discardUnsent(entry)}
                    class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]"
                  >
                    <DismissIcon />
                  </button>
                </div>
              );
            }}
          </For>
        </div>
        <Show when={uploadError()}>
          {(err) => (
            <div role="alert" class="anim-fade-up flex max-h-[min(9rem,24cqh)] items-start justify-between gap-2 overflow-y-auto rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-1 text-ui text-[var(--danger)]">
              <span class="min-w-0 flex-1 [overflow-wrap:anywhere]">{err()}</span>
              <button
                type="button"
                onClick={() => setUploadError(null)}
                aria-label={t("app.dismiss")}
                class="grid h-8 w-8 shrink-0 place-items-center rounded-lg hover:bg-[var(--danger-soft)]"
              >
                <DismissIcon />
              </button>
            </div>
          )}
        </Show>

        <Show when={slashMounted()}>
          <div
            ref={slashPanel}
            data-picker="slash"
            inert={!showSlashMenu()}
            data-expanded="false"
            data-instant=""
            class="model-picker absolute bottom-full left-0 right-0 z-30 mb-2 overflow-hidden rounded-2xl border border-transparent"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div
              ref={slashScroll}
              class="relative max-h-[min(18rem,calc(var(--picker-room)-2px),calc(var(--viewport-height)*0.4))] overflow-y-auto overscroll-contain p-2"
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
                    class={`model-picker-detail relative flex w-full items-center justify-between gap-3 rounded-xl px-3 py-2 text-left text-ui disabled:opacity-50 ${
                      selected()
                        ? "text-[var(--text-primary)]"
                        : "text-[var(--text-secondary)]"
                    }`}
                  >
                    <span class="shrink-0 font-mono font-medium text-[var(--accent)]">
                      {cmd.name}
                    </span>
                    <span class="truncate text-meta text-[var(--text-secondary)]" title={t(cmd.descKey)}>
                      {t(cmd.descKey)}
                    </span>
                  </button>
                );
              }}
            </For>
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
              class="model-picker absolute z-30 flex max-h-[var(--picker-room)] w-80 max-w-full flex-col rounded-2xl border border-transparent"
            >
              <div class="model-picker-surface" aria-hidden="true" />
              <div class="model-picker-detail relative shrink-0 border-b border-[var(--border-subtle)] p-2">
                <input
                  type="text"
                  ref={modelSearch}
                  value={modelFilter()}
                  onInput={(e) => {
                    if (modelHighlight) modelHighlight.hidden = true;
                    setModelFilter(e.currentTarget.value);
                  }}
                  aria-label={t("composer.modelSearch")}
                  placeholder={t("composer.modelSearch")}
                  class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-3 py-2 text-ui text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                />
              </div>
              <div ref={modelList} data-picker-list class="relative max-h-72 min-h-0 overflow-y-auto overscroll-contain rounded-b-[inherit] p-2" onPointerLeave={() => { if (modelHighlight) modelHighlight.hidden = true; }}>
                <div ref={modelHighlight} hidden aria-hidden="true" class="model-picker-highlight pointer-events-none absolute left-0 top-0 rounded-xl bg-[var(--bg-surface-hover)]" />
                <div ref={animateParentHeight}>
                <Show
                  when={groupedModels().length > 0}
                  fallback={
                    <div class="model-picker-detail px-3 py-4 text-center text-ui text-[var(--text-muted)]">
                      {t("composer.noModels")}
                    </div>
                  }
                >
                  <For each={groupedModels()}>
                    {(group) => (
                      <div class="mb-2 last:mb-0">
                        <div class="model-picker-detail px-3 py-1 text-meta [overflow-wrap:anywhere] font-medium text-[var(--text-muted)]">
                          {providerDisplayName(group.provider)}
                        </div>
                        <For each={group.items}>
                          {(model) => {
                            const active = () => model.id === s().model_id;
                            return (
                              <button
                                type="button"
                                data-model-option
                                data-picker-row
                                aria-pressed={active()}
                                title={`${model.label} · ${model.id}`}
                                onPointerMove={(e) => highlightModel(e.currentTarget)}
                                onFocus={(e) => { if (e.currentTarget.matches(":focus-visible")) highlightModel(e.currentTarget); }}
                                onBlur={() => { if (modelHighlight) modelHighlight.hidden = true; }}
                                onClick={(e) => {
                                  resetModelFilter = true;
                                  void patchSettings({ model_id: model.id });
                                  setPickerOpen("model", false, e, true);
                                }}
                                class={`model-picker-detail relative flex w-full items-center justify-between gap-2 rounded-xl px-3 py-2 text-left text-ui ${
                                  active()
                                    ? "text-[var(--text-primary)]"
                                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                                }`}
                              >
                                <div class="min-w-0">
                                  <div class="font-medium text-[var(--text-primary)] [overflow-wrap:anywhere]">
                                    {model.label}
                                  </div>
                                  <div class="font-mono text-meta text-[var(--text-muted)] [overflow-wrap:anywhere]">
                                    {model.id}
                                  </div>
                                </div>
                                <div class="flex shrink-0 items-center gap-2">
                                  <Show when={model.context_window_tokens}>
                                    <span class="font-mono text-meta text-[var(--text-muted)]">
                                      {formatCtx(model.context_window_tokens)}
                                    </span>
                                  </Show>
                                  <Show when={active()}>
                                    <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="h-4 w-4 text-[var(--accent)]">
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
            class="model-picker absolute z-30 w-48 max-w-full rounded-xl border border-transparent"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div data-picker-list class="max-h-[calc(var(--picker-room)-2px)] overflow-y-auto overscroll-contain rounded-xl p-1">
              <div class="model-picker-detail px-3 py-1 text-meta [overflow-wrap:anywhere] font-medium text-[var(--text-muted)]">
                {t("settings.reasoning")}
              </div>
              <For each={reasoningChoices()}>
                {(level) => {
                  const active = () => settings()?.reasoning_effort === level;
                  return (
                    <button
                      type="button"
                      aria-pressed={active()}
                      data-picker-row
                      onClick={(e) => {
                        setPickerOpen("reasoning", false, e, true);
                        void patchSettings({ reasoning_effort: level });
                      }}
                      class={`model-picker-detail flex w-full items-center justify-between gap-2 rounded-lg px-3 py-2 text-ui [overflow-wrap:anywhere] ${
                        active()
                          ? "bg-[var(--accent-soft)] font-medium text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <span>{level}</span>
                      <Show when={active()}>
                        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="h-4 w-4">
                          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                        </svg>
                      </Show>
                    </button>
                  );
                }}
              </For>
            </div>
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
            class="model-picker absolute z-30 w-[17rem] max-w-full rounded-xl border border-transparent"
          >
            <div class="model-picker-surface" aria-hidden="true" />
            <div data-picker-list class="max-h-[calc(var(--picker-room)-2px)] overflow-y-auto overscroll-contain rounded-xl p-1">
              <div class="model-picker-detail px-3 py-1 text-meta [overflow-wrap:anywhere] font-medium text-[var(--text-muted)]">
                {t("settings.permissionMode")}
              </div>
              <For each={PERMISSION_OPTIONS}>
                {(opt) => {
                  const active = () => settings()?.permission_mode === opt.value;
                  return (
                    <button
                      type="button"
                      aria-pressed={active()}
                      data-picker-row
                      onClick={(e) => {
                        setPickerOpen("permission", false, e, true);
                        void patchSettings({ permission_mode: opt.value });
                      }}
                      class="model-picker-detail flex w-full items-start justify-between gap-2 rounded-lg px-3 py-2 text-left hover:bg-[var(--bg-surface-hover)] aria-pressed:bg-[var(--accent-soft)]"
                    >
                      <div class="min-w-0">
                        <div
                          class={`text-ui font-medium ${opt.value === "yolo" ? "text-[var(--warn)]" : "text-[var(--text-primary)]"}`}
                        >
                          {t(opt.labelKey)}
                        </div>
                        <div class="mt-1 text-meta text-[var(--text-secondary)]">
                          {t(opt.descKey)}
                        </div>
                      </div>
                      <Show when={active()}>
                        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="h-4 w-4 shrink-0 text-[var(--accent)]">
                          <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                        </svg>
                      </Show>
                    </button>
                  );
                }}
              </For>
            </div>
          </div>
        </Show>

        <div
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={handleDrop}
          class={`relative border transition-[border-color,border-radius,background-color] duration-200 motion-reduce:transition-none ${
            props.dockedTop ? "rounded-b-2xl" : "rounded-2xl"
          } ${
            dragging()
              ? "border-dashed border-[var(--accent)] bg-[var(--accent-soft)]"
              : "border-[var(--border-strong)] bg-[var(--bg-surface)] focus-within:border-[var(--accent-border)]"
          }`}
        >
          <Show when={dragging()}>
            <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-[inherit] bg-[var(--bg-canvas)]/75 text-ui font-medium text-[var(--accent)] backdrop-blur-[1px]">
              {t("composer.dropHint")}
            </div>
          </Show>

          <Show when={attachmentItems().length > 0 || skillItems().length > 0 || uploadingCount() > 0}>
            <div class="flex max-h-[min(9rem,24cqh)] flex-wrap items-center gap-2 overflow-y-auto px-4 pt-3 pb-1">
              <For each={skillItems()}>
                {(skill) => (
                  <div
                    inert={skillItems.isLeaving(skill)}
                    class={`${skillItems.isLeaving(skill) ? "list-item-leaving" : "anim-fade-up"} inline-flex max-w-full items-center gap-1 rounded-lg bg-[var(--accent-soft)] pl-2 text-meta text-[var(--text-primary)]`}
                  >
                    <span class="truncate font-mono font-medium" title={skill}>
                      ${skill}
                    </span>
                    <button
                      type="button"
                      onClick={() => detachSkill(skill)}
                      aria-label={`${t("composer.skillRemove")}: ${skill}`}
                      class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:text-[var(--danger)]"
                    >
                      <DismissIcon />
                    </button>
                  </div>
                )}
              </For>
              <For each={attachmentItems()}>
                {(att) => (
                  <Show
                    when={att.previewUrl}
                    fallback={
                      <div inert={attachmentItems.isLeaving(att)} class={`${attachmentItems.isLeaving(att) ? "list-item-leaving" : "anim-fade-up"} inline-flex h-14 max-w-full items-center gap-2 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] pl-3 pr-1`}>
                        <div class="shrink-0 text-[var(--text-secondary)]" aria-hidden="true">
                          <Show
                            when={att.mime.startsWith("audio/")}
                            fallback={
                              <Show
                                when={att.mime.startsWith("video/")}
                                fallback={
                                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
                                    <path stroke-linecap="round" stroke-linejoin="round" d="M4 2.5h5.2L12.5 5.8V13.5H4V2.5Z" />
                                    <path stroke-linecap="round" stroke-linejoin="round" d="M9 2.5V6h3.5" />
                                  </svg>
                                }
                              >
                                <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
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
                        <div class="min-w-0 max-w-40">
                          <div class="truncate text-ui font-medium text-[var(--text-primary)]" title={att.label}>
                            {att.label}
                          </div>
                          <div class="flex items-center gap-1 font-mono text-meta text-[var(--text-muted)]">
                            <span>{mediaBadgeLabel(att.mime)}</span>
                            <span>·</span>
                            <span>{formatFileSize(att.size_bytes)}</span>
                          </div>
                        </div>
                        <button
                          type="button"
                          onClick={() => removeAttachment(att.attachment_id)}
                          aria-label={`${t("composer.removeAttachment")}: ${att.label}`}
                          class="grid h-8 w-8 shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--danger)]"
                        >
                          <DismissIcon />
                        </button>
                      </div>
                    }
                  >
                    {(url) => (
                      <div inert={attachmentItems.isLeaving(att)} class={`${attachmentItems.isLeaving(att) ? "list-item-leaving" : "anim-fade-up"} relative h-14 w-14 shrink-0`}>
                        <img
                          src={url()}
                          alt={att.label}
                          title={att.label}
                          class="h-full w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] object-cover"
                        />
                        <button
                          type="button"
                          onClick={() => removeAttachment(att.attachment_id)}
                          aria-label={`${t("composer.removeAttachment")}: ${att.label}`}
                          class="composer-remove-image text-[var(--text-secondary)] hover:text-[var(--danger)]"
                        >
                          <span class="grid h-6 w-6 place-items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-elevated)]">
                            <DismissIcon />
                          </span>
                        </button>
                      </div>
                    )}
                  </Show>
                )}
              </For>
              <Show when={uploadingCount() > 0}>
                <div role="status" class="anim-fade-up inline-flex h-14 items-center gap-2 rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-input)] px-3 text-meta text-[var(--text-secondary)]">
                  <span class="h-4 w-4 animate-spin rounded-full motion-reduce:animate-none border-[1.5px] border-[var(--border-strong)] border-t-[var(--accent)]" />
                  <span>{t("composer.uploading")}</span>
                </div>
              </Show>
            </div>
          </Show>

          <Show when={shellMode()}>
            <div class="flex items-center gap-2 px-4 pt-2 font-mono text-meta text-[var(--text-secondary)]">
              <span class="text-[var(--accent)]">$</span>
              <span>{t("composer.shellMode")}</span>
            </div>
          </Show>
          <Show when={shellBlocked()}>
            <div role="status" class="px-4 pt-2 text-meta text-[var(--danger)]">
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
                const previous = undoHistory.undo(currentDraftSnapshot());
                if (previous) applyComposerSnapshot(previous);
                return;
              }
              if (e.inputType === "historyRedo") {
                e.preventDefault();
                const next = undoHistory.redo(currentDraftSnapshot());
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
            aria-label={shellMode() ? t("composer.shellMode") : t("composer.placeholder")}
            class={`block min-h-12 max-h-44 w-full resize-none bg-transparent px-4 pb-2 sm:min-h-16 ${shellMode() ? "pt-2 font-mono text-sm" : "pt-4 text-body"} text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none`}
          />

          <div class="composer-toolbar flex items-center gap-2 px-3 pb-3 text-meta">
            <div onScroll={() => {
              const kind = openPopover();
              if (!kind) return;
              const panel = rootRef?.querySelector<HTMLElement>(`[data-picker="${kind}"]`);
              const trigger = rootRef?.querySelector<HTMLElement>(`[data-picker-trigger="${kind}"]`);
              if (panel && trigger) positionPicker(panel, trigger);
            }} class="composer-controls flex min-w-0 flex-1 items-center gap-1 overflow-x-auto whitespace-nowrap [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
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
                class="press-scale shrink-0 text-[var(--text-secondary)] enabled:hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                <svg aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="h-5 w-5">
                  <path stroke-linecap="round" d="m16.5 9-7.2 7.2a4.3 4.3 0 0 1-6.1-6.1l7.3-7.3a3 3 0 0 1 4.2 4.2l-7.3 7.3a1.6 1.6 0 0 1-2.3-2.3l6.4-6.4" />
                </svg>
              </button>

              <button
                type="button"
                onClick={() => props.onOpenSkills?.()}
                title={t("skills.title")}
                aria-label={store.attachedSkills.length ? `${t("skills.title")} · ${store.attachedSkills.length}` : t("skills.title")}
                class={`press-scale shrink-0 ${
                  store.attachedSkills.length > 0
                    ? "bg-[var(--accent-soft)] text-[var(--text-primary)]"
                    : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                }`}
              >
                <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
                  <path stroke-linecap="round" stroke-linejoin="round" d="M6.5 2.5 8 7l4.5 1.5L8 10l-1.5 4.5L5 10 .5 8.5 5 7l1.5-4.5ZM12.5 1.5v4m-2-2h4" />
                </svg>
                <span class="composer-control-label">{t("composer.skillsButton")}</span>
                <Show when={store.attachedSkills.length > 0}>
                  <span class="tabular-nums">{store.attachedSkills.length}</span>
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
                      title={s().model_label}
                      aria-label={`${t("settings.model")}: ${s().model_label}`}
                      class="press-scale text-ui font-medium text-[var(--text-primary)]"
                    >
                      <span class="min-w-0 truncate">{s().model_label}</span>
                      <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="picker-chevron h-3 w-3 shrink-0 text-[var(--text-muted)]">
                        <path stroke-linecap="round" stroke-linejoin="round" d="m4 6 4 4 4-4" />
                      </svg>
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
                        title={`${t("settings.reasoning")}: ${s().reasoning_effort ?? ""}`}
                        onClick={(e) => {
                          const current = openPopover();
                          if (current === "reasoning") {
                            setPickerOpen("reasoning", false, e, true);
                          } else {
                            if (current) setPickerOpen(current, false, e);
                            setPickerOpen("reasoning", true, e);
                          }
                        }}
                        class={`press-scale shrink-0 ${
                          openPopover() === "reasoning" ||
                          (s().reasoning_effort &&
                            s().reasoning_effort !== "none" &&
                            s().reasoning_effort !== "off")
                            ? "text-[var(--text-primary)]"
                            : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
                          <path stroke-linecap="round" stroke-linejoin="round" d="M6 10.5c0-1.8-2.5-2.2-2.5-5a4.5 4.5 0 1 1 9 0c0 2.8-2.5 3.2-2.5 5H6Zm0 2h4M7 14.5h2" />
                        </svg>
                        <span class="composer-control-label text-[var(--text-secondary)]">{t("composer.reasoningLabel")}</span>
                        <Show when={s().reasoning_effort}>
                          {(effort) => (
                            <span class="composer-effort max-w-20 truncate">{effort()}</span>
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
                      aria-label={`${t("settings.permissionMode")}: ${permissionLabel(s().permission_mode)}`}
                      title={`${t("settings.permissionMode")}: ${permissionLabel(s().permission_mode)}`}
                      onClick={(e) => {
                        const current = openPopover();
                        if (current === "permission") {
                          setPickerOpen("permission", false, e, true);
                        } else {
                          if (current) setPickerOpen(current, false, e);
                          setPickerOpen("permission", true, e);
                        }
                      }}
                      class={`press-scale shrink-0 ${
                        s().permission_mode === "yolo"
                          ? "font-medium text-[var(--warn)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4 shrink-0">
                        <path stroke-linecap="round" stroke-linejoin="round" d="M8 1.5 13.5 3.5V7c0 3.5-2.2 6-5.5 7.5C4.7 13 2.5 10.5 2.5 7V3.5L8 1.5Z" />
                        <Show when={s().permission_mode === "yolo"}>
                          <path stroke-linecap="round" d="M8 5v3m0 2.5v.1" />
                        </Show>
                      </svg>
                      <span class="composer-permission-label truncate">{permissionLabel(s().permission_mode)}</span>
                    </button>
                  </>
                )}
              </Show>
            </div>

            <Show when={store.settingsPending.length}>
              <span role="status" class="sr-only">{t("queue.submitting")}</span>
            </Show>

            <div class="composer-submit flex shrink-0 items-center">
              <Show
                when={showStop()}
                fallback={
                  <button
                    type="button"
                    disabled={!canSend()}
                    onClick={(e) => void handleSubmit(e.detail === 0)}
                    title={t("composer.send")}
                    aria-label={t("composer.send")}
                    aria-busy={sending()}
                    class="press-scale grid place-items-center rounded-lg bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)] enabled:hover:opacity-90 disabled:opacity-40"
                  >
                    <Show
                      when={sending()}
                      fallback={
                        <svg aria-hidden="true" viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="h-5 w-5">
                          <path stroke-linecap="round" stroke-linejoin="round" d="M10 16V4m-5.5 5.5L10 4l5.5 5.5" />
                        </svg>
                      }
                    >
                      <span class="h-4 w-4 animate-spin rounded-full motion-reduce:animate-none border-[1.5px] border-current border-t-transparent" />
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
                  aria-busy={stopping()}
                  class="press-scale grid place-items-center rounded-lg bg-[var(--btn-primary-bg)] text-[var(--btn-primary-fg)] enabled:hover:bg-[var(--danger)] disabled:opacity-50"
                >
                  <Show
                    when={stopping()}
                    fallback={<svg aria-hidden="true" viewBox="0 0 16 16" class="h-4 w-4"><rect x="2" y="2" width="12" height="12" rx="2" fill="currentColor" /></svg>}
                  >
                    <span class="h-4 w-4 animate-spin rounded-full motion-reduce:animate-none border-[1.5px] border-current border-t-transparent" />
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
