import { createEffect, createSignal } from "solid-js";

export type ThemeMode = "dark" | "light" | "system";

const STORAGE_KEY = "letcode.theme";

function readInitialTheme(): ThemeMode {
  try {
    const saved = window.localStorage.getItem(STORAGE_KEY);
    if (saved === "dark" || saved === "light" || saved === "system") {
      return saved;
    }
  } catch {
    // Ignore storage access errors
  }
  return "dark";
}

const [theme, setThemeSignal] = createSignal<ThemeMode>(readInitialTheme());

export { theme };

export function setTheme(next: ThemeMode): void {
  setThemeSignal(next);
  try {
    window.localStorage.setItem(STORAGE_KEY, next);
  } catch {
    // Ignore storage access errors
  }
}

function applyResolvedTheme(mode: ThemeMode): void {
  const prefersDark =
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-color-scheme: dark)").matches;
  const resolved = mode === "system" ? (prefersDark ? "dark" : "light") : mode;
  const root = document.documentElement;
  root.dataset.theme = resolved;
  root.classList.toggle("dark", resolved === "dark");
  const meta = document.querySelector('meta[name="theme-color"]');
  if (meta) {
    meta.setAttribute("content", resolved === "dark" ? "#0b0b0b" : "#f5f5f5");
  }
}

export function initTheme(): void {
  createEffect(() => {
    applyResolvedTheme(theme());
  });
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  media.addEventListener("change", () => {
    if (theme() === "system") {
      applyResolvedTheme("system");
    }
  });
}
