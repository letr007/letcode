import { createSignal, onCleanup, type JSX } from "solid-js";

type TabVariant = "vertical" | "horizontal" | "segment";

interface TabGeometry {
  x: number;
  y: number;
  width: number;
  height: number;
}

interface TabFrame extends TabGeometry {
  scaleX: number;
  scaleY: number;
}

export const TAB_MOTION = {
  vertical: 280,
  horizontal: 420,
  segment: 200,
  keyboard: 180,
  reduced: 150,
} as const;

export function prefersReducedMotion(): boolean {
  return (
    typeof window !== "undefined" &&
    window.matchMedia("(prefers-reduced-motion: reduce)").matches
  );
}

function easeInOutCubic(p: number): number {
  return p < 0.5 ? 4 * p * p * p : 1 - Math.pow(-2 * p + 2, 3) / 2;
}

export function createTabIndicator(options: {
  variant: TabVariant | (() => TabVariant);
  activeIndex: () => number;
  button: (index: number) => HTMLElement | undefined;
  container: () => HTMLElement | undefined;
}) {
  const variant = () => typeof options.variant === "function" ? options.variant() : options.variant;
  const [style, setStyle] = createSignal<JSX.CSSProperties>({
    width: "0px",
    height: "0px",
    opacity: 0,
    transform: "translate3d(0px, 0px, 0px) scale(1, 1)",
  });

  let frame: TabFrame = { x: 0, y: 0, width: 0, height: 0, scaleX: 1, scaleY: 1 };
  let opacity = 0;
  let visible = false;
  let raf = 0;
  let observer: ResizeObserver | undefined;
  let move: {
    from: TabFrame;
    to: TabFrame;
    start: number;
    duration: number;
    stretch: number;
  } | null = null;
  let fade: { from: number; to: number; start: number; duration: number } | null = null;

  const paint = () => {
    setStyle({
      width: `${frame.width}px`,
      height: `${frame.height}px`,
      opacity,
      transform: `translate3d(${frame.x}px, ${frame.y}px, 0) scale(${frame.scaleX}, ${frame.scaleY})`,
    });
  };

  const measure = (): TabGeometry | null => {
    const button = options.button(options.activeIndex());
    if (!button) return null;
    const width = button.offsetWidth;
    const height = button.offsetHeight;
    if (!width || !height) return null;
    return { x: button.offsetLeft, y: button.offsetTop, width, height };
  };

  const tick = (now: number) => {
    if (move) {
      const progress = Math.min(1, (now - move.start) / move.duration);
      const eased = easeInOutCubic(progress);
      const bump = Math.sin(Math.PI * progress) * move.stretch;
      const scaleX = move.from.scaleX + (move.to.scaleX - move.from.scaleX) * eased;
      const scaleY = move.from.scaleY + (move.to.scaleY - move.from.scaleY) * eased;
      const alongX = variant() !== "vertical";
      frame = {
        x: move.from.x + (move.to.x - move.from.x) * eased,
        y: move.from.y + (move.to.y - move.from.y) * eased,
        width: move.to.width,
        height: move.to.height,
        scaleX: scaleX * (alongX ? 1 + bump : 1),
        scaleY: scaleY * (alongX ? 1 : 1 + bump),
      };
      if (progress >= 1) move = null;
    }
    if (fade) {
      const progress = Math.min(1, (now - fade.start) / fade.duration);
      opacity = fade.from + (fade.to - fade.from) * progress;
      if (progress >= 1) fade = null;
    }
    paint();
    raf = move || fade ? requestAnimationFrame(tick) : 0;
  };

  const start = () => {
    if (!raf) raf = requestAnimationFrame(tick);
  };

  const sync = (opts: { instant?: boolean; fast?: boolean } = {}) => {
    const target = measure();
    if (!target) return;

    if (opts.instant) {
      if (raf) cancelAnimationFrame(raf);
      raf = 0;
      move = null;
      fade = null;
      frame = { ...target, scaleX: 1, scaleY: 1 };
      opacity = 1;
      visible = true;
      paint();
      return;
    }

    if (!visible) {
      frame = { ...target, scaleX: 1, scaleY: 1 };
      visible = true;
      move = null;
      opacity = 0;
      fade = { from: 0, to: 1, start: performance.now(), duration: TAB_MOTION.reduced };
      paint();
      start();
      return;
    }

    if (prefersReducedMotion()) {
      move = null;
      frame = { ...target, scaleX: 1, scaleY: 1 };
      opacity = 0;
      fade = { from: 0, to: 1, start: performance.now(), duration: TAB_MOTION.reduced };
      paint();
      start();
      return;
    }

    const visualWidth = frame.width * frame.scaleX;
    const visualHeight = frame.height * frame.scaleY;
    const distance =
      variant() === "vertical" ? Math.abs(target.y - frame.y) : Math.abs(target.x - frame.x);
    const axisSize = variant() === "vertical" ? target.height : target.width;
    const stretch = Math.min(0.2, (distance / Math.max(1, axisSize)) * 0.16);
    const from: TabFrame = {
      x: frame.x,
      y: frame.y,
      width: target.width,
      height: target.height,
      scaleX: visualWidth / target.width,
      scaleY: visualHeight / target.height,
    };
    const to: TabFrame = { ...target, scaleX: 1, scaleY: 1 };

    frame = from;
    opacity = 1;
    fade = null;
    move = {
      from,
      to,
      start: performance.now(),
      duration: opts.fast ? TAB_MOTION.keyboard : TAB_MOTION[variant()],
      stretch,
    };
    paint();
    start();
  };

  const attach = () => {
    observer?.disconnect();
    observer = new ResizeObserver(() => sync({ instant: true }));
    const container = options.container();
    if (container) {
      observer.observe(container);
      for (const button of container.querySelectorAll("button")) observer.observe(button);
    }
    sync({ instant: true });
  };

  const reset = () => {
    observer?.disconnect();
    observer = undefined;
    if (raf) cancelAnimationFrame(raf);
    raf = 0;
    move = null;
    fade = null;
    visible = false;
    opacity = 0;
    frame = { x: 0, y: 0, width: 0, height: 0, scaleX: 1, scaleY: 1 };
    paint();
  };

  onCleanup(reset);
  return { style, sync, attach, reset };
}
