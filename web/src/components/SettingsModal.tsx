import { For, Show, createMemo } from "solid-js";
import { type Locale, locale, setLocale, t } from "../i18n";
import { logout, patchSettings, store, togglePushSubscription } from "../store";
import { type ThemeMode, setTheme, theme } from "../theme";

interface SettingsModalProps {
  open: boolean;
  onClose: () => void;
}

const PERMISSION_MODES = ["safe", "default", "auto", "yolo"] as const;
const FAST_MODES = ["off", "fast", "ultrafast"] as const;
const THEMES: ThemeMode[] = ["dark", "light", "system"];
const LOCALES: { value: Locale; label: string }[] = [
  { value: "zh-CN", label: "中文" },
  { value: "en", label: "English" },
];

export function SettingsModal(props: SettingsModalProps) {
  const settings = () => store.snapshot?.settings;

  const currentModelOption = createMemo(() => {
    const s = settings();
    if (!s) {
      return undefined;
    }
    return s.models.find((m) => m.id === s.model_id);
  });

  const reasoningChoices = createMemo(
    () => currentModelOption()?.reasoning_efforts ?? [],
  );

  const permissionLabel = (mode: (typeof PERMISSION_MODES)[number]) => {
    switch (mode) {
      case "safe":
        return t("settings.permission.safe");
      case "default":
        return t("settings.permission.default");
      case "auto":
        return t("settings.permission.auto");
      case "yolo":
        return t("settings.permission.yolo");
    }
  };

  const fastLabel = (mode: (typeof FAST_MODES)[number]) => {
    switch (mode) {
      case "off":
        return t("settings.fast.off");
      case "fast":
        return t("settings.fast.fast");
      case "ultrafast":
        return t("settings.fast.ultrafast");
    }
  };

  const themeLabel = (mode: ThemeMode) => {
    switch (mode) {
      case "dark":
        return t("settings.theme.dark");
      case "light":
        return t("settings.theme.light");
      case "system":
        return t("settings.theme.system");
    }
  };

  return (
    <Show when={props.open}>
      <div
        class="anim-backdrop fixed inset-0 z-50 flex items-end justify-center bg-black/55 backdrop-blur-[2px] sm:items-center sm:p-4"
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            props.onClose();
          }
        }}
      >
        <div class="anim-modal max-h-[88dvh] w-full max-w-[460px] overflow-y-auto rounded-t-2xl border border-[var(--border-subtle)] bg-[var(--bg-elevated)] p-5 text-sm text-[var(--text-primary)] shadow-[var(--shadow-elevated)] sm:rounded-2xl">
          <div class="mb-5 flex items-center justify-between">
            <h2 class="text-[15px] font-semibold tracking-[-0.01em]">
              {t("settings.title")}
            </h2>
            <button
              type="button"
              onClick={() => props.onClose()}
              aria-label={t("settings.close")}
              class="press-scale flex h-7 w-7 items-center justify-center rounded-lg text-[var(--text-muted)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
            >
              <svg viewBox="0 0 20 20" fill="currentColor" class="h-4 w-4">
                <path d="M6.28 5.22a.75.75 0 0 0-1.06 1.06L8.94 10l-3.72 3.72a.75.75 0 1 0 1.06 1.06L10 11.06l3.72 3.72a.75.75 0 1 0 1.06-1.06L11.06 10l3.72-3.72a.75.75 0 0 0-1.06-1.06L10 8.94 6.28 5.22Z" />
              </svg>
            </button>
          </div>

          <div class="space-y-4 text-xs">
            <div class="grid grid-cols-2 gap-3">
              <div>
                <label class="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                  {t("settings.language")}
                </label>
                <div class="grid grid-cols-2 gap-1 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] p-1">
                  <For each={LOCALES}>
                    {(item) => (
                      <button
                        type="button"
                        onClick={() => setLocale(item.value)}
                        class={`press-scale rounded-lg py-1.5 text-xs font-medium ${
                          locale() === item.value
                            ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                            : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        {item.label}
                      </button>
                    )}
                  </For>
                </div>
              </div>

              <div>
                <label class="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                  {t("settings.theme")}
                </label>
                <div class="grid grid-cols-3 gap-1 rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)] p-1">
                  <For each={THEMES}>
                    {(mode) => (
                      <button
                        type="button"
                        onClick={() => setTheme(mode)}
                        class={`press-scale rounded-lg py-1.5 text-[11.5px] font-medium ${
                          theme() === mode
                            ? "bg-[var(--bg-surface-hover)] text-[var(--text-primary)]"
                            : "text-[var(--text-muted)] hover:text-[var(--text-primary)]"
                        }`}
                      >
                        {themeLabel(mode)}
                      </button>
                    )}
                  </For>
                </div>
              </div>
            </div>

            <Show when={settings()}>
              {(s) => (
                <>
                  <div class="border-t border-[var(--border-subtle)] pt-4">
                    <label class="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                      {t("settings.model")}
                    </label>
                    <div class="relative">
                      <select
                        value={s().model_id}
                        onChange={(e) =>
                          void patchSettings({ model_id: e.currentTarget.value })
                        }
                        class="w-full appearance-none rounded-xl border border-[var(--border-strong)] bg-[var(--bg-input)] py-2 pl-3 pr-9 text-[13px] text-[var(--text-primary)] focus:border-[var(--accent)] focus:outline-none"
                      >
                        <For each={s().models}>
                          {(model) => (
                            <option value={model.id}>
                              {model.label} ({model.id})
                            </option>
                          )}
                        </For>
                      </select>
                      <svg
                        viewBox="0 0 16 16"
                        fill="currentColor"
                        class="pointer-events-none absolute right-3 top-1/2 h-4 w-4 -translate-y-1/2 text-[var(--text-muted)]"
                      >
                        <path
                          fill-rule="evenodd"
                          d="M4.22 6.22a.75.75 0 0 1 1.06 0L8 8.94l2.72-2.72a.75.75 0 1 1 1.06 1.06l-3.25 3.25a.75.75 0 0 1-1.06 0L4.22 7.28a.75.75 0 0 1 0-1.06Z"
                          clip-rule="evenodd"
                        />
                      </svg>
                    </div>
                  </div>

                  <Show when={reasoningChoices().length > 0}>
                    <div>
                      <label class="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                        {t("settings.reasoning")}
                      </label>
                      <div class="flex flex-wrap gap-1.5">
                        <For each={reasoningChoices()}>
                          {(level) => (
                            <button
                              type="button"
                              onClick={() =>
                                void patchSettings({ reasoning_effort: level })
                              }
                              class={`press-scale rounded-lg border px-2.5 py-1.5 font-mono text-[11.5px] ${
                                s().reasoning_effort === level
                                  ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                                  : "border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              {level}
                            </button>
                          )}
                        </For>
                      </div>
                    </div>
                  </Show>

                  <div>
                    <label class="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                      {t("settings.permissionMode")}
                    </label>
                    <div class="grid grid-cols-4 gap-1.5">
                      <For each={PERMISSION_MODES}>
                        {(mode) => (
                          <button
                            type="button"
                            onClick={() =>
                              void patchSettings({ permission_mode: mode })
                            }
                            class={`press-scale rounded-lg border py-1.5 text-xs font-medium ${
                              s().permission_mode === mode
                                ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                                : "border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                            }`}
                          >
                            {permissionLabel(mode)}
                          </button>
                        )}
                      </For>
                    </div>
                  </div>

                  <div>
                    <label class="mb-1.5 block text-[11.5px] font-medium text-[var(--text-secondary)]">
                      {t("settings.fastMode")}
                    </label>
                    <div class="grid grid-cols-3 gap-1.5">
                      <For each={FAST_MODES}>
                        {(mode) => {
                          const active = () => (s().fast_mode ?? "off") === mode;
                          return (
                            <button
                              type="button"
                              onClick={() =>
                                void patchSettings({
                                  fast_mode: mode === "off" ? null : mode,
                                })
                              }
                              class={`press-scale rounded-lg border py-1.5 text-xs font-medium ${
                                active()
                                  ? "border-[var(--accent-border)] bg-[var(--accent-soft)] text-[var(--accent)]"
                                  : "border-[var(--border-subtle)] bg-[var(--bg-input)] text-[var(--text-secondary)] hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
                              }`}
                            >
                              {fastLabel(mode)}
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </>
              )}
            </Show>

            <div class="flex items-center justify-between gap-3 border-t border-[var(--border-subtle)] pt-4">
              <div class="min-w-0">
                <div class="text-[12.5px] font-medium text-[var(--text-primary)]">
                  {t("settings.pushTitle")}
                </div>
                <div class="mt-0.5 text-[11px] text-[var(--text-muted)]">
                  {store.pushEnabled
                    ? t("settings.pushHint")
                    : t("settings.pushDisabled")}
                </div>
              </div>
              <button
                type="button"
                disabled={!store.pushEnabled || store.pushBusy}
                onClick={() => void togglePushSubscription()}
                class={`press-scale shrink-0 rounded-lg border px-3 py-1.5 text-xs font-medium disabled:cursor-not-allowed disabled:opacity-40 ${
                  store.pushSubscribed
                    ? "border-[var(--ok-border)] bg-[var(--ok-soft)] text-[var(--ok)]"
                    : "border-[var(--border-strong)] bg-[var(--bg-surface)] text-[var(--text-primary)] hover:border-[var(--accent-border)]"
                }`}
              >
                {store.pushBusy
                  ? "…"
                  : store.pushSubscribed
                    ? t("settings.pushEnabled")
                    : t("settings.pushEnable")}
              </button>
            </div>

            <div class="flex justify-end border-t border-[var(--border-subtle)] pt-4">
              <button
                type="button"
                onClick={() => {
                  props.onClose();
                  void logout();
                }}
                class="press-scale rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3.5 py-1.5 text-xs font-medium text-[var(--danger)] hover:opacity-90"
              >
                {t("settings.signOut")}
              </button>
            </div>
          </div>
        </div>
      </div>
    </Show>
  );
}
