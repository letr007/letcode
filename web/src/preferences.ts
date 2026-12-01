import { createSignal } from "solid-js";

export type ThoughtsDisplayMode = "collapse" | "expand" | "hide";
export type ToolsDisplayMode = "compact" | "expanded";

const THOUGHTS_KEY = "letcode.thoughtsMode";
const TOOLS_KEY = "letcode.toolsMode";

function readThoughtsMode(): ThoughtsDisplayMode {
  try {
    const saved = window.localStorage.getItem(THOUGHTS_KEY);
    if (saved === "collapse" || saved === "expand" || saved === "hide") {
      return saved;
    }
  } catch {
  }
  return "collapse";
}

function readToolsMode(): ToolsDisplayMode {
  try {
    const saved = window.localStorage.getItem(TOOLS_KEY);
    if (saved === "compact" || saved === "expanded") {
      return saved;
    }
  } catch {
  }
  return "compact";
}

const [thoughtsMode, setThoughtsModeSignal] = createSignal<ThoughtsDisplayMode>(readThoughtsMode());
const [toolsMode, setToolsModeSignal] = createSignal<ToolsDisplayMode>(readToolsMode());

export { thoughtsMode, toolsMode };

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
