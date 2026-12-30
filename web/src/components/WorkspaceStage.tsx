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
    <div class="flex min-h-0 flex-1 flex-col items-center overflow-y-auto px-4 py-8 sm:px-6 [&>*]:my-auto [&>*]:shrink-0">
      <Show
        when={!store.workspaceTransition}
        fallback={
          <div role="status" class="flex w-full max-w-sm flex-col items-center text-center">
            <div class="h-5 w-5 animate-spin rounded-full border-2 border-[var(--border-strong)] border-t-[var(--text-primary)]" />
            <div class="mt-3 max-w-full truncate text-sm font-semibold text-[var(--text-primary)]">
              {active()?.name ?? t("workspace.title")}
            </div>
            <Show when={active()?.path}>
              {(path) => (
                <div
                  class="mt-1 max-w-full truncate font-mono text-meta text-[var(--text-muted)]"
                  title={path()}
                >
                  {compactWorkspacePath(path(), 3)}
                </div>
              )}
            </Show>
            <p class="mt-2 text-ui text-[var(--text-secondary)]">
              {t("workspace.startingWorkspace")}
            </p>
          </div>
        }
      >
        <div class="w-full max-w-md text-left">
          <Show
            when={active()}
            fallback={
              <>
                <h2 class="text-lg font-semibold text-[var(--text-primary)]">
                  {t("workspace.noneTitle")}
                </h2>
                <p class="mt-2 text-sm text-[var(--text-secondary)]">
                  {t("workspace.noneHint")}
                </p>
                <div class="mt-4 flex flex-wrap gap-2">
                  <button
                    ref={openButton}
                    type="button"
                    onClick={triggerPicker}
                    class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--btn-primary-bg)] px-4 py-2 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    {t("workspace.openDirectory")}
                  </button>
                  <button
                    type="button"
                    onClick={() => {
                      clearWorkspaceError();
                      setRemoteModalOpen(true);
                    }}
                    class="press-scale min-h-[var(--control-height)] rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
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
                  <div class="flex items-center gap-3">
                    <h2 class="min-w-0 truncate text-lg font-semibold text-[var(--text-primary)]" title={workspace().name}>
                      {workspace().name}
                    </h2>
                    <span class="flex shrink-0 items-center gap-1 text-meta text-[var(--text-secondary)]">
                      <span class={`size-2 rounded-full ${workspaceDotClass(workspace().status)}`} />
                      {statusLabel()}
                    </span>
                  </div>

                  <div
                    class="mt-1 truncate font-mono text-meta text-[var(--text-muted)]"
                    title={workspace().path}
                  >
                    {workspace().path}
                  </div>

                  <Show
                    when={errorDetail()}
                    fallback={
                      <p class="mt-4 text-sm text-[var(--text-secondary)]">
                        {running() ? t("workspace.chooseSession") : t("workspace.stoppedHint")}
                      </p>
                    }
                  >
                    {(message) => (
                      <div
                        role="alert"
                        class="mt-4 break-words rounded-lg bg-[var(--danger-soft)] px-3 py-2 text-ui text-[var(--danger)]"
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
                      class="press-scale min-h-[var(--control-height)] rounded-lg bg-[var(--btn-primary-bg)] px-4 py-2 text-ui font-medium text-[var(--btn-primary-fg)] enabled:hover:bg-[var(--accent-hover)] disabled:cursor-not-allowed disabled:opacity-45"
                    >
                      {running() ? t("sidebar.newSession") : failed() || errorDetail()
                        ? t("workspace.retryStart")
                        : t("workspace.startWorkspace")}
                    </button>
                    <button
                      ref={openButton}
                      type="button"
                      onClick={triggerPicker}
                      class="press-scale min-h-[var(--control-height)] rounded-lg px-3 py-2 text-ui font-medium text-[var(--text-secondary)] hover:bg-[var(--bg-surface-hover)] hover:text-[var(--text-primary)]"
                    >
                      {t("workspace.openOther")}
                    </button>
                  </div>
                </>
              );
            }}
          </Show>

          <Show when={otherWorkspaces().length > 0}>
            <div class="mt-8">
              <h3 class="mb-2 text-meta font-medium text-[var(--text-muted)]">
                {t("workspace.switchOther")}
              </h3>
              <div class="-mx-2 max-h-52 overflow-y-auto">
                <For each={otherWorkspaces()}>
                  {(item) => (
                    <button
                      type="button"
                      onClick={() => void switchWorkspace(item.id)}
                      class="flex min-h-[var(--control-height)] w-full items-center gap-2 rounded-lg px-2 py-2 text-left transition-colors duration-[var(--motion-hover)] hover:bg-[var(--bg-surface-hover)] focus-visible:-outline-offset-2"
                    >
                      <span
                        class={`size-2 shrink-0 rounded-full ${workspaceDotClass(item.status)}`}
                      />
                      <span class="min-w-0 flex-1 truncate text-ui font-medium text-[var(--text-primary)]">
                        {item.remote_url && `${item.remote_client_name || item.remote_url} · `}{item.name}
                      </span>
                      <span
                        class="max-w-1/2 truncate font-mono text-meta text-[var(--text-muted)]"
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
