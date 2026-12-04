const STORAGE_KEY = "letcode.activeWorkspaceId";

export class WorkspaceSelection {
  private selectedId: string | undefined;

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

  set(id: string | null): void {
    this.selectedId = id ?? undefined;
    try {
      if (id) window.sessionStorage.setItem(STORAGE_KEY, id);
      else window.sessionStorage.removeItem(STORAGE_KEY);
    } catch {
      // Ignore storage access errors
    }
  }
}
