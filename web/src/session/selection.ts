import * as api from "../api";
import { ApiClientError } from "../api";
import type { ServerSnapshot } from "../types";

const STORAGE_KEY = "letcode.activeSessionId";

function storageKey(workspaceId: string | null): string {
  return workspaceId ? `${STORAGE_KEY}:${workspaceId}` : STORAGE_KEY;
}

function readSelected(key: string): string | undefined {
  try {
    return window.sessionStorage.getItem(key)?.trim() || undefined;
  } catch {
    return undefined;
  }
}

export class SessionSelection {
  private selectedId: string | undefined;
  private revision = 0;
  private workspaceId: string | null = null;

  constructor() {
    this.selectedId = readSelected(storageKey(this.workspaceId));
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
    this.selectedId = readSelected(storageKey(next));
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
    const key = storageKey(this.workspaceId);
    try {
      if (id) window.sessionStorage.setItem(key, id);
      else window.sessionStorage.removeItem(key);
    } catch {
      return true;
    }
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
