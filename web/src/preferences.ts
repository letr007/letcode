import { createSignal } from "solid-js";

export type ThoughtsDisplayMode = "compact" | "titles" | "scroll" | "full";
export type ToolsDisplayMode = "compact" | "inline" | "detailed";
export type DiffDisplayMode = "compact" | "standard" | "full";

const THOUGHTS_KEY = "letcode.thoughtsMode";
const TOOLS_KEY = "letcode.toolsMode";
const DIFF_KEY = "letcode.diffMode";

function readThoughtsMode(): ThoughtsDisplayMode {
  try {
    const saved = window.localStorage.getItem(THOUGHTS_KEY);
    if (saved === "compact" || saved === "titles" || saved === "scroll" || saved === "full") {
      return saved;
    }
    if (saved === "expand") {
      return "full";
    }
  } catch {
  }
  return "compact";
}

function readToolsMode(): ToolsDisplayMode {
  try {
    const saved = window.localStorage.getItem(TOOLS_KEY);
    if (saved === "compact" || saved === "inline" || saved === "detailed") {
      return saved;
    }
    if (saved === "expanded") {
      return "detailed";
    }
  } catch {
  }
  return "compact";
}

function readDiffMode(): DiffDisplayMode {
  try {
    const saved = window.localStorage.getItem(DIFF_KEY);
    if (saved === "compact" || saved === "standard" || saved === "full") {
      return saved;
    }
  } catch {
  }
  return "standard";
}

const [thoughtsMode, setThoughtsModeSignal] = createSignal<ThoughtsDisplayMode>(readThoughtsMode());
const [toolsMode, setToolsModeSignal] = createSignal<ToolsDisplayMode>(readToolsMode());
const [diffMode, setDiffModeSignal] = createSignal<DiffDisplayMode>(readDiffMode());

export { diffMode, thoughtsMode, toolsMode };

export function setThoughtsMode(next: ThoughtsDisplayMode): void {
  setThoughtsModeSignal(next);
  try {
    window.localStorage.setItem(THOUGHTS_KEY, next);
  } catch {
  }
}

export function setToolsMode(next: ToolsDisplayMode): void {
  setToolsModeSignal(next);
  try {
    window.localStorage.setItem(TOOLS_KEY, next);
  } catch {
  }
}

export function setDiffMode(next: DiffDisplayMode): void {
  setDiffModeSignal(next);
  try {
    window.localStorage.setItem(DIFF_KEY, next);
  } catch {
  }
}
