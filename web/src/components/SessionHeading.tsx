import { createEffect, createSignal, onCleanup, onMount } from "solid-js";
import { store } from "../store";
import { SessionTitle } from "./SessionTitle";

interface SessionTitleCapture {
  sessionId: string;
  title: string;
  rect: DOMRect;
  fontSize: number;
  keyboard: boolean;
}

const [selection, setSelection] = createSignal<SessionTitleCapture | null>(null);
export const captureSessionTitleTransition = setSelection;

export function SessionHeading() {
  let heading!: HTMLHeadingElement;
  let flight: Animation | undefined;
  let launched: SessionTitleCapture | null = null;
  const workspaceName = () =>
    store.snapshot?.workspace_name ||
    store.workspaces.find((item) => item.id === store.activeWorkspaceId)?.name ||
    "letcode";
  const title = () => store.snapshot?.session.title || workspaceName();
  const requested = () => {
    const change = store.sessionTransition;
    const pick = selection();
    return change?.kind === "switch" && change.sessionId === pick?.sessionId ? pick : null;
  };
  const displayed = () => requested()?.title || store.snapshot?.session.title;
  const cancel = () => { flight?.cancel(); flight = undefined; heading?.style.removeProperty("z-index"); };

  createEffect(() => {
    const pick = selection();
    const pending = requested();
    const confirmed = pick?.sessionId === store.snapshot?.session.id && pick?.title === title();
    // The row is captured just before switchSession publishes the pending session ID.
    queueMicrotask(() => {
      if (!heading?.isConnected || selection() !== pick) return;
      if (!pick || (!requested() && !(pick.sessionId === store.snapshot?.session.id && pick.title === title()))) {
        cancel(); launched = null; setSelection(null); return;
      }
      if (!pending && !confirmed) return;
      if (launched === pick) return;
      cancel(); launched = pick;
      const rect = heading.getBoundingClientRect();
      if (!rect.width || !rect.height) return;
      const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;
      const ms = reduced ? 150 : pick.keyboard ? 190 : matchMedia("(min-width:64rem)").matches ? 320 : 480;
      const scale = pick.fontSize / parseFloat(getComputedStyle(heading).fontSize);
      const x = pick.rect.left - rect.left;
      const y = pick.rect.top + pick.rect.height / 2 - rect.top - rect.height / 2;
      heading.style.zIndex = "55";
      flight = heading.animate(reduced ? [{opacity:.3},{opacity:1}] : [
        {transform:`translate(${x}px,${y}px) scale(${scale})`}, {transform:"none"},
      ], {duration:ms,easing:"cubic-bezier(.32,.72,0,1)"});
      flight.onfinish = () => { heading.style.removeProperty("z-index"); flight = undefined; };
      if (pick.keyboard && (!document.activeElement || document.activeElement === document.body || document.activeElement.closest('aside,[role="dialog"],header'))) heading.focus({preventScroll:true});
    });
  });

  onMount(() => {
    const reset = () => { cancel(); setSelection(null); };
    window.addEventListener("resize", reset);
    window.visualViewport?.addEventListener("resize", reset);
    onCleanup(() => { window.removeEventListener("resize", reset); window.visualViewport?.removeEventListener("resize", reset); reset(); });
  });
  return <h1 ref={heading} tabindex="-1" class="relative origin-left truncate font-mono text-[13px] font-semibold tracking-[-0.01em] text-[var(--text-primary)]">
    <SessionTitle
      sessionId={requested()?.sessionId ?? store.snapshot?.session.id}
      title={displayed()}
      placeholder={workspaceName()}
    />
  </h1>;
}
