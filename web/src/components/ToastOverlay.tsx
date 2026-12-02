import { For, Show, createEffect, createSignal, onCleanup, type JSX } from "solid-js";
import { t } from "../i18n";
import { clearErrorBanner, clearNoticeBanner, store } from "../store";
import { useLeavingList } from "./useLeavingList";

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
  leaving?: boolean;
  onDismiss?: () => void;
  dismissOnClick?: boolean;
  onMouseEnter?: () => void;
  onMouseLeave?: () => void;
}) {
  return (
    <div
      role={props.role}
      inert={props.leaving}
      aria-live={props.role === "alert" ? "assertive" : "polite"}
      aria-atomic="true"
      onClick={props.dismissOnClick ? props.onDismiss : undefined}
      onMouseEnter={props.onMouseEnter}
      onMouseLeave={props.onMouseLeave}
      class={`${props.leaving ? "list-item-leaving" : "anim-popover"} pointer-events-auto flex w-fit max-w-full items-start gap-2 rounded-[12px] border px-3 py-2 text-[12px] text-[var(--text-primary)] shadow-[var(--shadow-popover)] ${TONE_CLASS[props.tone]} ${props.dismissOnClick ? "cursor-pointer" : ""}`}
    >
      <span
        class={`mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full ${TONE_DOT[props.tone]}`}
      />
      <span class="min-w-0 [overflow-wrap:anywhere] leading-5">{props.children}</span>
      <Show when={props.onDismiss}>
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            props.onDismiss?.();
          }}
          aria-label={t("app.dismiss")}
          class="inline-flex h-6 w-6 -my-0.5 -mr-1 shrink-0 items-center justify-center rounded-md bg-transparent text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] focus-visible:outline-2 focus-visible:outline-[var(--accent)]"
        >
          <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3.5 w-3.5">
            <path stroke-linecap="round" d="m4 4 8 8M12 4l-8 8" />
          </svg>
        </button>
      </Show>
    </div>
  );
}

export function ToastOverlay() {
  const retryToasts = useLeavingList(
    () => (store.retryBanner ? [store.retryBanner] : []),
    () => "retry",
  );
  const errorToasts = useLeavingList(
    () => (store.errorBanner ? [store.errorBanner] : []),
    () => "error",
  );
  const noticeToasts = useLeavingList(
    () => (store.noticeBanner ? [store.noticeBanner] : []),
    () => "notice",
  );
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
      <For each={retryToasts()}>
        {(retry) => (
          <ToastItem tone="warning" role="status" leaving={retryToasts.isLeaving(retry)}>
            {retry.phase === "started"
              ? t("store.retryStarted", {
                  attempt: retry.attempt,
                  max: retry.maxAttempts,
                })
              : t("store.retryBanner", {
                  attempt: retry.attempt,
                  max: retry.maxAttempts,
                  delay: Math.max(0, Math.ceil((retry.deadline - now()) / 1000)),
                })}
          </ToastItem>
        )}
      </For>

      <For each={errorToasts()}>
        {(banner) => (
          <ToastItem
            tone="danger"
            role="alert"
            leaving={errorToasts.isLeaving(banner)}
            onDismiss={clearErrorBanner}
          >
            {banner.message}
          </ToastItem>
        )}
      </For>

      <For each={noticeToasts()}>
        {(banner) => (
          <ToastItem
            tone="info"
            role="status"
            leaving={noticeToasts.isLeaving(banner)}
            onDismiss={clearNoticeBanner}
            dismissOnClick
            onMouseEnter={pauseNotice}
            onMouseLeave={resumeNotice}
          >
            {banner.message}
          </ToastItem>
        )}
      </For>
    </div>
  );
}
