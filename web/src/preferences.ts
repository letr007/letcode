import { createSignal } from "solid-js";

export type ProcessDisplayMode = "result" | "compact" | "standard" | "full";
export type DiffDisplayMode = "compact" | "standard" | "full";

const PROCESS_KEY = "letcode.processMode";
const LEGACY_THOUGHTS_KEY = "letcode.thoughtsMode";
const LEGACY_TOOLS_KEY = "letcode.toolsMode";
const DIFF_KEY = "letcode.diffMode";

function readProcessMode(): ProcessDisplayMode {
  try {
    const saved = window.localStorage.getItem(PROCESS_KEY);
    if (
      saved === "result" ||
      saved === "compact" ||
      saved === "standard" ||
      saved === "full"
    ) {
      return saved;
    }
    const legacyThoughts = window.localStorage.getItem(LEGACY_THOUGHTS_KEY);
    const legacyTools = window.localStorage.getItem(LEGACY_TOOLS_KEY);
    if (legacyThoughts === "result" || legacyTools === "result") {
      return "result";
    }
    if (
      legacyThoughts === "full" ||
      legacyThoughts === "expand" ||
      legacyTools === "detailed" ||
      legacyTools === "expanded"
    ) {
      return "full";
    }
    if (
      legacyThoughts === "titles" ||
      legacyThoughts === "scroll" ||
      legacyTools === "inline"
    ) {
      return "standard";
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

const [processMode, setProcessModeSignal] = createSignal<ProcessDisplayMode>(readProcessMode());
const [diffMode, setDiffModeSignal] = createSignal<DiffDisplayMode>(readDiffMode());

export { diffMode, processMode };

export function setProcessMode(next: ProcessDisplayMode): void {
  setProcessModeSignal(next);
  try {
    window.localStorage.setItem(PROCESS_KEY, next);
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
