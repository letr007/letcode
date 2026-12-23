export interface PromptLibraryStorage {
  readonly length: number;
  key(index: number): string | null;
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

export interface PromptLibraryEntry {
  id: string;
  title: string;
  prompt: string;
  /** A null workspace id makes the entry available from every workspace. */
  workspaceId: string | null;
  createdAt: number;
  updatedAt: number;
  lastUsedAt: number | null;
}

export interface PromptLibraryListOptions {
  workspaceId?: string | null;
  query?: string;
  sort?: "recent" | "title";
}

export interface SavePromptLibraryEntry {
  id?: string;
  title: string;
  prompt: string;
  workspaceId?: string | null;
}

export interface UpdatePromptLibraryEntry {
  title?: string;
  prompt?: string;
  workspaceId?: string | null;
}

export interface PromptInsertion {
  text: string;
  selectionStart: number;
  selectionEnd: number;
}

const LEGACY_STORAGE_KEY = "letcode.promptLibrary";
const ENTRY_KEY_PREFIX = "letcode.promptLibrary.entry:";
const MAX_ENTRIES = 200;

function defaultStorage(): PromptLibraryStorage | null {
  try {
    return typeof window !== "undefined" ? window.localStorage : null;
  } catch {
    return null;
  }
}

function normalizeWorkspaceId(value: string | null | undefined): string | null {
  const normalized = typeof value === "string" ? value.trim() : "";
  return normalized || null;
}

function normalizeText(value: unknown): string {
  return typeof value === "string" ? value.trim() : "";
}

function normalizeTimestamp(value: unknown, fallback: number): number {
  return typeof value === "number" && Number.isFinite(value) && value >= 0
    ? value
    : fallback;
}

function normalizeEntry(raw: unknown, fallbackNow: number): PromptLibraryEntry | null {
  if (!raw || typeof raw !== "object") return null;
  const value = raw as Record<string, unknown>;
  const id = normalizeText(value.id);
  const prompt = normalizeText(value.prompt);
  if (!id || !prompt) return null;

  const title = normalizeText(value.title) || prompt.split("\n", 1)[0].slice(0, 80);
  const createdAt = normalizeTimestamp(value.createdAt, fallbackNow);
  const updatedAt = normalizeTimestamp(value.updatedAt, createdAt);
  const lastUsedAt =
    value.lastUsedAt === null || value.lastUsedAt === undefined
      ? null
      : normalizeTimestamp(value.lastUsedAt, updatedAt);
  return {
    id,
    title,
    prompt,
    workspaceId: normalizeWorkspaceId(
      typeof value.workspaceId === "string" ? value.workspaceId : null,
    ),
    createdAt,
    updatedAt,
    lastUsedAt,
  };
}

function compareRecent(a: PromptLibraryEntry, b: PromptLibraryEntry): number {
  const aTime = a.lastUsedAt ?? a.updatedAt;
  const bTime = b.lastUsedAt ?? b.updatedAt;
  return bTime - aTime || b.updatedAt - a.updatedAt || b.createdAt - a.createdAt || a.id.localeCompare(b.id);
}

function compareTitle(a: PromptLibraryEntry, b: PromptLibraryEntry): number {
  return a.title.localeCompare(b.title, undefined, { sensitivity: "base" }) || compareRecent(a, b);
}

function matchesQuery(entry: PromptLibraryEntry, query: string): boolean {
  if (!query) return true;
  return `${entry.title}\n${entry.prompt}`.toLocaleLowerCase().includes(query.toLocaleLowerCase());
}

let generatedId = 0;

function clampSelection(value: number, length: number): number {
  return Math.max(0, Math.min(length, Number.isFinite(value) ? value : length));
}

export function insertPromptAtSelection(
  text: string,
  selectionStart: number,
  selectionEnd: number,
  prompt: string,
): PromptInsertion {
  const start = clampSelection(selectionStart, text.length);
  const end = Math.max(start, clampSelection(selectionEnd, text.length));
  const inserted = typeof prompt === "string" ? prompt : "";
  const nextText = `${text.slice(0, start)}${inserted}${text.slice(end)}`;
  const cursor = start + inserted.length;
  return { text: nextText, selectionStart: cursor, selectionEnd: cursor };
}

function createEntryId(now: number): string {
  generatedId += 1;
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  const randomSuffix =
    typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function"
      ? Array.from(crypto.getRandomValues(new Uint32Array(2)), (value) => value.toString(36)).join("-")
      : Math.random().toString(36).slice(2);
  return `prompt-${now.toString(36)}-${randomSuffix}-${generatedId.toString(36)}`;
}

function entryStorageKey(id: string): string {
  return `${ENTRY_KEY_PREFIX}${id}`;
}

export function isPromptLibraryStorageKey(key: string | null): boolean {
  return key === null || key === LEGACY_STORAGE_KEY || key.startsWith(ENTRY_KEY_PREFIX);
}

function parseStoredEntries(
  raw: string,
  now: number,
): { entries: PromptLibraryEntry[]; complete: boolean } | null {
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return null;
  }

  const values = Array.isArray(parsed)
    ? parsed
    : parsed && typeof parsed === "object" && Array.isArray((parsed as { entries?: unknown }).entries)
      ? (parsed as { entries: unknown[] }).entries
      : null;
  if (!values) return null;

  const entries: PromptLibraryEntry[] = [];
  let complete = true;
  for (const value of values) {
    const entry = normalizeEntry(value, now);
    if (entry) entries.push(entry);
    else complete = false;
  }
  return { entries, complete };
}

export class PromptLibraryStore {
  private readonly maxEntries: number;
  private readonly explicitStorage?: PromptLibraryStorage | null;
  private readonly now: () => number;
  private readonly makeId: (now: number) => string;
  private entries = new Map<string, PromptLibraryEntry>();
  private legacyEntryIds = new Set<string>();

  constructor(options?: {
    storage?: PromptLibraryStorage | null;
    maxEntries?: number;
    now?: () => number;
    makeId?: (now: number) => string;
  }) {
    this.explicitStorage = options?.storage;
    this.maxEntries = Math.max(1, options?.maxEntries ?? MAX_ENTRIES);
    this.now = options?.now ?? (() => Date.now());
    this.makeId = options?.makeId ?? createEntryId;
  }

  private getStorage(): PromptLibraryStorage | null {
    return this.explicitStorage !== undefined ? this.explicitStorage : defaultStorage();
  }

  private readStorageEntries(storage: PromptLibraryStorage): Map<string, PromptLibraryEntry> | null {
    const entries = new Map<string, PromptLibraryEntry>();
    try {
      this.legacyEntryIds.clear();
      const keys: string[] = [];
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        if (key?.startsWith(ENTRY_KEY_PREFIX)) keys.push(key);
      }

      for (const key of keys) {
        const raw = storage.getItem(key);
        if (!raw) continue;
        try {
          const entry = normalizeEntry(JSON.parse(raw), this.now());
          if (entry && key === entryStorageKey(entry.id)) entries.set(entry.id, entry);
        } catch {
          // Ignore malformed entries while keeping the remaining library available.
        }
      }

      const legacy = storage.getItem(LEGACY_STORAGE_KEY);
      if (legacy) {
        const parsed = parseStoredEntries(legacy, this.now());
        if (parsed) {
          let migrated = parsed.complete;
          for (const entry of parsed.entries) {
            this.legacyEntryIds.add(entry.id);
            if (entries.has(entry.id)) continue;
            try {
              storage.setItem(entryStorageKey(entry.id), JSON.stringify(entry));
              entries.set(entry.id, entry);
            } catch {
              migrated = false;
              entries.set(entry.id, entry);
            }
          }
          if (migrated) {
            try {
              storage.removeItem(LEGACY_STORAGE_KEY);
              this.legacyEntryIds.clear();
            } catch {
              // The migrated entries remain available from their individual keys.
            }
          }
        }
      }

      return entries;
    } catch {
      return null;
    }
  }

  private refreshEntries(): PromptLibraryStorage | null {
    const storage = this.getStorage();
    if (!storage) {
      this.entries.clear();
      this.legacyEntryIds.clear();
      return null;
    }
    const entries = this.readStorageEntries(storage);
    if (!entries) return null;
    this.entries = entries;
    this.trimLimit(storage);
    return storage;
  }

  private trimLimit(storage: PromptLibraryStorage, protectedId?: string): void {
    if (this.entries.size <= this.maxEntries) return;
    const ordered = [...this.entries.values()].sort(compareRecent);
    let retained = ordered.slice(0, this.maxEntries);
    if (protectedId && !retained.some((entry) => entry.id === protectedId)) {
      retained = [...ordered.slice(0, this.maxEntries - 1), this.entries.get(protectedId)!];
    }
    const retainedIds = new Set(retained.map((entry) => entry.id));
    const evicted = ordered.filter((entry) => !retainedIds.has(entry.id));
    this.entries = new Map(retained.map((entry) => [entry.id, entry]));
    for (const entry of evicted) {
      try {
        storage.removeItem(entryStorageKey(entry.id));
      } catch {
        // Storage failures do not prevent listing the entries that could be retained.
      }
    }
  }

  private persist(entry: PromptLibraryEntry, storage: PromptLibraryStorage): boolean {
    try {
      storage.setItem(entryStorageKey(entry.id), JSON.stringify(entry));
      return true;
    } catch {
      return false;
    }
  }

  private removeLegacyEntries(
    storage: PromptLibraryStorage,
    ids: Set<string>,
  ): boolean {
    let parsed: unknown;
    try {
      const raw = storage.getItem(LEGACY_STORAGE_KEY);
      if (raw === null) return true;
      parsed = JSON.parse(raw);
    } catch {
      return false;
    }

    const values = Array.isArray(parsed)
      ? parsed
      : parsed && typeof parsed === "object" && Array.isArray((parsed as { entries?: unknown }).entries)
        ? (parsed as { entries: unknown[] }).entries
        : null;
    if (!values) return false;

    const retained = values.filter((value) => {
      const entry = normalizeEntry(value, this.now());
      return !entry || !ids.has(entry.id);
    });
    if (retained.length === values.length) return true;

    const updated = Array.isArray(parsed)
      ? retained
      : { ...(parsed as Record<string, unknown>), entries: retained };
    try {
      storage.setItem(LEGACY_STORAGE_KEY, JSON.stringify(updated));
      for (const id of ids) this.legacyEntryIds.delete(id);
      return true;
    } catch {
      return false;
    }
  }

  list(options: PromptLibraryListOptions = {}): PromptLibraryEntry[] {
    this.refreshEntries();
    const query = normalizeText(options.query);
    const entries = [...this.entries.values()]
      .filter((entry) => {
        if (options.workspaceId === undefined) return true;
        const workspaceId = normalizeWorkspaceId(options.workspaceId);
        return workspaceId === null
          ? entry.workspaceId === null
          : entry.workspaceId === null || entry.workspaceId === workspaceId;
      })
      .filter((entry) => matchesQuery(entry, query))
      .map((entry) => ({ ...entry }));
    entries.sort(options.sort === "title" ? compareTitle : compareRecent);
    return entries;
  }

  search(query: string, workspaceId?: string | null): PromptLibraryEntry[] {
    return this.list({ query, workspaceId });
  }

  get(id: string): PromptLibraryEntry | null {
    this.refreshEntries();
    const entry = this.entries.get(id);
    return entry ? { ...entry } : null;
  }

  save(input: SavePromptLibraryEntry): PromptLibraryEntry | null {
    const storage = this.refreshEntries();
    if (!storage) return null;
    const title = normalizeText(input.title);
    const prompt = normalizeText(input.prompt);
    if (!prompt) return null;
    const now = this.now();
    const existing = input.id ? this.entries.get(input.id) : undefined;
    const entry: PromptLibraryEntry = {
      id: existing?.id ?? (normalizeText(input.id) || this.makeId(now)),
      title: title || prompt.split("\n", 1)[0].slice(0, 80),
      prompt,
      workspaceId: normalizeWorkspaceId(
        input.workspaceId === undefined ? existing?.workspaceId : input.workspaceId,
      ),
      createdAt: existing?.createdAt ?? now,
      updatedAt: now,
      lastUsedAt: existing?.lastUsedAt ?? null,
    };
    if (!this.persist(entry, storage)) return null;
    this.entries.set(entry.id, entry);
    this.trimLimit(storage, entry.id);
    return { ...entry };
  }

  update(id: string, update: UpdatePromptLibraryEntry): PromptLibraryEntry | null {
    const existing = this.get(id);
    if (!existing) return null;
    return this.save({
      id,
      title: update.title ?? existing.title,
      prompt: update.prompt ?? existing.prompt,
      workspaceId: update.workspaceId === undefined ? existing.workspaceId : update.workspaceId,
    });
  }

  markUsed(id: string): PromptLibraryEntry | null {
    const storage = this.refreshEntries();
    if (!storage) return null;
    const entry = this.entries.get(id);
    if (!entry) return null;
    const updated = { ...entry, lastUsedAt: this.now() };
    if (!this.persist(updated, storage)) return null;
    this.entries.set(id, updated);
    return { ...updated };
  }

  remove(id: string): boolean {
    const storage = this.refreshEntries();
    if (!storage) return false;
    if (!this.entries.has(id)) return false;
    if (this.legacyEntryIds.has(id) && !this.removeLegacyEntries(storage, new Set([id]))) {
      return false;
    }
    try {
      storage.removeItem(entryStorageKey(id));
    } catch {
      this.refreshEntries();
      return false;
    }
    const removed = this.entries.delete(id);
    return removed;
  }

  clearWorkspace(workspaceId: string | null | undefined): void {
    const normalized = normalizeWorkspaceId(workspaceId);
    if (normalized === null) return;
    const storage = this.refreshEntries();
    if (!storage) return;
    const matchingIds = new Set(
      [...this.entries.values()]
        .filter((entry) => entry.workspaceId === normalized && this.legacyEntryIds.has(entry.id))
        .map((entry) => entry.id),
    );
    if (matchingIds.size > 0 && !this.removeLegacyEntries(storage, matchingIds)) return;
    for (const [id, entry] of [...this.entries]) {
      if (entry.workspaceId === normalized) {
        try {
          storage.removeItem(entryStorageKey(id));
          this.entries.delete(id);
        } catch {
          this.refreshEntries();
        }
      }
    }
  }

  clearAll(): void {
    const storage = this.getStorage();
    if (!storage) {
      this.entries.clear();
      return;
    }
    const keys: string[] = [];
    try {
      for (let index = 0; index < storage.length; index += 1) {
        const key = storage.key(index);
        if (key?.startsWith(ENTRY_KEY_PREFIX) || key === LEGACY_STORAGE_KEY) keys.push(key);
      }
      for (const key of keys) storage.removeItem(key);
      this.entries.clear();
      this.legacyEntryIds.clear();
    } catch {
      this.refreshEntries();
    }
  }
}

export const promptLibrary = new PromptLibraryStore();
