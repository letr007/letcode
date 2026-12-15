const GLOBAL_PREFIXES = [
  "/v1/auth",
  "/v1/health",
  "/v1/push",
  "/v1/workspaces",
] as const;

const CLIENT_PREFIXES = ["/v1/config", "/v1/agents"];
let workspaceId: string | null = null;
let remoteClient = false;

export function setWorkspaceScope(id: string | null, remote = false): void {
  workspaceId = id?.trim() || null;
  remoteClient = remote;
}

export function currentWorkspaceId(): string | null {
  return workspaceId;
}

function matchesPrefix(path: string, prefixes: readonly string[]): boolean {
  return prefixes.some(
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
    matchesPrefix(path, GLOBAL_PREFIXES) ||
    (!remoteClient && matchesPrefix(path, CLIENT_PREFIXES))
  ) {
    return path;
  }
  return `/w/${encodeURIComponent(workspaceId)}${path}`;
}
