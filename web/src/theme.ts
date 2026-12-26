import { batch, createSignal, onCleanup } from "solid-js";

type ResolvedTheme = "dark" | "light";
export type ThemeMode = ResolvedTheme | "system";
type ThemeClick = MouseEvent & { currentTarget: HTMLElement };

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
const [resolvedTheme, setResolvedTheme] = createSignal<ResolvedTheme>("dark");
let reveal: { mode: ThemeMode; transition: ViewTransition } | undefined;

export { theme, resolvedTheme };

function resolveTheme(mode: ThemeMode): ResolvedTheme {
  if (mode !== "system") return mode;
  return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

function applyTheme(mode: ThemeMode): void {
  const resolved = resolveTheme(mode);
  const root = document.documentElement;
  root.dataset.theme = resolved;
  root.classList.toggle("dark", resolved === "dark");
  document.querySelector('meta[name="theme-color"]')
    ?.setAttribute("content", resolved === "dark" ? "#101510" : "#f4f6ef");
  batch(() => {
    setThemeSignal(mode);
    setResolvedTheme(resolved);
  });
}

function commitTheme(mode: ThemeMode): void {
  applyTheme(mode);
  try {
    window.localStorage.setItem(STORAGE_KEY, mode);
  } catch {
    // Ignore storage access errors
  }
}

function clearReveal(root: HTMLElement): void {
  reveal = undefined;
  delete root.dataset.themeReveal;
  root.style.removeProperty("--theme-reveal-origin");
  root.style.removeProperty("--theme-reveal-radius");
}

export function setTheme(next: ThemeMode, click?: ThemeClick): void {
  if (next === (reveal?.mode ?? theme())) return;
  const root = document.documentElement;
  if (reveal) {
    reveal.transition.skipTransition();
    clearReveal(root);
  }
  const resolved = resolveTheme(next);
  if (
    !click ||
    resolved === resolvedTheme() ||
    !document.startViewTransition ||
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  ) {
    commitTheme(next);
    return;
  }

  let { clientX: x, clientY: y } = click;
  if (click.detail === 0) {
    const rect = click.currentTarget.getBoundingClientRect();
    x = rect.left + rect.width / 2;
    y = rect.top + rect.height / 2;
  }
  const radius = Math.ceil(Math.hypot(
    Math.max(x, window.innerWidth - x),
    Math.max(y, window.innerHeight - y),
  ));
  root.style.setProperty("--theme-reveal-origin", `${x}px ${y}px`);
  root.style.setProperty("--theme-reveal-radius", `${radius}px`);
  root.dataset.themeReveal = resolved === "dark" ? "expand" : "contract";

  const transition = document.startViewTransition(() => {
    if (reveal?.transition === transition) commitTheme(next);
  });
  reveal = { mode: next, transition };
  const finish = () => {
    if (reveal?.transition === transition) clearReveal(root);
  };
  void transition.ready.catch(() => {});
  void transition.finished.then(finish, finish);
}

export function toggleTheme(click: ThemeClick): void {
  setTheme(resolveTheme(reveal?.mode ?? theme()) === "dark" ? "light" : "dark", click);
}

export function initTheme(): void {
  applyTheme(theme());
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const syncSystemTheme = () => {
    if (theme() === "system") applyTheme("system");
  };
  media.addEventListener("change", syncSystemTheme);
  onCleanup(() => media.removeEventListener("change", syncSystemTheme));
}
