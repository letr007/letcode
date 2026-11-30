import { For, Show, createSignal } from "solid-js";
import {
  cancelPrompt,
  dismissQuestion,
  resolvePermission,
  store,
  submitQuestion,
} from "../store";
import type { PendingPermissionView, PendingQuestionView } from "../types";

function PermissionCard(props: { perm: PendingPermissionView }) {
  const [busy, setBusy] = createSignal(false);

  async function decide(decision: "allow_once" | "allow_always" | "deny") {
    if (busy()) {
      return;
    }
    setBusy(true);
    try {
      await resolvePermission(props.perm.request_id, decision);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div class="rounded-lg border border-amber-500/40 bg-[#181611] p-3 text-xs">
      <div class="mb-1.5 flex flex-wrap items-center justify-between gap-2">
        <div class="flex items-center gap-2">
          <span class="rounded bg-amber-500/20 px-1.5 py-0.5 font-mono text-[11px] font-medium text-amber-300">
            Permission
          </span>
          <Show when={props.perm.agent_name}>
            {(agent) => (
              <span class="rounded bg-[#222938] px-1.5 py-0.5 font-mono text-[11px] text-sky-300">
                {agent()}
              </span>
            )}
          </Show>
          <span class="font-mono font-medium text-[#e6edf3]">
            {props.perm.tool_name}
          </span>
        </div>
      </div>

      <div class="mb-1.5 break-words text-[#e6edf3]">{props.perm.summary}</div>

      <Show when={props.perm.rationale}>
        {(rationale) => (
          <div class="mb-1.5 text-[11px] text-[#9ca3af]">{rationale()}</div>
        )}
      </Show>

      <Show when={props.perm.arguments}>
        {(args) => (
          <pre class="mb-2.5 max-h-28 overflow-auto rounded border border-[#2a2417] bg-[#0e0d0a] p-2 font-mono text-[11px] text-[#cbd5e1]">
            {args()}
          </pre>
        )}
      </Show>

      <div class="flex flex-wrap gap-2">
        <button
          type="button"
          disabled={busy()}
          onClick={() => void decide("allow_once")}
          class="rounded-md bg-emerald-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-emerald-500 disabled:opacity-50"
        >
          Allow once
        </button>
        <Show when={props.perm.can_allow_always}>
          <button
            type="button"
            disabled={busy()}
            onClick={() => void decide("allow_always")}
            class="rounded-md border border-emerald-500/40 bg-emerald-950/50 px-3 py-1.5 text-xs font-medium text-emerald-200 transition hover:bg-emerald-900/60 disabled:opacity-50"
          >
            {props.perm.grant_summary ?? "Allow always"}
          </button>
        </Show>
        <button
          type="button"
          disabled={busy()}
          onClick={() => void decide("deny")}
          class="rounded-md border border-red-500/40 bg-red-950/40 px-3 py-1.5 text-xs font-medium text-red-200 transition hover:bg-red-900/50 disabled:opacity-50"
        >
          Deny
        </button>
      </div>
    </div>
  );
}

function QuestionCard(props: { question: PendingQuestionView }) {
  const [selected, setSelected] = createSignal<string[][]>(
    props.question.questions.map(() => []),
  );
  const [customText, setCustomText] = createSignal<string[]>(
    props.question.questions.map(() => ""),
  );
  const [busy, setBusy] = createSignal(false);

  function toggleOption(qIndex: number, label: string, multiple: boolean) {
    setSelected((prev) => {
      const next = prev.map((arr) => [...arr]);
      const current = next[qIndex] ?? [];
      if (multiple) {
        if (current.includes(label)) {
          next[qIndex] = current.filter((item) => item !== label);
        } else {
          next[qIndex] = [...current, label];
        }
      } else {
        next[qIndex] = [label];
      }
      return next;
    });
  }

  function updateCustom(qIndex: number, value: string) {
    setCustomText((prev) => {
      const next = [...prev];
      next[qIndex] = value;
      return next;
    });
  }

  async function handleSubmit(e: Event) {
    e.preventDefault();
    if (busy()) {
      return;
    }
    const answers = props.question.questions.map((_, index) => {
      const picks = [...(selected()[index] ?? [])];
      const extra = (customText()[index] ?? "").trim();
      if (extra) {
        picks.push(extra);
      }
      return picks;
    });
    if (answers.some((arr) => arr.length === 0)) {
      return;
    }
    setBusy(true);
    try {
      await submitQuestion(props.question.request_id, answers);
    } finally {
      setBusy(false);
    }
  }

  async function handleCancel() {
    if (busy()) {
      return;
    }
    setBusy(true);
    try {
      await dismissQuestion(props.question.request_id);
    } finally {
      setBusy(false);
    }
  }

  return (
    <form
      onSubmit={(e) => void handleSubmit(e)}
      class="rounded-lg border border-sky-500/40 bg-[#111722] p-3 text-xs"
    >
      <div class="mb-2 flex items-center gap-2">
        <span class="rounded bg-sky-500/20 px-1.5 py-0.5 font-mono text-[11px] font-medium text-sky-300">
          Question
        </span>
        <Show when={props.question.child_session_id}>
          <span class="font-mono text-[11px] text-[#8b949e]">Subagent</span>
        </Show>
      </div>

      <div class="space-y-3">
        <For each={props.question.questions}>
          {(spec, index) => (
            <div class="space-y-1.5">
              <div class="font-medium text-[#e6edf3]">
                <span class="mr-1.5 font-mono text-[11px] text-sky-300">
                  [{spec.header}]
                </span>
                {spec.question}
              </div>
              <div class="grid gap-1.5">
                <For each={spec.options}>
                  {(opt) => {
                    const isPicked = () =>
                      (selected()[index()] ?? []).includes(opt.label);
                    return (
                      <button
                        type="button"
                        onClick={() => toggleOption(index(), opt.label, spec.multiple)}
                        class={`rounded-md border px-2.5 py-1.5 text-left transition ${
                          isPicked()
                            ? "border-sky-400 bg-sky-500/15 text-[#e6edf3]"
                            : "border-[#232c3f] bg-[#0e131c] text-[#cbd5e1] hover:border-[#34425e]"
                        }`}
                      >
                        <div class="font-medium">{opt.label}</div>
                        <div class="text-[11px] text-[#8b949e]">{opt.description}</div>
                      </button>
                    );
                  }}
                </For>
              </div>
              <input
                type="text"
                value={customText()[index()] ?? ""}
                onInput={(e) => updateCustom(index(), e.currentTarget.value)}
                placeholder="Or enter a custom answer..."
                class="w-full rounded-md border border-[#232c3f] bg-[#0c1018] px-2.5 py-1.5 text-xs text-[#e6edf3] placeholder-[#6e7681] focus:border-sky-500 focus:outline-none"
              />
            </div>
          )}
        </For>
      </div>

      <div class="mt-3 flex gap-2">
        <button
          type="submit"
          disabled={busy()}
          class="rounded-md bg-sky-600 px-3 py-1.5 text-xs font-medium text-white transition hover:bg-sky-500 disabled:opacity-50"
        >
          Submit
        </button>
        <button
          type="button"
          disabled={busy()}
          onClick={() => void handleCancel()}
          class="rounded-md border border-[#2b3448] bg-[#161b26] px-3 py-1.5 text-xs text-[#9ca3af] transition hover:text-[#e6edf3] disabled:opacity-50"
        >
          Cancel
        </button>
      </div>
    </form>
  );
}

export function InteractionCards() {
  const permissions = () => store.snapshot?.pending_permissions ?? [];
  const questions = () => store.snapshot?.pending_questions ?? [];
  const queued = () => store.snapshot?.queued_prompts ?? [];

  const hasAny = () =>
    permissions().length > 0 || questions().length > 0 || queued().length > 0;

  return (
    <Show when={hasAny()}>
      <div class="border-t border-[#1e2433] bg-[#0d1016] px-3 py-2.5 sm:px-6">
        <div class="mx-auto max-w-3xl space-y-2.5">
          <For each={permissions()}>
            {(perm) => <PermissionCard perm={perm} />}
          </For>
          <For each={questions()}>
            {(question) => <QuestionCard question={question} />}
          </For>
          <Show when={queued().length > 0}>
            <div class="flex flex-wrap gap-1.5">
              <For each={queued()}>
                {(item) => (
                  <div class="flex items-center gap-1.5 rounded-md border border-[#263044] bg-[#141923] px-2.5 py-1 text-xs text-[#cbd5e1]">
                    <span class="font-mono text-[10px] text-[#8b949e]">Queued</span>
                    <span class="max-w-[200px] truncate">{item.text}</span>
                    <button
                      type="button"
                      onClick={() => void cancelPrompt(item.submission_id)}
                      class="ml-1 text-[#8b949e] hover:text-red-300"
                      title="Cancel queued prompt"
                    >
                      x
                    </button>
                  </div>
                )}
              </For>
            </div>
          </Show>
        </div>
      </div>
    </Show>
  );
}
