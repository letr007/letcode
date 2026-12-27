import { type ComposerAttachment, revokePreviewUrls } from "../composerDrafts";
import type { HistoryAttachmentView, HistoryDraft, HistorySkills, QueuedPromptView } from "../types";

export const MAX_COMPOSER_UNDO_ENTRIES = 100;

export interface ComposerSnapshot {
  text: string;
  selectionStart: number;
  selectionEnd: number;
  shellMode: boolean;
  resources?: {
    attachments: ComposerAttachment[];
    skills: string[];
    historySkills?: HistorySkills;
  };
}

export function historyDraftSnapshot(draft: HistoryDraft | QueuedPromptView): ComposerSnapshot {
  const skills = draft.selected_skills ?? [];
  return {
    text: draft.text,
    shellMode: false,
    selectionStart: draft.text.length,
    selectionEnd: draft.text.length,
    resources: {
      attachments: "attachments" in draft ? draft.attachments : [],
      skills,
      historySkills: "submission_id" in draft
        ? draft.history_skills
        : skills.length ? { entry_id: draft.entry_id, names: [...skills] } : undefined,
    },
  };
}

export function hasComposerInput(
  text: string,
  attachments: readonly (ComposerAttachment | HistoryAttachmentView)[],
  skills: readonly string[],
): boolean {
  return text.trim().length > 0 || attachments.length > 0 || skills.length > 0;
}

export type ComposerUndoGroup =
  | "insert-word"
  | "insert-whitespace"
  | "backspace"
  | "delete"
  | "discrete";

export type ComposerShortcutAction =
  | "delete-to-start"
  | "delete-to-end"
  | "undo"
  | "redo";

export interface ComposerShortcutEvent {
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  isComposing?: boolean;
}

export interface ComposerTextEditResult {
  text: string;
  selectionStart: number;
  selectionEnd: number;
}

function clamp(value: number, min: number, max: number): number {
  return Math.max(min, Math.min(value, max));
}

function normalizeSnapshot(snapshot: ComposerSnapshot, includeResources = true): ComposerSnapshot {
  const len = snapshot.text.length;
  const selectionStart = clamp(snapshot.selectionStart, 0, len);
  const selectionEnd = clamp(snapshot.selectionEnd, selectionStart, len);
  return {
    text: snapshot.text,
    selectionStart,
    selectionEnd,
    shellMode: snapshot.shellMode,
    ...(includeResources && snapshot.resources ? { resources: snapshot.resources } : {}),
  };
}

function discardSnapshots(snapshots: ComposerSnapshot[]): void {
  for (const snapshot of snapshots) {
    if (snapshot.resources) revokePreviewUrls(snapshot.resources.attachments);
  }
  snapshots.length = 0;
}

export function composerEditShortcut(
  event: ComposerShortcutEvent,
): ComposerShortcutAction | null {
  if (event.isComposing || event.altKey) {
    return null;
  }
  const key = event.key.toLowerCase();
  const primaryMod = event.ctrlKey !== event.metaKey;
  if (primaryMod && !event.shiftKey && key === "z") {
    return "undo";
  }
  if (event.ctrlKey && !event.metaKey && !event.shiftKey && key === "y") {
    return "redo";
  }
  if (primaryMod && event.shiftKey && key === "z") {
    return "redo";
  }
  if (event.ctrlKey && !event.metaKey && !event.shiftKey && key === "u") {
    return "delete-to-start";
  }
  if (event.ctrlKey && !event.metaKey && !event.shiftKey && key === "k") {
    return "delete-to-end";
  }
  return null;
}

export function deleteToStart(
  text: string,
  selectionStart: number,
  selectionEnd: number,
): ComposerTextEditResult | null {
  const start = clamp(selectionStart, 0, text.length);
  const end = clamp(selectionEnd, start, text.length);
  const cutEnd = start === end ? start : end;
  if (cutEnd === 0) {
    return null;
  }
  return {
    text: text.slice(cutEnd),
    selectionStart: 0,
    selectionEnd: 0,
  };
}

export function deleteToEnd(
  text: string,
  selectionStart: number,
  selectionEnd: number,
): ComposerTextEditResult | null {
  const start = clamp(selectionStart, 0, text.length);
  const end = clamp(selectionEnd, start, text.length);
  if (start >= text.length && start === end) {
    return null;
  }
  return {
    text: text.slice(0, start),
    selectionStart: start,
    selectionEnd: start,
  };
}

export function classifyInputUndoGroup(
  inputType: string,
  data: string | null,
  selectionStart: number,
  selectionEnd: number,
): ComposerUndoGroup {
  if (selectionStart !== selectionEnd) {
    return "discrete";
  }
  if (inputType === "insertText") {
    if (!data || data.length !== 1 || data === "\n") {
      return "discrete";
    }
    return /\s/.test(data) ? "insert-whitespace" : "insert-word";
  }
  if (inputType === "deleteContentBackward") {
    return "backspace";
  }
  if (inputType === "deleteContentForward") {
    return "delete";
  }
  return "discrete";
}

function shouldCoalesceGroup(
  previous: ComposerUndoGroup | null,
  next: ComposerUndoGroup,
): boolean {
  if (previous === "insert-word") {
    return next === "insert-word" || next === "insert-whitespace";
  }
  if (previous === "insert-whitespace") {
    return next === "insert-whitespace";
  }
  if (previous === "backspace") {
    return next === "backspace";
  }
  if (previous === "delete") {
    return next === "delete";
  }
  return false;
}

export class ComposerUndoHistory {
  private undoStack: ComposerSnapshot[] = [];
  private redoStack: ComposerSnapshot[] = [];
  private lastGroup: ComposerUndoGroup | null = null;
  private lastAfterCursor: number | null = null;

  record(
    before: ComposerSnapshot,
    group: ComposerUndoGroup,
    afterCursor: number | null = null,
  ): void {
    const normalized = normalizeSnapshot(before);
    const cursorContinuous =
      this.lastAfterCursor !== null &&
      normalized.selectionStart === this.lastAfterCursor &&
      normalized.selectionEnd === this.lastAfterCursor;
    const coalesce =
      cursorContinuous && shouldCoalesceGroup(this.lastGroup, group);
    if (!coalesce) {
      if (this.undoStack.length >= MAX_COMPOSER_UNDO_ENTRIES) {
        discardSnapshots(this.undoStack.splice(0, 1));
      }
      this.undoStack.push(normalized);
    }
    discardSnapshots(this.redoStack);
    this.lastGroup = group;
    this.lastAfterCursor = afterCursor;
  }

  breakGroup(): void {
    this.lastGroup = null;
    this.lastAfterCursor = null;
  }

  clear(): void {
    discardSnapshots(this.undoStack);
    discardSnapshots(this.redoStack);
    this.lastGroup = null;
    this.lastAfterCursor = null;
  }

  undo(current: ComposerSnapshot): ComposerSnapshot | null {
    const previous = this.undoStack.pop();
    if (!previous) {
      return null;
    }
    this.redoStack.push(normalizeSnapshot(current, !!previous.resources));
    this.breakGroup();
    return normalizeSnapshot(previous);
  }

  redo(current: ComposerSnapshot): ComposerSnapshot | null {
    const next = this.redoStack.pop();
    if (!next) {
      return null;
    }
    if (this.undoStack.length >= MAX_COMPOSER_UNDO_ENTRIES) {
      discardSnapshots(this.undoStack.splice(0, 1));
    }
    this.undoStack.push(normalizeSnapshot(current, !!next.resources));
    this.breakGroup();
    return normalizeSnapshot(next);
  }
}
