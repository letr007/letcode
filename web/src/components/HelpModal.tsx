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
  { cmd: "/init", descKey: "composer.slash.init" },
  { cmd: "/compact", descKey: "composer.slash.compact" },
  { cmd: "/undo", descKey: "composer.slash.undo" },
  { cmd: "/redo", descKey: "composer.slash.redo" },
  { cmd: "/tree", descKey: "history.title" },
  { cmd: "/todo", descKey: "composer.slash.todo" },
  { cmd: "/skills", descKey: "composer.slash.skills" },
  { cmd: "/agents", descKey: "composer.slash.agents" },
  { cmd: "/subagents", descKey: "composer.slash.subagents" },
  { cmd: "/fake", descKey: "composer.slash.fake" },
  { cmd: "/redact", descKey: "composer.slash.redact" },
  { cmd: "/display", descKey: "composer.slash.display" },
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
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-4`}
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
          aria-describedby="help-subtitle"
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex max-h-[85dvh] w-full max-w-[580px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:rounded-2xl`}
        >
          <header class="flex shrink-0 items-center justify-between gap-4 border-b border-[var(--border-subtle)] px-4 py-3 sm:px-6">
            <h2 class="text-lg font-semibold">{t("help.title")}</h2>
            <p id="help-subtitle" class="sr-only">{t("help.subtitle")}</p>
            <button
              type="button"
              onClick={() => props.onClose()}
              aria-label={t("settings.close")}
              class="press-scale -mr-2 grid size-[var(--control-height)] shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-5">
                <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
              </svg>
            </button>
          </header>

          <div class="min-h-0 flex-1 space-y-6 overflow-y-auto overscroll-contain px-4 py-4 text-ui sm:px-6 sm:py-6">
            <section>
              <h3 class="mb-2 text-sm font-semibold">{t("help.shortcuts")}</h3>
              <div class="divide-y divide-[var(--border-subtle)]">
                <For each={SHORTCUTS}>
                  {(row) => (
                    <div class="flex items-center justify-between gap-3 py-2">
                      <span class="text-[var(--text-secondary)]">{t(row.descKey)}</span>
                      <div class="flex shrink-0 items-center gap-1">
                        <For each={row.keys}>
                          {(key) => (
                            <kbd class="inline-grid min-h-6 min-w-6 place-items-center rounded-md border border-[var(--border-strong)] bg-[var(--bg-surface)] px-1 font-mono text-meta">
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
              <h3 class="mb-2 text-sm font-semibold">{t("help.commands")}</h3>
              <div class="divide-y divide-[var(--border-subtle)]">
                <For each={SLASH_LIST}>
                  {(item) => (
                    <div class="flex items-baseline justify-between gap-4 py-2">
                      <code class="shrink-0 font-mono text-ui font-medium">
                        {item.cmd}
                      </code>
                      <span class="min-w-0 text-right text-[var(--text-secondary)] [overflow-wrap:anywhere]">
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
