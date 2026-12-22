import { For, Show, createEffect, onCleanup } from "solid-js";
import { useModalExit } from "./useModalExit";
import { useCommandGrow } from "./useCommandGrow";
import { type I18nKey, t } from "../i18n";

interface HelpModalProps {
  open: boolean;
  onClose: () => void;
}

const SLASH_LIST: { cmd: string; descKey: I18nKey }[] = [
  { cmd: "/new", descKey: "composer.slash.new" },
  { cmd: "/compact", descKey: "composer.slash.compact" },
  { cmd: "/undo", descKey: "composer.slash.undo" },
  { cmd: "/redo", descKey: "composer.slash.redo" },
  { cmd: "/tree", descKey: "history.title" },
  { cmd: "/todo", descKey: "composer.slash.todo" },
  { cmd: "/skills", descKey: "composer.slash.skills" },
  { cmd: "/prompts", descKey: "composer.slash.prompts" },
  { cmd: "/agents", descKey: "composer.slash.agents" },
  { cmd: "/subagents", descKey: "composer.slash.subagents" },
  { cmd: "/fake", descKey: "composer.slash.fake" },
  { cmd: "/redact", descKey: "composer.slash.redact" },
  { cmd: "/display", descKey: "composer.slash.display" },
  { cmd: "/diff", descKey: "composer.slash.diff" },
  { cmd: "/settings", descKey: "composer.slash.settings" },
  { cmd: "/status", descKey: "composer.slash.status" },
  { cmd: "/help", descKey: "composer.slash.help" },
  { cmd: "!<cmd>", descKey: "composer.slash.shell" },
];

const SHORTCUTS: { keys: string[]; descKey: I18nKey }[] = [
  { keys: ["Enter"], descKey: "help.shortcutSend" },
  { keys: ["Shift", "Enter"], descKey: "help.shortcutNewline" },
  { keys: ["Ctrl", "U"], descKey: "help.shortcutDeleteToStart" },
  { keys: ["Ctrl", "K"], descKey: "help.shortcutDeleteToEnd" },
  { keys: ["Ctrl", "Z"], descKey: "help.shortcutUndo" },
  { keys: ["Ctrl", "Y"], descKey: "help.shortcutRedo" },
  { keys: ["↑", "↓"], descKey: "help.shortcutHistory" },
  { keys: ["/"], descKey: "help.shortcutSlash" },
  { keys: ["Esc"], descKey: "help.shortcutEsc" },
];

export function HelpModal(props: HelpModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);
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
        <div
          ref={modalRef}
          role="dialog"
          aria-modal="true"
          aria-label={t("help.title")}
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex max-h-[85dvh] w-full max-w-[580px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:rounded-2xl`}
        >
          <header class="flex items-start justify-between gap-4 border-b border-[var(--border-subtle)] px-5 py-4">
            <div class="min-w-0">
              <h2 class="text-[15px] font-semibold tracking-[-0.015em]">
                {t("help.title")}
              </h2>
              <p class="mt-0.5 text-xs text-[var(--text-muted)]">
                {t("help.subtitle")}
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
          </header>

          <div class="flex-1 space-y-5 overflow-y-auto px-5 py-4 text-xs">
            <section>
              <div class="mb-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                {t("help.shortcuts")}
              </div>
              <div class="divide-y divide-[var(--border-subtle)] overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
                <For each={SHORTCUTS}>
                  {(row) => (
                    <div class="flex items-center justify-between gap-3 px-3.5 py-2">
                      <span class="text-[var(--text-secondary)]">{t(row.descKey)}</span>
                      <div class="flex shrink-0 items-center gap-1">
                        <For each={row.keys}>
                          {(key) => (
                            <kbd class="rounded-md border border-[var(--border-strong)] bg-[var(--bg-canvas)] px-1.5 py-0.5 font-mono text-[11px] text-[var(--text-primary)]">
                              {key}
                            </kbd>
                          )}
                        </For>
                      </div>
                    </div>
                  )}
                </For>
              </div>
            </section>

            <section>
              <div class="mb-2 text-[11px] font-semibold uppercase tracking-wider text-[var(--text-muted)]">
                {t("help.commands")}
              </div>
              <div class="divide-y divide-[var(--border-subtle)] overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
                <For each={SLASH_LIST}>
                  {(item) => (
                    <div class="flex items-baseline justify-between gap-4 px-3.5 py-2">
                      <code class="shrink-0 font-mono text-[12px] font-medium text-[var(--accent)]">
                        {item.cmd}
                      </code>
                      <span class="text-right text-[11.5px] text-[var(--text-secondary)]">
                        {t(item.descKey)}
                      </span>
                    </div>
                  )}
                </For>
              </div>
            </section>
          </div>
        </div>
      </div>
    </Show>
  );
}
