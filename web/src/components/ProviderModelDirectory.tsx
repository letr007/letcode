import { For, Show, batch, createMemo, createResource, createSignal, onCleanup } from "solid-js";
import { chatgpt } from "../api";
import { chatGptStatus, providerDisplayName } from "./providerModelConfig";
import { ChatGptLogin } from "./ChatGptLogin";
import { createDirectoryReflow } from "./providerMotion";
import { SelectMenu, type SelectOption } from "./SelectMenu";
import { t } from "../i18n";
import type { ConfigSnapshotResponse, ProviderConfigView, ProviderModelConfigView } from "../types";

interface Props {
  config: ConfigSnapshotResponse;
  busy: boolean;
  onInspect: (provider: string, model: ProviderModelConfigView, event: MouseEvent) => void;
  onCreateModel: (provider: string, event: MouseEvent) => void;
  onChatGptConnect: (account: string, model: string) => Promise<ConfigSnapshotResponse>;
  onCreateProvider: (event: MouseEvent) => void;
  onEditProvider: (provider: ProviderConfigView, event: MouseEvent) => void;
  onActivate: (name: string) => void;
  onDelete: (name: string) => Promise<void>;
}

const ghostAction =
  "press-scale inline-flex min-h-8 items-center rounded-md px-2 text-xs font-medium text-[var(--text-secondary)] transition hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)] focus-visible:outline-auto disabled:opacity-50";

function formatContextWindow(tokens?: number | null): string | null {
  if (!tokens || tokens <= 0) return null;
  if (tokens >= 1_000_000) {
    const value = tokens / 1_000_000;
    return `${Number.isInteger(value) ? value : value.toFixed(1)}M`;
  }
  if (tokens >= 1_000) {
    return `${Math.round(tokens / 1_000)}K`;
  }
  return String(tokens);
}

export function ProviderModelDirectory(props: Props) {
  const [providerName, setProviderName] = createSignal("");
  const [query, setQuery] = createSignal("");
  const [deleteTarget, setDeleteTarget] = createSignal("");
  let searchInput: HTMLInputElement | undefined;
  let root!: HTMLElement;
  let exits!: HTMLDivElement;

  const provider = createMemo(
    () =>
      props.config.providers.find((p) => p.name === providerName()) ??
      props.config.providers.find((p) => p.name === props.config.active_provider) ??
      props.config.providers[0],
  );

  const [accounts, { mutate, refetch }] = createResource(
    () => props.config,
    () => chatgpt.accounts().catch(() => null),
  );
  const status = createMemo(() => chatGptStatus(provider()?.chatgpt_account, accounts()));
  const signedIn = () => accounts()?.some((account) => account.signed_in);
  const refreshAccounts = () => void refetch();
  window.addEventListener("focus", refreshAccounts);
  onCleanup(() => window.removeEventListener("focus", refreshAccounts));

  const providerOptions = createMemo<SelectOption[]>(() =>
    props.config.providers.map((p) => ({
      value: p.name,
      label: providerDisplayName(p.name),
      badge: p.name === props.config.active_provider ? t("settings.providers.active") : undefined,
    })),
  );

  const reflow = createDirectoryReflow(() => root, () => exits);
  const term = () => query().trim().toLowerCase();

  const groups = createMemo(() => {
    const q = term();
    const selected = provider();
    const list = q ? props.config.providers : selected ? [selected] : [];
    return list
      .map((p) => ({
        provider: p,
        models: p.models
          .filter(
            (m) =>
              !q ||
              [p.name, m.id, m.label, `${p.name}/${m.id}`].some((v) =>
                v.toLowerCase().includes(q),
              ),
          )
          .sort((a, b) => Number(b.id === p.default_model) - Number(a.id === p.default_model)),
      }))
      .filter((g) => g.models.length > 0);
  });

  const modelsByProvider = createMemo(() => new Map(groups().map((g) => [g.provider, g.models])));
  const providers = createMemo(() => Array.from(modelsByProvider().keys()));
  const totalModels = createMemo(() => groups().reduce((sum, g) => sum + g.models.length, 0));

  function selectProvider(name: string) {
    reflow(() =>
      batch(() => {
        setProviderName(name);
        setQuery("");
        setDeleteTarget("");
      }),
    );
  }

  async function connectChatGpt(account: string, model: string) {
    const previous = new Set(props.config.providers.map((p) => p.name));
    const next = await props.onChatGptConnect(account, model);
    const added = next.providers.find((p) => p.chatgpt_account === account && !previous.has(p.name));
    if (added) selectProvider(added.name);
  }

  function clearSearch() {
    reflow(() => setQuery(""));
    searchInput?.focus({ preventScroll: true });
  }

  return (
    <section ref={root} class="relative min-w-0 space-y-3">
      <div class="flex flex-wrap items-center gap-2">
        <div class="min-w-[min(100%,11rem)] flex-1">
          <SelectMenu
            value={provider()?.name ?? ""}
            options={providerOptions()}
            disabled={props.busy || props.config.providers.length === 0}
            ariaLabel={t("settings.tab.providers")}
            class="min-h-9"
            onChange={selectProvider}
          />
        </div>
        <ChatGptLogin
          signedIn={signedIn()}
          onAccountsChange={mutate}
          onConnect={connectChatGpt}
        />
        <button
          type="button"
          disabled={props.busy}
          onClick={(event) => props.onCreateProvider(event)}
          class="press-scale inline-flex min-h-9 shrink-0 items-center gap-1 rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 text-xs font-medium text-[var(--text-primary)] transition hover:border-[var(--border-strong)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-50"
        >
          <span aria-hidden="true">+</span>
          <span data-create-provider-label class="inline-block">
            {t("settings.providers.add")}
          </span>
        </button>
      </div>

      <div class="relative flex items-center rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-input)] focus-within:border-[var(--text-muted)]">
        <svg
          viewBox="0 0 16 16"
          fill="none"
          stroke="currentColor"
          stroke-width="1.5"
          aria-hidden="true"
          class="pointer-events-none ms-3 h-3.5 w-3.5 shrink-0 text-[var(--text-muted)]"
        >
          <circle cx="7.2" cy="7.2" r="4.2" />
          <path stroke-linecap="round" d="m10.5 10.5 3 3" />
        </svg>
        <input
          ref={(el) => (searchInput = el)}
          type="search"
          aria-label={t("settings.providers.searchDirectory")}
          value={query()}
          onInput={(e) => reflow(() => setQuery(e.currentTarget.value))}
          onKeyDown={(e) => {
            if (e.key === "Escape" && query()) {
              e.preventDefault();
              e.stopPropagation();
              clearSearch();
            }
          }}
          placeholder={t("settings.providers.searchDirectory")}
          class="min-h-9 w-full min-w-0 bg-transparent px-2.5 text-[12.5px] text-[var(--text-primary)] placeholder:text-[var(--text-muted)] focus:outline-none [&::-webkit-search-cancel-button]:hidden"
        />
        <Show when={query()}>
          <button
            type="button"
            aria-label={t("settings.clearSearch")}
            onClick={clearSearch}
            class="anim-inline-in press-scale me-1 flex h-7 w-7 shrink-0 items-center justify-center rounded-md text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
          >
            <svg viewBox="0 0 16 16" fill="currentColor" class="h-3.5 w-3.5">
              <path d="M5.28 4.22a.75.75 0 0 0-1.06 1.06L6.94 8l-2.72 2.72a.75.75 0 1 0 1.06 1.06L8 9.06l2.72 2.72a.75.75 0 1 0 1.06-1.06L9.06 8l2.72-2.72a.75.75 0 0 0-1.06-1.06L8 6.94 5.28 4.22Z" />
            </svg>
          </button>
        </Show>
      </div>

      <Show when={!term() && provider()}>
        {(p) => (
          <div class="rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3.5 py-2.5">
            <div class="flex flex-wrap items-center justify-between gap-x-2 gap-y-1">
              <div class="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-0.5">
                <h3 class="break-all text-[13.5px] font-semibold text-[var(--text-primary)]">
                  {providerDisplayName(p().name)}
                </h3>
                <span class="rounded bg-[var(--bg-canvas)]/70 px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-muted)]">
                  {p().protocol ?? "completions"}
                </span>
                <Show keyed when={status()?.key}>
                  {(key) => (
                    <span
                      role="status"
                      class={`anim-inline-in inline-flex items-center gap-1.5 rounded px-1.5 py-0.5 text-[10.5px] font-medium ${
                        key === "chatgpt.signed_in"
                          ? "bg-[var(--ok-soft)] text-[var(--ok)]"
                          : "bg-[var(--bg-surface-hover)] text-[var(--text-secondary)]"
                      }`}
                    >
                      <span aria-hidden="true" class="anim-check-in size-1.5 rounded-full bg-current" />
                      {t(key)}
                    </span>
                  )}
                </Show>
                <Show when={p().name === props.config.active_provider}>
                  <span class="rounded bg-[var(--bg-surface-hover)] px-1.5 py-0.5 text-[10px] font-medium text-[var(--text-secondary)]">
                    {t("settings.providers.active")}
                  </span>
                </Show>
              </div>
              <div class="-mx-2 flex flex-wrap items-center gap-0.5">
                <Show
                  keyed
                  when={p().chatgpt_account}
                  fallback={
                    <button
                      type="button"
                      class={ghostAction}
                      disabled={props.busy}
                      onClick={(event) => props.onEditProvider(p(), event)}
                    >
                      <span data-connection-label class="inline-block">
                        {t("settings.providers.connection")}
                      </span>
                    </button>
                  }
                >
                  {(account) => (
                    <ChatGptLogin account={account} onAccountsChange={mutate} />
                  )}
                </Show>
                <Show when={p().name !== props.config.active_provider}>
                  <button
                    type="button"
                    class={ghostAction}
                    disabled={props.busy}
                    onClick={() => props.onActivate(p().name)}
                  >
                    {t("settings.providers.activateProvider")}
                  </button>
                  <Show
                    when={deleteTarget() === p().name}
                    fallback={
                      <button
                        type="button"
                        class={`${ghostAction} hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]`}
                        disabled={props.busy}
                        onClick={() => setDeleteTarget(p().name)}
                      >
                        {t("settings.providers.delete")}
                      </button>
                    }
                  >
                    <span class="anim-inline-in inline-flex items-center gap-0.5">
                      <button
                        type="button"
                        disabled={props.busy}
                        class={`${ghostAction} bg-[var(--danger-soft)] text-[var(--danger)] hover:bg-[var(--danger-soft)] hover:text-[var(--danger)]`}
                        onClick={async () => {
                          await props.onDelete(p().name);
                          setDeleteTarget("");
                        }}
                      >
                        {t("sidebar.deleteConfirm")}
                      </button>
                      <button
                        type="button"
                        class={ghostAction}
                        onClick={() => setDeleteTarget("")}
                      >
                        {t("sidebar.cancel")}
                      </button>
                    </span>
                  </Show>
                </Show>
              </div>
            </div>
            <div class="accordion-grid" data-open={Boolean(status()?.label)}>
              <div class="accordion-inner">
                <Show keyed when={status()?.label}>
                  {(label) => <p class="anim-inline-in pt-1 break-all text-xs text-[var(--text-secondary)]">{label}</p>}
                </Show>
              </div>
            </div>
            <p class="mt-1 break-all font-mono text-[11px] text-[var(--text-muted)]">
              {p().base_url}
            </p>
          </div>
        )}
      </Show>

      <div class="flex flex-wrap items-center justify-between gap-2 pt-0.5">
        <h3 class="text-xs font-semibold text-[var(--text-primary)]" aria-live="polite">
          {t("settings.providers.models", { count: totalModels() })}
        </h3>
        <Show when={!term() && provider()}>
          {(p) => (
            <div class="flex flex-wrap items-center gap-1">
              <Show when={p().chatgpt_account}>
                <button
                  type="button"
                  class={ghostAction}
                  disabled={props.busy}
                  onClick={(event) => props.onEditProvider(p(), event)}
                >
                  <span data-connection-label class="inline-block">
                    {t("settings.providers.fetchModels")}
                  </span>
                </button>
              </Show>
              <button
                type="button"
                class={ghostAction}
                onClick={(event) => props.onCreateModel(p().name, event)}
                disabled={props.busy}
              >
                <span class="me-1" aria-hidden="true">+</span>
                <span data-create-model-label class="inline-block">
                  {t("settings.providers.addModel")}
                </span>
              </button>
            </div>
          )}
        </Show>
      </div>

      <Show
        when={providers().length > 0}
        fallback={
          <div class="rounded-xl border border-dashed border-[var(--border-strong)] bg-[var(--bg-surface)]/50 px-4 py-6 text-center text-xs text-[var(--text-muted)]">
            {t(term() ? "settings.modelNoMatches" : "settings.providers.emptyModels")}
          </div>
        }
      >
        <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] divide-y divide-[var(--border-subtle)]">
          <For each={providers()}>
            {(p) => (
              <div>
                <Show when={term()}>
                  <h4 class="border-b border-[var(--border-subtle)] bg-[var(--bg-canvas)]/45 px-3 py-1.5 text-[10.5px] font-semibold tracking-wider text-[var(--text-muted)]">
                    {providerDisplayName(p.name)}
                  </h4>
                </Show>
                <ul class="divide-y divide-[var(--border-subtle)]">
                  <For each={modelsByProvider().get(p)}>
                    {(model) => {
                      const ctx = () => formatContextWindow(model.resolved.context_window);
                      return (
                        <li>
                          <button
                            type="button"
                            disabled={props.busy}
                            data-provider-name={p.name}
                            data-model-id={model.id}
                            onClick={(event) => props.onInspect(p.name, model, event)}
                            class="block w-full text-left transition-colors duration-150 motion-reduce:transition-none hover:bg-[var(--bg-surface-hover)] focus-visible:outline-auto disabled:opacity-50"
                          >
                            <span
                              data-row-content
                              class="pointer-events-none flex min-h-11 w-full items-center justify-between gap-3 px-3 py-2"
                            >
                              <span class="min-w-0">
                                <span
                                  data-model-title
                                  class="block w-fit max-w-full break-words text-[12.5px] font-medium text-[var(--text-primary)] [overflow-wrap:anywhere]"
                                >
                                  {model.label || model.id}
                                </span>
                                <Show when={model.label && model.label !== model.id}>
                                  <span class="block break-all font-mono text-[10.5px] text-[var(--text-muted)]">
                                    {model.id}
                                  </span>
                                </Show>
                              </span>
                              <span class="flex shrink-0 items-center gap-2 text-[11px] text-[var(--text-muted)]">
                                <Show when={ctx()}>
                                  {(windowSize) => (
                                    <span class="rounded bg-[var(--bg-canvas)]/70 px-1.5 py-0.5 font-mono text-[10px]">
                                      {windowSize()}
                                    </span>
                                  )}
                                </Show>
                                <Show when={model.id === p.default_model}>
                                  <span class="rounded border border-[var(--border-subtle)] bg-[var(--bg-canvas)] px-1.5 py-0.5 text-[10px] text-[var(--text-secondary)]">
                                    {t("settings.providers.defaultBadge")}
                                  </span>
                                </Show>
                                <svg
                                  viewBox="0 0 16 16"
                                  fill="currentColor"
                                  aria-hidden="true"
                                  class="h-3.5 w-3.5 text-[var(--text-muted)]"
                                >
                                  <path d="M6.22 3.22a.75.75 0 0 1 1.06 0l4.25 4.25a.75.75 0 0 1 0 1.06l-4.25 4.25a.75.75 0 0 1-1.06-1.06L9.94 8 6.22 4.28a.75.75 0 0 1 0-1.06Z" />
                                </svg>
                              </span>
                            </span>
                          </button>
                        </li>
                      );
                    }}
                  </For>
                </ul>
              </div>
            )}
          </For>
        </div>
      </Show>

      <div
        ref={exits}
        inert
        aria-hidden="true"
        class="pointer-events-none absolute inset-0 m-0! overflow-clip"
      />
    </section>
  );
}
