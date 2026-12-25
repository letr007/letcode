import { For, Show, createMemo, createSignal } from "solid-js";
import { t } from "../i18n";
import {
  clearWorkspaceError,
  openRemoteWorkspace,
  openWorkspace,
  startActiveWorkspace,
  startNewSession,
  store,
  switchWorkspace,
} from "../store";
import { compactWorkspacePath } from "../workspace/path";
import { DirectoryPicker } from "./DirectoryPicker";
import { RemoteWorkspaceModal } from "./RemoteWorkspaceModal";
import { directoryClient, remoteClientIdFor, workspaceDotClass } from "./WorkspaceSwitcher";

export function WorkspaceStage() {
  const [pickerOpen, setPickerOpen] = createSignal(false);
  const [remoteModalOpen, setRemoteModalOpen] = createSignal(false);
  const [pickerKeyboard, setPickerKeyboard] = createSignal(false);
  let openButton: HTMLButtonElement | undefined;

  const active = () =>
    store.workspaces.find((item) => item.id === store.activeWorkspaceId);

  const otherWorkspaces = createMemo(() => {
    const activeId = store.activeWorkspaceId;
    return store.workspaces
      .filter((item) => item.id !== activeId)
      .sort((a, b) => {
        return (a.remote_url ?? "").localeCompare(b.remote_url ?? "") || a.path.localeCompare(b.path);
      });
  });

  function triggerPicker(event: MouseEvent) {
    setPickerKeyboard(event.detail === 0);
    setPickerOpen(true);
  }

  function closePicker() {
    setPickerOpen(false);
    clearWorkspaceError();
  }

  return (
    <div class="flex flex-1 flex-col items-center justify-center px-5 py-10">
      <Show
        when={!store.workspaceTransition}
        fallback={
          <div class="flex max-w-sm flex-col items-center text-center">
            <div class="h-5 w-5 animate-spin rounded-full border-2 border-[var(--border-strong)] border-t-[var(--text-primary)]" />
            <div class="mt-3 text-[14px] font-semibold text-[var(--text-primary)]">
              {active()?.name ?? t("workspace.title")}
            </div>
            <Show when={active()?.path}>
              {(path) => (
                <div
                  class="mt-1 max-w-full truncate font-mono text-[11px] text-[var(--text-muted)]"
                  title={path()}
                >
                  {compactWorkspacePath(path(), 3)}
                </div>
              )}
            </Show>
            <p class="mt-2 text-[12px] text-[var(--text-secondary)]">
              {t("workspace.startingWorkspace")}
            </p>
          </div>
        }
      >
        <div class="w-full max-w-md rounded-2xl border border-[var(--border-subtle)] bg-[var(--bg-surface)] p-5 text-left">
          <Show
            when={active()}
            fallback={
              <>
                <div class="text-[14.5px] font-semibold text-[var(--text-primary)]">
                  {t("workspace.noneTitle")}
                </div>
                <p class="mt-1 text-[12.5px] leading-relaxed text-[var(--text-secondary)]">
                  {t("workspace.noneHint")}
                </p>
                <div class="mt-4 flex flex-wrap gap-2">
                  <button
                    ref={openButton}
                    type="button"
                    onClick={triggerPicker}
                    class="press-scale rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-2 text-[12px] font-medium text-[var(--btn-primary-fg)]"
                  >
                    {t("workspace.openDirectory")}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      clearWorkspaceError();
                      setRemoteModalOpen(true);
                    }}
                    class="press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-surface)] px-3.5 py-2 text-[12px] font-medium text-[var(--text-primary)] hover:bg-[var(--bg-surface-hover)]"
                  >
                    {t("workspace.addRemote")}
                  </button>
                </div>
              </>
            }
          >
            {(workspace) => {
              const failed = () => workspace().status === "failed";
              const running = () => workspace().status === "running";
              const errorDetail = () => workspace().error ?? store.workspaceError;
              const statusLabel = () => {
                switch (workspace().status) {
                  case "failed":
                    return t("workspace.status.failed");
                  case "running":
                    return t("workspace.status.running");
                  case "starting":
                    return t("workspace.status.starting");
                  case "stopping":
                    return t("workspace.status.stopping");
                  default:
                    return t("workspace.status.stopped");
                }
              };
              return (
                <>
                  <div class="flex items-center gap-2">
                    <span
                      class={`h-2 w-2 shrink-0 rounded-full ${workspaceDotClass(workspace().status)}`}
                    />
                    <h2 class="min-w-0 flex-1 truncate text-[14.5px] font-semibold text-[var(--text-primary)]">
                      {workspace().name}
                    </h2>
                    <span class="shrink-0 font-mono text-[10.5px] text-[var(--text-muted)]">
                      {statusLabel()}
                    </span>
                  </div>

                  <div
                    class="mt-1 truncate font-mono text-[11px] text-[var(--text-muted)]"
                    title={workspace().path}
                  >
                    {workspace().path}
                  </div>

                  <Show
                    when={errorDetail()}
                    fallback={
                      <p class="mt-2.5 text-[12.5px] leading-relaxed text-[var(--text-secondary)]">
                        {running() ? t("workspace.chooseSession") : t("workspace.stoppedHint")}
                      </p>
                    }
                  >
                    {(message) => (
                      <div
                        role="alert"
                        class="mt-3 break-words rounded-lg border border-[var(--danger-border)] bg-[var(--danger-soft)] px-3 py-2 text-[11.5px] leading-relaxed text-[var(--danger)]"
                      >
                        {message()}
                      </div>
                    )}
                  </Show>

                  <div class="mt-4 flex flex-wrap items-center gap-2">
                    <button
                      type="button"
                      disabled={!!store.sessionTransition || workspace().status === "stopping"}
                      onClick={() => running() ? void startNewSession() : void startActiveWorkspace()}
                      class="press-scale rounded-lg bg-[var(--btn-primary-bg)] px-3.5 py-2 text-[12px] font-medium text-[var(--btn-primary-fg)]"
                    >
                      {running() ? t("sidebar.newSession") : failed() || errorDetail()
                        ? t("workspace.retryStart")
                        : t("workspace.startWorkspace")}
                    </button>
                    <button
                      ref={openButton}
                      type="button"
                      onClick={triggerPicker}
                      class="press-scale rounded-lg border border-[var(--border-strong)] bg-[var(--bg-canvas)] px-3 py-2 text-[12px] font-medium text-[var(--text-primary)] hover:border-[var(--accent)]"
                    >
                      {t("workspace.openOther")}
                    </button>
                  </div>
                </>
              );
            }}
          </Show>

          <Show when={otherWorkspaces().length > 0}>
            <div class="mt-4 border-t border-[var(--border-subtle)] pt-3">
              <div class="mb-2 text-[11px] font-medium text-[var(--text-muted)]">
                {t("workspace.switchOther")}
              </div>
              <div class="max-h-52 space-y-1 overflow-y-auto">
                <For each={otherWorkspaces()}>
                  {(item) => (
                    <button
                      type="button"
                      onClick={() => void switchWorkspace(item.id)}
                      class="flex w-full items-center gap-2 rounded-lg px-2 py-1.5 text-left transition hover:bg-[var(--bg-surface-hover)]"
                    >
                      <span
                        class={`h-1.5 w-1.5 shrink-0 rounded-full ${workspaceDotClass(item.status)}`}
                      />
                      <span class="min-w-0 flex-1 truncate text-[12px] font-medium text-[var(--text-primary)]">
                        {item.remote_url && `${item.remote_client_name || item.remote_url} · `}{item.name}
                      </span>
                      <span
                        class="max-w-[50%] truncate font-mono text-[10.5px] text-[var(--text-muted)]"
                        title={item.path}
                      >
                        {compactWorkspacePath(item.path, 2)}
                      </span>
                    </button>
                  )}
                </For>
              </div>
            </div>
          </Show>
        </div>
      </Show>

      <DirectoryPicker
        open={pickerOpen()}
        clients={store.remoteClients.map(directoryClient)}
        initialClientId={remoteClientIdFor(active()?.remote_url)}
        initialPath={active()?.path ?? ""}
        error={store.workspaceError}
        trigger={() => openButton}
        keyboard={pickerKeyboard()}
        onClose={closePicker}
        onOpen={openWorkspace}
      />

      <RemoteWorkspaceModal
        open={remoteModalOpen()}
        error={store.workspaceError}
        onClose={() => {
          setRemoteModalOpen(false);
          clearWorkspaceError();
        }}
        onConnect={openRemoteWorkspace}
      />
    </div>
  );
}
