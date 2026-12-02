export interface CommandOrigin {
  left: number;
  top: number;
  width: number;
  height: number;
}

let pending: CommandOrigin | null = null;

export function setCommandOrigin(rect: DOMRect | null) {
  pending = rect
    ? { left: rect.left, top: rect.top, width: rect.width, height: rect.height }
    : null;
}

export function takeCommandOrigin(): CommandOrigin | null {
  const origin = pending;
  pending = null;
  return origin;
}
