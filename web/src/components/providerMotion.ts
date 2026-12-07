import { onCleanup } from "solid-js";

const curve = "cubic-bezier(.32,.72,0,1)";
const reduced = () => matchMedia("(prefers-reduced-motion: reduce)").matches;

type Pane = HTMLElement & { startViewTransition?: (update: () => Promise<void>) => ViewTransition };
type Anchor = () => HTMLElement | null | undefined;

/** Only the scrolling pane participates; settings tabs and hit targets stay live. */
export function createProviderMotion(pane: () => Pane | null) {
  let active: ViewTransition | undefined;
  let fallbackFlight: Animation | undefined;
  let lead: HTMLElement | undefined;
  let revision = 0;

  function clear() {
    revision++;
    active?.skipTransition();
    active = undefined;
    fallbackFlight?.cancel();
    fallbackFlight = undefined;
    pane()?.style.removeProperty("--provider-flight");
    lead?.style.removeProperty("view-transition-name");
    lead?.style.removeProperty("transform-origin");
    lead?.style.removeProperty("z-index");
    lead = undefined;
  }

  const reset = () => clear();
  window.addEventListener("resize", reset);
  onCleanup(() => {
    window.removeEventListener("resize", reset);
    clear();
  });

  function flightDuration(share: boolean, keyboard: boolean): number {
    if (!share) return 150;
    if (keyboard) return 205;
    return matchMedia("(max-width: 639px)").matches ? 460 : 310;
  }

  function textScale(beforeSize: number, target: HTMLElement, before: DOMRect, after: DOMRect): number {
    const afterSize = parseFloat(getComputedStyle(target).fontSize);
    if (beforeSize > 0 && afterSize > 0) {
      return beforeSize / afterSize;
    }
    return after.height > 0 ? before.height / after.height : 1;
  }

  function move(from: HTMLElement | null | undefined, update: () => void, to: Anchor, keyboard = false) {
    const scope = pane();
    const interrupted =
      active && scope
        ? getComputedStyle(scope, "::view-transition-group(provider-lead)").transform
        : "none";
    const before = from?.getClientRects().length ? from.getBoundingClientRect() : null;
    const beforeFontSize = from ? parseFloat(getComputedStyle(from).fontSize) : 0;
    clear();

    if (!scope || !from || !before) {
      update();
      return;
    }

    const token = revision;
    const share = !reduced();
    const ms = flightDuration(share, keyboard);

    if (!scope.startViewTransition) {
      update();
      queueMicrotask(() => {
        if (token !== revision) return;
        const target = to();
        if (!target?.isConnected || !target.animate) return;
        const after = target.getBoundingClientRect();
        if (!after.width || !after.height) return;
        lead = target;
        if (!share) {
          fallbackFlight = target.animate([{ opacity: 0.35 }, { opacity: 1 }], {
            duration: ms,
            easing: "ease-out",
          });
        } else {
          const scale = textScale(beforeFontSize, target, before, after);
          target.style.transformOrigin = "0 0";
          target.style.zIndex = "10";
          fallbackFlight = target.animate(
            [
              {
                transform: `translate(${before.left - after.left}px, ${before.top - after.top}px) scale(${scale})`,
              },
              { transform: "none" },
            ],
            { duration: ms, easing: curve },
          );
        }
        fallbackFlight.onfinish = () => {
          if (token !== revision) return;
          target.style.removeProperty("transform-origin");
          target.style.removeProperty("z-index");
          fallbackFlight = undefined;
          lead = undefined;
        };
      });
      return;
    }

    if (share) {
      from.style.viewTransitionName = "provider-lead";
      lead = from;
    }
    scope.style.setProperty("--provider-flight", `${ms}ms`);
    const transition = scope.startViewTransition(async () => {
      if (token !== revision) return;
      from.style.removeProperty("view-transition-name");
      update();
      await Promise.resolve();
      if (token !== revision) return;
      lead = share ? to() ?? undefined : undefined;
      if (lead) lead.style.viewTransitionName = "provider-lead";
    });
    active = transition;

    void transition.ready.then(
      () => {
        if (token !== revision || !lead?.isConnected || reduced()) return;
        const toBox = lead.getBoundingClientRect();
        // Use the browser's scoped snapshot coordinates, interpolating transform rather than layout size.
        const group = scope.getAnimations({ subtree: true }).find((animation) => {
          const effect = animation.effect as KeyframeEffect | null;
          return (
            effect?.pseudoElement === "::view-transition-group(provider-lead)" &&
            effect.getKeyframes().some((frame) => frame.transform)
          );
        });
        const effect = group?.effect as KeyframeEffect | undefined;
        const first = effect?.getKeyframes()[0];
        if (!effect || !first?.transform || !toBox.width || !toBox.height) return;
        const scale = textScale(beforeFontSize, lead, before, toBox);
        const transform =
          interrupted && interrupted !== "none"
            ? interrupted
            : `${first.transform} scale(${scale})`;
        effect.setKeyframes([{ transform }, {}]);
        effect.updateTiming({ easing: curve });
      },
      () => {},
    );

    void transition.finished.then(() => {
      if (token !== revision) return;
      lead?.style.removeProperty("view-transition-name");
      scope.style.removeProperty("--provider-flight");
      lead = undefined;
      active = undefined;
    });
  }

  return { move };
}

export function createDirectoryReflow(root: () => HTMLElement, exits: () => HTMLElement) {
  const running = new Map<HTMLElement, Animation>();
  const stop = () => {
    for (const animation of running.values()) animation.cancel();
    running.clear();
    exits()?.replaceChildren();
  };
  onCleanup(stop);

  function play(
    el: HTMLElement,
    frames: Keyframe[],
    options: KeyframeAnimationOptions,
    remove = false,
  ) {
    const animation = el.animate(frames, options);
    running.set(el, animation);
    animation.onfinish = () => {
      running.delete(el);
      if (remove) el.remove();
    };
  }

  return (update: () => void) => {
    const visible = root().closest("[data-settings-scroll]")?.getBoundingClientRect();
    if (!visible || !root().animate) return update();
    const seen = (rect: DOMRect) => rect.bottom > visible.top - 48 && rect.top < visible.bottom + 48;
    const positions = () => {
      const found = new Map<HTMLElement, DOMRect>();
      for (const el of root().querySelectorAll<HTMLElement>("button > [data-row-content]")) {
        found.set(el, el.getBoundingClientRect());
      }
      return found;
    };

    const first = positions();
    stop();
    update();
    const last = positions();
    const layer = exits().getBoundingClientRect();
    const less = reduced();

    for (const [el, rect] of first) {
      if (el.isConnected || !seen(rect)) continue;
      exits().append(el);
      Object.assign(el.style, {
        position: "absolute",
        left: `${rect.left - layer.left}px`,
        top: `${rect.top - layer.top}px`,
        width: `${rect.width}px`,
      });
      play(
        el,
        [{ opacity: 1 }, { opacity: 0 }],
        { duration: less ? 150 : 75, easing: "ease-out", fill: "both" },
        true,
      );
    }

    let enterIndex = 0;
    for (const [el, rect] of last) {
      const from = first.get(el);
      if (!seen(rect) && !(from && seen(from))) continue;
      if (!from) {
        const delay = less ? 0 : Math.min(enterIndex++, 5) * 25;
        play(
          el,
          less
            ? [{ opacity: 0 }, { opacity: 1 }]
            : [{ opacity: 0 }, { opacity: 0, offset: 0.48 }, { opacity: 1 }],
          { duration: less ? 150 : 210, delay, easing: "ease-in-out", fill: "backwards" },
        );
      } else if (!less && Math.abs(from.top - rect.top) > 0.5) {
        play(
          el,
          [{ transform: `translateY(${from.top - rect.top}px)` }, { transform: "none" }],
          { duration: 210, easing: "ease-in-out" },
        );
      }
    }
  };
}
