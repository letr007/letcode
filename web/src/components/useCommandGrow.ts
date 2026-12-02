import { createEffect, onCleanup } from "solid-js";
import { takeCommandOrigin, type CommandOrigin } from "./commandOrigin";

const OPEN_MS = 260;
const CLOSE_MS = 180;

export function useCommandGrow(
  open: () => boolean,
  panel: () => HTMLElement | undefined,
) {
  let origin: CommandOrigin | null = null;
  let grown = false;

  const reduced = () =>
    matchMedia("(prefers-reduced-motion: reduce)").matches;

  createEffect(() => {
    if (open()) {
      let attempts = 0;
      const grow = () => {
        const target = panel();
        if (!target || !target.isConnected) {
          if (attempts++ < 20) requestAnimationFrame(grow);
          return;
        }
        const next = takeCommandOrigin();
        if (next) origin = next;
        if (!origin) return;
        if (reduced()) {
          target.dataset.grow = "";
          return;
        }
        const to = target.getBoundingClientRect();
        if (!to.width || !to.height || !origin.width || !origin.height) return;
        target.dataset.grow = "";
        target.style.transformOrigin = "top left";
        target.style.transition = "none";
        target.style.transform = `translate(${origin.left - to.left}px, ${origin.top - to.top}px) scale(${origin.width / to.width}, ${origin.height / to.height})`;
        void target.offsetWidth;
        requestAnimationFrame(() => {
          target.style.transition = `transform ${OPEN_MS}ms cubic-bezier(.32,.72,0,1)`;
          target.style.transform = "none";
          grown = true;
        });
      };
      queueMicrotask(grow);
      return;
    }

    if (!grown) return;
    grown = false;
    const target = panel();
    if (!target || !origin) return;
    if (reduced()) {
      target.style.transform = "";
      target.style.transition = "";
      return;
    }
    const now = target.getBoundingClientRect();
    if (!now.width || !now.height) return;
    target.style.transition = `transform ${CLOSE_MS}ms cubic-bezier(.32,.72,0,1)`;
    target.style.transform = `translate(${origin.left - now.left}px, ${origin.top - now.top}px) scale(${origin.width / now.width}, ${origin.height / now.height})`;
  });

  onCleanup(() => {
    origin = null;
    grown = false;
  });
}
