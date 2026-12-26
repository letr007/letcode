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
      class={`${props.leaving ? "list-item-leaving" : "anim-popover"} pointer-events-auto flex w-fit max-w-full items-start gap-2 rounded-xl border px-3 py-2 text-[12px] text-[var(--text-primary)] shadow-[var(--shadow-popover)] ${TONE_CLASS[props.tone]} ${props.dismissOnClick ? "cursor-pointer" : ""}`}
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

interface QueuedToast {
  id: number;
  kind: "error" | "notice";
  message: string;
}

const MAX_TOASTS = 3;

export function ToastOverlay() {
  const retryToasts = useLeavingList(
    () => (store.retryBanner ? [store.retryBanner] : []),
    () => "retry",
  );
  const [queue, setQueue] = createSignal<QueuedToast[]>([]);
  const renderedQueue = useLeavingList(queue, (item) => String(item.id));
  const [now, setNow] = createSignal(Date.now());
  let nextId = 1;
  const noticeTimers = new Map<number, { timer: number | null; deadline: number; remaining: number }>();

  function clearTimer(id: number) {
    const entry = noticeTimers.get(id);
    if (entry?.timer != null) {
      window.clearTimeout(entry.timer);
      entry.timer = null;
    }
  }

  function dismissToast(id: number) {
    clearTimer(id);
    noticeTimers.delete(id);
    let targetKind: "error" | "notice" | null = null;
    let remainingSameKind = 0;
    setQueue((prev) => {
      const target = prev.find((item) => item.id === id);
      targetKind = target?.kind ?? null;
      const next = prev.filter((item) => item.id !== id);
      if (targetKind) {
        remainingSameKind = next.filter((item) => item.kind === targetKind).length;
      }
      return next;
    });
    if (targetKind === "error" && remainingSameKind === 0 && store.errorBanner) {
      clearErrorBanner();
    } else if (targetKind === "notice" && remainingSameKind === 0 && store.noticeBanner) {
      clearNoticeBanner();
    }
  }

  function scheduleNotice(id: number, delay = NOTICE_AUTO_DISMISS_MS) {
    clearTimer(id);
    const deadline = Date.now() + delay;
    const timer = window.setTimeout(() => dismissToast(id), delay);
    noticeTimers.set(id, { timer, deadline, remaining: delay });
  }

  function pauseNotice(id: number) {
    const entry = noticeTimers.get(id);
    if (!entry || entry.timer === null) return;
    window.clearTimeout(entry.timer);
    entry.timer = null;
    entry.remaining = Math.max(0, entry.deadline - Date.now());
  }

  function resumeNotice(id: number) {
    const entry = noticeTimers.get(id);
    if (!entry || entry.timer !== null || entry.remaining <= 0) return;
    scheduleNotice(id, entry.remaining);
  }

  function enqueue(kind: "error" | "notice", message: string) {
    const id = nextId++;
    setQueue((prev) => {
      const next = [...prev, { id, kind, message }];
      while (next.length > MAX_TOASTS) {
        const dropped = next.shift();
        if (dropped) {
          clearTimer(dropped.id);
          noticeTimers.delete(dropped.id);
        }
      }
      return next;
    });
    if (kind === "notice") {
      scheduleNotice(id);
    }
  }

  onCleanup(() => {
    for (const id of noticeTimers.keys()) {
      clearTimer(id);
    }
    noticeTimers.clear();
  });

  createEffect(() => {
    const banner = store.errorBanner;
    if (!banner) {
      setQueue((prev) => prev.filter((item) => item.kind !== "error"));
      return;
    }
    enqueue("error", banner.message);
  });

  createEffect(() => {
    const banner = store.noticeBanner;
    if (!banner) {
      setQueue((prev) => {
        for (const item of prev) {
          if (item.kind === "notice") {
            clearTimer(item.id);
            noticeTimers.delete(item.id);
          }
        }
        return prev.filter((item) => item.kind !== "notice");
      });
      return;
    }
    enqueue("notice", banner.message);
  });

  createEffect(() => {
    if (!store.retryBanner) return;
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    onCleanup(() => window.clearInterval(timer));
  });

  return (
    <div
      class="pointer-events-none fixed right-3.5 z-[80] flex max-w-[min(360px,calc(100vw-1.75rem))] flex-col items-end gap-2 sm:right-5"
      style={{ top: "calc(58px + env(safe-area-inset-top))" }}
    >
      <For each={retryToasts()}>
        {(retry) => (
          <ToastItem tone="warning" role="status" leaving={retryToasts.isLeaving(retry)}>
            <Show when={retry.reason}>{retry.reason} · </Show>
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

      <For each={renderedQueue()}>
        {(item) => (
          <ToastItem
            tone={item.kind === "error" ? "danger" : "info"}
            role={item.kind === "error" ? "alert" : "status"}
            leaving={renderedQueue.isLeaving(item)}
            onDismiss={() => dismissToast(item.id)}
            dismissOnClick
            onMouseEnter={item.kind === "notice" ? () => pauseNotice(item.id) : undefined}
            onMouseLeave={item.kind === "notice" ? () => resumeNotice(item.id) : undefined}
          >
            {item.message}
          </ToastItem>
        )}
      </For>
    </div>
  );
}
