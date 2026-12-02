import { Show, createEffect, createSignal, on, onCleanup, onMount, type JSX } from "solid-js";
import { t } from "../i18n";

interface Props {
  open: boolean;
  keyboard: boolean;
  trigger: () => HTMLElement | undefined;
  onOpenChange: (open: boolean) => void;
  children: (close: () => void) => JSX.Element;
}

const clamp = (p: number) => Math.max(0, Math.min(1, p));

export function MobileSessions(props: Props) {
  const [present, setPresent] = createSignal(false);
  const [contentReady, setContentReady] = createSignal(false);
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const desktop = matchMedia("(min-width: 64rem)");
  let panel!: HTMLDivElement, shade!: HTMLDivElement, content!: HTMLDivElement;
  let version = 0, releaseMs: number | undefined, position = 0;
  let drag: { id: number; x: number; y: number; last: number; time: number; velocity: number; start: number; moving: boolean } | undefined;
  let discardClick = false;

  function paint(p: number, ms: number) {
    position = p;
    const timing = `${ms}ms cubic-bezier(.32,.72,0,1)`;
    panel.style.transition = ms ? `transform ${timing}` : "none";
    panel.style.transform = reduced.matches ? "none" : `translateX(${-100 * (1 - p)}%)`;
    panel.style.opacity = reduced.matches ? String(p) : "1";
    shade.style.transition = `opacity ${timing}`;
    shade.style.opacity = String(p);
    content.style.transition = `opacity ${reduced.matches ? 0 : Math.round(ms * .35)}ms ease ${!reduced.matches && p === 1 && ms ? Math.round(ms * .4) : 0}ms`;
    content.style.opacity = reduced.matches ? "1" : String(clamp((p - .4) / .6));
  }

  function close() { props.onOpenChange(false); }
  function focusTrigger() {
    const active = document.activeElement;
    if (!active || active === document.body || panel?.contains(active)) props.trigger()?.focus({preventScroll:true});
  }
  createEffect(on(() => props.open, open => {
    const id = ++version;
    const fresh = open && !present();
    if (open) setPresent(true);
    const ms = reduced.matches ? 150 : releaseMs ?? (props.keyboard ? 220 : 390);
    releaseMs = undefined;
    if (!open && present()) focusTrigger();
    queueMicrotask(() => {
      if (id !== version || !present() || !panel.isConnected) return;
      if (fresh) {
        paint(0, 0);
        void panel.offsetWidth;
        requestAnimationFrame(() => {
          if (id !== version || !props.open) return;
          paint(1, ms);
          requestAnimationFrame(() => {
            if (id !== version || !props.open) return;
            setContentReady(true);
            requestAnimationFrame(() =>
              content.querySelector<HTMLButtonElement>("button")?.focus({ preventScroll: true }),
            );
          });
        });
        return;
      }
      paint(open ? 1 : 0, ms);
      if (open) content.querySelector<HTMLButtonElement>("button")?.focus({preventScroll:true});
      else void Promise.allSettled(panel.getAnimations().map(a => a.finished)).then(() => {
        if (id === version) { setPresent(false); setContentReady(false); }
      });
    });
  }));

  function pointerDown(e: PointerEvent) {
    if (drag || e.button !== 0 || !e.isPrimary || (e.target as Element).closest('input,textarea,[contenteditable="true"]')) return;
    discardClick = false;
    drag = {id:e.pointerId,x:e.clientX,y:e.clientY,last:e.clientX,time:e.timeStamp,velocity:0,start:position,moving:false};
  }
  function pointerMove(e: PointerEvent) {
    const d = drag;
    if (!d || e.pointerId !== d.id) return;
    const offset = e.clientX - d.x;
    if (!d.moving) {
      if (Math.max(Math.abs(offset), Math.abs(e.clientY-d.y)) < 8) return;
      if (offset >= 0 || Math.abs(offset) < Math.abs(e.clientY-d.y)) { drag = undefined; return; }
      d.moving = true;
      panel.setPointerCapture(e.pointerId);
    }
    d.velocity = (e.clientX-d.last) / Math.max(1, e.timeStamp-d.time); d.last=e.clientX; d.time=e.timeStamp;
    if (!reduced.matches) paint(clamp(d.start + offset / Math.max(1, panel.offsetWidth)), 0);
  }
  function pointerEnd(e: PointerEvent, cancelled: boolean) {
    const d = drag; drag = undefined;
    if (!d?.moving || d.id !== e.pointerId) return;
    discardClick = true;
    const width = Math.max(1, panel.offsetWidth);
    const velocity = e.timeStamp - d.time > 100 ? 0 : d.velocity;
    const p = clamp(d.start + (e.clientX-d.x)/width);
    const target = cancelled || p + velocity*110/width >= .5 ? 1 : 0;
    releaseMs = reduced.matches ? 150 : Math.max(90, 390*Math.abs(target-p)/(1+Math.abs(velocity)));
    paint(target, releaseMs);
    const end = target === 1;
    if (!end) close(); else releaseMs = undefined;
  }

  onMount(() => {
    const settle = () => {
      if (!present()) return;
      if (desktop.matches || !props.open) { ++version; setPresent(false); setContentReady(false); close(); }
      else { drag=undefined; paint(1,0); }
    };
    window.addEventListener("resize",settle);
    reduced.addEventListener("change",settle);
    onCleanup(() => { ++version; window.removeEventListener("resize",settle); reduced.removeEventListener("change",settle); });
  });
  return <Show when={present()}><div class="fixed inset-0 z-40 lg:hidden" style={{"pointer-events":props.open ? "auto" : "none"}}>
    <div ref={shade} class="absolute inset-0 bg-black/55 backdrop-blur-[2px]" onClick={close} />
    <div ref={panel} role="dialog" aria-label={t("app.openSessions")} aria-modal="true" inert={!props.open}
      class="relative h-full w-[280px] max-w-[85vw] [&_.overflow-y-auto]:touch-pan-y overflow-hidden border-r border-[var(--border-subtle)] bg-[var(--bg-sidebar)] shadow-[var(--shadow-elevated)]"
      onKeyDown={e => { if (e.key === "Escape" && !document.querySelector('[data-sessions-overlay]')) { releaseMs=220; close(); } }}
      onPointerDown={pointerDown} onPointerMove={pointerMove} onPointerUp={e => pointerEnd(e,false)} onPointerCancel={e => pointerEnd(e,true)}
      on:click={{ capture: true, handleEvent(e: Event) { if(discardClick) { discardClick=false; e.preventDefault(); e.stopPropagation(); } } }}>
      <div ref={content} class="h-full" style={{"padding-top":"env(safe-area-inset-top)","padding-bottom":"env(safe-area-inset-bottom)"}}>
        <Show when={contentReady()}>{props.children(close)}</Show>
      </div>
    </div>
  </div></Show>;
}
