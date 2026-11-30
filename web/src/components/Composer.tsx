import { For, Show, createSignal } from "solid-js";
import * as api from "../api";
import { t } from "../i18n";
import { interrupt, sendPrompt, store } from "../store";
import type { AttachmentUploadResponse } from "../types";

interface ComposerProps {
  onOpenSettings?: () => void;
}

export function Composer(props: ComposerProps) {
  const [text, setText] = createSignal("");
  const [attachments, setAttachments] = createSignal<AttachmentUploadResponse[]>([]);
  const [uploading, setUploading] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [dragging, setDragging] = createSignal(false);
  const [uploadError, setUploadError] = createSignal<string | null>(null);
  let fileInputRef: HTMLInputElement | undefined;
  let textareaRef: HTMLTextAreaElement | undefined;

  const isRunning = () => store.snapshot?.session.status === "running";

  function resizeTextarea() {
    if (!textareaRef) {
      return;
    }
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(textareaRef.scrollHeight, 180)}px`;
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
    const currentAttachments = attachments();
    if ((!trimmed && currentAttachments.length === 0) || sending() || uploading()) {
      return;
    }
    setSending(true);
    const ids = currentAttachments.map((item) => item.attachment_id);
    const ok = await sendPrompt(trimmed, ids);
    setSending(false);
    if (ok) {
      setText("");
      setAttachments([]);
      if (textareaRef) {
        textareaRef.style.height = "auto";
      }
    }
  }

  function handleKeyDown(e: KeyboardEvent) {
    if (e.key === "Enter" && !e.shiftKey && !e.isComposing) {
      e.preventDefault();
      void handleSubmit();
    }
  }

  const canSend = () =>
    !sending() &&
    !uploading() &&
    (text().trim().length > 0 || attachments().length > 0);

  return (
    <div class="shrink-0 bg-[var(--bg-canvas)] px-4 pb-[max(0.9rem,env(safe-area-inset-bottom))] pt-2 sm:px-6">
      <div class="mx-auto max-w-3xl space-y-2">
        <Show when={uploadError()}>
          {(err) => (
            <div class="rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-1.5 text-xs text-[var(--danger)]">
              {err()}
            </div>
          )}
        </Show>

        <div
          onDragOver={(e) => {
            e.preventDefault();
            setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={handleDrop}
          class={`rounded-2xl border bg-[var(--bg-surface)] shadow-[var(--shadow-composer)] transition ${
            dragging()
              ? "border-[var(--accent)] bg-[var(--accent-soft)]"
              : "border-[var(--border-strong)] focus-within:border-[var(--accent-border)]"
          }`}
        >
          <Show when={attachments().length > 0}>
            <div class="flex flex-wrap gap-1.5 px-3.5 pt-3">
              <For each={attachments()}>
                {(att) => (
                  <div class="inline-flex items-center gap-1.5 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1 text-xs text-[var(--text-secondary)]">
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
              resizeTextarea();
            }}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            placeholder={
              isRunning()
                ? t("composer.placeholderRunning")
                : t("composer.placeholder")
            }
            class="block max-h-44 w-full resize-none bg-transparent px-4 pb-1.5 pt-3 text-[14.5px] leading-relaxed text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
          />

          <div class="flex items-center justify-between gap-2 px-2.5 pb-2.5 pt-1">
            <div class="flex min-w-0 items-center gap-1.5">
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
                class="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:opacity-50"
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-[18px] w-[18px]">
                  <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" />
                  <circle cx="7" cy="8" r="1.2" fill="currentColor" stroke="none" />
                  <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 14 4-4 3 3 2.5-2.5 3.5 3.5" />
                </svg>
              </button>

              <Show when={store.snapshot?.settings.model_label}>
                {(label) => (
                  <button
                    type="button"
                    onClick={() => props.onOpenSettings?.()}
                    class="truncate rounded-lg px-2 py-1 font-mono text-[11px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-secondary)] md:hidden"
                  >
                    {label()}
                  </button>
                )}
              </Show>
            </div>

            <div class="flex shrink-0 items-center gap-1.5">
              <Show when={isRunning()}>
                <button
                  type="button"
                  onClick={() => void interrupt()}
                  title={t("composer.stop")}
                  class="inline-flex h-8 items-center gap-1.5 rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-2.5 text-xs font-medium text-[var(--danger)] transition hover:opacity-90"
                >
                  <span class="h-2.5 w-2.5 rounded-[2px] bg-[var(--danger)]" />
                  <span>{t("composer.stop")}</span>
                </button>
              </Show>

              <button
                type="button"
                disabled={!canSend()}
                onClick={() => void handleSubmit()}
                title={t("composer.send")}
                aria-label={t("composer.send")}
                class="flex h-8 w-8 items-center justify-center rounded-lg bg-[var(--accent)] text-[var(--accent-ink)] transition hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-35"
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
