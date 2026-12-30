import { scopedPath } from "./scope";

export function workspaceImageUrl(source: string): string | null {
  if (!source || /^(?:[a-z][\w+.-]*:|\/|#|\?)/i.test(source)) return null;
  let path: string;
  try {
    path = decodeURIComponent(source.split(/[?#]/, 1)[0]);
  } catch {
    return null;
  }
  if (!/\.(png|jpe?g|gif|webp|svg)$/i.test(path) || /[:\\\x00-\x1f\x7f]/.test(path)) return null;
  const segments = path.split("/");
  if (segments.includes("..") || segments.includes("")) return null;
  const relative = segments.filter(part => part !== ".").join("/");
  return scopedPath(`/v1/workspace-image?path=${encodeURIComponent(relative)}`);
}

export function scopedImageSet(srcset: string): string {
  // A comma inside a URL (notably a data URL) is not a candidate separator.
  return srcset.replace(/((?:^|,)\s*)(\S+?)(?=,?(?:\s|$))/g, (_, prefix: string, url: string) => {
    const scoped = url.startsWith("/v1/") ? scopedPath(url) : workspaceImageUrl(url);
    return prefix + (scoped ?? url);
  });
}
