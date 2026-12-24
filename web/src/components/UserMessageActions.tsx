import { Show, createEffect, createSignal, type JSX } from "solid-js";
import { t } from "../i18n";
import { hasComposerInput } from "./composerEdit";
import { canActOnMessage, continueFromMessage, retryMessage } from "../store";
import type { HistoryMessageView } from "../types";

const ACTION_CLASS =
  "press-scale inline-flex items-center rounded-md px-2 py-1 text-[11px] text-[var(--text-muted)] transition-colors hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:pointer-events-none disabled:opacity-40";

const PRIMARY_CLASS =
  "press-scale inline-flex items-center rounded-md bg-[var(--btn-primary-bg)] px-2.5 py-1 text-[11px] font-medium text-[var(--btn-primary-fg)] disabled:pointer-events-none disabled:opacity-40";

export function UserMessageActions(props: {
  message: HistoryMessageView;
  children: (content: JSX.Element) => JSX.Element;
  accessory?: JSX.Element;
}) {
  const [editing, setEditing] = createSignal(false);
  const [draft, setDraft] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let editButton: HTMLButtonElement | undefined;
  let textarea: HTMLTextAreaElement | undefined;
  let restoreFocus = false;

  const attachments = () => props.message.attachments ?? [];
  const canAct = () => canActOnMessage(props.message.id);
  const canSave = () => hasComposerInput(draft(), attachments(), props.message.selected_skills ?? []);

  function openEditor() {
    setDraft(props.message.text ?? "");
    setEditing(true);
  }

  function closeEditor() {
    if (busy()) return;
    restoreFocus = true;
    setEditing(false);
  }

  function resizeEditor(input: HTMLTextAreaElement) {
    input.style.height = "auto";
    input.style.height = `${input.scrollHeight}px`;
  }

  createEffect(() => {
    if (editing()) {
      if (textarea) {
        resizeEditor(textarea);
        textarea.focus({ preventScroll: true });
      }
    } else if (restoreFocus) {
      restoreFocus = false;
      editButton?.focus({ preventScroll: true });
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

  const content = (
    <Show
      when={editing()}
      fallback={<div class="whitespace-pre-wrap break-words">{props.message.text ?? ""}</div>}
    >
      <div
        class="user-message-edit"
        onKeyDown={(event) => {
          if (event.key !== "Escape" || event.isComposing) return;
          event.preventDefault();
          event.stopPropagation();
          closeEditor();
        }}
      >
        <textarea
          ref={textarea}
          rows={1}
          value={draft()}
          readOnly={busy()}
          onInput={(event) => {
            setDraft(event.currentTarget.value);
            resizeEditor(event.currentTarget);
          }}
          aria-label={t("messages.actions.edit")}
          class="block max-h-64 w-full resize-none bg-transparent p-0 text-[16px] leading-[inherit] text-inherit outline-none sm:text-[14.5px]"
        />
        <div class="mt-2 flex flex-wrap items-center justify-end gap-1.5">
          <button
            type="button"
            onClick={closeEditor}
            disabled={busy()}
            class={ACTION_CLASS}
          >
            {t("messages.actions.cancel")}
          </button>
          <button
            type="button"
            onClick={() => void save()}
            disabled={!canAct() || !canSave() || busy()}
            class={PRIMARY_CLASS}
          >
            {t("messages.actions.resend")}
          </button>
        </div>
      </div>
    </Show>
  );

  return (
    <>
      {props.children(content)}
      <Show when={!editing()}>
        <div class="user-message-actions flex flex-wrap items-center justify-end gap-0.5">
          {props.accessory}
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
      </Show>
    </>
  );
}
