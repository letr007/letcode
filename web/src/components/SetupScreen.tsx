import { Show, createSignal } from "solid-js";
import { locale, setLocale, t } from "../i18n";
import { completeSetup } from "../store";

const inputClass =
  "w-full rounded-xl border border-[var(--border-strong)] bg-[var(--bg-input)] px-3.5 py-2.5 font-mono text-sm text-[var(--text-primary)] placeholder:font-sans placeholder:text-[var(--text-muted)] focus:border-[var(--accent)] focus:outline-none disabled:opacity-45";

export function SetupScreen() {
  const [baseUrl, setBaseUrl] = createSignal("https://api.openai.com/v1");
  const [apiKey, setApiKey] = createSignal("");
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
    type = "text",
  ) => (
    <div>
      <label for={id} class="mb-1.5 block text-xs font-medium text-[var(--text-secondary)]">
        {label}
      </label>
      <input
        id={id}
        type={type}
        value={value()}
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
      <div class="absolute right-4 top-4">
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

        <form onSubmit={onSubmit} class="space-y-4">
          {field("setup-base-url", t("setup.baseUrl"), baseUrl, setBaseUrl)}
          {field("setup-api-key", t("setup.apiKey"), apiKey, setApiKey, "password")}
          {field("setup-model", t("setup.model"), model, setModel)}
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
