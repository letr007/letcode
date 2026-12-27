import type {
  AgentsCatalogResponse,
  AttachmentUploadResponse,
  ChildSessionMessagesResponse,
  ChildSessionsResponse,
  ConfigSnapshotResponse,
  PermissionDecisionKind,
  RunningTaskView,
  ServerSnapshot,
  ShellListResponse,
  SessionActivatedResponse,
  SessionInitialSettings,
  SessionListResponse,
  SessionTarget,
  SessionHistoryResponse,
  HistorySelectionResponse,
  HistorySkills,
  SessionMessagesResponse,
  UsageReport,
  ConnectRemoteWorkspaceRequest,
  RemoteServerProbe,
  UpdateConfigRequest,
  UpdateSettingsRequest,
  VapidPublicKeyResponse,
  WorkspaceDirectoriesResponse,
  SetupRequest,
  WorkspaceView,
  WorkspacesResponse,
} from "./types";
import { scopedPath } from "./workspace/scope";

export class ApiClientError extends Error {
  status: number;
  code: string;
  details?: Record<string, unknown>;

  constructor(
    status: number,
    code: string,
    message: string,
    details?: Record<string, unknown>,
  ) {
    super(message);
    this.status = status;
    this.code = code;
    this.details = details;
  }
}

async function request<T>(
  path: string,
  init: RequestInit = {},
  timeoutMs = 15_000,
  global = false,
): Promise<T> {
  const headers = new Headers(init.headers);
  if (init.body && !(init.body instanceof FormData) && !headers.has("Content-Type")) {
    headers.set("Content-Type", "application/json");
  }

  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), timeoutMs);
  const signal = init.signal
    ? AbortSignal.any([init.signal, controller.signal])
    : controller.signal;
  let response: Response;
  try {
    response = await fetch(global ? path : scopedPath(path), {
      ...init,
      headers,
      credentials: "include",
      signal,
    });
  } catch (err) {
    if (err instanceof DOMException && err.name === "AbortError") {
      throw new Error("Request timed out");
    }
    throw err;
  } finally {
    window.clearTimeout(timer);
  }

  if (response.ok) {
    const contentLength = response.headers.get("content-length");
    const contentType = response.headers.get("content-type") ?? "";
    if (
      response.status === 204 ||
      contentLength === "0" ||
      !contentType.includes("application/json")
    ) {
      return undefined as T;
    }
  }

  if (!response.ok) {
    let code = "http_error";
    let message = `Request failed (${response.status})`;
    let details: Record<string, unknown> | undefined;
    try {
      const data = (await response.json()) as {
        error?: { code?: string; message?: string; details?: Record<string, unknown> };
      };
      if (data?.error) {
        code = data.error.code ?? code;
        message = data.error.message ?? message;
        if (data.error.details && typeof data.error.details === "object") {
          details = data.error.details;
        }
      }
    } catch {
      // Non-JSON error body
    }
    throw new ApiClientError(response.status, code, message, details);
  }

  return (await response.json()) as T;
}

export async function pairWithCode(code: string): Promise<void> {
  await request<void>("/v1/auth/pair", {
    method: "POST",
    body: JSON.stringify({ code }),
  });
}

export async function loginWithToken(token: string): Promise<void> {
  await request<void>("/v1/auth/login", {
    method: "POST",
    body: JSON.stringify({ token }),
  });
}

export async function logout(): Promise<void> {
  await request<void>("/v1/auth/logout", { method: "POST" });
}

function withSessionQuery(path: string, sessionId?: string): string {
  if (!sessionId) {
    return path;
  }
  const sep = path.includes("?") ? "&" : "?";
  return `${path}${sep}session_id=${encodeURIComponent(sessionId)}`;
}

function instancePath(path: string, target: SessionTarget): string {
  return `${path}?instance_id=${encodeURIComponent(target.instance_id)}`;
}

function instanceQuery(path: string, target: SessionTarget): string {
  return withSessionQuery(instancePath(path, target), target.session_id);
}

export async function fetchState(sessionId?: string): Promise<ServerSnapshot> {
  return request<ServerSnapshot>(withSessionQuery("/v1/state", sessionId));
}

export async function fetchSessions(sessionId?: string): Promise<SessionListResponse> {
  return request<SessionListResponse>(withSessionQuery("/v1/sessions", sessionId));
}

/** The first scan of an unindexed transcript history can take a while. */
export async function fetchUsageReport(utcOffsetMinutes: number): Promise<UsageReport> {
  return request<UsageReport>(
    `/v1/usage?utc_offset_minutes=${utcOffsetMinutes}`,
    {},
    300_000,
  );
}

export async function fetchSessionMessages(
  sessionId: string,
  before?: number,
  limit = 50,
): Promise<SessionMessagesResponse> {
  const params = new URLSearchParams();
  if (before !== undefined) {
    params.set("before", String(before));
  }
  params.set("limit", String(limit));
  return request<SessionMessagesResponse>(
    `/v1/sessions/${encodeURIComponent(sessionId)}/messages?${params.toString()}`,
  );
}

export async function uploadAttachment(file: File): Promise<AttachmentUploadResponse> {
  const form = new FormData();
  form.append("file", file, file.name);
  return request<AttachmentUploadResponse>(
    "/v1/attachments",
    {
      method: "POST",
      body: form,
    },
    60_000,
  );
}

export async function submitPrompt(
  submissionId: string,
  text: string,
  attachmentIds: string[],
  selectedSkills: string[],
  target: SessionTarget,
  historySkills?: HistorySkills,
): Promise<void> {
  await request<void>(instancePath("/v1/prompts", target), {
    method: "POST",
    body: JSON.stringify({
      submission_id: submissionId,
      session_id: target.session_id,
      text,
      attachment_ids: attachmentIds,
      selected_skills: selectedSkills,
      history_skills: historySkills,
    }),
  });
}

export async function fetchShells(sessionId?: string): Promise<ShellListResponse> {
  return request<ShellListResponse>(withSessionQuery("/v1/shells", sessionId));
}

export async function runShell(
  id: string,
  command: string,
  target: SessionTarget,
): Promise<void> {
  await request<void>(instancePath("/v1/shells", target), {
    method: "POST",
    body: JSON.stringify({ id, command, session_id: target.session_id }),
  });
}

export async function cancelTask(kind: RunningTaskView["kind"], id: string, target: SessionTarget): Promise<void> {
  await request<void>(instanceQuery(`/v1/tasks/${kind}/${encodeURIComponent(id)}`, target), {
    method: "DELETE",
  });
}

export async function cancelShell(id: string, target: SessionTarget): Promise<void> {
  await request<void>(
    instanceQuery(`/v1/shells/${encodeURIComponent(id)}`, target),
    { method: "DELETE" },
  );
}

export async function cancelQueuedPrompt(
  submissionId: string,
  target: SessionTarget,
): Promise<void> {
  await request<void>(
    instanceQuery(`/v1/prompts/${encodeURIComponent(submissionId)}`, target),
    {
      method: "DELETE",
    },
  );
}

export async function interruptTurn(target: SessionTarget): Promise<void> {
  await request<void>(instanceQuery("/v1/interrupt", target), { method: "POST" });
}

export async function respondPermission(
  requestId: string,
  decision: PermissionDecisionKind,
): Promise<void> {
  await request<void>(`/v1/permissions/${encodeURIComponent(requestId)}`, {
    method: "POST",
    body: JSON.stringify({ decision }),
  });
}

export async function answerQuestion(
  requestId: string,
  answers: string[][],
): Promise<void> {
  await request<void>(`/v1/questions/${encodeURIComponent(requestId)}`, {
    method: "POST",
    body: JSON.stringify({ action: "answer", answers }),
  });
}

export async function cancelQuestion(
  requestId: string,
  reason?: string,
): Promise<void> {
  await request<void>(`/v1/questions/${encodeURIComponent(requestId)}`, {
    method: "POST",
    body: JSON.stringify({ action: "cancel", reason }),
  });
}

export async function createSession(
  settings?: SessionInitialSettings,
): Promise<SessionActivatedResponse | undefined> {
  return request<SessionActivatedResponse | undefined>("/v1/sessions", {
    method: "POST",
    body: JSON.stringify(settings),
  });
}

export async function resumeSession(
  sessionId: string,
): Promise<SessionActivatedResponse | undefined> {
  return request<SessionActivatedResponse | undefined>(
    `/v1/sessions/${encodeURIComponent(sessionId)}/resume`,
    {
      method: "POST",
    },
  );
}

export async function renameSession(target: SessionTarget, title: string): Promise<void> {
  await request<void>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}`, target), {
    method: "PATCH",
    body: JSON.stringify({ title }),
  });
}

export async function closeSession(target: SessionTarget): Promise<void> {
  await request<void>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/close`, target), {
    method: "POST",
  });
}

export async function deleteSession(sessionId: string): Promise<void> {
  await request<void>(`/v1/sessions/${encodeURIComponent(sessionId)}`, {
    method: "DELETE",
  });
}

export async function fetchSessionHistory(sessionId: string): Promise<SessionHistoryResponse> {
  return request<SessionHistoryResponse>(`/v1/sessions/${encodeURIComponent(sessionId)}/history`);
}

export function selectHistoryEntry(target: SessionTarget, entryId: string): Promise<HistorySelectionResponse> {
  return request<HistorySelectionResponse>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/history/select`, target), {
    method: "POST",
    body: JSON.stringify({ entry_id: entryId }),
  });
}

export async function fetchSessionChildren(sessionId: string): Promise<ChildSessionsResponse> {
  return request<ChildSessionsResponse>(`/v1/sessions/${encodeURIComponent(sessionId)}/children`);
}

export async function fetchChildSessionMessages(
  sessionId: string,
  childId: string,
): Promise<ChildSessionMessagesResponse> {
  return request<ChildSessionMessagesResponse>(
    `/v1/sessions/${encodeURIComponent(sessionId)}/children/${encodeURIComponent(childId)}/messages`,
  );
}

export async function navigateHistory(target: SessionTarget, targetEntryId: string): Promise<void> {
  await request<void>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/navigate`, target), {
    method: "POST",
    body: JSON.stringify({ target_entry_id: targetEntryId }),
  });
}

export async function retryMessage(
  target: SessionTarget,
  messageId: string,
  submissionId: string,
  text?: string,
): Promise<void> {
  await request<void>(
    instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/messages/${encodeURIComponent(messageId)}/retry`, target),
    { method: "POST", body: JSON.stringify({ submission_id: submissionId, text }) },
  );
}

export async function undoTurn(target: SessionTarget): Promise<void> {
  await request<void>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/undo`, target), { method: "POST" });
}

export async function redoTurn(target: SessionTarget): Promise<void> {
  await request<void>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/redo`, target), { method: "POST" });
}

export async function compactSession(target: SessionTarget): Promise<void> {
  await request<void>(instancePath(`/v1/sessions/${encodeURIComponent(target.session_id)}/compact`, target), { method: "POST" });
}

export async function updateSettings(
  patch: UpdateSettingsRequest,
  target?: SessionTarget,
): Promise<void> {
  const sessionUpdate = patch.model_id !== undefined || patch.permission_mode !== undefined
    || patch.reasoning_effort !== undefined || patch.fast_mode !== undefined || patch.fake_client !== undefined
    || patch.toggle_mcp_server !== undefined;
  const path = sessionUpdate && target
    ? instanceQuery("/v1/settings", target)
    : withSessionQuery("/v1/settings", target?.session_id);
  await request<void>(path, {
    method: "PATCH",
    body: JSON.stringify(patch),
  });
}

export async function fetchAgents(): Promise<AgentsCatalogResponse> {
  return request<AgentsCatalogResponse>("/v1/agents");
}

export async function updateAgentModels(
  agentName: string,
  modelIds: string[],
  revision: string,
): Promise<AgentsCatalogResponse> {
  return request<AgentsCatalogResponse>(`/v1/agents/${encodeURIComponent(agentName)}/models`, {
    method: "PATCH",
    body: JSON.stringify({ revision, model_ids: modelIds }),
  });
}

export async function fetchConfig(): Promise<ConfigSnapshotResponse> {
  return request<ConfigSnapshotResponse>("/v1/config");
}

export async function updateConfig(
  patch: UpdateConfigRequest,
): Promise<ConfigSnapshotResponse> {
  return request<ConfigSnapshotResponse>("/v1/config", {
    method: "PATCH",
    body: JSON.stringify(patch),
  });
}

export interface RemoteModel {
  id: string;
  display_name?: string;
}

export interface ChatGptAccount {
  id: string;
  label: string;
  signed_in: boolean;
}

export interface ChatGptLogin {
  ticket: string;
  url: string;
}

export const chatgpt = {
  accounts: () => request<ChatGptAccount[]>("/v1/config/chatgpt/accounts"),
  login: (account?: string) => request<ChatGptLogin>("/v1/config/chatgpt/login", {
    method: "POST", body: JSON.stringify({ account }),
  }),
  poll: (ticket: string, callback?: string, cancel = false) =>
    request<ChatGptAccount | null>("/v1/config/chatgpt/poll", {
      method: "POST", body: JSON.stringify({ ticket, callback, cancel }),
    }),
  models: (account: string) => request<RemoteModel[]>("/v1/config/chatgpt/models", {
    method: "POST", body: JSON.stringify({ account }),
  }, 75_000),
  logout: (account: string) => request<void>("/v1/config/chatgpt/logout", {
    method: "POST", body: JSON.stringify({ account }),
  }, 75_000),
};

const PROVIDER_MODELS_TIMEOUT_MS = 45_000;

export async function listProviderModels(
  draft: NonNullable<UpdateConfigRequest["upsert_provider"]>,
): Promise<RemoteModel[]> {
  const response = await request<{ models: RemoteModel[] }>(
    "/v1/config/provider-models",
    { method: "POST", body: JSON.stringify(draft) },
    PROVIDER_MODELS_TIMEOUT_MS,
  );
  return response.models;
}

export async function fetchVapidPublicKey(): Promise<VapidPublicKeyResponse> {
  return request<VapidPublicKeyResponse>("/v1/push/vapid-public-key");
}

export async function subscribePush(subscription: {
  endpoint: string;
  keys: { p256dh: string; auth: string };
}): Promise<void> {
  await request<void>("/v1/push/subscriptions", {
    method: "POST",
    body: JSON.stringify(subscription),
  });
}

export async function unsubscribePush(endpoint: string): Promise<void> {
  await request<void>("/v1/push/subscriptions", {
    method: "DELETE",
    body: JSON.stringify({ endpoint }),
  });
}

export async function fetchWorkspaces(): Promise<WorkspacesResponse> {
  return request<WorkspacesResponse>("/v1/workspaces");
}

export async function fetchWorkspaceDirectories(
  path?: string,
  signal?: AbortSignal,
  clientId?: string,
): Promise<WorkspaceDirectoriesResponse> {
  const query = path ? `?path=${encodeURIComponent(path)}` : "";
  return request<WorkspaceDirectoriesResponse>(
    `${clientId ? remoteClientPath(clientId) : "/v1/workspaces"}/directories${query}`,
    { signal },
    15_000,
    true,
  );
}

// The supervisor waits up to 30s for a worker to report ready.
const WORKSPACE_START_TIMEOUT_MS = 40_000;

function remoteClientPath(id: string): string {
  return `/v1/workspaces/${encodeURIComponent(id)}/client`;
}

export async function completeSetup(input: SetupRequest): Promise<void> {
  await request<void>(
    "/v1/setup",
    { method: "POST", body: JSON.stringify(input) },
    15_000,
    true,
  );
}

export async function registerWorkspace(path: string, clientId?: string): Promise<WorkspaceView> {
  return request<WorkspaceView>(
    clientId ? `${remoteClientPath(clientId)}/open` : "/v1/workspaces",
    { method: "POST", body: JSON.stringify({ path }) },
    WORKSPACE_START_TIMEOUT_MS,
  );
}

export async function probeRemoteServer(url: string, token: string): Promise<RemoteServerProbe> {
  return request<RemoteServerProbe>(
    "/v1/workspaces/remote/probe",
    { method: "POST", body: JSON.stringify({ url, token }) },
    20_000,
    true,
  );
}

export async function registerRemoteWorkspace(
  payload: ConnectRemoteWorkspaceRequest,
): Promise<WorkspaceView> {
  return request<WorkspaceView>(
    "/v1/workspaces/remote",
    { method: "POST", body: JSON.stringify(payload) },
    WORKSPACE_START_TIMEOUT_MS,
    true,
  );
}

export function connectRemoteClient(payload: ConnectRemoteWorkspaceRequest): Promise<WorkspaceView[]> {
  return request<WorkspaceView[]>(
    "/v1/workspaces/remote/connect",
    { method: "POST", body: JSON.stringify(payload) },
    WORKSPACE_START_TIMEOUT_MS,
  );
}

export function syncRemoteClient(id: string): Promise<WorkspaceView[]> {
  return request<WorkspaceView[]>(
    remoteClientPath(id),
    { method: "POST" },
    WORKSPACE_START_TIMEOUT_MS,
  );
}

export function disconnectRemoteClient(id: string): Promise<void> {
  return request<void>(remoteClientPath(id), { method: "DELETE" });
}

export async function startWorkspace(workspaceId: string): Promise<WorkspaceView> {
  return request<WorkspaceView>(
    `/v1/workspaces/${encodeURIComponent(workspaceId)}/start`,
    { method: "POST" },
    WORKSPACE_START_TIMEOUT_MS,
  );
}

export async function stopWorkspace(workspaceId: string, remote = false): Promise<void> {
  await request<void>(`/v1/workspaces/${encodeURIComponent(workspaceId)}${remote ? "/remote" : ""}/stop`, {
    method: "POST",
  });
}

export async function removeWorkspace(workspaceId: string, remote = false): Promise<void> {
  await request<void>(`/v1/workspaces/${encodeURIComponent(workspaceId)}${remote ? "/remote" : ""}`, {
    method: "DELETE",
  });
}
