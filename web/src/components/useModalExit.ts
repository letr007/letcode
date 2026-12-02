import { createEffect, createSignal, onCleanup } from "solid-js";

export function useModalExit(open: () => boolean, duration = 200) {
  const [mounted, setMounted] = createSignal(open());
  const [closing, setClosing] = createSignal(false);
  let timer: number | undefined;

  createEffect(() => {
    window.clearTimeout(timer);
    if (open()) {
      setClosing(false);
      setMounted(true);
      return;
    }
    if (!mounted()) return;
    setClosing(true);
    timer = window.setTimeout(() => {
      setClosing(false);
      setMounted(false);
    }, duration);
  });

  onCleanup(() => window.clearTimeout(timer));
  return { mounted, closing };
}
