import type { AttachmentUploadResponse, HistorySkills } from "./types";

export interface ComposerAttachment extends AttachmentUploadResponse {
  previewUrl?: string;
}

export interface ComposerDraft {
  text: string;
  shellMode: boolean;
  skills: string[];
  historySkills?: HistorySkills;
}

export interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

const STORAGE_KEY = "letcode.composerDrafts";
const MAX_DRAFTS = 100;

const EMPTY_DRAFT: ComposerDraft = {
  text: "",
  shellMode: false,
  skills: [],
};

export function composerDraftKey(
  workspaceId: string | null | undefined,
  sessionId: string | null | undefined,
): string | null {
  const ws = workspaceId?.trim();
  const sid = sessionId?.trim();
  if (!ws || !sid) return null;
  return `${ws}\0${sid}`;
}

function defaultStorage(): StorageLike | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

export function revokePreviewUrls(items: readonly ComposerAttachment[]): void {
  if (typeof URL === "undefined" || typeof URL.revokeObjectURL !== "function") {
    return;
  }
  for (const item of items) {
    if (item.previewUrl) {
      URL.revokeObjectURL(item.previewUrl);
    }
  }
}

function normalizeDraft(raw: unknown): ComposerDraft | null {
  if (!raw || typeof raw !== "object") return null;
  const obj = raw as Record<string, unknown>;
  const text = typeof obj.text === "string" ? obj.text : "";
  const shellMode = obj.shellMode === true;
  const skills = Array.isArray(obj.skills)
    ? obj.skills.filter((item): item is string => typeof item === "string" && item.trim().length > 0)
    : [];
  if (text.length === 0 && !shellMode && skills.length === 0) {
    return null;
  }
  const draft: ComposerDraft = { text, shellMode, skills };
  const source = obj.historySkills as Partial<HistorySkills> | undefined;
  if (typeof source?.entry_id === "string" && Array.isArray(source.names)) {
    const names = source.names.filter((name) => skills.includes(name));
    if (names.length) draft.historySkills = { entry_id: source.entry_id, names };
  }
  return draft;
}

export class ComposerDraftStore {
  private readonly storageKey: string;
  private readonly maxDrafts: number;
  private readonly explicitStorage?: StorageLike | null;
  private drafts = new Map<string, ComposerDraft>();
  private attachments = new Map<string, ComposerAttachment[]>();
  private loaded = false;

  constructor(options?: {
    storage?: StorageLike | null;
    storageKey?: string;
    maxDrafts?: number;
  }) {
    this.explicitStorage = options?.storage;
    this.storageKey = options?.storageKey ?? STORAGE_KEY;
    this.maxDrafts = options?.maxDrafts ?? MAX_DRAFTS;
  }

  private getStorage(): StorageLike | null {
    return this.explicitStorage !== undefined ? this.explicitStorage : defaultStorage();
  }

  private ensureLoaded(): void {
    if (this.loaded) return;
    this.loaded = true;
    const storage = this.getStorage();
    if (!storage) return;
    try {
      const raw = storage.getItem(this.storageKey);
      if (!raw) return;
      const parsed: unknown = JSON.parse(raw);
      if (!Array.isArray(parsed)) return;
      for (const entry of parsed) {
        if (!Array.isArray(entry) || entry.length !== 2 || typeof entry[0] !== "string") {
          continue;
        }
        const normalized = normalizeDraft(entry[1]);
        if (normalized) {
          this.drafts.set(entry[0], normalized);
        }
      }
      this.trimLimit();
    } catch {
    }
  }

  private trimLimit(): void {
    while (this.drafts.size > this.maxDrafts) {
      const oldest = this.drafts.keys().next().value;
      if (oldest === undefined) break;
      this.drafts.delete(oldest);
    }
  }

  private persist(): void {
    const storage = this.getStorage();
    if (!storage) return;
    try {
      if (this.drafts.size === 0) {
        storage.removeItem(this.storageKey);
      } else {
        storage.setItem(this.storageKey, JSON.stringify([...this.drafts.entries()]));
      }
    } catch {
    }
  }

  get(key: string | null): ComposerDraft {
    if (!key) return { ...EMPTY_DRAFT, skills: [] };
    this.ensureLoaded();
    const existing = this.drafts.get(key);
    if (!existing) return { ...EMPTY_DRAFT, skills: [] };
    const draft = { ...existing, skills: [...existing.skills] };
    const source = existing.historySkills;
    if (source) draft.historySkills = { entry_id: source.entry_id, names: [...source.names] };
    return draft;
  }

  patch(key: string | null, update: Partial<ComposerDraft>): void {
    if (!key) return;
    this.ensureLoaded();
    const current = this.drafts.get(key) ?? EMPTY_DRAFT;
    const next: ComposerDraft = {
      text: update.text ?? current.text,
      shellMode: update.shellMode ?? current.shellMode,
      skills: update.skills ? [...update.skills] : [...current.skills],
    };
    const source = "historySkills" in update ? update.historySkills : current.historySkills;
    if (source) {
      const names = source.names.filter((name) => next.skills.includes(name));
      if (names.length) next.historySkills = { entry_id: source.entry_id, names };
    }
    this.drafts.delete(key);
    if (next.text.length > 0 || next.shellMode || next.skills.length > 0) {
      this.drafts.set(key, next);
      this.trimLimit();
    }
    this.persist();
  }

  getAttachments(key: string | null): ComposerAttachment[] {
    if (!key) return [];
    const existing = this.attachments.get(key);
    return existing ? [...existing] : [];
  }

  setAttachments(key: string | null, items: ComposerAttachment[]): void {
    if (!key) return;
    if (items.length === 0) {
      this.attachments.delete(key);
    } else {
      this.attachments.set(key, [...items]);
    }
  }

  clearSession(workspaceId: string | null | undefined, sessionId: string | null | undefined): void {
    const key = composerDraftKey(workspaceId, sessionId);
    if (!key) return;
    this.ensureLoaded();
    if (this.drafts.delete(key)) {
      this.persist();
    }
    const items = this.attachments.get(key);
    if (items) {
      revokePreviewUrls(items);
      this.attachments.delete(key);
    }
  }

  clearWorkspaceAttachments(workspaceId: string | null | undefined): void {
    const ws = workspaceId?.trim();
    if (!ws) return;
    const prefix = `${ws}\0`;
    for (const [key, items] of [...this.attachments.entries()]) {
      if (key.startsWith(prefix)) {
        revokePreviewUrls(items);
        this.attachments.delete(key);
      }
    }
  }

  clearWorkspace(workspaceId: string | null | undefined): void {
    const ws = workspaceId?.trim();
    if (!ws) return;
    this.ensureLoaded();
    const prefix = `${ws}\0`;
    let changed = false;
    for (const key of [...this.drafts.keys()]) {
      if (key.startsWith(prefix)) {
        this.drafts.delete(key);
        changed = true;
      }
    }
    if (changed) {
      this.persist();
    }
    this.clearWorkspaceAttachments(ws);
  }

  clearAll(): void {
    this.loaded = true;
    this.drafts.clear();
    for (const items of this.attachments.values()) {
      revokePreviewUrls(items);
    }
    this.attachments.clear();
    this.persist();
  }
}

export const composerDrafts = new ComposerDraftStore();
