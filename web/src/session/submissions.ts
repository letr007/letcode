import { createSignal } from "solid-js";
import * as api from "../api";
import { revokePreviewUrls, type ComposerAttachment } from "../composerDrafts";
import { t } from "../i18n";
import type { HistorySkills, ServerSnapshot, SessionTarget } from "../types";

export interface PromptDraft {
  kind: "prompt";
  text: string;
  attachments: ComposerAttachment[];
  skills: string[];
  historySkills?: HistorySkills;
}

export interface HistoryRetry {
  kind: "retry";
  messageId: string;
  text?: string;
  original: string;
}

interface Submission {
  id: string;
  workspace: string;
  target: SessionTarget;
  message: PromptDraft | HistoryRetry;
}

export interface UnsentMessage extends Submission {
  reason: string;
}

interface Pending extends Submission {
  unknown: boolean;
  restore?: () => boolean;
  resolve: (accepted: boolean) => void;
}

interface SubmissionHandlers {
  selected: (item: Submission) => boolean;
  disconnected: () => void;
  rejected: (item: Submission, error: api.ApiClientError) => void;
}

function release({ message }: Submission) {
  if (message.kind === "prompt") revokePreviewUrls(message.attachments);
}

export function createSubmissions(handlers: SubmissionHandlers) {
  const pending = new Set<Pending>();
  const [unsent, setUnsent] = createSignal<UnsentMessage[]>([]);

  function confirm(target: SessionTarget, id: string) {
    const matches = (item: Submission) => item.id === id && item.target.instance_id === target.instance_id;
    const item = [...pending].find(matches);
    if (item) {
      pending.delete(item);
      release(item);
      item.resolve(true);
      return;
    }
    const previous = unsent().find(matches);
    if (previous) discard(previous);
  }

  function keep(item: Pending, reason: string) {
    pending.delete(item);
    const { id, target, message, workspace } = item;
    setUnsent((list) => [...list, { id, target, message, workspace, reason }]);
    item.resolve(false);
  }

  async function deliver(item: Pending) {
    item.unknown = false;
    const { id, target, message } = item;
    try {
      if (message.kind === "prompt") {
        await api.submitPrompt(
          id,
          message.text.trim(),
          message.attachments.map((file) => file.attachment_id),
          message.skills,
          target,
          message.historySkills,
        );
      } else {
        await api.retryMessage(target, message.messageId, id, message.text);
      }
      confirm(target, id);
    } catch (err) {
      if (!pending.has(item)) return;
      if (!(err instanceof api.ApiClientError)) {
        item.unknown = true;
        item.resolve(false);
        if (handlers.selected(item)) handlers.disconnected();
        return;
      }
      const expired = err.code === "attachment_expired";
      if (expired && message.kind === "prompt") {
        const missing = err.details?.attachment_id;
        revokePreviewUrls(message.attachments.filter((file) => file.attachment_id === missing));
        message.attachments = message.attachments.filter((file) => file.attachment_id !== missing);
      }
      const closed = err.status === 404 || err.code === "instance_changed";
      if (handlers.selected(item)) handlers.rejected(item, err);
      if (!expired && !closed && handlers.selected(item) && item.restore?.()) {
        pending.delete(item);
        item.resolve(false);
      } else {
        keep(item, expired ? t("composer.attachmentExpired") : err.message);
      }
    }
  }

  function submit(item: Submission, restore?: () => boolean): Promise<boolean> {
    return new Promise((resolve) => {
      const request = { ...item, restore, resolve, unknown: false };
      pending.add(request);
      void deliver(request);
    });
  }

  function sync(workspace: string, view: ServerSnapshot) {
    for (const item of pending) {
      if (item.workspace !== workspace || item.target.session_id !== view.session.id) continue;
      if (item.target.instance_id !== view.instance_id) {
        keep(item, t("composer.instanceEnded"));
      } else if (view.queued_prompts.some((prompt) => prompt.submission_id === item.id)) {
        confirm(item.target, item.id);
      }
    }
  }

  function close(workspace: string, sessionId?: string) {
    for (const item of pending) {
      if (item.workspace === workspace && (!sessionId || item.target.session_id === sessionId)) {
        keep(item, t("composer.instanceEnded"));
      }
    }
  }

  function unknown(target: SessionTarget) {
    return [...pending].filter((item) => item.unknown && item.target.instance_id === target.instance_id);
  }

  async function retryUnknown(target: SessionTarget) {
    for (const item of unknown(target)) {
      if (!pending.has(item) || !item.unknown || !handlers.selected(item)) continue;
      await deliver(item);
      if (item.unknown) break;
    }
  }

  function take(item: UnsentMessage): boolean {
    if (!unsent().includes(item)) return false;
    setUnsent((list) => list.filter((entry) => entry !== item));
    return true;
  }

  function discard(item: UnsentMessage) {
    if (take(item)) release(item);
  }

  function stop(workspace: string) {
    close(workspace);
    setUnsent((list) => list.map((entry) => {
      const { message } = entry;
      if (entry.workspace !== workspace || message.kind !== "prompt" || !message.attachments.length) return entry;
      release(entry);
      return { ...entry, message: { ...message, attachments: [] }, reason: t("composer.attachmentExpired") };
    }));
  }

  function clear(workspace?: string, sessionId?: string) {
    const matches = (item: Submission) => (!workspace || item.workspace === workspace)
      && (!sessionId || item.target.session_id === sessionId);
    for (const item of pending) {
      if (matches(item)) {
        pending.delete(item);
        release(item);
        item.resolve(false);
      }
    }
    for (const item of unsent()) {
      if (matches(item)) discard(item);
    }
  }

  return { submit, sync, confirm, close, unknown, retryUnknown, unsent, take, discard, stop, clear };
}
