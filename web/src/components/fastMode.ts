import type { ConfigSnapshotResponse } from "../types";

export type FastModeTier = "fast" | "ultrafast";

export interface ParsedModelRoute {
  provider: string;
  model: string;
}

export function parseModelRoute(route: string): ParsedModelRoute | null {
  const separator = route.indexOf("/");
  if (separator <= 0) return null;
  const provider = route.slice(0, separator).trim();
  const model = route.slice(separator + 1).trim();
  return provider && model ? { provider, model } : null;
}

export function resolveFastModes(
  config: ConfigSnapshotResponse | null | undefined,
  route: string,
): FastModeTier[] {
  const parsed = parseModelRoute(route);
  if (!parsed || !config) return [];
  const provider = config.providers.find((item) => item.name === parsed.provider);
  const model = provider?.models.find((item) => item.id === parsed.model);
  const modes = model?.resolved?.fast_modes;
  if (!Array.isArray(modes)) return [];
  return modes.filter(
    (mode): mode is FastModeTier => mode === "fast" || mode === "ultrafast",
  );
}
