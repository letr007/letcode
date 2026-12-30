import * as api from "../api";
import { ApiClientError } from "../api";
import type { ServerSnapshot } from "../types";

const ACTIVE_KEY = "letcode.activeSessionId";
const DRAFT_KEY = "letcode.lastDraftSessionId";

function storageKey(key: string, workspaceId: string | null): string {
  return workspaceId ? `${key}:${workspaceId}` : key;
}

function readSelected(key: string): string | undefined {
  try {
    return window.sessionStorage.getItem(key)?.trim() || undefined;
  } catch {
    return undefined;
  }
}

function saveId(key: string, id: string | null): void {
  try {
    if (id) window.sessionStorage.setItem(key, id);
    else window.sessionStorage.removeItem(key);
  } catch {}
}

export class SessionSelection {
  private selectedId = readSelected(ACTIVE_KEY);
  private lastDraftId = readSelected(DRAFT_KEY);
  private revision = 0;
  private workspaceId: string | null = null;

  get draftId(): string | undefined {
    return this.lastDraftId;
  }

  setDraft(id: string | null): void {
    this.lastDraftId = id ?? undefined;
    saveId(storageKey(DRAFT_KEY, this.workspaceId), id);
  }

  clearWorkspace(id: string): void {
    saveId(storageKey(ACTIVE_KEY, id), null);
    saveId(storageKey(DRAFT_KEY, id), null);
    if (this.workspaceId === id) {
      this.selectedId = undefined;
      this.lastDraftId = undefined;
    }
  }

  get id(): string | undefined {
    return this.selectedId;
  }

  get generation(): number {
    return this.revision;
  }

  useWorkspace(workspaceId: string | null): void {
    const next = workspaceId?.trim() || null;
    if (next === this.workspaceId) return;
    this.workspaceId = next;
    this.selectedId = readSelected(storageKey(ACTIVE_KEY, next));
    this.lastDraftId = readSelected(storageKey(DRAFT_KEY, next));
    this.revision += 1;
  }

  begin(): number {
    return ++this.revision;
  }

  isCurrent(generation: number): boolean {
    return generation === this.revision;
  }

  commit(id: string | null, generation: number): boolean {
    if (!this.isCurrent(generation)) return false;
    this.selectedId = id ?? undefined;
    saveId(storageKey(ACTIVE_KEY, this.workspaceId), id);
    return true;
  }

  async resolve(generation: number, explicitId?: string): Promise<ServerSnapshot | null | undefined> {
    if (!this.isCurrent(generation)) return;
    try {
      const snapshot = explicitId
        ? (await api.resumeSession(explicitId))?.snapshot
        : await api.fetchState(this.selectedId);
      return this.isCurrent(generation) ? snapshot : undefined;
    } catch (err) {
      if (!this.isCurrent(generation)) return;
      if (err instanceof ApiClientError && err.status === 404) return null;
      throw err;
    }
  }
}
