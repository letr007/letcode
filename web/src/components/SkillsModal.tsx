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
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-black/60 backdrop-blur-[3px] sm:items-center sm:p-4`}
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
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex max-h-[84dvh] w-full max-w-lg flex-col overflow-hidden rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] shadow-[var(--shadow-elevated)] sm:rounded-2xl`}
        >
          <div class="flex items-start justify-between gap-3 border-b border-[var(--border-subtle)] px-5 py-4">
            <div class="min-w-0">
              <div class="flex items-center gap-2">
                <h2 class="text-[15px] font-semibold text-[var(--text-primary)]">
                  {t("skills.title")}
                </h2>
                <span class="rounded-full bg-[var(--bg-surface)] px-2 py-0.5 font-mono text-[11px] text-[var(--text-muted)]">
                  {allSkills().length}
                </span>
              </div>
              <p class="mt-0.5 text-[12px] text-[var(--text-muted)]">
                {t("skills.subtitle")}
              </p>
            </div>
            <button
              type="button"
              onClick={() => props.onClose()}
              aria-label={t("settings.close")}
              class="press-scale flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.8" class="h-4 w-4">
                <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
              </svg>
            </button>
          </div>

          <Show when={allSkills().length > 0}>
            <div class="flex items-center gap-2 border-b border-[var(--border-subtle)] px-4 py-2.5">
              <svg
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                stroke-width="1.5"
                class="h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
              >
                <circle cx="7.2" cy="7.2" r="4.2" />
                <path stroke-linecap="round" d="m10.5 10.5 3 3" />
              </svg>
              <input
                ref={searchInputRef}
                type="text"
                value={query()}
                onInput={(e) => setQuery(e.currentTarget.value)}
                placeholder={t("skills.search")}
                class="w-full bg-transparent text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none"
              />
              <Show when={query().length > 0}>
                <button
                  type="button"
                  onClick={() => setQuery("")}
                  class="rounded px-1.5 py-0.5 text-[11px] text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                >
                  ×
                </button>
              </Show>
            </div>
          </Show>

          <div class="min-h-0 flex-1 overflow-y-auto px-4 py-3">
            <Show
              when={allSkills().length > 0}
              fallback={
                <div class="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)]/50 px-5 py-8 text-center text-[12.5px] text-[var(--text-muted)]">
                  {t("skills.empty")}
                </div>
              }
            >
              <Show
                when={filteredSkills().length > 0}
                fallback={
                  <div class="py-8 text-center text-[12.5px] text-[var(--text-muted)]">
                    {t("skills.noMatches")}
                  </div>
                }
              >
                <div class="space-y-1.5">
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
                          class={`flex w-full items-start justify-between gap-3 rounded-xl border px-3.5 py-2.5 text-left transition ${
                            attached()
                              ? "border-[var(--accent-border)] bg-[var(--accent-soft)]/70"
                              : "border-[var(--border-subtle)] bg-[var(--bg-surface)] hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)]"
                          }`}
                        >
                          <div class="min-w-0 flex-1">
                            <div class="flex flex-wrap items-center gap-1.5">
                              <span
                                class={`font-mono text-[12.5px] font-semibold ${
                                  attached() ? "text-[var(--accent)]" : "text-[var(--text-primary)]"
                                }`}
                              >
                                ${skill.name}
                              </span>
                              <Show when={skill.location}>
                                <span class="rounded bg-[var(--bg-canvas)]/80 px-1.5 py-0.5 text-[10px] text-[var(--text-muted)]">
                                  {skill.location}
                                </span>
                              </Show>
                            </div>
                            <Show when={skill.description}>
                              <p class="mt-1 line-clamp-2 text-[11.5px] leading-snug text-[var(--text-muted)]">
                                {skill.description}
                              </p>
                            </Show>
                          </div>
                          <span
                            class={`mt-0.5 inline-flex shrink-0 items-center gap-1 rounded-lg border px-2.5 py-1 text-[11px] font-medium ${
                              attached()
                                ? "border-[var(--accent-border)] bg-[var(--accent)] text-[var(--accent-ink)]"
                                : "border-[var(--border-subtle)] bg-[var(--bg-canvas)] text-[var(--text-secondary)]"
                            }`}
                          >
                            <Show when={attached()}>
                              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" class="h-3 w-3">
                                <path stroke-linecap="round" stroke-linejoin="round" d="m3.5 8.5 3 3 6-6.5" />
                              </svg>
                            </Show>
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
            <div class="flex items-center justify-between gap-3 border-t border-[var(--border-subtle)] bg-[var(--bg-sidebar)]/60 px-5 py-3 text-[12px]">
              <span class="text-[var(--text-secondary)]">
                {t("skills.selectedCount", { count: attachedCount() })}
              </span>
              <div class="flex items-center gap-2">
                <button
                  type="button"
                  onClick={() => clearAttachedSkills()}
                  class="rounded-lg px-2.5 py-1 text-[11.5px] text-[var(--text-muted)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                >
                  {t("skills.clearAll")}
                </button>
                <button
                  type="button"
                  onClick={() => props.onClose()}
                  class="press-scale rounded-lg bg-[var(--accent)] px-3 py-1 text-[11.5px] font-medium text-[var(--accent-ink)] hover:bg-[var(--accent-hover)]"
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
