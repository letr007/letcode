import { createEffect, createSignal, onCleanup, type JSX } from "solid-js";

export function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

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
  const [style, setStyle] = createSignal<JSX.CSSProperties>({
    width: "0px",
    height: "0px",
    opacity: 0,
    transform: "translate3d(0px, 0px, 0px)",
  });
  const [instant, setInstant] = createSignal(true);
  let visible = false;

  const measure = (snap: boolean) => {
    const container = options.container();
    const key = options.activeKey();
    if (!container || !key) {
      visible = false;
      setStyle((prev) => ({ ...prev, opacity: 0 }));
      return;
    }
    const items = container.querySelectorAll<HTMLElement>("[data-nav-key]");
    let target: HTMLElement | undefined;
    for (const item of items) {
      if (item.dataset.navKey === key) {
        target = item;
        break;
      }
    }
    if (!target || !target.offsetWidth || !target.offsetHeight) {
      visible = false;
      setStyle((prev) => ({ ...prev, opacity: 0 }));
      return;
    }
    const shouldSnap = snap || !visible;
    setInstant(shouldSnap);
    setStyle({
      width: `${target.offsetWidth}px`,
      height: `${target.offsetHeight}px`,
      opacity: 1,
      transform: `translate3d(${target.offsetLeft}px, ${target.offsetTop}px, 0)`,
    });
    if (shouldSnap) {
      requestAnimationFrame(() => setInstant(false));
    }
    visible = true;
  };

  createEffect(() => {
    const isOpen = options.open();
    const key = options.activeKey();
    const count = options.itemCount();
    void count;
    if (!isOpen) {
      visible = false;
      setInstant(true);
      setStyle({
        width: "0px",
        height: "0px",
        opacity: 0,
        transform: "translate3d(0px, 0px, 0px)",
      });
      return;
    }
    if (!key) {
      visible = false;
      setStyle((prev) => ({ ...prev, opacity: 0 }));
      return;
    }
    let observer: ResizeObserver | undefined;
    const frame = requestAnimationFrame(() => {
      measure(false);
      const container = options.container();
      if (container && typeof ResizeObserver !== "undefined") {
        observer = new ResizeObserver(() => measure(true));
        observer.observe(container);
      }
    });
    onCleanup(() => {
      cancelAnimationFrame(frame);
      observer?.disconnect();
    });
  });

  return { style, instant };
}
