import { createEffect, on, onCleanup } from "solid-js";
import { createTabIndicator, prefersReducedMotion } from "./createTabIndicator";

export { prefersReducedMotion } from "./createTabIndicator";

export function animatePanelSwitch(
  element: HTMLElement | undefined,
  direction: number,
  previous?: Animation,
): Animation | undefined {
  previous?.cancel();
  if (!element) return undefined;
  const reduced = prefersReducedMotion();
  const desktop = window.matchMedia("(min-width: 640px)").matches;
  const keyframes: Keyframe[] = reduced
    ? [{ opacity: 0.55 }, { opacity: 1 }]
    : [
        {
          opacity: 0.55,
          transform: desktop
            ? `translateY(${direction * 4}px)`
            : `translateX(${direction * 5}px)`,
        },
        { opacity: 1, transform: "translate(0, 0)" },
      ];
  return element.animate(keyframes, {
    duration: reduced ? 150 : 190,
    easing: "cubic-bezier(0.16, 1, 0.3, 1)",
  });
}

export function useNavIndicator(options: {
  open: () => boolean;
  activeKey: () => string | null;
  container: () => HTMLElement | undefined;
  itemCount: () => number;
}) {
  const items = () => Array.from(
    options.container()?.querySelectorAll<HTMLElement>("[data-nav-key]") ?? [],
  );
  const indicator = createTabIndicator({
    variant: () => window.matchMedia("(min-width: 640px)").matches ? "vertical" : "horizontal",
    activeIndex: () => items().findIndex((item) => item.dataset.navKey === options.activeKey()),
    button: (index) => items()[index],
    container: options.container,
  });

  createEffect(() => {
    const open = options.open();
    const count = options.itemCount();
    if (!open || count === 0) {
      indicator.reset();
      return;
    }
    const frame = requestAnimationFrame(() => indicator.attach());
    onCleanup(() => cancelAnimationFrame(frame));
  });

  createEffect(on(options.activeKey, () => {
    if (options.open()) indicator.sync();
  }, { defer: true }));

  return { style: indicator.style };
}
