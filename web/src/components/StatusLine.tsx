import { Show, createSignal } from "solid-js";
import { t } from "../i18n";
import { store } from "../store";
import type { SettingsTab } from "./SettingsModal";

interface StatusLineProps {
  onOpenSettings?: (tab?: SettingsTab) => void;
  onToggleTodos?: () => void;
  onOpenHelp?: () => void;
}

function formatCompact(n: number): string {
  if (n >= 1_000_000) {
    return `${(n / 1_000_000).toFixed(1)}m`;
  }
  if (n >= 1_000) {
    return `${(n / 1_000).toFixed(1)}k`;
  }
  return String(n);
}

function TuiScannerBar(props: { mode: "running" | "compacting" }) {
  return (
    <span
      class="tui-scanner inline-flex items-center gap-[3px]"
      aria-label={props.mode === "compacting" ? t("app.status.compacting") : t("app.status.running")}
    >
      <span class="tui-scanner-cell" style={{ "--i": "0" }} />
      <span class="tui-scanner-cell" style={{ "--i": "1" }} />
      <span class="tui-scanner-cell" style={{ "--i": "2" }} />
      <span class="tui-scanner-cell" style={{ "--i": "3" }} />
      <span class="tui-scanner-cell" style={{ "--i": "4" }} />
      <span class="tui-scanner-cell" style={{ "--i": "5" }} />
      <span class="tui-scanner-cell" style={{ "--i": "6" }} />
    </span>
  );
}

export function StatusLine(props: StatusLineProps) {
  const [copiedId, setCopiedId] = createSignal(false);

  const snapshot = () => store.snapshot;
  const usage = () => snapshot()?.token_usage ?? null;
  const status = () => snapshot()?.session.status ?? "idle";
  const hasPendingApproval = () =>
    (snapshot()?.pending_permissions.length ?? 0) > 0 ||
    (snapshot()?.pending_questions.length ?? 0) > 0;

  const tokenSegments = () => {
    const u = usage();
    if (!u || u.context_window_tokens <= 0) {
      return { cachePct: 0, inputPct: 0, outputPct: 0, usedPct: 0, cacheHitPct: null as number | null };
    }
    const win = u.context_window_tokens;
    const cached = Math.min(u.cached_tokens, u.input_tokens);
    const uncachedInput = Math.max(0, u.input_tokens - cached);
    const output = u.output_tokens;
    const totalTracked = Math.max(win, cached + uncachedInput + output);
    const cachePct = (cached / totalTracked) * 100;
    const inputPct = (uncachedInput / totalTracked) * 100;
    const outputPct = (output / totalTracked) * 100;
    const usedPct = Math.min(100, Math.round((u.used_tokens / win) * 100));
    const cacheHitPct =
      u.input_tokens > 0 && cached > 0
        ? (cached / u.input_tokens) * 100
        : null;
    return { cachePct, inputPct, outputPct, usedPct, cacheHitPct };
  };

  function copySessionId() {
    const id = snapshot()?.session.id;
    if (!id) return;
    void navigator.clipboard?.writeText(id).then(() => {
      setCopiedId(true);
      window.setTimeout(() => setCopiedId(false), 1400);
    });
  }

  const shortSessionId = () => {
    const id = snapshot()?.session.id ?? "";
    return id.length > 10 ? id.slice(-8) : id;
  };

  const redactLabel = () => {
    const st = snapshot()?.settings.redact_status;
    if (!st) return t("status.redact");
    if (st.startsWith("downloading:")) {
      return t("status.redactDownloading", { pct: st.slice("downloading:".length) });
    }
    return t("status.redactLoading");
  };

  const todos = () => snapshot()?.todos ?? [];
  const doneTodos = () =>
    todos().filter((item) => item.status === "completed").length;

  return (
    <div class="shrink-0 px-3.5 pb-[max(0.65rem,env(safe-area-inset-bottom))] pt-1 sm:px-6">
      <div class="mx-auto flex min-h-6 max-w-[780px] flex-wrap items-center justify-between gap-x-3 gap-y-1 px-1 text-[11px] text-[var(--text-muted)]">
      <div class="flex min-w-0 items-center gap-2.5 overflow-hidden">
        <Show
          when={status() === "running" || status() === "compacting"}
          fallback={
            <Show when={hasPendingApproval()}>
              <span
                class="font-mono text-[10.5px] font-semibold text-[var(--warn)]"
                title={t("interaction.permission")}
              >
                [!]
              </span>
            </Show>
          }
        >
          <TuiScannerBar mode={status() === "compacting" ? "compacting" : "running"} />
        </Show>

        <Show when={snapshot()?.git_branch}>
          {(branch) => (
            <span
              class="inline-flex min-w-0 items-center gap-1 font-mono text-[var(--text-secondary)]"
              title={`git: ${branch()}`}
            >
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-3 w-3 shrink-0 text-[var(--text-muted)]">
                <circle cx="5" cy="3.8" r="1.5" />
                <circle cx="5" cy="12.2" r="1.5" />
                <circle cx="11.5" cy="6" r="1.5" />
                <path stroke-linecap="round" d="M5 5.3v5.4M5 10.5c0-2.4 6.5-1.3 6.5-3" />
              </svg>
              <span class="max-w-[140px] truncate">{branch()}</span>
            </span>
          )}
        </Show>

        <Show when={snapshot()?.context_branch}>
          {(ctx) => (
            <span class="hidden items-center gap-1 font-mono text-[var(--text-muted)] md:inline-flex">
              <span class="opacity-45">·</span>
              <span class="max-w-[90px] truncate">{ctx()}</span>
            </span>
          )}
        </Show>

        <Show when={snapshot()?.settings.fast_mode}>
          {(fast) => (
            <button
              type="button"
              onClick={() => props.onOpenSettings?.("model")}
              class="hidden items-center gap-1 rounded bg-[var(--warn-soft)] px-1.5 py-0.5 font-mono text-[10px] font-medium text-[var(--warn)] transition hover:opacity-85 sm:inline-flex"
            >
              <span>⚡</span>
              <span>{fast()}</span>
            </button>
          )}
        </Show>

        <Show when={snapshot()?.settings.redact_enabled}>
          <button
            type="button"
            onClick={() => props.onOpenSettings?.("safety")}
            class="inline-flex shrink-0 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
          >
            <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" class="h-2.5 w-2.5 shrink-0 text-[var(--text-muted)]">
              <path stroke-linecap="round" stroke-linejoin="round" d="M8 2 3 4v3.8c0 3.1 2.1 5.6 5 6.4 2.9-.8 5-3.3 5-6.4V4L8 2Z" />
            </svg>
            <span>{redactLabel()}</span>
          </button>
        </Show>

        <Show when={snapshot()?.settings.fake_client}>
          {(fake) => (
            <button
              type="button"
              onClick={() => props.onOpenSettings?.("safety")}
              title={t("status.fake", { client: fake() })}
              class="hidden shrink-0 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)] sm:inline-flex"
            >
              <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.35" class="h-3 w-3 shrink-0 text-[var(--text-muted)]">
                <path
                  stroke-linecap="round"
                  stroke-linejoin="round"
                  d="M2.2 6.2C3.8 5 6 5.2 8 6.4 10 5.2 12.2 5 13.8 6.2c.3 2.5-.7 4.4-2.8 4.6-1.3.1-2.2-.5-3-1.4-.8.9-1.7 1.5-3 1.4-2.1-.2-3.1-2.1-2.8-4.6Z"
                />
                <circle cx="5.4" cy="7.9" r="0.8" fill="currentColor" stroke="none" />
                <circle cx="10.6" cy="7.9" r="0.8" fill="currentColor" stroke="none" />
              </svg>
              <span>{fake()}</span>
            </button>
          )}
        </Show>

        <Show when={todos().length > 0}>
          <button
            type="button"
            onClick={() => props.onToggleTodos?.()}
            class="inline-flex shrink-0 items-center gap-1 rounded border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-1.5 py-0.5 font-mono text-[10px] text-[var(--text-secondary)] transition hover:border-[var(--border-strong)] hover:text-[var(--text-primary)]"
          >
            <span class="text-[var(--ok)]">✓</span>
            <span>{doneTodos()}/{todos().length}</span>
          </button>
        </Show>

        <Show when={shortSessionId()}>
          <button
            type="button"
            onClick={copySessionId}
            title={snapshot()?.session.id}
            class="hidden font-mono text-[10.5px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)] lg:inline-flex"
          >
            {copiedId() ? t("messages.copied") : `#${shortSessionId()}`}
          </button>
        </Show>
      </div>

      <div class="flex shrink-0 items-center gap-2.5 font-mono text-[11px] tabular-nums">
        <Show
          when={status() !== "compacting"}
          fallback={
            <span class="shimmer-text font-sans text-[11px] font-medium">
              {t("messages.compacting")}
            </span>
          }
        >
          <Show when={usage()}>
            {(u) => {
              const seg = tokenSegments;
              return (
                <div
                  class="flex items-center gap-2"
                  title={t("app.tokensTooltip", {
                    used: formatCompact(u().used_tokens),
                    window: formatCompact(u().context_window_tokens),
                    pct: seg().usedPct,
                  })}
                >
                  <Show when={u().context_window_tokens > 0}>
                    <div class="hidden h-[5px] w-14 overflow-hidden rounded-full bg-[var(--border-subtle)] sm:flex">
                      <Show when={seg().cachePct > 0}>
                        <div
                          class="h-full bg-[var(--warn)] transition-all duration-300"
                          style={{ width: `${seg().cachePct}%` }}
                        />
                      </Show>
                      <Show when={seg().inputPct > 0}>
                        <div
                          class="h-full bg-[var(--accent)] transition-all duration-300"
                          style={{ width: `${seg().inputPct}%` }}
                        />
                      </Show>
                      <Show when={seg().outputPct > 0}>
                        <div
                          class="h-full bg-[var(--ok)] transition-all duration-300"
                          style={{ width: `${seg().outputPct}%` }}
                        />
                      </Show>
                    </div>
                  </Show>

                  <span class="hidden items-center gap-1.5 sm:inline-flex">
                    <span class="text-[var(--accent)]">
                      ↑{formatCompact(u().input_tokens)}
                    </span>
                    <span class="text-[var(--ok)]">
                      ↓{formatCompact(u().output_tokens)}
                    </span>
                  </span>

                  <Show when={seg().cacheHitPct !== null}>
                    <span class="hidden text-[var(--warn)] md:inline">
                      {seg().cacheHitPct!.toFixed(1)}%
                    </span>
                  </Show>

                  <Show when={u().context_window_tokens > 0}>
                    <span
                      class={
                        seg().usedPct >= 85
                          ? "text-[var(--danger)]"
                          : "text-[var(--text-secondary)]"
                      }
                    >
                      {seg().usedPct}%
                    </span>
                  </Show>
                </div>
              );
            }}
          </Show>
        </Show>

        <span class="hidden opacity-35 sm:inline">·</span>
        <button
          type="button"
          onClick={() => props.onOpenHelp?.()}
          class="hidden text-[10.5px] text-[var(--text-muted)] transition hover:text-[var(--text-primary)] sm:inline"
        >
          / commands
        </button>
      </div>
      </div>
    </div>
  );
}
