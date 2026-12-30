import { Show, createSignal } from "solid-js";
import { locale, setLocale, t } from "../i18n";
import { ChatGptLogin } from "./ChatGptLogin";
import { completeSetup, logout } from "../store";

const inputClass =
  "min-h-12 w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] px-3 py-2 font-mono text-base text-[var(--text-primary)] transition-colors placeholder:font-sans placeholder:text-ui placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-2 focus:outline-offset-1 focus:outline-[var(--accent-border)] disabled:opacity-50 sm:text-sm";

export function SetupScreen() {
  const [baseUrl, setBaseUrl] = createSignal("https://api.openai.com/v1");
  const [apiKey, setApiKey] = createSignal("");
  const [showKey, setShowKey] = createSignal(false);
  const [model, setModel] = createSignal("");
  const [error, setError] = createSignal<string | null>(null);
  const [submitting, setSubmitting] = createSignal(false);

  const ready = () => !!baseUrl().trim() && !!apiKey().trim() && !!model().trim();

  async function onSubmit(event: Event) {
    event.preventDefault();
    if (!ready() || submitting()) return;
    setSubmitting(true);
    setError(null);
    const message = await completeSetup({
      base_url: baseUrl().trim(),
      api_key: apiKey().trim(),
      model: model().trim(),
    });
    setSubmitting(false);
    setError(message);
  }

  const field = (
    id: string,
    label: string,
    value: () => string,
    setValue: (value: string) => void,
    placeholder?: string,
  ) => (
    <div>
      <label for={id} class="mb-2 block text-sm font-medium">
        {label}
      </label>
      <input
        id={id}
        type="text"
        value={value()}
        placeholder={placeholder}
        onInput={(event) => {
          setValue(event.currentTarget.value);
          setError(null);
        }}
        spellcheck={false}
        autocomplete="off"
        disabled={submitting()}
        class={inputClass}
      />
    </div>
  );

  return (
    <div class="flex h-dvh flex-col items-center gap-6 overflow-y-auto bg-[var(--bg-canvas)] px-4 pb-8 pt-4 text-[var(--text-primary)] sm:px-6">
      <div class="flex shrink-0 items-center gap-1 self-end">
        <button
          type="button"
          onClick={() => void logout()}
          class="press-scale min-h-11 min-w-11 rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
        >
          {t("settings.signOut")}
        </button>
        <button
          type="button"
          onClick={() => setLocale(locale() === "zh-CN" ? "en" : "zh-CN")}
          class="press-scale min-h-11 min-w-11 rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
        >
          {locale() === "zh-CN" ? "English" : "中文"}
        </button>
      </div>

      <div class="anim-fade-up my-auto w-full max-w-[400px] shrink-0">
        <header class="mb-6">
          <h1 class="flex items-center gap-2 text-lg font-semibold">
            <img src="/icon.svg" alt="" class="size-6 rounded-md" />
            {t("setup.title")}
          </h1>
          <p class="mt-2 text-sm text-[var(--text-secondary)]">{t("setup.description")}</p>
        </header>

        <Show when={error()}>
          {(message) => (
            <div
              role="alert"
              class="anim-fade-up mb-4 text-ui text-[var(--danger)] [overflow-wrap:anywhere]"
            >
              {message()}
            </div>
          )}
        </Show>

        <div class="[&>div>button]:h-12 [&>div>button]:w-full">
          <ChatGptLogin onConnect={async (account, model) => {
            const message = await completeSetup({ chatgpt_account: account, model });
            if (message) throw new Error(message);
          }} />
        </div>
        <form onSubmit={onSubmit} class="mt-6 space-y-4 border-t border-[var(--border-subtle)] pt-6">
          {field("setup-base-url", t("setup.baseUrl"), baseUrl, setBaseUrl, "https://api.openai.com/v1")}
          <div>
            <label for="setup-api-key" class="mb-2 block text-sm font-medium">
              {t("setup.apiKey")}
            </label>
            <div class="relative">
              <input
                id="setup-api-key"
                type={showKey() ? "text" : "password"}
                value={apiKey()}
                placeholder="sk-…"
                onInput={(event) => {
                  setApiKey(event.currentTarget.value);
                  setError(null);
                }}
                spellcheck={false}
                autocomplete="off"
                disabled={submitting()}
                class={`${inputClass} pr-12`}
              />
              <button
                type="button"
                onClick={() => setShowKey((v) => !v)}
                aria-label={showKey() ? t("login.hideToken") : t("login.showToken")}
                class="absolute right-0 top-1/2 grid size-12 -translate-y-1/2 place-items-center rounded-lg text-[var(--text-secondary)] transition hover:text-[var(--text-primary)] focus-visible:-outline-offset-4"
              >
                <Show
                  when={showKey()}
                  fallback={
                    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-5">
                      <path stroke-linecap="round" stroke-linejoin="round" d="M2.5 10s2.8-5 7.5-5 7.5 5 7.5 5-2.8 5-7.5 5-7.5-5-7.5-5Z" />
                      <circle cx="10" cy="10" r="2.2" />
                    </svg>
                  }
                >
                  <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true" class="size-5">
                    <path stroke-linecap="round" stroke-linejoin="round" d="M3 3l14 14M8.5 8.6a2.2 2.2 0 0 0 2.9 2.9M6.2 6.3C4.1 7.4 2.5 10 2.5 10s2.8 5 7.5 5c1.5 0 2.8-.4 3.9-1.1M9.1 5.1c.3-.1.6-.1.9-.1 4.7 0 7.5 5 7.5 5s-.9 1.6-2.5 3" />
                  </svg>
                </Show>
              </button>
            </div>
          </div>
          {field("setup-model", t("setup.model"), model, setModel, "gpt-5.4")}
          <button
            type="submit"
            disabled={!ready() || submitting()}
            class="press-scale min-h-12 w-full rounded-lg bg-[var(--accent)] px-4 py-3 text-sm font-semibold text-[var(--accent-ink)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            {submitting() ? t("setup.submitting") : t("setup.submit")}
          </button>
        </form>
      </div>
    </div>
  );
}
