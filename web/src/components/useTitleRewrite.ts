import { type Accessor, createEffect, createSignal, on, onCleanup } from "solid-js";
import { splitGraphemes } from "./streamText";

export function useTitleRewrite(
  sessionId: Accessor<string | null | undefined>,
  title: Accessor<string | null | undefined>,
): { text: Accessor<string>; active: Accessor<boolean> } {
  const [text, setText] = createSignal(title() ?? "");
  const [active, setActive] = createSignal(false);

  createEffect(on([sessionId, title], ([id, value], previous) => {
    const next = value ?? "";
    if (!previous || id !== previous[0] || !previous[1] || !next || text() === next ||
        window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setText(next);
      setActive(false);
      return;
    }

    const from = splitGraphemes(text());
    const to = splitGraphemes(next);
    const eraseMs = Math.min(320, from.length * 18);
    const typeMs = Math.min(700, to.length * 28);
    const typeAt = eraseMs + 140;
    let startedAt: number | undefined;
    let frame: number;
    setActive(true);

    const draw = (now: number) => {
      startedAt ??= now;
      const elapsed = now - startedAt;
      if (elapsed < eraseMs) {
        setText(from.slice(0, Math.ceil(from.length * (1 - elapsed / eraseMs))).join(""));
      } else if (elapsed < typeAt) {
        setText("");
      } else {
        const count = Math.min(to.length, Math.floor(to.length * (elapsed - typeAt) / typeMs));
        setText(to.slice(0, count).join(""));
        if (count === to.length) {
          setActive(false);
          return;
        }
      }
      frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    onCleanup(() => cancelAnimationFrame(frame));
  }));

  return { text, active };
}
