import { Show, createEffect, createSignal, onCleanup, type JSX } from "solid-js";
import { t } from "../i18n";
import { clearErrorBanner, clearNoticeBanner, store } from "../store";

const NOTICE_AUTO_DISMISS_MS = 4500;

type ToastTone = "info" | "warning" | "danger";

const TONE_CLASS: Record<ToastTone, string> = {
  info: "border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-primary)]",
  warning: "border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-primary)]",
  danger: "border-[var(--border-strong)] bg-[var(--bg-elevated)] text-[var(--text-primary)]",
};

const TONE_DOT: Record<ToastTone, string> = {
  info: "bg-[var(--text-muted)]",
  warning: "bg-[var(--warn)]",
  danger: "bg-[var(--danger)]",
};

function ToastItem(props: {
  tone: ToastTone;
  role: "alert" | "status";
  children: JSX.Element;
  onDismiss?: () => void;
  dismissOnClick?: boolean;
  onMouseEnter?: () => void;
  onMouseLeave?: () => void;
}) {
  return (
    <div
      role={props.role}
      aria-live={props.role === "alert" ? "assertive" : "polite"}
      aria-atomic="true"
      onClick={props.dismissOnClick ? props.onDismiss : undefined}
      onMouseEnter={props.onMouseEnter}
      onMouseLeave={props.onMouseLeave}
      class={`anim-popover pointer-events-auto flex w-full items-start gap-2.5 rounded-xl border px-3.5 py-2.5 text-[12px] text-[var(--text-primary)] shadow-[var(--shadow-popover)] ${TONE_CLASS[props.tone]} ${props.dismissOnClick ? "cursor-pointer" : ""}`}
    >
      <span
        class={`mt-1.5 h-1.5 w-1.5 shrink-0 rounded-full ${TONE_DOT[props.tone]}`}
      />
      <span class="min-w-0 flex-1 break-words leading-snug">{props.children}</span>
      <Show when={props.onDismiss}>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            props.onDismiss?.();
          }}
          aria-label={t("app.dismiss")}
          class="press-scale -mr-0.5 -mt-0.5 shrink-0 rounded-md p-1 text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
        >
          <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
            <path d="M5.28 4.22a.75.75 0 0 1 1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 0 1-1.06-1.06L8 9.06l2.72-2.72a.75.75 0 0 1 1.06 1.06L9.06 8l2.72-2.72a.75.75 0 0 1-1.06-1.06L8 6.94 5.28 4.22Z" />
          </svg>
        </button>
      </Show>
    </div>
  );
}

export function ToastOverlay() {
  const [now, setNow] = createSignal(Date.now());
  let noticeTimer: number | null = null;
  let noticeDeadline = 0;
  let noticeRemaining = NOTICE_AUTO_DISMISS_MS;

  function clearNoticeTimer() {
    if (noticeTimer !== null) {
      window.clearTimeout(noticeTimer);
      noticeTimer = null;
    }
  }

  function scheduleNoticeDismiss() {
    clearNoticeTimer();
    noticeDeadline = Date.now() + noticeRemaining;
    noticeTimer = window.setTimeout(() => {
      noticeTimer = null;
      if (store.noticeBanner) {
        clearNoticeBanner();
      }
    }, noticeRemaining);
  }

  function pauseNotice() {
    if (noticeTimer === null) return;
    clearNoticeTimer();
    noticeRemaining = Math.max(0, noticeDeadline - Date.now());
  }

  function resumeNotice() {
    if (!store.noticeBanner || noticeTimer !== null || noticeRemaining <= 0) return;
    scheduleNoticeDismiss();
  }

  createEffect(() => {
    const notice = store.noticeBanner;
    if (!notice) {
      clearNoticeTimer();
      noticeRemaining = NOTICE_AUTO_DISMISS_MS;
      return;
    }
    noticeRemaining = NOTICE_AUTO_DISMISS_MS;
    scheduleNoticeDismiss();
    onCleanup(clearNoticeTimer);
  });

  createEffect(() => {
    if (!store.retryBanner) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => window.clearInterval(timer));
  });

  return (
    <div
      class="pointer-events-none fixed right-3.5 z-30 flex max-w-[min(360px,calc(100vw-1.75rem))] flex-col items-end gap-2 sm:right-5"
      style={{ top: "calc(58px + env(safe-area-inset-top))" }}
    >
      <Show when={store.retryBanner}>
        {(retry) => (
          <ToastItem tone="warning" role="status">
            {retry().phase === "started"
              ? t("store.retryStarted", {
                  attempt: retry().attempt,
                  max: retry().maxAttempts,
                })
              : t("store.retryBanner", {
                  attempt: retry().attempt,
                  max: retry().maxAttempts,
                  delay: Math.max(0, Math.ceil((retry().deadline - now()) / 1000)),
                })}
          </ToastItem>
        )}
      </Show>

      <Show when={store.errorBanner}>
        {(banner) => (
          <ToastItem tone="danger" role="alert" onDismiss={clearErrorBanner}>
            {banner().message}
          </ToastItem>
        )}
      </Show>

      <Show when={store.noticeBanner}>
        {(banner) => (
          <ToastItem
            tone="info"
            role="status"
            onDismiss={clearNoticeBanner}
            dismissOnClick
            onMouseEnter={pauseNotice}
            onMouseLeave={resumeNotice}
          >
            {banner().message}
          </ToastItem>
        )}
      </Show>
    </div>
  );
}
