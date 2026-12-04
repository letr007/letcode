const GLOBAL_PREFIXES = [
  "/v1/auth",
  "/v1/health",
  "/v1/config",
  "/v1/push",
  "/v1/workspaces",
  "/v1/agents",
] as const;

let workspaceId: string | null = null;

export function setWorkspaceScope(id: string | null): void {
  workspaceId = id?.trim() || null;
}

export function currentWorkspaceId(): string | null {
  return workspaceId;
}

function isGlobalPath(path: string): boolean {
  return GLOBAL_PREFIXES.some(
    (prefix) =>
      path === prefix ||
      path.startsWith(`${prefix}/`) ||
      path.startsWith(`${prefix}?`),
  );
}

export function scopedPath(path: string): string {
  if (
    !workspaceId ||
    !path.startsWith("/") ||
    path.startsWith("//") ||
    path.startsWith("/w/") ||
    isGlobalPath(path)
  ) {
    return path;
  }
  return `/w/${encodeURIComponent(workspaceId)}${path}`;
}
