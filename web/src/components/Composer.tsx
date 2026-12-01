import { For, Show, createMemo, createSignal, onCleanup, onMount } from "solid-js";
import * as api from "../api";
import { type I18nKey, t } from "../i18n";
import {
  setThoughtsMode,
  setToolsMode,
} from "../preferences";
import {
  clearAttachedSkills,
  compact,
  detachSkill,
  interrupt,
  patchSettings,
  redo,
  sendPrompt,
  setFakeClient,
  showNotice,
  startNewSession,
  store,
  toggleRedact,
  undo,
} from "../store";
import type { AttachmentUploadResponse, ModelOptionView } from "../types";
import type { SettingsTab } from "./SettingsModal";

interface ComposerProps {
  onOpenSettings?: (tab?: SettingsTab) => void;
  onToggleTodos?: () => void;
  onOpenHistory: () => void;
  onOpenHelp?: () => void;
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
  return `${Math.round(tokens / 1000)}k`;
}

export function Composer(props: ComposerProps) {
  const [text, setText] = createSignal("");
  const [attachments, setAttachments] = createSignal<AttachmentUploadResponse[]>([]);
  const [uploading, setUploading] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [dragging, setDragging] = createSignal(false);
  const [uploadError, setUploadError] = createSignal<string | null>(null);
  const [openPopover, setOpenPopover] = createSignal<PopoverKind>(null);
  const [modelFilter, setModelFilter] = createSignal("");
  const [slashIndex, setSlashIndex] = createSignal(0);
  const [promptHistory, setPromptHistory] = createSignal<string[]>([]);
  const [historyCursor, setHistoryCursor] = createSignal<number | null>(null);
  const [historyDraft, setHistoryDraft] = createSignal("");

  let fileInputRef: HTMLInputElement | undefined;
  let textareaRef: HTMLTextAreaElement | undefined;
  let rootRef: HTMLDivElement | undefined;

  const isRunning = () => store.snapshot?.session.status === "running";
  const isIdle = () => store.snapshot?.session.status === "idle";
  const settings = () => store.snapshot?.settings;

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
      run: () => props.onOpenSettings?.("mcp"),
    },
    {
      name: "/thoughts",
      descKey: "composer.slash.thoughts",
      requiresIdle: false,
      run: () => props.onOpenSettings?.("general"),
    },
    {
      name: "/tools",
      descKey: "composer.slash.tools",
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
  ];

  const matchingSlashCommands = createMemo(() => {
    const raw = text();
    if (!raw.startsWith("/") || raw.includes("\n") || raw.includes(" ")) {
      return [];
    }
    const lower = raw.toLowerCase();
    return slashCommands.filter((cmd) => cmd.name.startsWith(lower));
  });

  const showSlashMenu = () => matchingSlashCommands().length > 0;

  onMount(() => {
    const onDocPointerDown = (e: PointerEvent) => {
      if (openPopover() && rootRef && !rootRef.contains(e.target as Node)) {
        setOpenPopover(null);
      }
    };
    const onDocKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && openPopover()) {
        setOpenPopover(null);
      }
    };
    document.addEventListener("pointerdown", onDocPointerDown);
    document.addEventListener("keydown", onDocKeyDown);
    onCleanup(() => {
      document.removeEventListener("pointerdown", onDocPointerDown);
      document.removeEventListener("keydown", onDocKeyDown);
    });
  });

  function resizeTextarea() {
    if (!textareaRef) {
      return;
    }
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(textareaRef.scrollHeight, 180)}px`;
  }

  function executeSlashCommand(cmd: SlashCommand) {
    if (cmd.requiresIdle && !isIdle()) {
      return;
    }
    setText("");
    if (textareaRef) {
      textareaRef.style.height = "auto";
    }
    cmd.run();
  }

  async function uploadFiles(files: File[]) {
    const images = files.filter((file) => file.type.startsWith("image/"));
    if (images.length === 0) {
      return;
    }
    setUploadError(null);
    setUploading(true);
    try {
      for (const file of images) {
        const uploaded = await api.uploadAttachment(file);
        setAttachments((prev) => [...prev, uploaded]);
      }
    } catch (err) {
      setUploadError(err instanceof Error ? err.message : t("composer.uploadFailed"));
    } finally {
      setUploading(false);
      if (fileInputRef) {
        fileInputRef.value = "";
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
      if (item.kind === "file" && item.type.startsWith("image/")) {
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
    setAttachments((prev) => prev.filter((item) => item.attachment_id !== id));
  }

  async function handleSubmit() {
    const trimmed = text().trim();
    if (attachments().length === 0) {
      const lower = trimmed.toLowerCase();
      if (lower.startsWith("/fake ")) {
        const arg = lower.slice(6).trim();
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
      if (lower.startsWith("/thoughts ")) {
        const arg = lower.slice(10).trim();
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
        if (arg === "collapse" || arg === "compact" || arg === "off") {
          setThoughtsMode("collapse");
          showNotice(t("composer.thoughtsSet", { mode: t("settings.thoughts.collapse") }));
        } else if (arg === "expand" || arg === "full" || arg === "on") {
          setThoughtsMode("expand");
          showNotice(t("composer.thoughtsSet", { mode: t("settings.thoughts.expand") }));
        } else if (arg === "hide" || arg === "none") {
          setThoughtsMode("hide");
          showNotice(t("composer.thoughtsSet", { mode: t("settings.thoughts.hide") }));
        }
        return;
      }
      if (lower.startsWith("/tools ")) {
        const arg = lower.slice(7).trim();
        setText("");
        if (textareaRef) textareaRef.style.height = "auto";
        if (arg === "compact" || arg === "collapse" || arg === "collapsed") {
          setToolsMode("compact");
          showNotice(t("composer.toolsSet", { mode: t("settings.tools.compact") }));
        } else if (arg === "expanded" || arg === "expand" || arg === "detailed" || arg === "full") {
          setToolsMode("expanded");
          showNotice(t("composer.toolsSet", { mode: t("settings.tools.expanded") }));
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
    setSending(true);
    try {
      const ids = currentAttachments.map((item) => item.attachment_id);
      const skills = [...store.attachedSkills];
      const ok = await sendPrompt(trimmed, ids, skills);
      if (ok) {
        if (trimmed) {
          setPromptHistory((prev) =>
            prev[prev.length - 1] === trimmed ? prev : [...prev.slice(-49), trimmed],
          );
        }
        setHistoryCursor(null);
        setHistoryDraft("");
        setText("");
        setAttachments([]);
        clearAttachedSkills();
        if (textareaRef) {
          textareaRef.style.height = "auto";
        }
      }
    } finally {
      setSending(false);
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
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
      const hist = promptHistory();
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
            setHistoryDraft(text());
            const next = hist.length - 1;
            setHistoryCursor(next);
            setText(hist[next]);
          } else if (cur > 0) {
            const next = cur - 1;
            setHistoryCursor(next);
            setText(hist[next]);
          }
          requestAnimationFrame(() => resizeTextarea());
          return;
        }
        if (e.key === "ArrowDown" && historyCursor() !== null) {
          e.preventDefault();
          const cur = historyCursor()!;
          if (cur < hist.length - 1) {
            const next = cur + 1;
            setHistoryCursor(next);
            setText(hist[next]);
          } else {
            setHistoryCursor(null);
            setText(historyDraft());
          }
          requestAnimationFrame(() => resizeTextarea());
          return;
        }
      }
    }

    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void handleSubmit();
    }
  }

  const permissionLabel = (mode?: string) => {
    const found = PERMISSION_OPTIONS.find((item) => item.value === mode);
    return found ? t(found.labelKey) : (mode ?? "");
  };

  const canSend = () =>
    !sending() &&
    !uploading() &&
    (text().trim().length > 0 || attachments().length > 0);

  return (
    <div
      ref={rootRef}
      class="shrink-0 bg-[var(--bg-canvas)] px-3.5 pb-[max(0.95rem,env(safe-area-inset-bottom))] pt-2 sm:px-6"
    >
      <div class="relative mx-auto max-w-[780px] space-y-2">
        <Show when={uploadError()}>
          {(err) => (
            <div class="anim-fade-up rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-1.5 text-xs text-[var(--danger)]">
              {err()}
            </div>
          )}
        </Show>

        <Show when={showSlashMenu()}>
          <div class="anim-popover absolute bottom-full left-0 right-0 z-30 mb-2 overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-1.5 shadow-[var(--shadow-popover)]">
            <For each={matchingSlashCommands()}>
              {(cmd, idx) => {
                const disabled = () => cmd.requiresIdle && !isIdle();
                const selected = () => idx() === slashIndex() % matchingSlashCommands().length;
                return (
                  <button
                    type="button"
                    disabled={disabled()}
                    onMouseEnter={() => setSlashIndex(idx())}
                    onClick={() => executeSlashCommand(cmd)}
                    class={`flex w-full items-center justify-between gap-3 rounded-xl px-3 py-2 text-left text-xs transition disabled:cursor-not-allowed disabled:opacity-40 ${
                      selected()
                        ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                        : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)]"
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
        </Show>

        <Show when={openPopover() === "model" && settings()}>
          {(s) => (
            <div class="anim-popover absolute bottom-full left-0 z-30 mb-2 w-[320px] max-w-[calc(100vw-2rem)] overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] shadow-[var(--shadow-popover)]">
              <div class="border-b border-[var(--border-subtle)] p-2">
                <input
                  type="text"
                  autofocus
                  value={modelFilter()}
                  onInput={(e) => setModelFilter(e.currentTarget.value)}
                  placeholder={t("composer.modelSearch")}
                  class="w-full rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 text-xs text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none"
                />
              </div>
              <div class="max-h-72 overflow-y-auto p-1.5">
                <Show
                  when={groupedModels().length > 0}
                  fallback={
                    <div class="px-3 py-4 text-center text-xs text-[var(--text-muted)]">
                      {t("composer.noModels")}
                    </div>
                  }
                >
                  <For each={groupedModels()}>
                    {(group) => (
                      <div class="mb-1.5 last:mb-0">
                        <div class="px-2.5 py-1 font-mono text-[10px] uppercase tracking-wider text-[var(--text-muted)]">
                          {group.provider}
                        </div>
                        <For each={group.items}>
                          {(model) => {
                            const active = () => model.id === s().model_id;
                            return (
                              <button
                                type="button"
                                onClick={() => {
                                  setOpenPopover(null);
                                  setModelFilter("");
                                  void patchSettings({ model_id: model.id });
                                }}
                                class={`flex w-full items-center justify-between gap-2 rounded-xl px-2.5 py-2 text-left text-xs transition ${
                                  active()
                                    ? "bg-[var(--accent-soft)] text-[var(--text-primary)]"
                                    : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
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
          )}
        </Show>

        <Show when={openPopover() === "reasoning" && reasoningChoices().length > 0}>
          <div class="anim-popover absolute bottom-full left-12 z-30 mb-2 w-48 overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-1.5 shadow-[var(--shadow-popover)]">
            <div class="px-2.5 py-1 text-[10.5px] font-medium text-[var(--text-muted)]">
              {t("settings.reasoning")}
            </div>
            <For each={reasoningChoices()}>
              {(level) => {
                const active = () => settings()?.reasoning_effort === level;
                return (
                  <button
                    type="button"
                    onClick={() => {
                      setOpenPopover(null);
                      void patchSettings({ reasoning_effort: level });
                    }}
                    class={`flex w-full items-center justify-between rounded-xl px-2.5 py-1.5 font-mono text-xs transition ${
                      active()
                        ? "bg-[var(--accent-soft)] text-[var(--accent)]"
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

        <Show when={openPopover() === "permission"}>
          <div class="anim-popover absolute bottom-full left-16 z-30 mb-2 w-68 max-w-[calc(100vw-2rem)] overflow-hidden rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-1.5 shadow-[var(--shadow-popover)]">
            <div class="px-2.5 py-1 text-[10.5px] font-medium text-[var(--text-muted)]">
              {t("settings.permissionMode")}
            </div>
            <For each={PERMISSION_OPTIONS}>
              {(opt) => {
                const active = () => settings()?.permission_mode === opt.value;
                return (
                  <button
                    type="button"
                    onClick={() => {
                      setOpenPopover(null);
                      void patchSettings({ permission_mode: opt.value });
                    }}
                    class={`flex w-full items-start justify-between gap-2 rounded-xl px-2.5 py-2 text-left transition ${
                      active()
                        ? "bg-[var(--accent-soft)]"
                        : "hover:bg-[var(--bg-surface-hover)]"
                    }`}
                  >
                    <div class="min-w-0">
                      <div
                        class={`text-xs font-medium ${
                          active() ? "text-[var(--accent)]" : "text-[var(--text-primary)]"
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
          class={`relative rounded-2xl border bg-[var(--bg-surface)] shadow-[var(--shadow-composer)] transition-colors ${
            dragging()
              ? "border-dashed border-[var(--accent)] bg-[var(--accent-soft)]"
              : "border-[var(--border-strong)] focus-within:border-[var(--accent-border)]"
          }`}
        >
          <Show when={dragging()}>
            <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center rounded-2xl bg-[var(--bg-canvas)]/75 text-xs font-medium text-[var(--accent)] backdrop-blur-[1px]">
              {t("composer.dropHint")}
            </div>
          </Show>

          <Show when={attachments().length > 0 || store.attachedSkills.length > 0}>
            <div class="flex flex-wrap gap-1.5 px-3.5 pt-3">
              <For each={store.attachedSkills}>
                {(skill) => (
                  <div class="anim-fade-up inline-flex items-center gap-1.5 rounded-lg border border-[var(--accent-border)] bg-[var(--accent-soft)] px-2.5 py-1 text-xs text-[var(--accent)]">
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
              <For each={attachments()}>
                {(att) => (
                  <div class="anim-fade-up inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1 text-xs text-[var(--text-secondary)]">
                    <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5 text-[var(--accent)]">
                      <path d="M2.5 3A1.5 1.5 0 0 0 1 4.5v7A1.5 1.5 0 0 0 2.5 13h11a1.5 1.5 0 0 0 1.5-1.5v-7A1.5 1.5 0 0 0 13.5 3h-11Zm1.75 7.5 2.15-2.15a.5.5 0 0 1 .7 0l1.4 1.4 1.9-1.9a.5.5 0 0 1 .7 0l2.15 2.15v.5a.5.5 0 0 1-.5.5h-8a.5.5 0 0 1-.5-.5v-.5Z" />
                    </svg>
                    <span class="max-w-[160px] truncate font-mono text-[11px] text-[var(--text-primary)]">
                      {att.label}
                    </span>
                    <button
                      type="button"
                      onClick={() => removeAttachment(att.attachment_id)}
                      aria-label={t("composer.removeAttachment")}
                      class="rounded p-0.5 text-[var(--text-muted)] transition hover:text-[var(--danger)]"
                    >
                      <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3">
                        <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
                      </svg>
                    </button>
                  </div>
                )}
              </For>
            </div>
          </Show>

          <textarea
            ref={textareaRef}
            rows={1}
            value={text()}
            onInput={(e) => {
              setText(e.currentTarget.value);
              setSlashIndex(0);
              resizeTextarea();
            }}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            placeholder={
              isRunning()
                ? t("composer.placeholderRunning")
                : t("composer.placeholder")
            }
            class="block max-h-44 w-full resize-none bg-transparent px-4 pb-2 pt-3.5 text-[14.5px] leading-relaxed text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
          />

          <div class="flex items-center justify-between gap-2 px-2.5 pb-2.5 pt-1">
            <div class="flex min-w-0 flex-nowrap items-center gap-1 overflow-x-auto [scrollbar-width:none] [&::-webkit-scrollbar]:hidden">
              <input
                ref={fileInputRef}
                type="file"
                accept="image/*"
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
                class="press-scale flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4">
                  <rect x="2.75" y="3.75" width="14.5" height="12.5" rx="2.5" />
                  <circle cx="7" cy="8" r="1.15" fill="currentColor" stroke="none" />
                  <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 14 4-4 2.8 2.8 2.4-2.4 3.8 3.6" />
                </svg>
              </button>

              <Show when={settings()}>
                {(s) => (
                  <>
                    <button
                      type="button"
                      onClick={() =>
                        setOpenPopover((v) => (v === "model" ? null : "model"))
                      }
                      class={`press-scale inline-flex h-7 max-w-[118px] shrink-0 items-center gap-1 rounded-lg border px-2 text-[11.5px] font-medium transition sm:max-w-[190px] ${
                        openPopover() === "model"
                          ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                          : "border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <span class="truncate font-mono">{s().model_label}</span>
                      <svg viewBox="0 0 16 16" fill="currentColor" class="h-3 w-3 shrink-0 opacity-70">
                        <path
                          fill-rule="evenodd"
                          d="M4.22 6.22a.75.75 0 0 1 1.06 0L8 8.94l2.72-2.72a.75.75 0 1 1 1.06 1.06l-3.25 3.25a.75.75 0 0 1-1.06 0L4.22 7.28a.75.75 0 0 1 0-1.06Z"
                          clip-rule="evenodd"
                        />
                      </svg>
                    </button>

                    <Show when={reasoningChoices().length > 0}>
                      <button
                        type="button"
                        onClick={() =>
                          setOpenPopover((v) =>
                            v === "reasoning" ? null : "reasoning",
                          )
                        }
                        class={`press-scale inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border px-2 text-[11.5px] font-medium transition ${
                          openPopover() === "reasoning" ||
                          (s().reasoning_effort &&
                            s().reasoning_effort !== "none" &&
                            s().reasoning_effort !== "off")
                            ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                            : "border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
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
                      onClick={() =>
                        setOpenPopover((v) =>
                          v === "permission" ? null : "permission",
                        )
                      }
                      class={`press-scale inline-flex h-7 shrink-0 items-center gap-1 rounded-lg border px-2 text-[11.5px] font-medium transition ${
                        openPopover() === "permission"
                          ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                          : s().permission_mode === "yolo"
                            ? "border-[var(--warn-border)] bg-[var(--warn-soft)] text-[var(--warn)]"
                            : "border-transparent text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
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

            <div class="flex shrink-0 items-center gap-1.5">
              <Show when={isRunning()}>
                <button
                  type="button"
                  onClick={() => void interrupt()}
                  title={t("composer.stop")}
                  class="press-scale inline-flex h-8 items-center gap-1.5 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 text-xs font-medium text-[var(--danger)] hover:opacity-90"
                >
                  <span class="h-2.5 w-2.5 rounded-[2px] bg-[var(--danger)]" />
                  <span class="hidden sm:inline">{t("composer.stop")}</span>
                </button>
              </Show>

              <button
                type="button"
                disabled={!canSend()}
                onClick={() => void handleSubmit()}
                title={t("composer.send")}
                aria-label={t("composer.send")}
                class="press-scale flex h-8 w-8 items-center justify-center rounded-xl bg-[var(--accent)] text-[var(--accent-ink)] hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-30"
              >
                <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                  <path
                    fill-rule="evenodd"
                    d="M10 17a.75.75 0 0 1-.75-.75V5.612L5.29 9.77a.75.75 0 0 1-1.08-1.04l5.25-5.5a.75.75 0 0 1 1.08 0l5.25 5.5a.75.75 0 1 1-1.08 1.04l-3.96-4.158V16.25A.75.75 0 0 1 10 17Z"
                    clip-rule="evenodd"
                  />
                </svg>
              </button>
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}
