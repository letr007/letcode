import * as api from "../api";
import { ApiClientError } from "../api";
import type { ServerSnapshot } from "../types";

const STORAGE_KEY = "letcode.activeSessionId";

export class SessionSelection {
  private selectedId: string | undefined;
  private revision = 0;

  constructor() {
    try {
      this.selectedId = window.sessionStorage.getItem(STORAGE_KEY)?.trim() || undefined;
    } catch {
      this.selectedId = undefined;
    }
  }

  get id(): string | undefined {
    return this.selectedId;
  }

  get generation(): number {
    return this.revision;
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
    try {
      if (id) window.sessionStorage.setItem(STORAGE_KEY, id);
      else window.sessionStorage.removeItem(STORAGE_KEY);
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
