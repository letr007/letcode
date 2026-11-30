import { For, Show, createSignal } from "solid-js";
import * as api from "../api";
import { interrupt, sendPrompt, store } from "../store";
import type { AttachmentUploadResponse } from "../types";

export function Composer() {
  const [text, setText] = createSignal("");
  const [attachments, setAttachments] = createSignal<AttachmentUploadResponse[]>([]);
  const [uploading, setUploading] = createSignal(false);
  const [sending, setSending] = createSignal(false);
  const [uploadError, setUploadError] = createSignal<string | null>(null);
  let fileInputRef: HTMLInputElement | undefined;
  let textareaRef: HTMLTextAreaElement | undefined;

  const isRunning = () => store.snapshot?.session.status === "running";

  function resizeTextarea() {
    if (!textareaRef) {
      return;
    }
    textareaRef.style.height = "auto";
    textareaRef.style.height = `${Math.min(textareaRef.scrollHeight, 160)}px`;
  }

  async function handleFilesSelected(files: FileList | null) {
    if (!files || files.length === 0) {
      return;
    }
    setUploadError(null);
    setUploading(true);
    try {
      for (const file of Array.from(files)) {
        const uploaded = await api.uploadAttachment(file);
        setAttachments((prev) => [...prev, uploaded]);
      }
    } catch (err) {
      setUploadError(err instanceof Error ? err.message : "Image upload failed");
    } finally {
      setUploading(false);
      if (fileInputRef) {
        fileInputRef.value = "";
      }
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

  return (
    <div class="border-t border-[#1e2433] bg-[#0f1117] px-3 py-2.5 pb-[max(0.625rem,env(safe-area-inset-bottom))] sm:px-6">
      <div class="mx-auto max-w-3xl space-y-2">
        <Show when={uploadError()}>
          {(err) => (
            <div class="rounded border border-red-500/40 bg-red-950/40 px-2.5 py-1 text-xs text-red-200">
              {err()}
            </div>
          )}
        </Show>

        <Show when={attachments().length > 0}>
          <div class="flex flex-wrap gap-1.5">
            <For each={attachments()}>
              {(att) => (
                <div class="flex items-center gap-1.5 rounded border border-[#2a3448] bg-[#141923] px-2 py-0.5 text-xs text-[#cbd5e1]">
                  <span class="max-w-[160px] truncate font-mono text-[11px]">
                    {att.label}
                  </span>
                  <button
                    type="button"
                    onClick={() => removeAttachment(att.attachment_id)}
                    class="text-[#8b949e] hover:text-red-300"
                  >
                    x
                  </button>
                </div>
              )}
            </For>
          </div>
        </Show>

        <div class="flex items-end gap-2 rounded-lg border border-[#232a3a] bg-[#141923] px-2.5 py-2 focus-within:border-sky-500/70">
          <input
            ref={fileInputRef}
            type="file"
            accept="image/*"
            multiple
            class="hidden"
            onChange={(e) => void handleFilesSelected(e.currentTarget.files)}
          />
          <button
            type="button"
            disabled={uploading()}
            onClick={() => fileInputRef?.click()}
            title="Attach image"
            class="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-[#8b949e] transition hover:bg-[#1e2535] hover:text-[#e6edf3] disabled:opacity-50"
          >
            <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
              <path
                fill-rule="evenodd"
                d="M1 5.25A2.25 2.25 0 0 1 3.25 3h13.5A2.25 2.25 0 0 1 19 5.25v9.5A2.25 2.25 0 0 1 16.75 17H3.25A2.25 2.25 0 0 1 1 14.75v-9.5Zm1.5 5.81v3.69c0 .414.336.75.75.75h13.5a.75.75 0 0 0 .75-.75v-2.69l-2.22-2.219a.75.75 0 0 0-1.06 0l-1.91 1.909.47.47a.75.75 0 1 1-1.06 1.06L6.53 8.091a.75.75 0 0 0-1.06 0l-2.97 2.97ZM12 7a1 1 0 1 1-2 0 1 1 0 0 1 2 0Z"
                clip-rule="evenodd"
              />
            </svg>
          </button>

          <textarea
            ref={textareaRef}
            rows={1}
            value={text()}
            onInput={(e) => {
              setText(e.currentTarget.value);
              resizeTextarea();
            }}
            onKeyDown={handleKeyDown}
            placeholder={
              isRunning()
                ? "Type to queue a follow-up..."
                : "Message letcode..."
            }
            class="max-h-40 flex-1 resize-none bg-transparent py-1 text-sm text-[#e6edf3] placeholder-[#6e7681] focus:outline-none"
          />

          <Show when={isRunning()}>
            <button
              type="button"
              onClick={() => void interrupt()}
              class="shrink-0 rounded-md border border-red-500/40 bg-red-950/50 px-2.5 py-1.5 text-xs font-medium text-red-200 transition hover:bg-red-900/60"
            >
              Stop
            </button>
          </Show>

          <button
            type="button"
            disabled={
              sending() ||
              uploading() ||
              (!text().trim() && attachments().length === 0)
            }
            onClick={() => void handleSubmit()}
            class="shrink-0 rounded-md bg-sky-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-sky-500 disabled:opacity-40"
          >
            {sending() ? "..." : "Send"}
          </button>
        </div>
      </div>
    </div>
  );
}
