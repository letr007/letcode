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

  prefer(id: string): void {
    this.selectedId = id;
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

  async resolve(generation: number): Promise<ServerSnapshot | undefined> {
    if (!this.isCurrent(generation)) return;
    const preferredId = this.selectedId;
    if (preferredId) {
      try {
        const snapshot = await api.fetchState(preferredId);
        return this.isCurrent(generation) ? snapshot : undefined;
      } catch (err) {
        if (!this.isCurrent(generation)) return;
        if (!(err instanceof ApiClientError) || err.status !== 404) throw err;
      }
      try {
        const activated = await api.resumeSession(preferredId);
        if (!this.isCurrent(generation)) return;
        if (activated?.snapshot) return activated.snapshot;
      } catch {
        if (!this.isCurrent(generation)) return;
      }
    }
    const snapshot = await api.fetchState();
    return this.isCurrent(generation) ? snapshot : undefined;
  }
}
