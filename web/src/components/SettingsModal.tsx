import { For, Show, createMemo } from "solid-js";
import { logout, patchSettings, store, togglePushSubscription } from "../store";

interface SettingsModalProps {
  open: boolean;
  onClose: () => void;
}

const PERMISSION_MODES = ["safe", "default", "auto", "yolo"];
const FAST_MODES = [
  { value: "off", label: "Off" },
  { value: "fast", label: "Fast" },
  { value: "ultrafast", label: "Ultrafast" },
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

  return (
    <Show when={props.open}>
      <div
        class="fixed inset-0 z-50 flex items-end justify-center bg-black/60 sm:items-center"
        onClick={(e) => {
          if (e.target === e.currentTarget) {
            props.onClose();
          }
        }}
      >
        <div class="w-full max-w-md rounded-t-xl border border-[#232a3a] bg-[#121620] p-4 text-sm text-[#e6edf3] shadow-xl sm:rounded-xl">
          <div class="mb-4 flex items-center justify-between">
            <h2 class="font-medium">Session Settings</h2>
            <button
              type="button"
              onClick={() => props.onClose()}
              class="rounded px-2 py-1 text-xs text-[#8b949e] hover:bg-[#1c2333] hover:text-[#e6edf3]"
            >
              Close
            </button>
          </div>

          <div class="space-y-4 text-xs">
            <Show when={settings()}>
              {(s) => (
                <>
                  <div>
                    <label class="mb-1 block font-mono text-[11px] uppercase tracking-wider text-[#8b949e]">
                      Model
                    </label>
                    <select
                      value={s().model_id}
                      onChange={(e) =>
                        void patchSettings({ model_id: e.currentTarget.value })
                      }
                      class="w-full rounded-md border border-[#232a3a] bg-[#0c1018] px-2.5 py-2 text-xs text-[#e6edf3] focus:border-sky-500 focus:outline-none"
                    >
                      <For each={s().models}>
                        {(model) => (
                          <option value={model.id}>
                            {model.label} ({model.id})
                          </option>
                        )}
                      </For>
                    </select>
                  </div>

                  <Show when={reasoningChoices().length > 0}>
                    <div>
                      <label class="mb-1 block font-mono text-[11px] uppercase tracking-wider text-[#8b949e]">
                        Reasoning Effort
                      </label>
                      <div class="flex flex-wrap gap-1.5">
                        <For each={reasoningChoices()}>
                          {(level) => (
                            <button
                              type="button"
                              onClick={() =>
                                void patchSettings({ reasoning_effort: level })
                              }
                              class={`rounded-md border px-2.5 py-1 font-mono transition ${
                                s().reasoning_effort === level
                                  ? "border-sky-400 bg-sky-500/20 text-sky-200"
                                  : "border-[#232a3a] bg-[#0c1018] text-[#9ca3af] hover:text-[#e6edf3]"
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
                    <label class="mb-1 block font-mono text-[11px] uppercase tracking-wider text-[#8b949e]">
                      Permission Mode
                    </label>
                    <div class="grid grid-cols-4 gap-1.5">
                      <For each={PERMISSION_MODES}>
                        {(mode) => (
                          <button
                            type="button"
                            onClick={() =>
                              void patchSettings({ permission_mode: mode })
                            }
                            class={`rounded-md border py-1.5 font-mono transition ${
                              s().permission_mode === mode
                                ? "border-sky-400 bg-sky-500/20 text-sky-200"
                                : "border-[#232a3a] bg-[#0c1018] text-[#9ca3af] hover:text-[#e6edf3]"
                            }`}
                          >
                            {mode}
                          </button>
                        )}
                      </For>
                    </div>
                  </div>

                  <div>
                    <label class="mb-1 block font-mono text-[11px] uppercase tracking-wider text-[#8b949e]">
                      Fast Mode
                    </label>
                    <div class="grid grid-cols-3 gap-1.5">
                      <For each={FAST_MODES}>
                        {(item) => {
                          const active = () =>
                            (s().fast_mode ?? "off") === item.value;
                          return (
                            <button
                              type="button"
                              onClick={() =>
                                void patchSettings({
                                  fast_mode:
                                    item.value === "off" ? null : item.value,
                                })
                              }
                              class={`rounded-md border py-1.5 transition ${
                                active()
                                  ? "border-sky-400 bg-sky-500/20 text-sky-200"
                                  : "border-[#232a3a] bg-[#0c1018] text-[#9ca3af] hover:text-[#e6edf3]"
                              }`}
                            >
                              {item.label}
                            </button>
                          );
                        }}
                      </For>
                    </div>
                  </div>
                </>
              )}
            </Show>

            <div class="flex items-center justify-between border-t border-[#1e2433] pt-3">
              <div>
                <div class="font-medium text-[#e6edf3]">Web Push Notifications</div>
                <div class="text-[11px] text-[#8b949e]">
                  {store.pushEnabled
                    ? "Requires HTTPS and browser notification permission"
                    : "Disabled on server"}
                </div>
              </div>
              <button
                type="button"
                disabled={!store.pushEnabled || store.pushBusy}
                onClick={() => void togglePushSubscription()}
                class={`rounded-md border px-3 py-1.5 text-xs font-medium transition disabled:opacity-40 ${
                  store.pushSubscribed
                    ? "border-emerald-500/40 bg-emerald-950/50 text-emerald-200"
                    : "border-[#2b3448] bg-[#161b26] text-[#cbd5e1] hover:border-sky-500/50"
                }`}
              >
                {store.pushBusy
                  ? "..."
                  : store.pushSubscribed
                    ? "Enabled"
                    : "Enable"}
              </button>
            </div>

            <div class="flex justify-end border-t border-[#1e2433] pt-3">
              <button
                type="button"
                onClick={() => {
                  props.onClose();
                  void logout();
                }}
                class="rounded-md border border-red-500/40 bg-red-950/30 px-3 py-1.5 text-xs text-red-200 transition hover:bg-red-900/40"
              >
                Sign out
              </button>
            </div>
          </div>
        </div>
      </div>
    </Show>
  );
}
