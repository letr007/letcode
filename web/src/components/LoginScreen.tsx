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
    <div class="relative flex h-dvh items-start justify-center overflow-y-auto bg-[var(--bg-canvas)] px-6 pb-8 pt-16 text-[var(--text-primary)]">
      <div class="absolute right-4 top-4">
        <button
          type="button"
          onClick={() => setLocale(locale() === "zh-CN" ? "en" : "zh-CN")}
          class="press-scale rounded-lg border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-2.5 py-1.5 text-xs font-medium text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
        >
          {locale() === "zh-CN" ? "English" : "中文"}
        </button>
      </div>

      <div class="anim-fade-up my-auto w-full max-w-[360px]">
        <h1 class="mb-8 text-center">
          <LetcodeLogo class="mx-auto h-8 w-auto select-none" />
          <span class="mt-4 block text-sm text-[var(--text-secondary)]">{t("login.subtitle")}</span>
        </h1>

        <Show when={store.authError}>
          {(err) => (
            <div
              role="alert"
              class="anim-fade-up mb-4 flex flex-wrap items-center justify-between gap-2 rounded-xl border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-2.5 text-xs leading-relaxed text-[var(--danger)]"
            >
              <span class="min-w-0 flex-1">{err()}</span>
              <Show when={store.authConnectionFailed}>
                <button
                  type="button"
                  onClick={() => void retryInitConnection()}
                  class="press-scale shrink-0 rounded-md border border-[var(--danger-border)] bg-[var(--bg-surface)] px-2.5 py-1 text-[11px] font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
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
              class="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]"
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
                class="min-h-11 w-full rounded-xl border border-[var(--border-strong)] bg-[var(--bg-surface)] py-2.5 pl-3.5 pr-11 font-mono text-base text-[var(--text-primary)] transition-colors placeholder:font-sans placeholder:text-[var(--text-muted)] focus:border-[var(--accent-border)] focus:outline-none sm:text-sm"
              />
              <button
                type="button"
                onClick={() => setShowToken((v) => !v)}
                aria-label={showToken() ? t("login.hideToken") : t("login.showToken")}
                class="absolute right-0 top-1/2 grid size-11 -translate-y-1/2 place-items-center rounded-lg text-[var(--text-muted)] transition hover:text-[var(--text-primary)]"
              >
                <Show
                  when={showToken()}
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

          <button
            type="submit"
            disabled={!token().trim() || submitting()}
            class="press-scale min-h-11 w-full rounded-xl bg-[var(--accent)] px-4 py-2.5 text-sm font-semibold text-[var(--accent-ink)] hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-40"
          >
            {submitting() ? t("login.connecting") : t("login.signIn")}
          </button>
        </form>

        <p class="mt-5 border-t border-[var(--border-subtle)] pt-4 text-xs leading-relaxed text-[var(--text-muted)]">
          {t("login.pairHintBefore")}
          <code class="rounded bg-[var(--bg-input)] px-1.5 py-0.5 text-[11px] text-[var(--text-secondary)]">
            letcode web
          </code>
          {t("login.pairHintAfter")}
        </p>
      </div>
    </div>
  );
}
