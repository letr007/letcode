import { For, Show, batch, createEffect, createSignal, on, onCleanup, onMount } from "solid-js";
import { Portal } from "solid-js/web";
import { fetchWorkspaceDirectories } from "../api";
import { t } from "../i18n";
import type { WorkspaceDirectoriesResponse } from "../types";

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

export function DirectoryPicker(props: {
  open: boolean;
  initialPath: string;
  error?: string | null;
  onClose: () => void;
  onOpen: (path: string) => Promise<boolean>;
  trigger?: () => HTMLElement | undefined;
  keyboard?: boolean;
  onExitComplete?: () => void;
}) {
  const [mounted, setMounted] = createSignal(false);
  const [pathInput, setPathInput] = createSignal("");
  const [listing, setListing] = createSignal<WorkspaceDirectoriesResponse | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  const [openError, setOpenError] = createSignal<string | null>(null);
  const [submitting, setSubmitting] = createSignal(false);
  let inputRef: HTMLInputElement | undefined;
  let dialogRef: HTMLDivElement | undefined;
  let surfaceRef: HTMLDivElement | undefined;
  let backdropRef: HTMLDivElement | undefined;
  let contentRef: HTMLDivElement | undefined;
  let listRef: HTMLDivElement | undefined;
  let openingUntil = 0;
  let generation = 0;
  let visibility = 0;
  let controller: AbortController | undefined;
  let requestedPath: string | undefined;
  const motions = new Map<HTMLElement, Animation>();
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const curve = "cubic-bezier(.32,.72,0,1)";
  const duration = () => props.keyboard ? 220 : matchMedia("(pointer: coarse)").matches ? 480 : 320;

  function animate(node: HTMLElement, frames: Keyframe[], ms: number, easing = curve) {
    motions.get(node)?.cancel();
    const animation = node.animate(frames, { duration: ms, easing, fill: "both" });
    motions.set(node, animation);
    void animation.finished.then(() => {
      if (motions.get(node) === animation) {
        motions.delete(node);
        animation.cancel();
      }
    }, () => {});
    return animation;
  }

  function frameTransform(from: DOMRect, to: DOMRect) {
    return `translate(${from.left - to.left}px, ${from.top - to.top}px) scale(${from.width / Math.max(1, to.width)}, ${from.height / Math.max(1, to.height)})`;
  }

  function parts() {
    return Array.from(dialogRef?.querySelectorAll<HTMLElement>("[data-directory-part]") ?? []);
  }

  function capture() {
    return {
      surface: surfaceRef?.getBoundingClientRect(),
      parts: new Map(parts().map((node) => [node, node.getBoundingClientRect()])),
    };
  }

  function resizeFrom(before: ReturnType<typeof capture>) {
    if (!props.open || !surfaceRef || !dialogRef) return;
    const after = dialogRef.getBoundingClientRect();
    const opening = openingUntil > performance.now();
    const ms = reduced.matches ? 150 : Math.max(220, openingUntil - performance.now());
    if (before.surface) {
      const opacity = getComputedStyle(surfaceRef).opacity;
      animate(surfaceRef, reduced.matches
        ? [{ opacity }, { opacity: 1 }]
        : [{ transform: frameTransform(before.surface, after), opacity, borderRadius: getComputedStyle(surfaceRef).borderRadius },
          { transform: "none", opacity: 1, borderRadius: getComputedStyle(dialogRef).borderRadius }],
        ms, opening ? curve : "ease-in-out");
    }
    for (const node of parts()) {
      const from = before.parts.get(node);
      const opacity = getComputedStyle(node).opacity;
      motions.get(node)?.cancel();
      const to = node.getBoundingClientRect();
      animate(node, opening && !reduced.matches
        ? [{ opacity }, { opacity, offset: .5 }, { opacity: 1 }]
        : reduced.matches || !from
          ? [{ opacity }, { opacity: 1 }]
          : [{ transform: `translate(${from.left - to.left}px, ${from.top - to.top}px)`, opacity }, { transform: "none", opacity: 1 }],
        ms, opening ? curve : "ease-in-out");
    }
  }

  function present(open: boolean, fresh: boolean, version: number) {
    if (!surfaceRef || !dialogRef || !backdropRef) return;
    const target = dialogRef.getBoundingClientRect();
    const trigger = props.trigger?.();
    const origin = trigger?.getBoundingClientRect() ?? target;
    const from = fresh ? origin : surfaceRef.getBoundingClientRect();
    const to = open ? target : origin;
    const ms = reduced.matches ? 150 : duration();
    openingUntil = open ? performance.now() + ms : 0;
    const radius = parseFloat(getComputedStyle(trigger ?? dialogRef).borderTopLeftRadius);
    const smallRadius = `${radius * target.width / Math.max(1, origin.width)}px / ${radius * target.height / Math.max(1, origin.height)}px`;
    const fullRadius = getComputedStyle(dialogRef).borderRadius;
    const motion = animate(surfaceRef, reduced.matches
      ? [{ opacity: fresh ? 0 : getComputedStyle(surfaceRef).opacity }, { opacity: open ? 1 : 0 }]
      : [{ transform: frameTransform(from, target), borderRadius: fresh ? smallRadius : getComputedStyle(surfaceRef).borderRadius },
        { transform: frameTransform(to, target), borderRadius: open ? fullRadius : smallRadius }], ms);
    animate(backdropRef, [{ opacity: fresh ? 0 : getComputedStyle(backdropRef).opacity }, { opacity: open ? 1 : 0 }], reduced.matches ? 150 : ms, "ease-out");
    for (const node of parts()) {
      const opacity = fresh ? 0 : Number(getComputedStyle(node).opacity);
      const transform = reduced.matches ? "none" : getComputedStyle(node).transform;
      animate(node, open
        ? [{ opacity, transform }, { opacity, transform: "none", offset: .5 }, { opacity: 1, transform: "none" }]
        : [{ opacity, transform }, { opacity: 0, transform, offset: .3 }, { opacity: 0, transform }], ms, "ease-out");
    }
    if (!open) void motion.finished.then(() => {
      if (version !== visibility || props.open) return;
      setMounted(false);
      props.trigger?.()?.focus({ preventScroll: true });
      props.onExitComplete?.();
    }, () => {});
  }

  async function load(target?: string, direction = 1) {
    requestedPath = target;
    const gen = ++generation;
    controller?.abort();
    const next = new AbortController();
    controller = next;
    setLoading(true);
    try {
      const result = await fetchWorkspaceDirectories(target, next.signal);
      if (gen !== generation) return;
      await replaceListing(() => {
        setListing(result);
        setPathInput(result.path);
      }, gen, direction);
    } catch (err) {
      if (gen !== generation || next.signal.aborted) return;
      await replaceListing(() => {
        setListing(null);
        setLoadError(errorText(err));
      }, gen, direction);
    } finally {
      if (gen === generation) setLoading(false);
    }
  }

  async function replaceListing(update: () => void, gen: number, direction: number) {
    if (contentRef && listing()) {
      const fade = animate(contentRef, [{ opacity: getComputedStyle(contentRef).opacity }, { opacity: 0 }], reduced.matches ? 75 : 66, "ease-out");
      await fade.finished.catch(() => {});
    }
    if (gen !== generation || !props.open) return;
    const before = capture();
    batch(() => { setLoadError(null); setOpenError(null); update(); setLoading(false); });
    if (listRef) listRef.scrollTop = 0;
    resizeFrom(before);
    if (contentRef) animate(contentRef, reduced.matches
      ? [{ opacity: 0 }, { opacity: 1 }]
      : [{ opacity: 0, transform: `translateX(${direction * 8}px)` },
        { opacity: 0, transform: `translateX(${direction * 4}px)`, offset: .5 },
        { opacity: 1, transform: "none" }], reduced.matches ? 150 : 220, "ease-in-out");
  }

  createEffect(
    on(
      () => props.open,
      (isOpen) => {
        const version = ++visibility;
        if (!isOpen) {
          generation++;
          controller?.abort();
          if (mounted()) present(false, false, version);
          return;
        }
        const fresh = !mounted();
        setMounted(true);
        if (fresh) {
          const start = props.initialPath;
          batch(() => {
            setListing(null);
            setLoadError(null);
            setOpenError(null);
            setSubmitting(false);
            setPathInput(start);
          });
          void load(start);
        } else if (loading()) {
          void load(requestedPath);
        }
        queueMicrotask(() => {
          if (version !== visibility) return;
          present(true, fresh, version);
          inputRef?.focus({ preventScroll: true });
        });
      },
      { defer: true },
    ),
  );

  createEffect(() => {
    if (!props.open) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape") return;
      event.preventDefault();
      event.stopPropagation();
      if (!submitting()) props.onClose();
    };
    document.addEventListener("keydown", onKeyDown, true);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown, true));
  });

  onMount(() => {
    const settle = () => {
      openingUntil = 0;
      for (const motion of motions.values()) motion.cancel();
      motions.clear();
      if (mounted() && !props.open) {
        setMounted(false);
        props.trigger?.()?.focus({ preventScroll: true });
        props.onExitComplete?.();
      }
    };
    window.addEventListener("resize", settle);
    reduced.addEventListener("change", settle);
    onCleanup(() => {
      window.removeEventListener("resize", settle);
      reduced.removeEventListener("change", settle);
    });
  });

  onCleanup(() => {
    generation++;
    visibility++;
    controller?.abort();
    for (const motion of motions.values()) motion.cancel();
    motions.clear();
  });

  function close() {
    if (submitting()) return;
    props.onClose();
  }

  function jump(event: SubmitEvent) {
    event.preventDefault();
    if (submitting()) return;
    void load(pathInput().trim() || undefined);
  }

  function up() {
    const parent = listing()?.parent;
    if (!parent || submitting()) return;
    void load(parent, -1);
  }

  async function selectFolder() {
    const current = listing();
    if (!current || selectDisabled()) return;
    setSubmitting(true);
    setOpenError(null);
    const ok = await props.onOpen(current.path);
    setSubmitting(false);
    if (ok) props.onClose();
    else {
      const before = capture();
      setOpenError(props.error ?? null);
      resizeFrom(before);
    }
  }

  const pathDirty = () => {
    const current = listing();
    return current ? pathInput().trim() !== current.path : false;
  };
  const selectDisabled = () =>
    loading() || submitting() || Boolean(loadError()) || !listing() || pathDirty();

  function onTab(event: KeyboardEvent) {
    if (event.key !== "Tab" || !dialogRef) return;
    const focusable = Array.from(
      dialogRef.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      ),
    );
    if (focusable.length === 0) return;
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first.focus();
    }
  }

  return (
    <Show when={mounted()}>
      <Portal>
        <div
          data-sessions-overlay
          class="fixed inset-0 z-[60] flex items-end justify-center sm:items-center sm:p-5"
          onClick={(event) => {
            if (event.target === event.currentTarget) close();
          }}
        >
        <div ref={backdropRef} class="pointer-events-none absolute inset-0 bg-black/55 backdrop-blur-[2px]" />
        <div
          ref={dialogRef}
          role="dialog"
          aria-modal="true"
          aria-label={t("workspace.serverDirectories")}
          aria-busy={loading() || submitting()}
          inert={!props.open}
          onKeyDown={onTab}
          class="relative flex max-h-[85dvh] w-full max-w-[520px] flex-col rounded-t-2xl border border-transparent text-sm text-[var(--text-primary)] sm:rounded-2xl"
        >
          <div ref={surfaceRef} aria-hidden="true" class="pointer-events-none absolute -inset-px origin-top-left rounded-[inherit] border border-[var(--border-subtle)] bg-[var(--bg-elevated)] shadow-[var(--shadow-elevated)]" />
          <header data-directory-part class="relative flex shrink-0 items-center justify-between gap-4 border-b border-[var(--border-subtle)] px-5 py-3.5">
            <h2 class="text-[15px] font-semibold tracking-[-0.015em]">
              {t("workspace.serverDirectories")}
            </h2>
            <button
              type="button"
              onClick={close}
              disabled={submitting()}
              aria-label={t("settings.close")}
              class="press-scale flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:pointer-events-none disabled:opacity-45"
            >
              <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
              </svg>
            </button>
          </header>

          <div data-directory-part class="relative flex min-h-0 flex-1 flex-col gap-2.5 overflow-hidden px-5 py-4">
            <form onSubmit={jump}>
              <label
                for="workspace-directory-path"
                class="mb-1 block text-[11px] font-medium text-[var(--text-muted)]"
              >
                {t("workspace.path")}
              </label>
              <div class="flex gap-1.5">
                <input
                  id="workspace-directory-path"
                  ref={inputRef}
                  type="text"
                  value={pathInput()}
                  onInput={(event) => setPathInput(event.currentTarget.value)}
                  spellcheck={false}
                  autocomplete="off"
                  disabled={submitting()}
                  class="min-w-0 flex-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] px-2.5 py-1.5 font-mono text-[12px] text-[var(--text-primary)] focus:border-[var(--accent-border)] focus:outline-none disabled:opacity-45"
                />
                <button
                  type="submit"
                  disabled={submitting()}
                  class="press-scale shrink-0 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-[11px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)] disabled:cursor-not-allowed disabled:opacity-45"
                >
                  {t("workspace.go")}
                </button>
              </div>
            </form>

            <div class="flex items-center justify-between gap-2">
              <button
                type="button"
                onClick={up}
                disabled={!listing()?.parent || submitting() || Boolean(loadError())}
                class="press-scale inline-flex items-center gap-1 rounded-lg px-2 py-1 text-[11px] text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
              >
                <svg
                  viewBox="0 0 16 16"
                  fill="none"
                  stroke="currentColor"
                  stroke-width="1.6"
                  class="h-3 w-3"
                >
                  <path stroke-linecap="round" stroke-linejoin="round" d="M8 12.5v-9m0 0L4.5 7M8 3.5 11.5 7" />
                </svg>
                {t("workspace.parent")}
              </button>
              <Show when={loading()}>
                <span class="h-3 w-3 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
              </Show>
            </div>

            <div ref={contentRef} class="flex min-h-0 flex-1 flex-col gap-2.5">
            <Show when={loadError() ?? openError()}>
              {(message) => (
                <div
                  role="alert"
                  class="break-words rounded-lg border border-[var(--danger)] bg-[var(--danger-soft)] px-2.5 py-1.5 text-[11px] leading-snug text-[var(--danger)]"
                >
                  {message()}
                </div>
              )}
            </Show>

            <div ref={listRef} class="min-h-0 flex-1 overflow-y-auto rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)]">
              <For each={listing()?.directories ?? []}>
                {(directory) => (
                  <button
                    type="button"
                    onClick={() => void load(directory.path)}
                    disabled={submitting() || Boolean(loadError())}
                    class="flex w-full items-center gap-2 border-b border-[var(--border-subtle)] px-3 py-2 text-left last:border-b-0 hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    <svg
                      viewBox="0 0 20 20"
                      fill="currentColor"
                      class="h-4 w-4 shrink-0 text-[var(--text-muted)]"
                    >
                      <path d="M2.5 5.5A1.5 1.5 0 0 1 4 4h3.2c.4 0 .78.16 1.06.44l1.1 1.1c.28.28.66.44 1.06.44H16a1.5 1.5 0 0 1 1.5 1.5v6.5A1.5 1.5 0 0 1 16 15.5H4A1.5 1.5 0 0 1 2.5 14V5.5Z" />
                    </svg>
                    <span class="min-w-0 flex-1 truncate font-mono text-[12px]">
                      {directory.name}
                    </span>
                  </button>
                )}
              </For>
              <Show
                when={
                  !loadError() &&
                  listing() &&
                  listing()!.directories.length === 0
                }
              >
                <div class="px-3 py-4 text-center text-[11px] text-[var(--text-muted)]">
                  {t("workspace.emptyDirectory")}
                </div>
              </Show>
            </div>
            </div>
          </div>

          <footer data-directory-part class="relative flex shrink-0 items-center justify-end gap-1.5 border-t border-[var(--border-subtle)] px-5 py-3">
            <button
              type="button"
              onClick={close}
              disabled={submitting()}
              class="press-scale rounded-lg px-2.5 py-1.5 text-[11px] font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:pointer-events-none disabled:opacity-45"
            >
              {t("workspace.cancel")}
            </button>
            <button
              type="button"
              onClick={() => void selectFolder()}
              disabled={selectDisabled()}
              class="press-scale rounded-lg bg-[var(--btn-primary-bg)] px-3 py-1.5 text-[11px] font-medium text-[var(--btn-primary-fg)] disabled:cursor-not-allowed disabled:opacity-45"
            >
              {submitting() ? "…" : t("workspace.selectFolder")}
            </button>
          </footer>
        </div>
        </div>
      </Portal>
    </Show>
  );
}
