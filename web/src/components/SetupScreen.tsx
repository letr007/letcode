import { Show, createSignal } from "solid-js";
import { locale, setLocale, t } from "../i18n";
import { ChatGptLogin } from "./ChatGptLogin";
import { completeSetup, logout } from "../store";

const inputClass =
  "w-full rounded-xl border border-[var(--border-strong)] bg-[var(--bg-input)] px-3.5 py-2.5 font-mono text-sm text-[var(--text-primary)] placeholder:font-sans placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none disabled:opacity-45";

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
      <label for={id} class="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]">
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
    <div class="relative flex min-h-dvh items-center justify-center bg-[var(--bg-canvas)] px-4 py-10 text-[var(--text-primary)]">
      <div class="absolute right-4 top-4 flex items-center gap-2">
        <button
          type="button"
          onClick={() => void logout()}
          class="press-scale rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
        >
          {t("settings.signOut")}
        </button>
        <button
          type="button"
          onClick={() => setLocale(locale() === "zh-CN" ? "en" : "zh-CN")}
          class="press-scale rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
        >
          {locale() === "zh-CN" ? "English" : "中文"}
        </button>
      </div>

      <div class="anim-modal w-full max-w-[420px] rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-7 shadow-[var(--shadow-elevated)]">
        <div class="mb-6 flex items-center gap-3.5">
          <img
            src="/icon.svg"
            alt="letcode"
            class="h-10 w-10 rounded-xl border border-[var(--border-subtle)]"
          />
          <div>
            <h1 class="text-lg font-semibold tracking-[-0.02em] text-[var(--text-primary)]">
              {t("setup.title")}
            </h1>
            <p class="text-xs text-[var(--text-muted)]">{t("setup.description")}</p>
          </div>
        </div>

        <Show when={error()}>
          {(message) => (
            <div
              role="alert"
              class="anim-fade-up mb-4 break-words rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-2.5 text-xs leading-relaxed text-[var(--danger)]"
            >
              {message()}
            </div>
          )}
        </Show>

        <ChatGptLogin onConnect={async (account, model) => {
          const message = await completeSetup({ chatgpt_account: account, model });
          if (message) throw new Error(message);
        }} />
        <form onSubmit={onSubmit} class="space-y-4">
          {field("setup-base-url", t("setup.baseUrl"), baseUrl, setBaseUrl, "https://api.openai.com/v1")}
          <div>
            <label for="setup-api-key" class="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]">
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
                class={`${inputClass} pr-10`}
              />
              <button
                type="button"
                onClick={() => setShowKey((v) => !v)}
                aria-label={showKey() ? t("login.hideToken") : t("login.showToken")}
                class="absolute right-2.5 top-1/2 -translate-y-1/2 rounded-md p-1 text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
              >
                <Show
                  when={showKey()}
                  fallback={
                    <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4">
                      <path stroke-linecap="round" stroke-linejoin="round" d="M2.5 10s2.8-5 7.5-5 7.5 5 7.5 5-2.8 5-7.5 5-7.5-5-7.5-5Z" />
                      <circle cx="10" cy="10" r="2.2" />
                    </svg>
                  }
                >
                  <svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" class="h-4 w-4">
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
            class="press-scale w-full rounded-xl bg-[var(--accent)] px-4 py-2.5 text-sm font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            {submitting() ? t("setup.submitting") : t("setup.submit")}
          </button>
        </form>
      </div>
    </div>
  );
}
