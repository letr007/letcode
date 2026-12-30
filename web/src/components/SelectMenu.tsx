import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  on,
  onCleanup,
  type JSX,
} from "solid-js";
import { Portal } from "solid-js/web";
import { createTabIndicator, prefersReducedMotion } from "./createTabIndicator";
import { pickerDuration } from "./pickerMotion";
import "./SelectMenu.css";

export interface SelectOption {
  value: string;
  label: string;
  badge?: string;
}

export interface SelectMenuProps {
  id?: string;
  value: string;
  options: SelectOption[];
  onChange: (value: string) => void;
  disabled?: boolean;
  placeholder?: string;
  mono?: boolean;
  wrapLabel?: boolean;
  ariaLabel?: string;
  class?: string;
}

export function SelectMenu(props: SelectMenuProps) {
  const uid = createUniqueId();
  const listboxId = `select-menu-${uid}`;
  const [open, setOpen] = createSignal(false);
  const [mounted, setMounted] = createSignal(false);
  const [activeIndex, setActiveIndex] = createSignal(0);

  let triggerRef: HTMLButtonElement | undefined;
  let panelRef: HTMLDivElement | undefined;
  let listRef: HTMLDivElement | undefined;
  let highlightRef: HTMLDivElement | undefined;
  let closeTimer: number | undefined;
  let changeSeq = 0;

  const selectedIndex = createMemo(() =>
    props.options.findIndex((option) => option.value === props.value),
  );
  const selectedOption = createMemo(() => {
    const idx = selectedIndex();
    return idx >= 0 ? props.options[idx] : undefined;
  });

  function clearCloseTimer() {
    if (closeTimer !== undefined) {
      window.clearTimeout(closeTimer);
      closeTimer = undefined;
    }
  }

  onCleanup(clearCloseTimer);

  function highlightOption(index: number, instant = false) {
    if (!highlightRef || !listRef) return;
    const row = listRef.querySelector<HTMLElement>(`[data-option-index="${index}"]`);
    if (!row) {
      highlightRef.hidden = true;
      return;
    }
    const listRect = listRef.getBoundingClientRect();
    const rowRect = row.getBoundingClientRect();
    if (instant) highlightRef.dataset.instant = "true";
    highlightRef.style.width = `${rowRect.width}px`;
    highlightRef.style.height = `${rowRect.height}px`;
    highlightRef.style.transform = `translate(${rowRect.left - listRect.left}px, ${rowRect.top - listRect.top + listRef.scrollTop}px)`;
    highlightRef.hidden = false;
    if (instant) {
      void highlightRef.offsetWidth;
      delete highlightRef.dataset.instant;
    }
  }

  function positionPanel(panel: HTMLDivElement, trigger: HTMLButtonElement) {
    const rect = trigger.getBoundingClientRect();
    const margin = 8;
    const gap = 4;
    const width = Math.min(Math.max(rect.width, 140), window.innerWidth - margin * 2);
    const left = Math.max(margin, Math.min(rect.left, window.innerWidth - margin - width));
    const spaceBelow = window.innerHeight - rect.bottom - margin - gap;
    const spaceAbove = rect.top - margin - gap;
    const openUp = spaceBelow < 180 && spaceAbove > spaceBelow;
    const maxHeight = Math.max(120, Math.min(280, openUp ? spaceAbove : spaceBelow));

    panel.dataset.side = openUp ? "top" : "bottom";
    panel.style.left = `${left}px`;
    panel.style.width = `${width}px`;
    if (listRef) listRef.style.maxHeight = `${maxHeight}px`;

    const panelHeight = Math.min(panel.scrollHeight, maxHeight + 8);
    if (openUp) {
      panel.style.top = `${Math.max(margin, rect.top - gap - panelHeight)}px`;
    } else {
      panel.style.top = `${Math.min(window.innerHeight - margin - panelHeight, rect.bottom + gap)}px`;
    }
  }

  function applyState(
    nextOpen: boolean,
    keyboard: boolean,
    touch: boolean,
    seq: number,
    instant = false,
  ) {
    const trigger = triggerRef;
    const panel = panelRef;
    const surface = panel?.querySelector<HTMLElement>(".select-menu-surface");
    if (!trigger || !panel || !surface) {
      if (!nextOpen && seq === changeSeq) setMounted(false);
      return;
    }

    clearCloseTimer();
    const reduced = prefersReducedMotion();
    const duration = reduced ? 100 : pickerDuration(nextOpen, keyboard, touch);
    panel.style.setProperty("--picker-time", `${duration}ms`);

    if (nextOpen) {
      const fresh = panel.style.visibility === "hidden";
      if (fresh) panel.dataset.instant = "true";
      positionPanel(panel, trigger);
      const idx = Math.max(0, activeIndex());
      const activeRow = listRef?.querySelector<HTMLElement>(`[data-option-index="${idx}"]`);
      activeRow?.scrollIntoView({ block: "nearest" });
      highlightOption(idx, fresh);
      if (fresh) {
        panel.style.visibility = "";
        void surface.getBoundingClientRect();
      }
      if (!instant) delete panel.dataset.instant;
      panel.dataset.state = "open";
      listRef?.focus({ preventScroll: true });
      return;
    }

    if (instant) {
      panel.dataset.instant = "true";
      panel.dataset.state = "closed";
      setMounted(false);
      return;
    }

    delete panel.dataset.instant;
    panel.dataset.state = "closed";
    const finish = () => {
      if (seq === changeSeq && !open()) setMounted(false);
    };
    const animations = surface.getAnimations();
    if (animations.length > 0) {
      void Promise.allSettled(animations.map((animation) => animation.finished)).then(finish);
    }
    closeTimer = window.setTimeout(finish, duration + 40);
  }

  function setMenuOpen(
    nextOpen: boolean,
    event?: MouseEvent | KeyboardEvent,
    returnFocus = false,
    instant = false,
  ) {
    if (nextOpen && (props.disabled || props.options.length === 0)) return;
    if (!nextOpen && !open() && !mounted()) return;
    const seq = ++changeSeq;
    const keyboard =
      event instanceof KeyboardEvent || (event instanceof MouseEvent && event.detail === 0);
    const touch =
      event && "pointerType" in event
        ? (event as PointerEvent).pointerType === "touch"
        : matchMedia("(pointer: coarse)").matches;

    if (nextOpen) {
      setActiveIndex(Math.max(0, selectedIndex()));
      setMounted(true);
    }
    setOpen(nextOpen);
    if (returnFocus) triggerRef?.focus({ preventScroll: true });

    if (panelRef) {
      applyState(nextOpen, keyboard, touch, seq, instant);
    } else if (nextOpen) {
      queueMicrotask(() => {
        if (seq === changeSeq && open()) {
          applyState(true, keyboard, touch, seq, instant);
        }
      });
    }
  }

  function selectIndex(index: number, event?: MouseEvent | KeyboardEvent) {
    const option = props.options[index];
    if (!option) return;
    if (option.value !== props.value) {
      props.onChange(option.value);
    }
    setMenuOpen(false, event, true);
  }

  function moveActive(next: number) {
    const count = props.options.length;
    if (!count) return;
    const clamped = ((next % count) + count) % count;
    setActiveIndex(clamped);
    const row = listRef?.querySelector<HTMLElement>(`[data-option-index="${clamped}"]`);
    row?.scrollIntoView({ block: "nearest" });
    highlightOption(clamped);
  }

  function onTriggerKeyDown(event: KeyboardEvent) {
    if (props.disabled) return;
    if (
      event.key === "ArrowDown" ||
      event.key === "ArrowUp" ||
      event.key === "Enter" ||
      event.key === " "
    ) {
      event.preventDefault();
      setMenuOpen(true, event);
    }
  }

  function onListKeyDown(event: KeyboardEvent) {
    if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      setMenuOpen(false, event, true);
      return;
    }
    if (event.key === "Tab") {
      setMenuOpen(false, event, true);
      return;
    }
    if (event.key === "ArrowDown") {
      event.preventDefault();
      moveActive(activeIndex() + 1);
      return;
    }
    if (event.key === "ArrowUp") {
      event.preventDefault();
      moveActive(activeIndex() - 1);
      return;
    }
    if (event.key === "Home") {
      event.preventDefault();
      moveActive(0);
      return;
    }
    if (event.key === "End") {
      event.preventDefault();
      moveActive(props.options.length - 1);
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      selectIndex(activeIndex(), event);
    }
  }

  createEffect(() => {
    if (!open()) return;
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (!target) return;
      if (triggerRef?.contains(target) || panelRef?.contains(target)) return;
      setMenuOpen(false);
      const suppressClick = (clickEvent: MouseEvent) => {
        clickEvent.stopPropagation();
        clickEvent.preventDefault();
      };
      window.addEventListener("click", suppressClick, { capture: true, once: true });
      window.setTimeout(
        () => window.removeEventListener("click", suppressClick, true),
        400,
      );
    };
    const onWindowKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      setMenuOpen(false, event, true);
    };
    const onViewportChange = (event: Event) => {
      if (event.type === "scroll" && event.target instanceof Node && panelRef?.contains(event.target)) {
        return;
      }
      setMenuOpen(false, undefined, false, true);
    };
    document.addEventListener("pointerdown", onPointerDown, true);
    window.addEventListener("keydown", onWindowKeyDown, true);
    window.addEventListener("resize", onViewportChange);
    window.addEventListener("scroll", onViewportChange, true);
    onCleanup(() => {
      document.removeEventListener("pointerdown", onPointerDown, true);
      window.removeEventListener("keydown", onWindowKeyDown, true);
      window.removeEventListener("resize", onViewportChange);
      window.removeEventListener("scroll", onViewportChange, true);
    });
  });

  createEffect(() => {
    if (props.disabled && open()) setMenuOpen(false);
  });

  return (
    <>
      <button
        ref={(el) => (triggerRef = el)}
        id={props.id}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open()}
        aria-controls={mounted() ? listboxId : undefined}
        aria-label={props.ariaLabel}
        disabled={props.disabled}
        data-select-trigger
        data-select-value={props.value}
        onClick={(event) => setMenuOpen(!open(), event)}
        onKeyDown={onTriggerKeyDown}
        class={`flex min-h-[var(--control-height)] w-full min-w-0 items-center justify-between gap-2 rounded-lg border bg-[var(--bg-input)] px-3 py-1 text-left text-ui text-[var(--text-primary)] transition-colors duration-[var(--motion-hover)] enabled:hover:border-[var(--accent-border)] disabled:cursor-not-allowed disabled:opacity-50 ${
          open() ? "border-[var(--accent-border)]" : "border-[var(--border-strong)]"
        } ${props.mono ? "font-mono" : ""} ${props.class ?? ""}`}
      >
        <span class="flex min-w-0 flex-1 items-center gap-2">
          <span class={props.wrapLabel ? "min-w-0 [overflow-wrap:anywhere]" : "truncate"}>
            {selectedOption()?.label ?? props.placeholder ?? props.value}
          </span>
          <Show when={selectedOption()?.badge}>
            {(badge) => (
              <span class="max-w-1/2 shrink-0 truncate font-sans text-meta font-normal text-[var(--text-muted)]">
                {badge()}
              </span>
            )}
          </Show>
        </span>
        <svg
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="1.5"
          aria-hidden="true"
          class="picker-chevron size-4 shrink-0 text-[var(--text-secondary)]"
        >
          <path stroke-linecap="round" stroke-linejoin="round" d="m4.25 6.25 3.75 3.5 3.75-3.5" />
        </svg>
      </button>

      <Show when={mounted()}>
        <Portal>
          <div
            ref={(el) => (panelRef = el)}
            data-select-panel
            data-side="bottom"
            data-state="closed"
            style={{ visibility: "hidden" }}
            class="select-menu fixed z-[60] rounded-xl p-1"
          >
            <div class="select-menu-surface" aria-hidden="true" />
            <div
              ref={(el) => (listRef = el)}
              inert={!open()}
              id={listboxId}
              role="listbox"
              aria-label={props.ariaLabel}
              tabIndex={-1}
              aria-activedescendant={`${listboxId}-opt-${activeIndex()}`}
              onKeyDown={onListKeyDown}
              class="select-menu-list overflow-y-auto overscroll-contain focus:outline-none"
            >
              <div
                ref={(el) => (highlightRef = el)}
                hidden
                aria-hidden="true"
                class="select-menu-highlight pointer-events-none absolute left-0 top-0 rounded-lg bg-[var(--bg-surface-hover)]"
              />
              <For each={props.options}>
                {(option, index) => {
                  const selected = () => option.value === props.value;
                  return (
                    <button
                      id={`${listboxId}-opt-${index()}`}
                      type="button"
                      role="option"
                      aria-selected={selected()}
                      data-option-index={index()}
                      data-option-value={option.value}
                      onMouseEnter={() => {
                        setActiveIndex(index());
                        highlightOption(index());
                      }}
                      onClick={(event) => selectIndex(index(), event)}
                      class={`select-menu-option relative flex min-h-[var(--control-height)] w-full items-center justify-between gap-2 rounded-lg px-2 py-1 text-left text-ui ${
                        props.mono ? "font-mono" : ""
                      } ${
                        selected()
                          ? "font-medium text-[var(--text-primary)]"
                          : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      <span class={props.wrapLabel ? "min-w-0 [overflow-wrap:anywhere]" : "min-w-0 truncate"}>{option.label}</span>
                      <span class="flex max-w-1/2 shrink-0 items-center gap-2 empty:hidden">
                        <Show when={option.badge}>
                          {(badge) => (
                            <span class="truncate font-sans text-meta font-normal text-[var(--text-muted)]">
                              {badge()}
                            </span>
                          )}
                        </Show>
                        <Show when={selected()}>
                          <svg
                            viewBox="0 0 16 16"
                            fill="none"
                            stroke="currentColor"
                            stroke-width="1.5"
                            aria-hidden="true"
                            class="size-4 shrink-0 text-[var(--text-primary)]"
                          >
                            <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                          </svg>
                        </Show>
                      </span>
                    </button>
                  );
                }}
              </For>
            </div>
          </div>
        </Portal>
      </Show>
    </>
  );
}

export interface SegmentOption<T extends string> {
  value: T;
  label: string;
}

export function SegmentedControl<T extends string>(props: {
  id?: string;
  value: T;
  options: readonly SegmentOption<T>[];
  onChange: (value: T) => void;
  disabled?: boolean;
  ariaLabel?: string;
  ariaLabelledBy?: string;
  ariaDescribedBy?: string;
  class?: string;
}) {
  let groupRef: HTMLDivElement | undefined;
  let lastKeyboard = false;
  const buttons: (HTMLButtonElement | undefined)[] = [];
  const activeIndex = createMemo(() =>
    Math.max(
      0,
      props.options.findIndex((option) => option.value === props.value),
    ),
  );
  const indicator = createTabIndicator({
    variant: "segment",
    activeIndex,
    button: (index) => buttons[index],
    container: () => groupRef,
  });

  createEffect(
    on(
      () => [props.value, props.options.length] as const,
      ([, count], prev) => {
        if (!groupRef?.isConnected) return;
        const instant = !prev || prev[1] !== count;
        const fast = lastKeyboard;
        lastKeyboard = false;
        queueMicrotask(() => {
          if (groupRef?.isConnected) indicator.sync({ instant, fast });
        });
      },
    ),
  );

  function selectAt(index: number, keyboard: boolean) {
    const count = props.options.length;
    if (!count || props.disabled) return;
    const next = ((index % count) + count) % count;
    const option = props.options[next];
    if (!option) return;
    if (option.value !== props.value) {
      lastKeyboard = keyboard;
      props.onChange(option.value);
    }
    if (keyboard) buttons[next]?.focus({ preventScroll: true });
  }

  function onKeyDown(event: KeyboardEvent, index: number) {
    if (event.key === "ArrowRight" || event.key === "ArrowDown") {
      event.preventDefault();
      selectAt(index + 1, true);
    } else if (event.key === "ArrowLeft" || event.key === "ArrowUp") {
      event.preventDefault();
      selectAt(index - 1, true);
    }
  }

  const gridStyle = (): JSX.CSSProperties => ({
    "grid-template-columns": `repeat(${props.options.length}, minmax(0, 1fr))`,
  });

  return (
    <div
      ref={(el) => {
        groupRef = el;
        queueMicrotask(() => {
          if (el.isConnected) indicator.attach();
        });
      }}
      id={props.id}
      role="radiogroup"
      aria-label={props.ariaLabel}
      aria-labelledby={props.ariaLabelledBy}
      aria-describedby={props.ariaDescribedBy}
      style={gridStyle()}
      class={`relative grid gap-1 rounded-lg bg-[var(--bg-surface)] outline-1 -outline-offset-1 outline-[var(--border-subtle)] ${
        props.disabled ? "opacity-50" : ""
      } ${props.class ?? ""}`}
    >
      <div class="settings-tab-indicator" data-variant="segment" style={indicator.style()} />
      <For each={props.options}>
        {(option, index) => {
          const active = () => option.value === props.value;
          return (
            <button
              ref={(el) => {
                buttons[index()] = el;
              }}
              type="button"
              role="radio"
              aria-checked={active()}
              tabIndex={active() ? 0 : -1}
              disabled={props.disabled}
              onClick={(event) => selectAt(index(), event.detail === 0)}
              onKeyDown={(event) => onKeyDown(event, index())}
              class={`press-scale relative z-10 min-h-[var(--control-height)] min-w-0 rounded-md px-2 py-1 text-center text-ui font-medium [overflow-wrap:anywhere] focus-visible:-outline-offset-2 ${
                active()
                  ? "text-[var(--text-primary)]"
                  : "text-[var(--text-secondary)] hover:text-[var(--text-primary)]"
              }`}
            >
              {option.label}
            </button>
          );
        }}
      </For>
    </div>
  );
}
