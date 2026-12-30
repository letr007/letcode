import { For, Show, createEffect, createMemo, createSignal, onCleanup } from "solid-js";
import { useModalExit } from "./useModalExit";
import { useCommandGrow } from "./useCommandGrow";
import { t } from "../i18n";
import {
  attachSkill,
  clearAttachedSkills,
  detachSkill,
  store,
} from "../store";

interface SkillsModalProps {
  open: boolean;
  onClose: () => void;
}

export function SkillsModal(props: SkillsModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [query, setQuery] = createSignal("");
  let searchInputRef: HTMLInputElement | undefined;

  createEffect(() => {
    if (!props.open) {
      setQuery("");
      return;
    }
    requestAnimationFrame(() => searchInputRef?.focus());
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        props.onClose();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown));
  });

  const allSkills = () => store.snapshot?.settings.skills ?? [];

  const filteredSkills = createMemo(() => {
    const list = allSkills();
    const q = query().trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (item) =>
        item.name.toLowerCase().includes(q) ||
        item.description.toLowerCase().includes(q) ||
        item.location.toLowerCase().includes(q),
    );
  });

  const attachedCount = () => store.attachedSkills.length;

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-4`}
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            props.onClose();
          }
        }}
      >
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t("skills.title")}
          ref={modalRef}
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex max-h-[85dvh] w-full max-w-[580px] flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:rounded-2xl`}
        >
          <header class="flex shrink-0 items-start justify-between gap-4 px-4 py-4 sm:px-6">
            <div class="min-w-0">
              <div class="flex items-baseline gap-2">
                <h2 class="text-lg font-semibold">
                  {t("skills.title")}
                </h2>
                <span class="text-ui tabular-nums text-[var(--text-muted)]">
                  {allSkills().length}
                </span>
              </div>
              <p class="mt-1 text-ui text-[var(--text-secondary)]">
                {t("skills.subtitle")}
              </p>
            </div>
            <button
              type="button"
              onClick={() => props.onClose()}
              aria-label={t("settings.close")}
              class="press-scale -mr-2 grid size-[var(--control-height)] shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-5">
                <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
              </svg>
            </button>
          </header>

          <Show when={allSkills().length > 0}>
            <div class="mx-4 mb-2 flex shrink-0 items-center gap-2 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] pl-3 focus-within:border-[var(--accent)] focus-within:outline-2 focus-within:outline-offset-1 focus-within:outline-[var(--accent-border)] sm:mx-6">
              <svg
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                aria-hidden="true"
                class="size-4 shrink-0 text-[var(--text-muted)]"
              >
                <circle cx="7.2" cy="7.2" r="4.2" />
                <path stroke-linecap="round" d="m10.5 10.5 3 3" />
              </svg>
              <input
                ref={searchInputRef}
                type="text"
                value={query()}
                onInput={(e) => setQuery(e.currentTarget.value)}
                aria-label={t("skills.search")}
                placeholder={t("skills.search")}
                class="min-h-[var(--control-height)] min-w-0 flex-1 bg-transparent pr-2 text-base placeholder:text-[var(--text-muted)] focus:outline-none sm:text-sm"
              />
              <Show when={query().length > 0}>
                <button
                  type="button"
                  onClick={() => setQuery("")}
                  aria-label={t("settings.clearSearch")}
                  class="grid size-[var(--control-height)] shrink-0 place-items-center rounded-lg text-[var(--text-secondary)] hover:text-[var(--text-primary)] focus-visible:-outline-offset-2"
                >
                  <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-4">
                    <path stroke-linecap="round" d="m4 4 8 8M12 4l-8 8" />
                  </svg>
                </button>
              </Show>
            </div>
          </Show>

          <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-2 pb-4 pt-1 sm:px-4">
            <Show
              when={allSkills().length > 0}
              fallback={
                <div class="px-4 py-8 text-center text-sm text-[var(--text-muted)]">
                  {t("skills.empty")}
                </div>
              }
            >
              <Show
                when={filteredSkills().length > 0}
                fallback={
                  <div class="px-4 py-8 text-center text-sm text-[var(--text-muted)]">
                    {t("skills.noMatches")}
                  </div>
                }
              >
                <div class="space-y-1">
                  <For each={filteredSkills()}>
                    {(skill) => {
                      const attached = () => store.attachedSkills.includes(skill.name);
                      return (
                        <button
                          type="button"
                          onClick={() => {
                            if (attached()) {
                              detachSkill(skill.name);
                            } else {
                              attachSkill(skill.name);
                            }
                          }}
                          aria-pressed={attached()}
                          class={`flex min-h-11 w-full items-start justify-between gap-3 rounded-lg px-2 py-3 text-left transition-colors duration-[var(--motion-hover)] ${
                            attached() ? "bg-[var(--accent-soft)]" : "hover:bg-[var(--bg-surface-hover)]"
                          }`}
                        >
                          <div class="min-w-0 flex-1">
                            <div class="flex flex-wrap items-baseline gap-x-2 gap-y-1 [overflow-wrap:anywhere]">
                              <span class="font-mono text-sm font-semibold">
                                ${skill.name}
                              </span>
                              <Show when={skill.location}>
                                <span class="text-meta text-[var(--text-muted)]">
                                  {skill.location}
                                </span>
                              </Show>
                            </div>
                            <Show when={skill.description}>
                              <p class="mt-1 line-clamp-2 text-ui text-[var(--text-secondary)] [overflow-wrap:anywhere]">
                                {skill.description}
                              </p>
                            </Show>
                          </div>
                          <span class="inline-flex min-w-20 shrink-0 items-center justify-end gap-1 text-ui font-medium">
                            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-4">
                              <path stroke-linecap="round" stroke-linejoin="round" d={attached() ? "m3.5 8.5 3 3 6-6.5" : "M8 3v10M3 8h10"} />
                            </svg>
                            <span>{attached() ? t("skills.attached") : t("skills.attach")}</span>
                          </span>
                        </button>
                      );
                    }}
                  </For>
                </div>
              </Show>
            </Show>
          </div>

          <Show when={attachedCount() > 0}>
            <div class="flex shrink-0 flex-wrap items-center justify-between gap-2 border-t border-[var(--border-subtle)] px-4 py-3 text-ui sm:px-6">
              <span class="text-[var(--text-secondary)]">
                {t("skills.selectedCount", { count: attachedCount() })}
              </span>
              <div class="ml-auto flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => clearAttachedSkills()}
                  class="min-h-[var(--control-height)] rounded-lg px-2 py-1 text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  {t("skills.clearAll")}
                </button>
                <button
                  type="button"
                  onClick={() => props.onClose()}
                  class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--accent)] px-4 py-1 font-medium text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
                >
                  {t("settings.close")}
                </button>
              </div>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
