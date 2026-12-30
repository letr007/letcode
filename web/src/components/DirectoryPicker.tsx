import {
  For,
  Show,
  batch,
  createEffect,
  createMemo,
  createSignal,
  on,
  onCleanup,
  onMount,
} from "solid-js";
import { Portal } from "solid-js/web";
import { fetchWorkspaceDirectories } from "../api";
import { t } from "../i18n";
import { store } from "../store";
import type { WorkspaceDirectoriesResponse } from "../types";
import { splitPathSegments } from "../workspace/path";
import { SelectMenu } from "./SelectMenu";
import { workspaceDotClass } from "./WorkspaceSwitcher";

function errorText(err: unknown): string {
  return err instanceof Error ? err.message : String(err);
}

const collator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

export function DirectoryPicker(props: {
  open: boolean;
  initialPath: string;
  clients: { id: string; url: string; label: string }[];
  initialClientId?: string;
  error?: string | null;
  onClose: () => void;
  onOpen: (path: string, clientId?: string) => Promise<boolean>;
  trigger?: () => HTMLElement | undefined;
  keyboard?: boolean;
  onExitComplete?: () => void;
}) {
  const [mounted, setMounted] = createSignal(false);
  const [clientId, setClientId] = createSignal<string>();
  const [pathInput, setPathInput] = createSignal("");
  const [filterQuery, setFilterQuery] = createSignal("");
  const [showHidden, setShowHidden] = createSignal(false);
  const [listing, setListing] = createSignal<WorkspaceDirectoriesResponse | null>(null);
  const [loading, setLoading] = createSignal(false);
  const [loadError, setLoadError] = createSignal<string | null>(null);
  const [openError, setOpenError] = createSignal<string | null>(null);
  const [submitting, setSubmitting] = createSignal(false);

  let inputRef: HTMLInputElement | undefined;
  let dialogRef: HTMLDivElement | undefined;
  let backdropRef: HTMLDivElement | undefined;
  let contentRef: HTMLDivElement | undefined;
  let listRef: HTMLDivElement | undefined;
  let breadcrumbRef: HTMLDivElement | undefined;
  let heightMotion: Animation | undefined;
  let generation = 0;
  let visibility = 0;
  let controller: AbortController | undefined;
  let requestedPath: string | undefined;
  const motions = new Map<HTMLElement, Animation>();
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  const curve = "cubic-bezier(.32,.72,0,1)";
  const duration = () =>
    props.keyboard ? 220 : matchMedia("(pointer: coarse)").matches ? 420 : 280;

  const clientOptions = createMemo(() => [
    { value: "", label: t("workspace.local") },
    ...props.clients.map((client) => ({ value: client.id, label: client.label })),
  ]);

  const workspaceByPath = createMemo(() => {
    const url = props.clients.find((client) => client.id === clientId())?.url ?? null;
    const map = new Map<string, (typeof store.workspaces)[number]>();
    for (const item of store.workspaces) {
      if ((item.remote_url || null) === url) map.set(item.path, item);
    }
    return map;
  });

  const segments = createMemo(() => splitPathSegments(listing()?.path ?? ""));

  const hiddenCount = createMemo(() => {
    const dirs = listing()?.directories ?? [];
    let count = 0;
    for (const dir of dirs) {
      if (dir.name.startsWith(".")) count += 1;
    }
    return count;
  });

  const visibleDirectories = createMemo(() => {
    const dirs = listing()?.directories ?? [];
    const q = filterQuery().trim().toLowerCase();
    const includeHidden = showHidden() || q.startsWith(".");
    const filtered = dirs.filter((dir) => {
      if (!includeHidden && dir.name.startsWith(".")) return false;
      if (q && !dir.name.toLowerCase().includes(q)) return false;
      return true;
    });
    return [...filtered].sort((a, b) => {
      const aHidden = a.name.startsWith(".");
      const bHidden = b.name.startsWith(".");
      if (aHidden !== bHidden) return aHidden ? 1 : -1;
      return collator.compare(a.name, b.name);
    });
  });

  function animate(node: HTMLElement, frames: Keyframe[], ms: number, easing = curve) {
    motions.get(node)?.cancel();
    const animation = node.animate(frames, { duration: ms, easing, fill: "both" });
    motions.set(node, animation);
    void animation.finished.then(
      () => {
        if (motions.get(node) === animation) {
          motions.delete(node);
          animation.cancel();
        }
      },
      () => {},
    );
    return animation;
  }

  function collapsedTransform(target: DOMRect) {
    const source = props.trigger?.()?.getBoundingClientRect();
    if (!source) return "scale(0.96)";
    const dx = source.left + source.width / 2 - (target.left + target.width / 2);
    const dy = source.top + source.height / 2 - (target.top + target.height / 2);
    const scale = Math.min(1, source.width / Math.max(1, target.width));
    return `translate(${dx}px, ${dy}px) scale(${scale})`;
  }

  function present(open: boolean, fresh: boolean, version: number) {
    if (!dialogRef || !backdropRef) return;
    const style = getComputedStyle(dialogRef);
    const current = { transform: style.transform, opacity: style.opacity };
    motions.get(dialogRef)?.cancel();
    const collapsed = { transform: collapsedTransform(dialogRef.getBoundingClientRect()), opacity: 0 };
    const from = fresh ? collapsed : current;
    const to = open ? { transform: "none", opacity: 1 } : collapsed;
    const ms = reduced.matches ? 150 : duration();
    const motion = animate(
      dialogRef,
      reduced.matches
        ? [{ opacity: from.opacity }, { opacity: to.opacity }]
        : [from, to],
      ms,
    );
    animate(
      backdropRef,
      [
        { opacity: fresh ? 0 : getComputedStyle(backdropRef).opacity },
        { opacity: open ? 1 : 0 },
      ],
      ms,
      "ease-out",
    );
    if (!open) {
      void motion.finished.then(
        () => {
          if (version !== visibility || props.open) return;
          setMounted(false);
          props.trigger?.()?.focus({ preventScroll: true });
          props.onExitComplete?.();
        },
        () => {},
      );
    }
  }

  function resize(update: () => void) {
    if (!dialogRef || reduced.matches) {
      update();
      return;
    }
    const from = dialogRef.offsetHeight;
    heightMotion?.cancel();
    update();
    const to = dialogRef.offsetHeight;
    if (Math.abs(to - from) < 1) return;
    const motion = dialogRef.animate([{ height: `${from}px` }, { height: `${to}px` }], {
      duration: matchMedia("(pointer: coarse)").matches ? 360 : 260,
      easing: curve,
    });
    heightMotion = motion;
    motion.onfinish = () => {
      if (heightMotion === motion) heightMotion = undefined;
    };
  }

  async function load(target?: string, direction = 1) {
    requestedPath = target;
    const gen = ++generation;
    controller?.abort();
    const next = new AbortController();
    controller = next;
    resize(() => {
      setLoading(true);
      setOpenError(null);
    });
    try {
      const result = await fetchWorkspaceDirectories(target, next.signal, clientId());
      if (gen !== generation) return;
      await replaceListing(
        () => {
          setListing(result);
          setPathInput(result.path);
          setFilterQuery("");
          setLoadError(null);
        },
        gen,
        direction,
      );
      queueMicrotask(() => {
        if (breadcrumbRef) {
          breadcrumbRef.scrollLeft = breadcrumbRef.scrollWidth;
        }
      });
    } catch (err) {
      if (gen !== generation || next.signal.aborted) return;
      resize(() =>
        batch(() => {
          setLoadError(errorText(err));
          setLoading(false);
        }),
      );
    } finally {
      if (gen === generation) setLoading(false);
    }
  }

  async function replaceListing(update: () => void, gen: number, direction: number) {
    if (contentRef && listing()) {
      const fade = animate(
        contentRef,
        [{ opacity: getComputedStyle(contentRef).opacity }, { opacity: 0 }],
        reduced.matches ? 60 : 55,
        "ease-out",
      );
      await fade.finished.catch(() => {});
    }
    if (gen !== generation || !props.open) return;
    resize(() =>
      batch(() => {
        setOpenError(null);
        update();
        setLoading(false);
      }),
    );
    if (listRef) listRef.scrollTop = 0;
    if (contentRef) {
      animate(
        contentRef,
        reduced.matches
          ? [{ opacity: 0 }, { opacity: 1 }]
          : [
              { opacity: 0, transform: `translateX(${direction * 6}px)` },
              { opacity: 1, transform: "none" },
            ],
        reduced.matches ? 120 : 170,
        "ease-out",
      );
    }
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
            setClientId(props.initialClientId);
            setListing(null);
            setFilterQuery("");
            setShowHidden(false);
            setLoadError(null);
            setOpenError(null);
            setSubmitting(false);
            setPathInput(start);
          });
          void load(start || undefined);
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
      heightMotion?.cancel();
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
    heightMotion?.cancel();
    for (const motion of motions.values()) motion.cancel();
    motions.clear();
  });

  function close() {
    if (submitting()) return;
    props.onClose();
  }

  function switchClient(value: string) {
    const next = value || undefined;
    if (next === clientId() || submitting()) return;
    resize(() =>
      batch(() => {
        setClientId(next);
        setListing(null);
        setPathInput("");
        setShowHidden(false);
        setLoadError(null);
      }),
    );
    void load();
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
    const target = pathInput().trim() || listing()?.path || "";
    if (!target || submitting()) return;
    resize(() =>
      batch(() => {
        setSubmitting(true);
        setOpenError(null);
      }),
    );
    const ok = await props.onOpen(target, clientId());
    setSubmitting(false);
    if (ok) {
      props.onClose();
    } else {
      resize(() => setOpenError(props.error ?? null));
    }
  }

  const selectDisabled = () => submitting() || !pathInput().trim();
  const pathDiverged = () => {
    const typed = pathInput().trim();
    const current = listing()?.path;
    return Boolean(typed && current && typed !== current);
  };
  const targetFolderLabel = () => {
    const raw = (pathInput().trim() || listing()?.path || "").replace(/[\\/]+$/, "");
    if (!raw) return "";
    const parts = raw.split(/[\\/]/).filter(Boolean);
    return parts[parts.length - 1] ?? raw;
  };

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
          class="fixed inset-0 z-[60] flex items-end justify-center sm:items-center sm:p-4"
          onClick={(event) => {
            if (event.target === event.currentTarget) close();
          }}
        >
          <div
            ref={backdropRef}
            class="pointer-events-none absolute inset-0 bg-black/50"
          />
          <div
            ref={dialogRef}
            role="dialog"
            aria-modal="true"
            aria-label={t("workspace.open")}
            aria-busy={loading() || submitting()}
            inert={!props.open}
            onKeyDown={onTab}
            class="relative flex max-h-[85dvh] w-full max-w-[540px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:rounded-2xl"
          >
            <header
              class="flex shrink-0 items-center justify-between gap-4 px-4 pt-3 sm:px-6 sm:pt-4"
            >
              <h2 class="text-base font-semibold">
                {t("workspace.open")}
              </h2>
              <button
                type="button"
                onClick={close}
                disabled={submitting()}
                aria-label={t("settings.close")}
                class="press-scale flex size-[var(--control-height)] shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:pointer-events-none disabled:opacity-45"
              >
                <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="size-5" aria-hidden="true">
                  <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
                </svg>
              </button>
            </header>

            <div class="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto overscroll-contain px-4 py-3 sm:px-6">
              <Show when={props.clients.length > 0}>
                <div>
                  <div class="mb-1 block text-ui font-medium text-[var(--text-secondary)]">
                    {t("workspace.client")}
                  </div>
                  <SelectMenu
                    value={clientId() ?? ""}
                    options={clientOptions()}
                    onChange={switchClient}
                    disabled={submitting()}
                    ariaLabel={t("workspace.client")}
                  />
                </div>
              </Show>

              <form onSubmit={jump}>
                <label
                  for="workspace-directory-path"
                  class="mb-1 block text-ui font-medium text-[var(--text-secondary)]"
                >
                  {t("workspace.path")}
                </label>
                <div class="flex gap-2">
                  <input
                    id="workspace-directory-path"
                    ref={inputRef}
                    type="text"
                    value={pathInput()}
                    onInput={(event) => {
                      const value = event.currentTarget.value;
                      resize(() =>
                        batch(() => {
                          setPathInput(value);
                          setOpenError(null);
                        }),
                      );
                    }}
                    spellcheck={false}
                    autocomplete="off"
                    disabled={submitting()}
                    class="h-[var(--control-height)] min-w-0 flex-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 font-mono text-base text-[var(--text-primary)] focus:outline-2 focus:-outline-offset-2 focus:outline-[var(--accent-border)] disabled:opacity-45 lg:text-ui"
                  />
                  <button
                    type="submit"
                    disabled={submitting()}
                    class="press-scale min-h-[var(--control-height)] min-w-11 shrink-0 rounded-lg bg-[var(--accent-soft)] px-3 text-ui font-medium text-[var(--text-primary)] enabled:hover:bg-[var(--bg-surface-hover)] disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    {t("workspace.go")}
                  </button>
                </div>
              </form>

              <div class="flex items-center gap-2">
                <button
                  type="button"
                  onClick={up}
                  disabled={!listing()?.parent || submitting()}
                  title={t("workspace.parent")}
                  aria-label={t("workspace.parent")}
                  class="press-scale inline-flex min-h-[var(--control-height)] shrink-0 items-center gap-1 rounded-lg px-2 text-ui text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)] disabled:cursor-not-allowed disabled:opacity-40"
                >
                  <svg
                    viewBox="0 0 16 16"
                    fill="none"
                    stroke="currentColor"
                    stroke-width="1.5"
                    class="size-4"
                  >
                    <path
                      stroke-linecap="round"
                      stroke-linejoin="round"
                      d="M8 12.5v-9m0 0L4.5 7M8 3.5 11.5 7"
                    />
                  </svg>
                  <span>{t("workspace.parent")}</span>
                </button>

                <Show when={segments().length > 0}>
                  <nav
                    ref={breadcrumbRef}
                    aria-label={t("workspace.path")}
                    class="flex min-w-0 flex-1 items-center overflow-x-auto whitespace-nowrap font-mono text-meta text-[var(--text-secondary)]"
                  >
                    <For each={segments()}>
                      {(segment, index) => (
                        <>
                          <Show when={index() > 0 && segments()[index() - 1]?.label !== "/"}>
                            <span class="text-[var(--text-muted)]" aria-hidden="true">
                              /
                            </span>
                          </Show>
                          <button
                            type="button"
                            disabled={submitting() || index() === segments().length - 1}
                            onClick={() => void load(segment.path, -1)}
                            aria-current={index() === segments().length - 1 ? "location" : undefined}
                            class={`min-h-[var(--control-height)] min-w-[var(--control-height)] shrink-0 rounded-md px-1 focus-visible:-outline-offset-2 ${
                              index() === segments().length - 1
                                ? "font-medium text-[var(--text-primary)]"
                                : "hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                            }`}
                          >
                            {segment.label}
                          </button>
                        </>
                      )}
                    </For>
                  </nav>
                </Show>

                <Show when={loading()}>
                  <span class="h-3 w-3 shrink-0 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-[var(--text-primary)]" />
                </Show>
              </div>

              <Show when={listing()}>
                <div class="flex items-center gap-2">
                  <div class="relative min-w-0 flex-1">
                    <svg
                      viewBox="0 0 16 16"
                      fill="none"
                      stroke="currentColor"
                      stroke-width="1.5"
                      class="pointer-events-none absolute left-2 top-1/2 size-4 -translate-y-1/2 text-[var(--text-muted)]"
                    >
                      <circle cx="7.2" cy="7.2" r="4.2" />
                      <path stroke-linecap="round" d="m10.5 10.5 3 3" />
                    </svg>
                    <input
                      type="text"
                      value={filterQuery()}
                      onInput={(event) => {
                        const value = event.currentTarget.value;
                        resize(() => setFilterQuery(value));
                      }}
                      placeholder={t("workspace.filterDirectories")}
                      aria-label={t("workspace.filterDirectories")}
                      disabled={submitting()}
                      class={`h-[var(--control-height)] w-full rounded-lg bg-[var(--bg-input)] pl-8 text-base text-[var(--text-primary)] placeholder:text-ui placeholder:text-[var(--text-muted)] focus:outline-2 focus:-outline-offset-2 focus:outline-[var(--accent-border)] disabled:opacity-45 lg:text-ui ${filterQuery() ? "pr-12" : "pr-2"}`}
                    />
                    <Show when={filterQuery().length > 0}>
                      <button
                        type="button"
                        onClick={() => resize(() => setFilterQuery(""))}
                        aria-label={t("sidebar.clearSearch")}
                        class="absolute right-0 top-0 flex size-[var(--control-height)] items-center justify-center rounded-lg text-[var(--text-muted)] hover:text-[var(--text-primary)] focus-visible:-outline-offset-2"
                      >
                        <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="size-4" aria-hidden="true">
                          <path stroke-linecap="round" d="m4 4 8 8m0-8-8 8" />
                        </svg>
                      </button>
                    </Show>
                  </div>

                  <Show when={hiddenCount() > 0}>
                    <button
                      type="button"
                      onClick={() => resize(() => setShowHidden((v) => !v))}
                      aria-pressed={showHidden()}
                      class={`press-scale min-h-[var(--control-height)] shrink-0 rounded-lg px-2 text-ui ${
                        showHidden()
                          ? "bg-[var(--session-active-bg)] font-semibold text-[var(--session-active-fg)]"
                          : "text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                      }`}
                    >
                      {t("workspace.hiddenDirectories", { count: hiddenCount() })}
                    </button>
                  </Show>
                </div>
              </Show>

              <div ref={contentRef} class="flex min-h-32 flex-1 flex-col gap-2">
                <Show when={loadError() ?? openError()}>
                  {(message) => (
                    <div
                      role="alert"
                      class="flex flex-wrap items-center justify-between gap-2 break-words rounded-lg bg-[var(--danger-soft)] px-3 py-2 text-ui text-[var(--danger)]"
                    >
                      <span class="min-w-0 flex-1">{message()}</span>
                      <Show when={loadError()}>
                        <button
                          type="button"
                          onClick={() => void load(undefined, -1)}
                          class="min-h-[var(--control-height)] shrink-0 rounded-lg px-2 text-ui font-medium hover:bg-[var(--bg-surface)]"
                        >
                          {t("workspace.defaultDirectory")}
                        </button>
                      </Show>
                    </div>
                  )}
                </Show>

                <div
                  ref={listRef}
                  class="min-h-24 flex-1 overflow-y-auto"
                >
                  <For each={visibleDirectories()}>
                    {(directory) => {
                      const existing = () => workspaceByPath().get(directory.path);
                      return (
                        <button
                          type="button"
                          onClick={() => void load(directory.path)}
                          disabled={submitting()}
                          title={directory.path}
                          class="flex min-h-[var(--control-height)] w-full items-center gap-2 rounded-lg px-2 py-2 text-left enabled:hover:bg-[var(--bg-surface-hover)] focus-visible:-outline-offset-2 disabled:cursor-not-allowed disabled:opacity-45"
                        >
                          <svg
                            viewBox="0 0 20 20"
                            fill="none"
                            stroke="currentColor"
                            stroke-width="1.5"
                            aria-hidden="true"
                            class={`size-4 shrink-0 ${
                              directory.name.startsWith(".")
                                ? "text-[var(--text-muted)]/60"
                                : "text-[var(--text-muted)]"
                            }`}
                          >
                            <path d="M2.5 5.5A1.5 1.5 0 0 1 4 4h3.2c.4 0 .78.16 1.06.44l1.1 1.1c.28.28.66.44 1.06.44H16a1.5 1.5 0 0 1 1.5 1.5v6.5A1.5 1.5 0 0 1 16 15.5H4A1.5 1.5 0 0 1 2.5 14V5.5Z" />
                          </svg>
                          <span class="min-w-0 flex-1 truncate font-mono text-ui">
                            {directory.name}
                          </span>
                          <Show when={existing()}>
                            {(ws) => (
                              <span class="inline-flex shrink-0 items-center gap-1 text-meta text-[var(--text-secondary)]">
                                <span
                                  class={`size-2 rounded-full ${workspaceDotClass(ws().status)}`}
                                />
                                <span>
                                  {ws().status === "running"
                                    ? t("workspace.status.running")
                                    : t("workspace.openedBadge")}
                                </span>
                              </span>
                            )}
                          </Show>
                        </button>
                      );
                    }}
                  </For>

                  <Show when={listing() && visibleDirectories().length === 0}>
                    <div class="px-3 py-6 text-center text-ui text-[var(--text-muted)]">
                      {filterQuery().trim()
                        ? t("workspace.noMatchingDirectories")
                        : hiddenCount() > 0 && !showHidden()
                          ? t("workspace.onlyHiddenDirectories", { count: hiddenCount() })
                          : t("workspace.emptyDirectory")}
                    </div>
                  </Show>
                </div>
              </div>
            </div>

            <footer
              class="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-[var(--border-subtle)] px-4 py-3 sm:px-6"
            >
              <Show when={pathDiverged()}>
                <span class="min-w-0 text-meta text-[var(--warn)]">
                  {t("workspace.pathNotApplied")}
                </span>
              </Show>
              <div class="ml-auto flex min-w-0 max-w-full items-center gap-2">
                <button
                  type="button"
                  onClick={close}
                  disabled={submitting()}
                  class="press-scale min-h-[var(--control-height)] shrink-0 rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] disabled:pointer-events-none disabled:opacity-45"
                >
                  {t("workspace.cancel")}
                </button>
                <button
                  type="button"
                  onClick={() => void selectFolder()}
                  disabled={selectDisabled()}
                  title={pathInput().trim() || listing()?.path || undefined}
                  class="press-scale inline-flex min-h-[var(--control-height)] min-w-0 max-w-[220px] items-center gap-2 rounded-lg bg-[var(--btn-primary-bg)] px-4 py-2 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-45"
                >
                  <Show when={submitting()}>
                    <span class="h-3 w-3 shrink-0 animate-spin rounded-full border-[1.5px] border-current/30 border-t-current" />
                  </Show>
                  <span class="truncate">
                    {submitting()
                      ? t("workspace.startingAction")
                      : targetFolderLabel()
                        ? t("workspace.selectTarget", { name: targetFolderLabel() })
                        : t("workspace.selectFolder")}
                  </span>
                </button>
              </div>
            </footer>
          </div>
        </div>
      </Portal>
    </Show>
  );
}
