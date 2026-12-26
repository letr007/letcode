import { For, Show, createSignal, createUniqueId, onCleanup } from "solid-js";
import { chatgpt, type ChatGptAccount, type ChatGptLogin as Login, type RemoteModel } from "../api";
import { lookup, t } from "../i18n";
import { animateParentHeight } from "./heightMotion";
import { useModalExit } from "./useModalExit";
import { SelectMenu } from "./SelectMenu";

const button = "press-scale rounded-lg transition-colors motion-reduce:transition-none border border-[var(--border-subtle)] bg-[var(--bg-surface)] px-3 py-2 text-xs font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)] disabled:opacity-50";
const primary = "press-scale rounded-lg transition-colors motion-reduce:transition-none bg-[var(--text-primary)] px-3 py-2 text-xs font-medium text-[var(--bg-canvas)] disabled:opacity-50";

export function ChatGptLogin(props: {
  account?: string;
  signedIn?: boolean;
  onAccountsChange?: (accounts: ChatGptAccount[]) => void;
  onConnect?: (account: string, model: string) => Promise<void>;
}) {
  const [open, setOpen] = createSignal(false);
  const { mounted } = useModalExit(open, 210);
  const panelId = createUniqueId();
  let trigger!: HTMLButtonElement;
  const [accounts, setAccounts] = createSignal<ChatGptAccount[]>([]);
  const [selected, setSelected] = createSignal<ChatGptAccount>();
  const [login, setLogin] = createSignal<Login>();
  const [models, setModels] = createSignal<RemoteModel[]>([]);
  const [model, setModel] = createSignal("");
  const [error, setError] = createSignal("");
  const [busy, setBusy] = createSignal(false);
  let timer: number | undefined;
  let callback: HTMLInputElement | undefined;
  let epoch = 0;
  let pendingPaste = false;
  let polling: Login | undefined;

  function close() {
    epoch++;
    pendingPaste = false;
    window.clearTimeout(timer);
    const pending = login();
    if (pending) void chatgpt.poll(pending.ticket, undefined, true).catch(() => {});
    setLogin(undefined);
    setAccounts([]);
    setSelected(undefined);
    setModels([]);
    setOpen(false);
    setBusy(false);
    setError("");
  }
  onCleanup(close);

  function dismiss() {
    close();
    trigger.focus({ preventScroll: true });
  }

  function showError(err: unknown) {
    const message = err instanceof Error ? err.message : "";
    setError(lookup(message) ?? (message || t("chatgpt.failed")));
  }

  async function run(action: () => Promise<void>) {
    const current = epoch;
    setError("");
    setBusy(true);
    try {
      await action();
    } catch (err) {
      if (epoch === current) showError(err);
    } finally {
      if (epoch === current) setBusy(false);
    }
  }

  async function refresh() {
    const current = epoch;
    const saved = await chatgpt.accounts();
    if (epoch !== current) return;
    props.onAccountsChange?.(saved);
    setAccounts(saved.filter((a) => !props.account || a.id === props.account));
  }

  async function choose(account: ChatGptAccount) {
    setSelected(account);
    if (!props.onConnect) return;
    const current = epoch;
    const list = await chatgpt.models(account.id);
    if (epoch !== current) return;
    setModels(list);
    setModel(list[0].id);
  }

  async function poll(attempt: Login, pasted?: string) {
    if (attempt !== login()) return;
    if (polling === attempt) return;
    window.clearTimeout(timer);
    polling = attempt;
    const current = epoch;
    try {
      const account = await chatgpt.poll(attempt.ticket, pasted);
      if (attempt !== login()) return;
      if (account) {
        setLogin(undefined);
        await run(async () => {
          await refresh();
          if (epoch === current) await choose(account);
        });
      } else if (pasted) {
        setError("");
      }
    } catch (err) {
      if (attempt !== login()) return;
      showError(err);
      if (!(err instanceof Error && err.message === "chatgpt.invalid_callback")) setLogin(undefined);
    } finally {
      if (polling === attempt) polling = undefined;
      if (attempt === login()) {
        if (pendingPaste) paste();
        else timer = window.setTimeout(() => void poll(attempt), 1200);
      }
    }
  }

  function authorize(id?: string, checkSaved = false) {
    const popup = window.open("about:blank", "_blank");
    if (popup) popup.opener = null;
    const current = epoch;
    void run(async () => {
      try {
        if (checkSaved) {
          await refresh();
          if (epoch !== current || accounts().length) {
            popup?.close();
            return;
          }
        }
        const attempt = await chatgpt.login(id);
        if (epoch !== current) {
          popup?.close();
          await chatgpt.poll(attempt.ticket, undefined, true);
          return;
        }
        const target = new URL(attempt.url);
        if (target.origin !== "https://auth.openai.com" || target.pathname !== "/api/accounts/authorize") {
          throw new Error(t("chatgpt.failed"));
        }
        setLogin(attempt);
        if (popup && !popup.closed) popup.location.replace(attempt.url);
        void poll(attempt);
      } catch (err) {
        popup?.close();
        throw err;
      }
    });
  }

  function paste() {
    const attempt = login();
    if (!attempt || !callback) return;
    pendingPaste = polling === attempt;
    if (pendingPaste) return;
    const text = callback.value.trim();
    if (!text) return;
    callback.value = "";
    void poll(attempt, text);
  }

  return (
    <div
      class="min-w-0 text-xs text-[var(--text-secondary)]"
      classList={{ contents: !!props.onAccountsChange, "mb-3": !props.onAccountsChange }}
    >
      <button
        ref={trigger}
        class={props.account
          ? "press-scale min-h-8 rounded-md px-2 transition-colors hover:bg-[var(--bg-surface-hover)] motion-reduce:transition-none"
          : button}
        classList={{ "bg-[var(--bg-surface-hover)]": open() }}
        type="button"
        aria-expanded={open()}
        aria-controls={panelId}
        onClick={() => {
          if (open()) return dismiss();
          setOpen(true);
          if (props.account || props.signedIn) void run(refresh);
          else authorize(undefined, true);
        }}
      >
        {props.account ? t("chatgpt.manage_account") : props.signedIn ? t("chatgpt.add_account") : t("chatgpt.login")}
      </button>
      <div
        id={panelId}
        class="accordion-grid order-last w-full min-w-0 basis-full"
        classList={{ "-mt-2": !!props.onAccountsChange && !props.account, "-mt-0.5": !!props.account }}
        data-open={open() ? "true" : "false"}
        inert={!open() ? true : undefined}
      >
        <div class="accordion-inner">
          <Show when={mounted()}>
            <div
              class="pt-2 transition-opacity duration-150 motion-reduce:transition-none"
              classList={{ "opacity-0": !open() }}
            >
              <div class="overflow-hidden rounded-xl border border-[var(--border-subtle)] bg-[var(--bg-input)]">
                <div ref={animateParentHeight} class="space-y-3 p-3">
                  <div class="flex items-center justify-between gap-3">
                    <strong class="text-sm text-[var(--text-primary)]">{t("chatgpt.manage")}</strong>
                    <button type="button" class="press-scale rounded-md px-2 py-1 transition-colors hover:bg-[var(--bg-surface-hover)] motion-reduce:transition-none" onClick={dismiss}>{t("chatgpt.cancel")}</button>
                  </div>
                  <p>{t("chatgpt.plan")} <a href="https://chatgpt.com/#settings/Usage" target="_blank" rel="noreferrer" class="underline">{t("chatgpt.usage")}</a></p>
                  <Show when={login()}>{(attempt) =>
                    <div class="anim-inline-in space-y-2">
                      <a class="font-medium underline" href={attempt().url} target="_blank" rel="noreferrer">{t("chatgpt.open")}</a>
                      <p>{t("chatgpt.remote")}</p>
                      <div class="flex flex-wrap gap-2">
                        <input type="password" ref={callback} autocomplete="off" spellcheck={false}
                          class="min-w-0 flex-1 rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3 py-2"
                          placeholder={t("chatgpt.callback_input")} aria-label={t("chatgpt.callback_input")}
                          onKeyDown={(e) => { if (e.key === "Enter") {e.preventDefault(); paste();} }} />
                        <button type="button" class={button} onClick={paste}>{t("chatgpt.submit")}</button>
                      </div>
                    </div>
                  }</Show>
                  <Show when={!login() && models().length === 0}>
                    <For each={accounts()}>{(account) =>
                      <div class="anim-inline-in flex flex-wrap items-center gap-2">
                        <span class="min-w-0 flex-1 break-words">{account.label}</span>
                        <Show when={account.signed_in && props.onConnect}>
                          <button type="button" class={button} disabled={busy()} onClick={() => void run(() => choose(account))}>{t("chatgpt.models")}</button>
                        </Show>
                        <button type="button" class={button} disabled={busy()} onClick={() => authorize(account.id)}>{t("chatgpt.again")}</button>
                        <Show when={account.signed_in}>
                          <button type="button" class={button} disabled={busy()} onClick={() => void run(async () => {
                            if (!window.confirm(t("chatgpt.confirm_logout"))) return;
                            try { await chatgpt.logout(account.id); } finally { await refresh(); setSelected(undefined); }
                          })}>{t("chatgpt.logout")}</button>
                        </Show>
                      </div>
                    }</For>
                    <Show when={!props.account}>
                      <button type="button" disabled={busy()} class={primary} onClick={() => authorize()}>{t("chatgpt.login")}</button>
                    </Show>
                    <Show when={props.account && !busy() && !accounts().length}><p>{t("chatgpt.unknown_account")}</p></Show>
                  </Show>
                  <Show when={!login() && selected()}>{(account) =>
                    <div class="anim-inline-in space-y-2">
                      <p class="flex items-center gap-1.5 text-[var(--ok)]" role="status">
                        <svg class="anim-check-in size-4 shrink-0" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" aria-hidden="true">
                          <path d="m3 8 3 3 7-7" />
                        </svg>
                        <span class="break-all">{t("chatgpt.connected")} · {account().label}</span>
                      </p>
                      <Show when={models().length > 0 && props.onConnect}>
                        <div class="anim-inline-in flex flex-wrap items-center gap-2">
                          <div class="min-w-[min(100%,12rem)] flex-1">
                            <SelectMenu
                              value={model()}
                              options={models().map((m) => ({ value: m.id, label: m.display_name || m.id }))}
                              onChange={setModel}
                              ariaLabel={t("setup.model")}
                              disabled={busy()}
                            />
                          </div>
                          <button
                            type="button"
                            class={primary}
                            disabled={busy()}
                            onClick={() => void run(async () => {
                              await props.onConnect?.(account().id, model());
                              dismiss();
                            })}
                          >
                            {t("chatgpt.connect")}
                          </button>
                        </div>
                      </Show>
                    </div>
                  }</Show>
                  <Show when={busy()}>
                    <div role="status" class="anim-inline-in flex items-center gap-2 text-[var(--text-muted)]">
                      <span class="size-3 animate-spin rounded-full border-[1.5px] border-[var(--border-strong)] border-t-current motion-reduce:animate-none" aria-hidden="true" />
                      {t("messages.loading")}
                    </div>
                  </Show>
                  <Show when={error()}><p role="alert" class="anim-inline-in break-words text-[var(--danger)]">{error()}</p></Show>
                </div>
              </div>
            </div>
          </Show>
        </div>
      </div>
    </div>
  );
}
