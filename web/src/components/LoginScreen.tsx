import { Show, createSignal, onMount } from "solid-js";
import { locale, setLocale, t } from "../i18n";
import { LetcodeLogo } from "./LetcodeLogo";
import { clearAuthError, login, retryInitConnection, store } from "../store";

export function LoginScreen() {
  const [token, setToken] = createSignal("");
  const [showToken, setShowToken] = createSignal(false);
  const [submitting, setSubmitting] = createSignal(false);
  let tokenInputRef: HTMLInputElement | undefined;

  onMount(() => {
    tokenInputRef?.focus({ preventScroll: true });
  });

  async function onSubmit(e: Event) {
    e.preventDefault();
    const trimmed = token().trim();
    if (!trimmed || submitting()) {
      return;
    }
    setSubmitting(true);
    try {
      await login(trimmed);
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <div class="flex h-dvh flex-col items-center gap-6 overflow-y-auto bg-[var(--bg-canvas)] px-4 pb-8 pt-4 text-[var(--text-primary)] sm:px-6">
      <div class="shrink-0 self-end">
        <button
          type="button"
          onClick={() => setLocale(locale() === "zh-CN" ? "en" : "zh-CN")}
          class="press-scale min-h-11 min-w-11 rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
        >
          {locale() === "zh-CN" ? "English" : "中文"}
        </button>
      </div>

      <div class="anim-fade-up my-auto w-full max-w-[360px] shrink-0">
        <header class="mb-6">
          <LetcodeLogo class="h-6 w-auto select-none" />
          <h1 class="mt-4 text-lg font-semibold">{t("login.subtitle")}</h1>
        </header>

        <Show when={store.authError}>
          {(err) => (
            <div
              role="alert"
              class="anim-fade-up mb-4 flex flex-wrap items-center justify-between gap-2 text-ui text-[var(--danger)]"
            >
              <span class="min-w-0 flex-auto [overflow-wrap:anywhere]">{err()}</span>
              <Show when={store.authConnectionFailed}>
                <button
                  type="button"
                  onClick={() => void retryInitConnection()}
                  class="press-scale min-h-11 shrink-0 rounded-lg border border-[var(--border-strong)] px-3 py-2 font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
                >
                  {t("login.retryConnection")}
                </button>
              </Show>
            </div>
          )}
        </Show>

        <form onSubmit={onSubmit} class="space-y-4">
          <div>
            <label
              for="access-token"
              class="mb-2 block text-sm font-medium"
            >
              {t("login.tokenLabel")}
            </label>
            <div class="relative">
              <input
                ref={tokenInputRef}
                id="access-token"
                type={showToken() ? "text" : "password"}
                autocomplete="current-password"
                placeholder={t("login.tokenPlaceholder")}
                value={token()}
                onInput={(e) => {
                  setToken(e.currentTarget.value);
                  if (store.authError) clearAuthError();
                }}
                class="min-h-12 w-full rounded-lg border border-[var(--border-strong)] bg-[var(--bg-input)] py-2 pl-3 pr-12 font-mono text-base text-[var(--text-primary)] transition-colors placeholder:font-sans placeholder:text-ui placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-2 focus:outline-offset-1 focus:outline-[var(--accent-border)] sm:text-sm"
              />
              <button
                type="button"
                onClick={() => setShowToken((v) => !v)}
                aria-label={showToken() ? t("login.hideToken") : t("login.showToken")}
                class="absolute right-0 top-1/2 grid size-12 -translate-y-1/2 place-items-center rounded-lg text-[var(--text-secondary)] transition hover:text-[var(--text-primary)] focus-visible:-outline-offset-4"
              >
                <Show
                  when={showToken()}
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

          <button
            type="submit"
            disabled={!token().trim() || submitting()}
            class="press-scale min-h-12 w-full rounded-lg bg-[var(--accent)] px-4 py-3 text-sm font-semibold text-[var(--accent-ink)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            {submitting() ? t("login.connecting") : t("login.signIn")}
          </button>
        </form>

        <p class="mt-4 text-ui text-[var(--text-secondary)]">
          {t("login.pairHintBefore")}
          <code class="whitespace-nowrap font-mono text-ui font-medium text-[var(--text-primary)]">
            letcode web
          </code>
          {t("login.pairHintAfter")}
        </p>
      </div>
    </div>
  );
}
