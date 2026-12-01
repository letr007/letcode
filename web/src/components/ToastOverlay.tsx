import { Show, createEffect, onCleanup } from "solid-js";
import { t } from "../i18n";
import { clearErrorBanner, clearNoticeBanner, store } from "../store";

const NOTICE_AUTO_DISMISS_MS = 4500;

export function ToastOverlay() {
  createEffect(() => {
    const notice = store.noticeBanner;
    if (!notice) return;
    const timer = window.setTimeout(() => {
      if (store.noticeBanner === notice) {
        clearNoticeBanner();
      }
    }, NOTICE_AUTO_DISMISS_MS);
    onCleanup(() => window.clearTimeout(timer));
  });

  return (
    <div class="pointer-events-none fixed right-3.5 top-[58px] z-40 flex max-w-[min(380px,calc(100vw-1.75rem))] flex-col items-end gap-2 sm:right-5">
      <Show when={store.retryBanner}>
        {(banner) => (
          <div class="anim-fade-up pointer-events-auto flex items-center gap-2.5 rounded-md border border-[var(--border-strong)] border-x-[3px] border-x-[var(--warn)] bg-[var(--bg-elevated)] px-3.5 py-2 font-mono text-[12px] text-[var(--text-primary)] shadow-[var(--shadow-popover)]">
            <span class="break-words">{banner()}</span>
          </div>
        )}
      </Show>

      <Show when={store.errorBanner}>
        {(banner) => (
          <div class="anim-fade-up pointer-events-auto flex items-start gap-2.5 rounded-md border border-[var(--border-strong)] border-x-[3px] border-x-[var(--danger)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12px] text-[var(--text-primary)] shadow-[var(--shadow-popover)]">
            <span class="min-w-0 flex-1 break-words leading-snug">{banner().message}</span>
            <button
              type="button"
              onClick={() => clearErrorBanner()}
              aria-label={t("app.dismiss")}
              class="shrink-0 rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
              </svg>
            </button>
          </div>
        )}
      </Show>

      <Show when={store.noticeBanner}>
        {(banner) => (
          <div
            role="status"
            onClick={() => clearNoticeBanner()}
            class="anim-fade-up pointer-events-auto flex cursor-pointer items-start gap-2.5 rounded-md border border-[var(--border-strong)] border-x-[3px] border-x-[var(--accent)] bg-[var(--bg-elevated)] px-3.5 py-2 text-[12px] text-[var(--text-primary)] shadow-[var(--shadow-popover)]"
          >
            <span class="min-w-0 flex-1 break-words leading-snug">{banner().message}</span>
            <button
              type="button"
              onClick={(e) => {
                e.stopPropagation();
                clearNoticeBanner();
              }}
              aria-label={t("app.dismiss")}
              class="shrink-0 rounded p-0.5 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
                <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
              </svg>
            </button>
          </div>
        )}
      </Show>
    </div>
  );
}
