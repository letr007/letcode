import { For, Show, createEffect, createMemo, createSignal, on, onCleanup } from "solid-js";
import { useModalExit } from "./useModalExit";
import { useCommandGrow } from "./useCommandGrow";
import { animatePanelSwitch, prefersReducedMotion, useNavIndicator } from "./useNavIndicator";
import * as api from "../api";
import { t } from "../i18n";
import { showNotice, store } from "../store";
import type { AgentsCatalogResponse, ExpertAgentView } from "../types";
import { formatConfigError } from "./configError";
import { SegmentedControl, SelectMenu } from "./SelectMenu";
import { ToggleSwitch } from "./ToggleSwitch";

interface AgentsModalProps {
  open: boolean;
  onClose: () => void;
}

export function AgentsModal(props: AgentsModalProps) {
  const { mounted, closing } = useModalExit(() => props.open);
  let modalRef: HTMLDivElement | undefined;
  let navRef: HTMLElement | undefined;
  let contentRef: HTMLDivElement | undefined;
  let panelAnimation: Animation | undefined;
  useCommandGrow(() => props.open, () => modalRef);
  const [catalog, setCatalog] = createSignal<AgentsCatalogResponse | null>(null);
  const experts = () => catalog()?.experts ?? [];
  const [selectedName, setSelectedName] = createSignal<string | null>(null);
  const [draftModels, setDraftModels] = createSignal<string[]>([]);
  const [modelFilter, setModelFilter] = createSignal("");
  const [loading, setLoading] = createSignal(false);
  const [saving, setSaving] = createSignal(false);
  const [error, setError] = createSignal<string | null>(null);
  const [pendingDiscard, setPendingDiscard] = createSignal<(() => void) | null>(null);

  async function loadAgents() {
    setLoading(true);
    setError(null);
    try {
      const resp = await api.fetchAgents();
      setCatalog(resp);
      const cur = selectedName();
      const target =
        (cur && resp.experts.find((item) => item.agent_name === cur)) ||
        resp.experts[0] ||
        null;
      if (target) {
        setSelectedName(target.agent_name);
        setDraftModels([...target.allowed_models]);
      }
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setLoading(false);
    }
  }

  createEffect(() => {
    if (!props.open) {
      setModelFilter("");
      setPendingDiscard(null);
      return;
    }
    void loadAgents();
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        if (pendingDiscard()) {
          setPendingDiscard(null);
          return;
        }
        guardUnsaved(props.onClose);
      }
    };
    document.addEventListener("keydown", onKeyDown);
    onCleanup(() => document.removeEventListener("keydown", onKeyDown));
  });

  const selectedExpert = createMemo(() => {
    const name = selectedName();
    return experts().find((item) => item.agent_name === name) ?? experts()[0] ?? null;
  });

  const navIndicator = useNavIndicator({
    open: () => props.open,
    activeKey: () => selectedExpert()?.agent_name ?? null,
    container: () => navRef,
    itemCount: () => experts().length,
  });

  createEffect(
    on(
      () => selectedExpert()?.agent_name ?? null,
      (nextName, prevName) => {
        if (!props.open || !nextName || !prevName || nextName === prevName) return;
        const list = experts();
        const prevIndex = list.findIndex((item) => item.agent_name === prevName);
        const nextIndex = list.findIndex((item) => item.agent_name === nextName);
        const direction = prevIndex >= 0 && nextIndex >= 0 && nextIndex < prevIndex ? -1 : 1;
        panelAnimation = animatePanelSwitch(contentRef, direction, panelAnimation);
      },
      { defer: true },
    ),
  );

  onCleanup(() => panelAnimation?.cancel());

  function guardUnsaved(action: () => void) {
    if (isDirty()) {
      setPendingDiscard(() => action);
      return;
    }
    setPendingDiscard(null);
    action();
  }

  function confirmDiscard() {
    const action = pendingDiscard();
    setPendingDiscard(null);
    action?.();
  }

  function selectExpert(expert: ExpertAgentView) {
    if (expert.agent_name === selectedName()) return;
    guardUnsaved(() => {
      setSelectedName(expert.agent_name);
      setDraftModels([...expert.allowed_models]);
      setError(null);
    });
  }

  function toggleModel(modelId: string) {
    setDraftModels((prev) =>
      prev.includes(modelId)
        ? prev.filter((id) => id !== modelId)
        : [...prev, modelId],
    );
  }

  function setDefaultModel(modelId: string, trigger?: HTMLElement) {
    setDraftModels((prev) => [modelId, ...prev.filter((id) => id !== modelId)]);
    if (trigger && !prefersReducedMotion()) {
      trigger.animate([{ opacity: 0.55 }, { opacity: 1 }], {
        duration: 180,
        easing: "ease-out",
      });
    }
  }

  const allModels = () => store.snapshot?.settings.models ?? [];
  const filteredModels = createMemo(() => {
    const q = modelFilter().trim().toLowerCase();
    const list = allModels();
    if (!q) return list;
    return list.filter(
      (m) => m.label.toLowerCase().includes(q) || m.id.toLowerCase().includes(q),
    );
  });

  const isDirty = createMemo(() => {
    const expert = selectedExpert();
    if (!expert) return false;
    const draft = draftModels();
    return (
      expert.allowed_models.length !== draft.length ||
      expert.allowed_models.some((id, index) => id !== draft[index])
    );
  });

  createEffect(() => {
    if (!isDirty()) {
      setPendingDiscard(null);
    }
  });

  const effortOptions = createMemo(() => {
    const expert = selectedExpert();
    const levels = [...(expert?.reasoning_efforts ?? [])];
    const current = expert?.reasoning_effort;
    if (current && !levels.includes(current)) levels.push(current);
    return [
      { value: "", label: t("agents.reasoningInherit") },
      ...levels.map((level) => ({ value: level, label: level })),
    ];
  });

  async function saveRouteSetting(
    key: "reasoning_effort" | "backend" | "fallback_to_main" | "follow_main",
    value: string | boolean,
  ) {
    const expert = selectedExpert();
    const current = catalog();
    if (!expert || !current || saving()) return;
    setSaving(true);
    setError(null);
    try {
      const next = await api.updateConfig({
        revision: current.revision,
        set_entry: {
          path: ["agents", expert.agent_name, key],
          kind: typeof value === "boolean" ? "bool" : "text",
          value: String(value),
          delete: value === "",
        },
      });
      setCatalog({
        revision: next.revision,
        experts: current.experts.map((item) =>
          item.agent_name === expert.agent_name
            ? { ...item, [key]: value === "" ? undefined : value }
            : item,
        ),
      });
      showNotice(t("agents.saved", { name: expert.agent_name }));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setSaving(false);
    }
  }

  async function saveAllowedModels(nextModels: string[]) {
    const expert = selectedExpert();
    const current = catalog();
    if (!expert || !current || expert.follow_main || saving()) return;
    setSaving(true);
    setError(null);
    try {
      const next = await api.updateAgentModels(expert.agent_name, nextModels, current.revision);
      setCatalog(next);
      setDraftModels([...nextModels]);
      showNotice(t("agents.saved", { name: expert.agent_name }));
    } catch (err) {
      setError(formatConfigError(err));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Show when={mounted()}>
      <div
        class={`${closing() ? "anim-backdrop-out" : "anim-backdrop"} fixed inset-0 z-50 flex items-end justify-center bg-[var(--bg-sidebar)]/65 backdrop-blur-[2px] sm:items-center sm:p-4`}
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            guardUnsaved(props.onClose);
          }
        }}
      >
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t("agents.title")}
          ref={modalRef}
          class={`${closing() ? "anim-modal-out" : "anim-modal"} flex h-[92dvh] w-full max-w-3xl flex-col overflow-hidden rounded-t-2xl bg-[var(--bg-elevated)] text-ui text-[var(--text-primary)] shadow-[var(--shadow-elevated)] [overflow-wrap:anywhere] sm:h-[min(640px,84dvh)] sm:rounded-2xl`}
        >
          <div class="flex items-start justify-between gap-3 border-b border-[var(--border-subtle)] px-4 py-3 sm:px-6 sm:py-4">
            <div class="min-w-0">
              <h2 class="text-base font-semibold text-[var(--text-primary)]">
                {t("agents.title")}
              </h2>
              <p class="mt-1 text-meta text-[var(--text-muted)]">
                {t("agents.subtitle")}
              </p>
            </div>
            <button
              type="button"
              onClick={() => guardUnsaved(props.onClose)}
              aria-label={t("settings.close")}
              class="press-scale -me-2 flex size-11 shrink-0 items-center justify-center rounded-lg text-[var(--text-muted)] sm:me-0 sm:size-[var(--control-height)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" class="h-4 w-4">
                <path stroke-linecap="round" d="M5 5l10 10M15 5 5 15" />
              </svg>
            </button>
          </div>

          <div
            class="accordion-grid"
            data-open={pendingDiscard() ? "true" : "false"}
            inert={!pendingDiscard() ? true : undefined}
          >
            <div class="accordion-inner">
              <div
                role={pendingDiscard() ? "alert" : undefined}
                class="flex flex-wrap items-center justify-between gap-2 border-b border-[var(--warn-border)] bg-[var(--warn-soft)] px-4 py-2 text-meta text-[var(--warn)]"
              >
                <span>{t("settings.unsavedPrompt")}</span>
                <div class="flex items-center gap-2">
                  <button
                    type="button"
                    onClick={() => setPendingDiscard(null)}
                    class="settings-action press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 text-ui font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
                  >
                    {t("settings.keepEditing")}
                  </button>
                  <button
                    type="button"
                    onClick={confirmDiscard}
                    class="settings-action press-scale rounded-lg bg-[var(--danger)] px-3 text-ui font-medium text-[var(--bg-canvas)] hover:opacity-90"
                  >
                    {t("settings.discardChanges")}
                  </button>
                </div>
              </div>
            </div>
          </div>

          <Show when={error()}>
            {(err) => (
              <div role="alert" class="anim-inline-in border-b border-[var(--danger-border)] bg-[var(--danger-soft)] px-4 py-2 text-meta text-[var(--danger)]">
                {err()}
              </div>
            )}
          </Show>

          <Show
            when={!loading() || experts().length > 0}
            fallback={
              <div class="flex flex-1 items-center justify-center text-meta text-[var(--text-muted)]">
                {t("messages.loading")}
              </div>
            }
          >
            <div class="flex min-h-0 flex-1 flex-col sm:flex-row">
              <nav
                ref={navRef}
                class="relative flex shrink-0 gap-1 overflow-x-auto border-b border-[var(--border-subtle)] bg-[var(--bg-sidebar)] p-2 sm:w-[220px] sm:flex-col sm:overflow-y-auto sm:border-b-0 sm:border-r"
              >
                <span
                  aria-hidden="true"
                  class="nav-pill-indicator"
                  style={navIndicator.style()}
                />
                <For each={experts()}>
                  {(expert) => {
                    const active = () =>
                      selectedExpert()?.agent_name === expert.agent_name;
                    return (
                      <button
                        type="button"
                        data-nav-key={expert.agent_name}
                        aria-current={active() ? "true" : undefined}
                        disabled={saving()}
                        onClick={() => selectExpert(expert)}
                        class={`settings-action press-scale relative z-10 max-w-full shrink-0 rounded-lg px-3 py-2 text-left sm:w-full ${
                          active()
                            ? "text-[var(--text-primary)]"
                            : "text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)]"
                        }`}
                      >
                        <div class="flex items-center justify-between gap-2">
                          <span class="truncate font-mono text-ui font-semibold">
                            {expert.agent_name}
                          </span>
                          <span class="shrink-0 text-meta text-[var(--text-muted)]">
                            {expert.follow_main
                              ? t("agents.followingMain")
                              : expert.allowed_models.length > 0
                                ? t("agents.selectedCount", { count: expert.allowed_models.length })
                                : t("agents.allAllowed")}
                          </span>
                        </div>
                        <Show when={!expert.follow_main && (expert.allowed_models[0] ?? expert.route_id)}>
                          <div class="mt-1 truncate font-mono text-meta text-[var(--text-muted)]">
                            {expert.allowed_models[0] ?? expert.route_id}
                          </div>
                        </Show>
                      </button>
                    );
                  }}
                </For>
              </nav>

              <Show when={selectedExpert()}>
                {(expert) => (
                  <div ref={contentRef} class="min-h-0 min-w-0 flex-1 overflow-y-auto overscroll-contain px-4 pb-[max(1rem,env(safe-area-inset-bottom))] sm:px-6 sm:[scrollbar-gutter:stable]">
                    <div class="sticky top-0 z-10 flex flex-wrap items-center justify-between gap-2 border-b border-[var(--border-subtle)] bg-[var(--bg-elevated)] py-3">
                      <div class="min-w-0 flex-[1_1_8rem]">
                        <h3 class="font-mono text-sm font-semibold text-[var(--text-primary)]">
                          {expert().agent_name}
                        </h3>
                        <Show when={expert().follow_main || (expert().allowed_models[0] ?? expert().route_id)}>
                          <span class="mt-1 block truncate font-mono text-meta text-[var(--text-muted)]">
                            {expert().follow_main
                              ? t("agents.followingMain")
                              : `${t("agents.defaultRoute")} · ${expert().allowed_models[0] ?? expert().route_id}`}
                          </span>
                        </Show>
                      </div>
                      <div class="flex items-center gap-2">
                        <Show when={draftModels().length > 0}>
                          <button
                            type="button"
                            disabled={saving() || expert().follow_main}
                            onClick={() => void saveAllowedModels([])}
                            class="settings-action press-scale rounded-lg px-2 text-ui text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)] disabled:opacity-50"
                          >
                            {t("agents.resetDefault")}
                          </button>
                        </Show>
                        <button
                          type="button"
                          disabled={saving() || expert().follow_main || !isDirty()}
                          onClick={() => void saveAllowedModels(draftModels())}
                          aria-busy={saving()}
                          class="settings-submit settings-action press-scale rounded-lg bg-[var(--btn-primary-bg)] px-4 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:opacity-90 disabled:opacity-40"
                        >
                          <Show when={saving()}>
                            <span aria-hidden="true" class="size-3 animate-spin rounded-full border-[1.5px] border-current border-t-transparent motion-reduce:animate-none" />
                          </Show>
                          <span>{t("settings.providers.save")}</span>
                        </button>
                      </div>
                    </div>

                    <div class="flex flex-wrap items-start gap-4 border-b border-[var(--border-subtle)] py-4">
                      <div class="flex w-full items-center justify-between gap-3">
                        <div>
                          <div class="font-medium">{t("agents.followMain")}</div>
                          <p class="mt-1 text-meta text-[var(--text-muted)]">
                            {t("agents.followMainHint")}
                          </p>
                        </div>
                        <ToggleSwitch
                          checked={expert().follow_main}
                          disabled={loading() || saving()}
                          ariaLabel={t("agents.followMain")}
                          onChange={() => void saveRouteSetting("follow_main", !expert().follow_main)}
                        />
                      </div>
                      <Show when={expert().reasoning_efforts.length > 0 || expert().reasoning_effort}>
                        <div class="min-w-0 flex-[1_1_12rem]">
                          <div class="mb-1 text-ui font-medium text-[var(--text-secondary)]">
                            {t("agents.reasoningEffort")}
                          </div>
                          <SelectMenu
                            value={expert().reasoning_effort ?? ""}
                            options={effortOptions()}
                            disabled={saving()}
                            mono={Boolean(expert().reasoning_effort)}
                            ariaLabel={t("agents.reasoningEffort")}
                            onChange={(value) => void saveRouteSetting("reasoning_effort", value)}
                          />
                        </div>
                      </Show>
                      <Show when={expert().agent_name === "historian"}>
                        <div class="flex w-full items-center justify-between gap-3">
                          <div>
                            <div class="font-medium">{t("agents.historianFallback")}</div>
                            <p class="mt-1 text-meta text-[var(--text-muted)]">
                              {t("agents.historianFallbackHint")}
                            </p>
                          </div>
                          <ToggleSwitch
                            checked={expert().fallback_to_main ?? false}
                            disabled={saving()}
                            ariaLabel={t("agents.historianFallback")}
                            onChange={() => void saveRouteSetting("fallback_to_main", !expert().fallback_to_main)}
                          />
                        </div>
                      </Show>
                      <Show when={expert().backend}>
                        {(backend) => (
                          <div class="min-w-0 flex-[1_1_12rem]">
                            <div class="mb-1 text-ui font-medium text-[var(--text-secondary)]">
                              {t("agents.reviewerBackend")}
                            </div>
                            <SegmentedControl
                              value={backend()}
                              options={[
                                { value: "chat", label: t("agents.backendChat") },
                                { value: "jev", label: t("agents.backendJev") },
                              ]}
                              disabled={saving()}
                              ariaLabel={t("agents.reviewerBackend")}
                              onChange={(value) => void saveRouteSetting("backend", value)}
                            />
                            <p class="mt-1 text-meta text-[var(--text-muted)]">
                              {t("agents.backendHint")}
                            </p>
                          </div>
                        )}
                      </Show>
                    </div>

                    <div class="pt-4 pb-2">
                      <p class="mb-2 text-meta text-[var(--text-muted)]">{t("agents.modelOrderHint")}</p>
                      <input
                        type="text"
                        value={modelFilter()}
                        onInput={(e) => setModelFilter(e.currentTarget.value)}
                        placeholder={t("settings.modelSearch")}
                        aria-label={t("settings.modelSearch")}
                        class="settings-input text-ui"
                      />
                    </div>

                    <div>
                      <div class="space-y-1">
                        <For each={filteredModels()}>
                          {(model) => {
                            const checked = () => draftModels().includes(model.id);
                            const isDefault = () => draftModels()[0] === model.id;
                            return (
                              <div class="flex items-center gap-2">
                              <button
                                type="button"
                                disabled={saving() || expert().follow_main}
                                aria-pressed={checked()}
                                onClick={() => toggleModel(model.id)}
                                class={`settings-choice press-scale flex min-w-0 flex-1 items-center justify-between gap-3 rounded-lg px-2 py-2 text-left disabled:cursor-not-allowed disabled:opacity-50 ${
                                  checked()
                                    ? "bg-[var(--accent-soft)] text-[var(--text-primary)]"
                                    : "text-[var(--text-secondary)] enabled:hover:bg-[var(--bg-surface-hover)] enabled:hover:text-[var(--text-primary)]"
                                }`}
                              >
                                <div class="min-w-0">
                                  <div class="truncate text-ui font-medium">
                                    {model.label}
                                  </div>
                                  <div class="truncate font-mono text-meta text-[var(--text-muted)]">
                                    {model.id}
                                  </div>
                                </div>
                                <span
                                  class={`flex h-4 w-4 shrink-0 items-center justify-center rounded-md border transition-colors duration-150 ${
                                    checked()
                                      ? "border-[var(--text-primary)] bg-[var(--text-primary)] text-[var(--bg-canvas)]"
                                      : "border-[var(--border-strong)]"
                                  }`}
                                >
                                  <Show when={checked()}>
                                    <svg viewBox="0 0 12 12" fill="none" stroke="currentColor" stroke-width="1.5" class="anim-check-in size-3">
                                      <path stroke-linecap="round" stroke-linejoin="round" d="M2.2 6.3 4.7 8.8 9.8 3.5" />
                                    </svg>
                                  </Show>
                                </span>
                              </button>
                              <Show when={checked()}>
                                <button
                                  type="button"
                                  disabled={saving() || expert().follow_main || isDefault()}
                                  onClick={(e) => setDefaultModel(model.id, e.currentTarget)}
                                  class={`settings-action anim-inline-in press-scale shrink-0 rounded-lg border px-2 text-meta disabled:opacity-60 ${
                                    isDefault()
                                      ? "border-[var(--border-strong)] bg-[var(--bg-surface)] font-medium text-[var(--text-primary)]"
                                      : "border-[var(--border-subtle)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                                  }`}
                                >
                                  {t(isDefault() ? "agents.defaultModel" : "agents.setDefault")}
                                </button>
                              </Show>
                              </div>
                            );
                          }}
                        </For>
                      </div>
                    </div>
                  </div>
                )}
              </Show>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
