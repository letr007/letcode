import { Show, createSignal } from "solid-js";
import { login, store } from "../store";

export function LoginScreen() {
  const [token, setToken] = createSignal("");
  const [submitting, setSubmitting] = createSignal(false);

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
    <div class="flex min-h-dvh items-center justify-center bg-[#0f1117] px-4 py-8">
      <div class="w-full max-w-sm rounded-lg border border-[#242b3b] bg-[#141821] p-6">
        <div class="mb-5 flex items-center gap-3">
          <img
            src="/icon.svg"
            alt="letcode"
            class="h-8 w-8 rounded-md border border-[#262f42]"
          />
          <div>
            <h1 class="text-base font-semibold tracking-tight text-[#f3f6fa]">
              letcode
            </h1>
            <p class="text-xs text-[#8b949e]">Remote workspace session</p>
          </div>
        </div>

        <Show when={store.authError}>
          {(err) => (
            <div class="mb-4 rounded-md border border-red-500/40 bg-red-950/40 px-3 py-2 text-xs text-red-200">
              {err()}
            </div>
          )}
        </Show>

        <form onSubmit={onSubmit} class="space-y-4">
          <div>
            <label
              for="access-token"
              class="mb-1.5 block text-xs font-medium text-[#b1bac4]"
            >
              Access token
            </label>
            <input
              id="access-token"
              type="password"
              autocomplete="current-password"
              placeholder="Paste token from letcode web"
              value={token()}
              onInput={(e) => setToken(e.currentTarget.value)}
              class="w-full rounded-md border border-[#2a3244] bg-[#0d1017] px-3 py-2 text-sm text-[#e6edf3] placeholder-[#6e7681] focus:border-sky-500 focus:outline-none"
            />
          </div>

          <button
            type="submit"
            disabled={!token().trim() || submitting()}
            class="w-full rounded-md bg-sky-500 px-3 py-2 text-sm font-medium text-[#081018] transition hover:bg-sky-400 disabled:cursor-not-allowed disabled:opacity-45"
          >
            {submitting() ? "Connecting..." : "Sign in"}
          </button>
        </form>

        <p class="mt-4 text-xs leading-relaxed text-[#6e7681]">
          You can also open the pairing link printed by{" "}
          <code class="text-[#94a3b8]">letcode web</code> to sign in automatically.
        </p>
      </div>
    </div>
  );
}
