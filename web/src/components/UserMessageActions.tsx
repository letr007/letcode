import { Show, createEffect, createSignal, type JSX } from "solid-js";
import { t } from "../i18n";
import { canActOnMessage, continueFromMessage, retryMessage } from "../store";
import type { HistoryMessageView } from "../types";
import { useModalExit } from "./useModalExit";

const ACTION_CLASS =
  "press-scale inline-flex items-center rounded-md px-2 py-1 text-[11px] text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:pointer-events-none disabled:opacity-40";

const PRIMARY_CLASS =
  "press-scale inline-flex items-center rounded-md bg-[var(--btn-primary-bg)] px-2.5 py-1 text-[11px] font-medium text-[var(--btn-primary-fg)] disabled:pointer-events-none disabled:opacity-40";

export function UserMessageActions(props: {
  message: HistoryMessageView;
  children?: JSX.Element;
}) {
  const [editing, setEditing] = createSignal(false);
  const [draft, setDraft] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  const { mounted, closing } = useModalExit(editing, 150);
  let editButton: HTMLButtonElement | undefined;
  let textarea: HTMLTextAreaElement | undefined;
  let restoreFocus = false;

  const attachments = () => props.message.attachments ?? [];
  const canAct = () => canActOnMessage(props.message.id);
  const canSave = () => draft().trim().length > 0 || attachments().length > 0;

  function openEditor() {
    setDraft(props.message.text ?? "");
    setEditing(true);
  }

  function closeEditor() {
    if (busy()) return;
    restoreFocus = true;
    setEditing(false);
  }

  createEffect(() => {
    if (editing()) {
      requestAnimationFrame(() => textarea?.focus({ preventScroll: true }));
      return;
    }
    if (mounted()) return;
    setDraft("");
    if (restoreFocus) {
      restoreFocus = false;
      requestAnimationFrame(() => editButton?.focus({ preventScroll: true }));
    }
  });

  async function save() {
    if (!canAct() || !canSave() || busy()) return;
    setBusy(true);
    const ok = await retryMessage(props.message.id, draft());
    setBusy(false);
    if (ok) closeEditor();
  }

  async function rerun() {
    if (!canAct() || busy()) return;
    setBusy(true);
    await retryMessage(props.message.id);
    setBusy(false);
  }

  async function continueHere() {
    if (!canAct() || busy()) return;
    setBusy(true);
    await continueFromMessage(props.message.id);
    setBusy(false);
  }

  return (
    <div class="flex w-full flex-col gap-1">
      <Show
        when={mounted()}
        fallback={
          <div class="user-message-actions flex flex-wrap items-center justify-end gap-0.5">
            {props.children}
            <button
              ref={editButton}
              type="button"
              onClick={openEditor}
              disabled={!canAct()}
              title={t("messages.actions.edit")}
              aria-label={t("messages.actions.edit")}
              class={ACTION_CLASS}
            >
              {t("messages.actions.edit")}
            </button>
            <button
              type="button"
              onClick={() => void rerun()}
              disabled={!canAct() || busy()}
              title={t("messages.actions.rerun")}
              aria-label={t("messages.actions.rerun")}
              class={ACTION_CLASS}
            >
              {t("messages.actions.rerun")}
            </button>
            <button
              type="button"
              onClick={() => void continueHere()}
              disabled={!canAct() || busy()}
              title={t("messages.actions.branchNote")}
              aria-label={t("messages.actions.branch")}
              class={ACTION_CLASS}
            >
              {t("messages.actions.branch")}
            </button>
          </div>
        }
      >
        <div
          inert={closing()}
          onKeyDown={(event) => {
            if (event.key !== "Escape") return;
            event.preventDefault();
            event.stopPropagation();
            closeEditor();
          }}
          class={`${closing() ? "list-item-leaving" : "anim-inline-in"} user-message-edit w-full rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-2.5`}
        >
          <textarea
            ref={textarea}
            rows={3}
            value={draft()}
            onInput={(event) => setDraft(event.currentTarget.value)}
            aria-label={t("messages.actions.edit")}
            class="w-full resize-y rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-2 text-[13.5px] leading-relaxed text-[var(--text-primary)] outline-none focus:border-[var(--accent-border)]"
          />
          <div class="mt-2 flex flex-wrap items-center justify-end gap-1.5">
            <button
              type="button"
              onClick={closeEditor}
              disabled={busy()}
              title={t("messages.actions.cancel")}
              aria-label={t("messages.actions.cancel")}
              class={ACTION_CLASS}
            >
              {t("messages.actions.cancel")}
            </button>
            <button
              type="button"
              onClick={() => void save()}
              disabled={!canAct() || !canSave() || busy()}
              title={t("messages.actions.resend")}
              aria-label={t("messages.actions.resend")}
              class={PRIMARY_CLASS}
            >
              {t("messages.actions.resend")}
            </button>
          </div>
        </div>
      </Show>
    </div>
  );
}
