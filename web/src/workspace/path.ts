export interface PathSegment {
  label: string;
  path: string;
}

function separatorOf(path: string): "\\" | "/" {
  return path.includes("\\") && !path.includes("/") ? "\\" : "/";
}

export function compactWorkspacePath(path: string, maxSegments = 3): string {
  const trimmed = path.trim();
  if (!trimmed) return "";

  const sep = separatorOf(trimmed);
  const unixHome = trimmed.match(/^\/(?:Users|home)\/[^/]+(\/.*)?$/);
  if (unixHome) {
    const rest = unixHome[1] ?? "";
    const normalized = rest ? `~${rest}` : "~";
    const parts = normalized.split("/").filter(Boolean);
    if (parts.length <= maxSegments + 1) return normalized;
    return `…/${parts.slice(-maxSegments).join("/")}`;
  }

  const normalized = trimmed.replace(/[\\/]+$/, "");
  if (!normalized) return sep;
  const parts = normalized.split(/[\\/]+/).filter(Boolean);
  if (parts.length <= maxSegments) return trimmed;
  return `…${sep}${parts.slice(-maxSegments).join(sep)}`;
}

export function splitPathSegments(path: string): PathSegment[] {
  const trimmed = path.trim();
  if (!trimmed) return [];

  if (/^[a-zA-Z]:[\\/]/.test(trimmed) || /^[a-zA-Z]:$/.test(trimmed)) {
    const sep = separatorOf(trimmed);
    const drive = trimmed.slice(0, 2);
    const rest = trimmed.slice(2).split(/[\\/]+/).filter(Boolean);
    const segments: PathSegment[] = [{ label: `${drive}${sep}`, path: `${drive}${sep}` }];
    let current = `${drive}${sep}`;
    for (const part of rest) {
      current = current.endsWith(sep) ? `${current}${part}` : `${current}${sep}${part}`;
      segments.push({ label: part, path: current });
    }
    return segments;
  }

  if (trimmed.startsWith("/")) {
    const parts = trimmed.split("/").filter(Boolean);
    const segments: PathSegment[] = [{ label: "/", path: "/" }];
    let current = "";
    for (const part of parts) {
      current = `${current}/${part}`;
      segments.push({ label: part, path: current });
    }
    return segments;
  }

  const sep = separatorOf(trimmed);
  const parts = trimmed.split(/[\\/]+/).filter(Boolean);
  const segments: PathSegment[] = [];
  let current = "";
  for (const part of parts) {
    current = current ? `${current}${sep}${part}` : part;
    segments.push({ label: part, path: current });
  }
  return segments;
}
