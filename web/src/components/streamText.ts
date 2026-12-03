import { createSignal } from "solid-js";

const BASE_GRAPHEMES_PER_SECOND = 110;
const MAX_GRAPHEMES_PER_SECOND = 1200;
const ACCELERATION_PER_BACKLOG = 2.2;
const MAX_FRAME_SECONDS = 0.25;
const REDUCED_MOTION_QUERY = "(prefers-reduced-motion: reduce)";

interface StreamEntry {
  full: string;
  graphemeEnds: number[];
  shownGraphemes: number;
  shownEnd: number;
  carry: number;
}

const entries = new Map<string, StreamEntry>();
const [revision, setRevision] = createSignal(0);
export const streamRevision = revision;

const segmenter =
  typeof Intl !== "undefined" && "Segmenter" in Intl
    ? new Intl.Segmenter(undefined, { granularity: "grapheme" })
    : null;

let frameHandle: number | null = null;
let lastFrameAt = 0;

export function splitGraphemes(text: string): string[] {
  if (segmenter) {
    const segments: string[] = [];
    for (const part of segmenter.segment(text)) {
      segments.push(part.segment);
    }
    return segments;
  }
  return Array.from(text);
}

function graphemeEnds(text: string): number[] {
  const ends: number[] = [];
  if (segmenter) {
    for (const part of segmenter.segment(text)) {
      ends.push(part.index + part.segment.length);
    }
    return ends;
  }
  for (let index = 0; index < text.length; ) {
    const code = text.codePointAt(index) ?? 0;
    index += code > 0xffff ? 2 : 1;
    ends.push(index);
  }
  return ends;
}

function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" && window.matchMedia(REDUCED_MOTION_QUERY).matches
  );
}

function shownAtLength(ends: number[], length: number): number {
  let count = 0;
  while (count < ends.length && (count === 0 ? 0 : ends[count - 1]) < length) {
    count += 1;
  }
  return count;
}

function createEntry(full: string, startLength: number): StreamEntry {
  const ends = graphemeEnds(full);
  const shownGraphemes = Math.min(shownAtLength(ends, startLength), ends.length);
  return {
    full,
    graphemeEnds: ends,
    shownGraphemes,
    shownEnd: shownGraphemes === 0 ? 0 : ends[shownGraphemes - 1],
    carry: 0,
  };
}

function syncEntry(entry: StreamEntry, full: string): void {
  if (entry.full === full) return;
  entry.full = full;
  entry.graphemeEnds = graphemeEnds(full);
  entry.shownGraphemes = Math.min(entry.shownGraphemes, entry.graphemeEnds.length);
  entry.shownEnd =
    entry.shownGraphemes === 0 ? 0 : entry.graphemeEnds[entry.shownGraphemes - 1];
}

function markDrained(key: string, entry: StreamEntry): void {
  if (entry.shownEnd < entry.full.length) return;
  entries.delete(key);
}

export function ingestStreamText(key: string, full: string, previousLength: number): void {
  let entry = entries.get(key);
  if (!entry) {
    if (previousLength >= full.length) return;
    entry = createEntry(full, previousLength);
    entries.set(key, entry);
  } else {
    syncEntry(entry, full);
  }

  if (prefersReducedMotion() && entry.shownEnd < entry.full.length) {
    entry.shownGraphemes = entry.graphemeEnds.length;
    entry.shownEnd = entry.full.length;
    markDrained(key, entry);
    return;
  }

  if (entry.shownEnd < entry.full.length) {
    schedule();
  }
}

function advanceEntry(entry: StreamEntry, budget: number): boolean {
  const target = Math.min(entry.graphemeEnds.length, entry.shownGraphemes + budget);
  if (target <= entry.shownGraphemes) return false;
  entry.shownGraphemes = target;
  entry.shownEnd = entry.graphemeEnds[target - 1];
  return true;
}

function frameRate(backlog: number): number {
  return Math.min(
    MAX_GRAPHEMES_PER_SECOND,
    BASE_GRAPHEMES_PER_SECOND + backlog * ACCELERATION_PER_BACKLOG,
  );
}

function step(now: number): void {
  frameHandle = null;
  const dt =
    lastFrameAt === 0 ? 1 / 60 : Math.min(MAX_FRAME_SECONDS, (now - lastFrameAt) / 1000);
  lastFrameAt = now;

  const reducedMotion = prefersReducedMotion();
  let changed = false;
  let pending = false;
  for (const [key, entry] of entries) {
    const backlog = entry.graphemeEnds.length - entry.shownGraphemes;
    if (backlog <= 0 || reducedMotion) {
      entry.shownEnd = entry.full.length;
      markDrained(key, entry);
      changed = true;
      continue;
    }

    entry.carry += frameRate(backlog) * dt;
    const whole = Math.floor(entry.carry);
    if (whole > 0) {
      entry.carry -= whole;
      if (advanceEntry(entry, whole)) changed = true;
    }

    if (entry.shownGraphemes >= entry.graphemeEnds.length) {
      entry.shownEnd = entry.full.length;
      markDrained(key, entry);
      changed = true;
    } else {
      pending = true;
    }
  }

  if (changed) {
    setRevision((value) => value + 1);
  }
  if (pending) {
    schedule();
  } else {
    lastFrameAt = 0;
  }
}

function schedule(): void {
  if (frameHandle !== null || typeof requestAnimationFrame === "undefined") return;
  frameHandle = requestAnimationFrame(step);
}

export interface StreamTextView {
  text: string;
  pending: boolean;
}

export function streamTextView(key: string, full: string): StreamTextView {
  const entry = entries.get(key);
  if (!entry) {
    return { text: full, pending: false };
  }
  return {
    text: entry.shownEnd === 0 ? "" : entry.full.slice(0, entry.shownEnd),
    pending: entry.shownEnd < entry.full.length,
  };
}

export function resetStreamText(): void {
  if (frameHandle !== null) {
    cancelAnimationFrame(frameHandle);
    frameHandle = null;
  }
  entries.clear();
  lastFrameAt = 0;
  setRevision((value) => value + 1);
}
