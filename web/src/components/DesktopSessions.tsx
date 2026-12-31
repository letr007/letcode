import { Show, createSignal, type JSX } from "solid-js";
import { t } from "../i18n";

const WIDTH_KEY = "letcode.sidebarWidth";
const MIN_WIDTH = 216;
const MAX_WIDTH = 440;

function readWidth() {
  try {
    const width = Number(localStorage.getItem(WIDTH_KEY));
    if (width >= MIN_WIDTH && width <= MAX_WIDTH) return width;
  } catch {
    // Storage may be unavailable.
  }
}

export function DesktopSessions(props: { collapsed: boolean; children: JSX.Element }) {
  const [width, setWidth] = createSignal(readWidth());
  const [drag, setDrag] = createSignal<{ id: number; offset: number; start: number | undefined }>();
  let sidebar!: HTMLElement;

  function save(value: number | undefined) {
    setWidth(value);
    try {
      if (value === undefined) localStorage.removeItem(WIDTH_KEY);
      else localStorage.setItem(WIDTH_KEY, String(value));
    } catch {
      // Keep the in-memory width.
    }
  }

  function clamp(value: number) {
    return Math.max(MIN_WIDTH, Math.min(MAX_WIDTH, Math.round(value)));
  }

  function resizeByKey(event: KeyboardEvent) {
    const step = event.key === "ArrowLeft" ? -8 : event.key === "ArrowRight" ? 8 : 0;
    if (!step) return;
    event.preventDefault();
    save(clamp((width() ?? sidebar.offsetWidth) + step));
  }

  return (
    <>
      <aside
        ref={sidebar}
        id="desktop-sessions"
        inert={props.collapsed}
        style={{ "--spacing-sidebar": width() === undefined ? undefined : `${width()}px` }}
        data-resizing={drag() ? "true" : undefined}
        class={`sidebar-shell hidden shrink-0 overflow-hidden bg-[var(--bg-sidebar)] lg:block ${
          props.collapsed
            ? "w-0 border-r-0 opacity-0"
            : "w-sidebar border-r border-[var(--border-subtle)] opacity-100"
        }`}
      >
        <div class="h-full w-sidebar">{props.children}</div>
      </aside>
      <Show when={!props.collapsed}>
        <div
          role="separator"
          tabIndex={0}
          aria-controls="desktop-sessions"
          aria-orientation="vertical"
          aria-label={t("app.resizeSidebar")}
          aria-valuemin={MIN_WIDTH}
          aria-valuemax={MAX_WIDTH}
          aria-valuenow={width() ?? 248}
          class="sidebar-resizer relative z-10 -mx-1 hidden w-2 shrink-0 cursor-col-resize touch-none select-none lg:block"
          onPointerDown={(event) => {
            if (event.button !== 0 || !event.isPrimary || drag()) return;
            event.preventDefault();
            event.currentTarget.setPointerCapture(event.pointerId);
            setDrag({ id: event.pointerId, offset: event.clientX - sidebar.offsetWidth, start: width() });
          }}
          onPointerMove={(event) => {
            const active = drag();
            if (active?.id === event.pointerId) setWidth(clamp(event.clientX - active.offset));
          }}
          onPointerUp={(event) => {
            const active = drag();
            if (active?.id !== event.pointerId) return;
            if (width() !== active.start) save(width());
            setDrag(undefined);
          }}
          onLostPointerCapture={(event) => {
            const active = drag();
            if (active?.id !== event.pointerId) return;
            setWidth(active.start);
            setDrag(undefined);
          }}
          onDblClick={() => save(undefined)}
          onKeyDown={resizeByKey}
        />
      </Show>
    </>
  );
}
