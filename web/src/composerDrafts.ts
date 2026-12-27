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
  readonly length: number;
  key(index: number): string | null;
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

function copyDraft(existing: ComposerDraft): ComposerDraft {
  const draft = { ...existing, skills: [...existing.skills] };
  const source = existing.historySkills;
  if (source) draft.historySkills = { entry_id: source.entry_id, names: [...source.names] };
  return draft;
}

function storedValue(raw: string | null): unknown {
  if (!raw) return null;
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

export class ComposerDraftStore {
  private readonly storageKey: string;
  private readonly maxDrafts: number;
  private readonly explicitStorage?: StorageLike | null;
  private drafts = new Map<string, ComposerDraft>();
  private attachments = new Map<string, ComposerAttachment[]>();
  private migrated = false;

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

  private storedKey(key: string): string {
    return `${this.storageKey}:${key}`;
  }

  private storedKeys(storage: StorageLike, prefix = ""): string[] {
    const keys: string[] = [];
    const start = this.storedKey(prefix);
    for (let index = 0; index < storage.length; index++) {
      const key = storage.key(index);
      if (key?.startsWith(start)) keys.push(key);
    }
    return keys;
  }

  private migrate(storage: StorageLike): void {
    if (this.migrated) return;
    const entries = storedValue(storage.getItem(this.storageKey));
    if (Array.isArray(entries)) {
      for (const [index, entry] of entries.slice(-this.maxDrafts).entries()) {
        if (!Array.isArray(entry) || typeof entry[0] !== "string") continue;
        const key = this.storedKey(entry[0]);
        const draft = normalizeDraft(entry[1]);
        if (draft && storage.getItem(key) === null) {
          storage.setItem(key, JSON.stringify({ ...draft, savedAt: index }));
        }
      }
      storage.removeItem(this.storageKey);
      this.trimStorage(storage);
    }
    this.migrated = true;
  }

  private trimStorage(storage: StorageLike): void {
    if (storage.length <= this.maxDrafts) return;
    const keys = this.storedKeys(storage);
    if (keys.length <= this.maxDrafts) return;
    const byAge = keys.map((key) => {
      const value = storedValue(storage.getItem(key));
      const savedAt = value && typeof value === "object" && "savedAt" in value ? value.savedAt : null;
      return { key, savedAt: typeof savedAt === "number" ? savedAt : 0 };
    });
    byAge.sort((a, b) => a.savedAt - b.savedAt);
    for (const { key } of byAge.slice(0, keys.length - this.maxDrafts)) {
      storage.removeItem(key);
    }
  }

  private remember(key: string, draft: ComposerDraft): void {
    this.drafts.delete(key);
    this.drafts.set(key, draft);
    while (this.drafts.size > this.maxDrafts) {
      const oldest = this.drafts.keys().next().value;
      if (oldest === undefined) break;
      this.drafts.delete(oldest);
    }
  }

  open(key: string | null): ComposerDraft {
    if (!key) return { ...EMPTY_DRAFT, skills: [] };
    let draft = this.drafts.get(key) ?? EMPTY_DRAFT;
    const storage = this.getStorage();
    if (storage) {
      try {
        this.migrate(storage);
        const value = storedValue(storage.getItem(this.storedKey(key)));
        draft = normalizeDraft(value) ?? EMPTY_DRAFT;
      } catch {}
    }
    this.remember(key, draft);
    return copyDraft(draft);
  }

  get(key: string | null): ComposerDraft {
    const existing = key && this.drafts.get(key);
    return existing ? copyDraft(existing) : this.open(key);
  }

  patch(key: string | null, update: Partial<ComposerDraft>): void {
    if (!key) return;
    const current = this.get(key);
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
    this.remember(key, next);
    const storage = this.getStorage();
    if (!storage) return;
    const savedKey = this.storedKey(key);
    try {
      if (next.text || next.shellMode || next.skills.length) {
        const added = storage.getItem(savedKey) === null;
        const savedAt = performance.timeOrigin + performance.now();
        storage.setItem(savedKey, JSON.stringify({ ...next, savedAt }));
        if (added) this.trimStorage(storage);
      } else {
        storage.removeItem(savedKey);
      }
    } catch {}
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
    this.drafts.delete(key);
    const storage = this.getStorage();
    if (storage) {
      try {
        this.migrate(storage);
        storage.removeItem(this.storedKey(key));
      } catch {}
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
    const prefix = `${ws}\0`;
    for (const key of this.drafts.keys()) {
      if (key.startsWith(prefix)) this.drafts.delete(key);
    }
    const storage = this.getStorage();
    if (storage) {
      try {
        this.migrate(storage);
        for (const key of this.storedKeys(storage, prefix)) storage.removeItem(key);
      } catch {}
    }
    this.clearWorkspaceAttachments(ws);
  }

  clearAll(): void {
    this.drafts.clear();
    for (const items of this.attachments.values()) {
      revokePreviewUrls(items);
    }
    this.attachments.clear();
    const storage = this.getStorage();
    if (storage) {
      try {
        storage.removeItem(this.storageKey);
        for (const key of this.storedKeys(storage)) storage.removeItem(key);
      } catch {}
    }
  }
}

export const composerDrafts = new ComposerDraftStore();
