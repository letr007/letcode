import { onCleanup } from "solid-js";

const curve = "cubic-bezier(.32,.72,0,1)";

export function afterDisclosure(panel: HTMLElement, done: () => void) {
  requestAnimationFrame(() => {
    if (!panel.isConnected) return;
    void Promise.allSettled(panel.getAnimations().map(a => a.finished)).then(() => {
      if (panel.isConnected && !panel.getAnimations().length) done();
    });
  });
}

export function animateParentHeight(inner: HTMLElement) {
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let last = -1;
  let motion: Animation | undefined;

  const natural = (outer: HTMLElement) => {
    const style = getComputedStyle(outer);
    const chrome =
      parseFloat(style.paddingTop) +
      parseFloat(style.paddingBottom) +
      parseFloat(style.borderTopWidth) +
      parseFloat(style.borderBottomWidth);
    const max = parseFloat(style.maxHeight);
    const height = inner.offsetHeight + chrome;
    return Number.isNaN(max) ? height : Math.min(height, max);
  };

  const observer = new ResizeObserver(() => {
    const outer = inner.parentElement;
    if (!outer) return;
    const to = natural(outer);
    if (last < 0 || reduced.matches) {
      last = to;
      return;
    }
    if (Math.abs(to - last) < 1) return;
    const from = motion ? outer.offsetHeight : last;
    motion?.cancel();
    last = to;
    const next = outer.animate([{ height: `${from}px` }, { height: `${to}px` }], {
      duration: matchMedia("(pointer: coarse)").matches ? 340 : 240,
      easing: curve,
    });
    motion = next;
    next.onfinish = () => {
      if (motion === next) motion = undefined;
    };
  });
  observer.observe(inner);
  onCleanup(() => {
    observer.disconnect();
    motion?.cancel();
  });
}
