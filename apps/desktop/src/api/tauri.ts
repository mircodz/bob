import { invoke } from "@tauri-apps/api/core";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { getCurrentWebview, type DragDropEvent } from "@tauri-apps/api/webview";
import type { PromptCatalog } from "../utils/promptCommands";
import type {
  ApprovalOptions,
  AttachmentData,
  BootstrapDto,
  ClipboardImageDto,
  ClipboardReadDto,
  ContentSearchPage,
  GitStatusDto,
  ImageAttachmentInput,
  LiveSnapshotDto,
  MemorySnapshotDto,
  MetadataSnapshot,
  ModelInfo,
  OpenedSessionDto,
  PermissionGrant,
  PermissionMode,
  PreviewSessionDto,
  ProviderAuthEventDto,
  ProviderAuthStatusDto,
  ProviderLoginStartDto,
  ReadonlyTickDto,
  Receipt,
  SessionListDto,
  SessionSnapshot,
  SessionStatusEventDto,
  SessionTrace,
  Stats,
  ThreadTurn,
  TraceManifestDto,
  View,
  VoiceEventDto,
  VoiceInstallProgressDto,
  VoiceStatusDto,
  WorkspaceDirEntryDto,
  WorkspaceFileDto,
} from "../types/bob";

export interface BrowserRequest {
  sessionId: string;
  generation: string;
  operationId: string;
  url: string;
}

interface BrowserNavigation {
  owner: string;
  url: string;
  revision: number;
  status: "loading" | "finished" | "blocked";
}

export function onBrowserNavigation(handler: (event: BrowserNavigation) => void) {
  return getCurrentWebview().listen<BrowserNavigation>("bob:browser-navigation", event => handler(event.payload));
}

export interface MachineStatusDto {
  id: string;
  name: string;
  state: "disconnected" | "connecting" | "connected" | "error";
  os: string | null;
  version: string | null;
  relay_url: string | null;
  paired_at: number;
  last_connected_at: number;
  error: string | null;
}

export interface HostDirEntryDto {
  name: string;
  path: string;
  is_git_repo: boolean;
}

export interface HostDirListingDto {
  path: string;
  parent: string | null;
  home: string | null;
  entries: HostDirEntryDto[];
}

export interface RemoteDeviceDto {
  endpoint_id: string;
  name: string;
  paired_at: number;
  last_seen_at: number;
  allow_yolo: boolean;
}

export interface RemoteStatusDto {
  running: boolean;
  embedded: boolean;
  pid: number | null;
  endpoint_id: string | null;
  machine_name: string;
  relay_url: string | null;
  active_sessions: number;
  service_installed: boolean;
  devices: RemoteDeviceDto[];
}

export interface PairTicketDto {
  url: string;
  qr_svg: string;
  endpoint_id: string;
  machine_name: string;
  expires_in_secs: number;
}

export type RemotePairEventDto =
  | { kind: "paired"; device: RemoteDeviceDto }
  | { kind: "timeout" }
  | { kind: "error"; message: string };

export interface McpOAuthConfigDto {
  authorize_url: string;
  token_url: string;
  client_id: string;
  scope: string;
  callback_port: number;
}

export interface McpServerViewDto {
  name: string;
  scope: "global" | "project" | "override";
  transport: "stdio" | "http";
  command: string;
  args: string[];
  env: Record<string, string>;
  url: string | null;
  oauth: McpOAuthConfigDto | null;
  config_file: string | null;
  has_auth: boolean;
  state: "ready" | "failed" | "disconnected" | "not_loaded";
  tools: number;
  tool_names: string[];
  message: string | null;
}

export interface McpPresetDto {
  name: string;
  label: string;
  description: string;
  transport: "stdio" | "http";
  command: string;
  args: string[];
  url: string | null;
  command_available: boolean;
  already_configured: boolean;
  requires_setup: boolean;
}

export interface McpSnapshotDto {
  global_config_path: string;
  project_config_path: string | null;
  has_live_session: boolean;
  servers: McpServerViewDto[];
  presets?: McpPresetDto[];
}

export interface SaveMcpServerInput {
  name: string;
  previous_name?: string | null;
  scope: "global" | "project" | "override";
  transport: "stdio" | "http";
  command: string;
  args: string[];
  env: Record<string, string>;
  url?: string | null;
  oauth?: McpOAuthConfigDto | null;
  config_file?: string | null;
  bearer_token?: string | null;
  clear_auth?: boolean;
}

export interface LspServerHealthDto {
  name: string;
  state: "starting" | "indexing" | "ready" | "failed";
  progress: number | null;
  message: string | null;
}

export interface LspStatusEventDto {
  host_id?: string;
  session_id: string;
  servers: LspServerHealthDto[];
}

export interface LspServerViewDto {
  name: string;
  scope: "global" | "project" | "override";
  command: string;
  args: string[];
  extensions: string[];
  root: string;
  command_available: boolean;
  state: "starting" | "indexing" | "ready" | "failed" | "not_loaded";
  progress: number | null;
  message: string | null;
}

export interface LspPresetDto {
  name: string;
  label: string;
  command: string;
  args: string[];
  extensions: string[];
  root: string;
  command_available: boolean;
  detected_in_workspace: boolean;
  already_configured: boolean;
  note?: string | null;
}

export interface LspSnapshotDto {
  global_config_path: string;
  project_config_path: string | null;
  has_live_session: boolean;
  servers: LspServerViewDto[];
  presets: LspPresetDto[];
}

export interface SaveLspServerInput {
  name: string;
  previous_name?: string | null;
  scope: "global" | "project" | "override";
  command: string;
  args: string[];
  extensions: string[];
  root: string;
}

export interface ConfigFileDto {
  path: string;
  resolved_path: string;
  exists: boolean;
  content: string;
}

export interface ConfigFileWriteResultDto {
  file: ConfigFileDto;
  mcp: McpSnapshotDto | null;
  lsp: LspSnapshotDto | null;
}

// ---------------------------------------------------------------------------
// Multi-machine routing context
// ---------------------------------------------------------------------------

let activeSessionHostId = "local";
let activeSidebarHostId = "local";
const sessionHostRegistry = new Map<string, string>();

export function setActiveSessionHost(hostId: string) {
  activeSessionHostId = hostId || "local";
}

export function setActiveSidebarHost(hostId: string) {
  activeSidebarHostId = hostId || "local";
}

export function registerSessionHost(sessionId: string, hostId: string) {
  if (sessionId) {
    sessionHostRegistry.set(sessionId, hostId || "local");
  }
}

export function getSessionHost(sessionId: string): string {
  return sessionHostRegistry.get(sessionId) || "local";
}

function normalizeHostId(hostId?: string | null): string | null {
  return hostId && hostId !== "local" ? hostId : null;
}

function resolveHostForSession(
  sessionId?: string | null,
  explicitHostId?: string | null
): string | null {
  const chosen =
    explicitHostId ??
    (sessionId ? sessionHostRegistry.get(sessionId) : undefined) ??
    activeSessionHostId;
  return normalizeHostId(chosen);
}

function resolveHostForSidebar(explicitHostId?: string | null): string | null {
  return normalizeHostId(explicitHostId ?? activeSidebarHostId);
}

export interface StorageStats {
  database_bytes: number;
  sessions: number;
  messages: number;
}

export type NotificationStatus =
  | "authorized"
  | "denied"
  | "not_determined"
  | "fallback"
  | "supported";

export interface SendNotificationOptions {
  urgent?: boolean;
  sound?: boolean;
  onlyWhenUnfocused?: boolean;
  force?: boolean;
}

export const api = {
  // Multi-machine client management
  listMachines: () => invoke<MachineStatusDto[]>("list_machines"),

  pairMachine: (ticketUri: string, deviceName?: string | null) =>
    invoke<MachineStatusDto>("pair_machine", {
      ticketUri,
      deviceName: deviceName ?? null,
    }),

  connectMachine: (endpointId: string) =>
    invoke<MachineStatusDto>("connect_machine", { endpointId }),

  disconnectMachine: (endpointId: string) =>
    invoke<void>("disconnect_machine", { endpointId }),

  removeMachine: (endpointId: string) =>
    invoke<boolean>("remove_machine", { endpointId }),

  onMachineState: (
    handler: (status: MachineStatusDto) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<MachineStatusDto>("bob:machine-state", (event) => handler(event.payload)),

  // Routed machine operations
  getBootstrap: (hostId?: string | null) =>
    invoke<BootstrapDto>("get_bootstrap", {
      hostId: resolveHostForSidebar(hostId),
    }),

  getStorageStats: (hostId?: string | null) =>
    invoke<StorageStats>("get_storage_stats", { hostId: resolveHostForSidebar(hostId) }),

  listSessions: (params?: {
    search?: string;
    workspace?: string;
    before?: number;
    limit?: number;
    hostId?: string | null;
  }) =>
    invoke<SessionListDto>("list_sessions", {
      hostId: resolveHostForSidebar(params?.hostId),
      search: params?.search ?? null,
      workspace: params?.workspace ?? null,
      before: params?.before ?? null,
      limit: params?.limit ?? null,
    }),

  searchContent: (params: {
    query: string;
    workspace?: string | null;
    sessionId?: string | null;
    threadId?: string | null;
    beforeSequence?: number | null;
    limit?: number;
    hostId?: string | null;
  }) =>
    invoke<ContentSearchPage>("search_content", {
      hostId: params.sessionId
        ? resolveHostForSession(params.sessionId, params.hostId)
        : resolveHostForSidebar(params.hostId),
      query: params.query,
      workspace: params.workspace ?? null,
      sessionId: params.sessionId ?? null,
      threadId: params.threadId ?? null,
      beforeSequence: params.beforeSequence ?? null,
      limit: params.limit ?? null,
    }),

  readClipboard: () => invoke<ClipboardReadDto>("read_clipboard"),

  readImageFiles: (paths: string[]) =>
    invoke<ClipboardImageDto[]>("read_image_files", { paths }),

  previewSession: (sessionId: string, hostId?: string | null) =>
    invoke<PreviewSessionDto>("preview_session", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId,
    }),

  openSession: (sessionId: string, hostId?: string | null) =>
    invoke<OpenedSessionDto | null>("open_session", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId,
    }),

  closeSession: (sessionId: string, hostId?: string | null) =>
    invoke<void>("close_session", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId,
    }),

  forkSession: (sessionId: string, hostId?: string | null) =>
    invoke<OpenedSessionDto>("fork_session", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId,
    }),

  renameSession: (sessionId: string, title: string, hostId?: string | null) =>
    invoke<string>("rename_session", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId,
      title,
    }),

  deleteSession: (sessionId: string, hostId?: string | null) =>
    invoke<boolean>("delete_session", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId,
    }),

  createSession: (params: {
    workspace: string;
    model?: string;
    reasoning?: string;
    hostId?: string | null;
  }) =>
    invoke<OpenedSessionDto>("create_session", {
      hostId: resolveHostForSidebar(params.hostId),
      workspace: params.workspace,
      model: params.model ?? null,
      reasoning: params.reasoning ?? null,
    }),

  getView: (
    threadId: string,
    before?: number | null,
    limit?: number,
    sessionId?: string | null,
    opts?: { after?: number | null; around?: number | null; hostId?: string | null }
  ) =>
    invoke<View>("get_view", {
      hostId: resolveHostForSession(sessionId, opts?.hostId),
      sessionId: sessionId ?? null,
      threadId,
      before: before ?? null,
      after: opts?.after ?? null,
      around: opts?.around ?? null,
      limit: limit ?? null,
    }),

  getMetadata: (threadId: string, sessionId?: string | null, hostId?: string | null) =>
    invoke<MetadataSnapshot | null>("get_metadata", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId: sessionId ?? null,
      threadId,
    }),

  getThreadTurns: (threadId: string, hostId?: string | null) =>
    invoke<ThreadTurn[]>("get_thread_turns", {
      hostId: resolveHostForSession(null, hostId),
      threadId,
    }),

  getEntryText: (threadId: string, sequence: number, hostId?: string | null) =>
    invoke<string>("get_entry_text", {
      hostId: resolveHostForSession(null, hostId),
      threadId,
      sequence,
    }),

  getToolInput: (
    operationId: string,
    sessionId?: string | null,
    hostId?: string | null
  ) =>
    invoke<unknown>("get_tool_input", {
      hostId: resolveHostForSession(sessionId, hostId),
      operationId,
    }),

  getToolOutput: (operationId: string, hostId?: string | null) =>
    invoke<string>("get_tool_output", {
      hostId: resolveHostForSession(null, hostId),
      operationId,
    }),

  getAttachment: (
    attachmentId: string,
    sessionId?: string | null,
    hostId?: string | null
  ) =>
    invoke<AttachmentData>("get_attachment", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId: sessionId ?? null,
      attachmentId,
    }),

  getApprovalOptions: (
    operationId: string,
    revision: number,
    sessionId?: string | null,
    hostId?: string | null
  ) =>
    invoke<ApprovalOptions>("get_approval_options", {
      hostId: resolveHostForSession(sessionId, hostId),
      sessionId: sessionId ?? null,
      operationId,
      revision,
    }),

  listPromptCommands: (sessionId: string) =>
    invoke<PromptCatalog>("list_prompt_commands", {
      hostId: resolveHostForSession(sessionId),
      sessionId,
    }),

  expandPromptCommand: (sessionId: string, name: string, args: string) =>
    invoke<string | null>("expand_prompt_command", {
      hostId: resolveHostForSession(sessionId),
      sessionId,
      name,
      args,
    }),

  submitMessage: (
    threadId: string,
    text: string,
    steer = false,
    sessionId?: string | null,
    attachments?: ImageAttachmentInput[]
  ) =>
    invoke<Receipt>("submit_message", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
      text,
      steer,
      attachments: attachments && attachments.length > 0 ? attachments : null,
    }),

  steerSubmission: (submissionId: string, sessionId?: string | null) =>
    invoke<Receipt>("steer_submission", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      submissionId,
    }),

  recallSubmission: (submissionId: string, sessionId?: string | null) =>
    invoke<Receipt>("recall_submission", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      submissionId,
    }),

  stopThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("stop_thread", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
    }),

  resumeThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("resume_thread", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
    }),

  compactThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("compact_thread", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
    }),

  clearThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("clear_thread", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
    }),

  unwindThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("unwind_thread", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
    }),

  getJobOutput: (jobId: string, sessionId?: string | null) =>
    invoke<string>("get_job_output", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      jobId,
    }),

  stopJob: (jobId: string, sessionId?: string | null) =>
    invoke<Receipt>("stop_job", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      jobId,
    }),

  decideApproval: (
    operationId: string,
    revision: number,
    approve: boolean,
    grant: PermissionGrant | null = null,
    sessionId?: string | null
  ) =>
    invoke<Receipt>("decide_approval", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      operationId,
      revision,
      approve,
      grant,
    }),

  answerQuestion: (
    operationId: string,
    revision: number,
    answer: string,
    sessionId?: string | null
  ) =>
    invoke<Receipt>("answer_question", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      operationId,
      revision,
      answer,
    }),

  decidePlan: (
    operationId: string,
    revision: number,
    approve: boolean,
    feedback: string | null = null,
    sessionId?: string | null
  ) =>
    invoke<Receipt>("decide_plan", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      operationId,
      revision,
      approve,
      feedback,
    }),

  setPermissionMode: (mode: PermissionMode, sessionId?: string | null) =>
    invoke<Receipt>("set_permission_mode", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      mode,
    }),

  setYolo: (enabled: boolean, sessionId?: string | null) =>
    invoke<Receipt>("set_yolo", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      enabled,
    }),

  listModels: (sessionId: string, refresh = false) =>
    invoke<ModelInfo[]>("list_models", {
      hostId: resolveHostForSession(sessionId),
      sessionId,
      refresh,
    }),

  setModel: (
    threadId: string,
    model: string,
    reasoning?: string,
    sessionId?: string | null
  ) =>
    invoke<SessionSnapshot>("set_model", {
      hostId: resolveHostForSession(sessionId),
      sessionId: sessionId ?? null,
      threadId,
      model,
      reasoning: reasoning ?? null,
    }),

  getStats: (days?: number | null, hostId?: string | null) =>
    invoke<Stats>("get_stats", {
      hostId: resolveHostForSidebar(hostId),
      days: days ?? null,
    }),

  getSessionTrace: (sessionId: string, threadId?: string | null) =>
    invoke<SessionTrace>("get_session_trace", {
      hostId: resolveHostForSession(sessionId),
      sessionId,
      threadId: threadId ?? null,
    }),

  getTraceManifest: (artifactId: string) =>
    invoke<TraceManifestDto>("get_trace_manifest", {
      hostId: resolveHostForSession(),
      artifactId,
    }),

  getGitStatus: (workspace: string, hostId?: string | null) =>
    invoke<GitStatusDto>("get_git_status", {
      hostId: resolveHostForSession(null, hostId),
      workspace,
    }),

  getGitDiff: (workspace: string, path?: string | null, hostId?: string | null) =>
    invoke<string>("get_git_diff", {
      hostId: resolveHostForSession(null, hostId),
      workspace,
      path: path ?? null,
    }),

  listWorkspaceFiles: (workspace: string, query: string, hostId?: string | null) =>
    invoke<string[]>("list_workspace_files", {
      hostId: resolveHostForSession(null, hostId),
      workspace,
      query,
    }),

  listWorkspaceDir: (
    workspace: string,
    relPath?: string | null,
    hostId?: string | null
  ) =>
    invoke<WorkspaceDirEntryDto[]>("list_workspace_dir", {
      hostId: resolveHostForSession(null, hostId),
      workspace,
      relPath: relPath ?? null,
    }),

  readWorkspaceFile: (workspace: string, relPath: string, hostId?: string | null) =>
    invoke<WorkspaceFileDto>("read_workspace_file", {
      hostId: resolveHostForSession(null, hostId),
      workspace,
      relPath,
    }),

  listHostDirectories: (path?: string | null, hostId?: string | null) =>
    invoke<HostDirListingDto>("list_host_directories", {
      hostId: resolveHostForSidebar(hostId),
      path: path ?? null,
    }),

  listMemories: (workspace?: string | null, hostId?: string | null) =>
    invoke<MemorySnapshotDto>("list_memories", {
      hostId: resolveHostForSidebar(hostId),
      workspace: workspace ?? null,
    }),

  createMemory: (params: {
    scope: "global" | "repo";
    directory?: string | null;
    content: string;
    pinned?: boolean;
    enabled?: boolean;
    activeWorkspace?: string | null;
    hostId?: string | null;
  }) =>
    invoke<MemorySnapshotDto>("create_memory", {
      hostId: resolveHostForSidebar(params.hostId),
      scope: params.scope,
      directory: params.directory ?? null,
      content: params.content,
      pinned: params.pinned ?? null,
      enabled: params.enabled ?? null,
      activeWorkspace: params.activeWorkspace ?? null,
    }),

  updateMemory: (
    id: number,
    content: string,
    activeWorkspace?: string | null,
    hostId?: string | null
  ) =>
    invoke<MemorySnapshotDto>("update_memory", {
      hostId: resolveHostForSidebar(hostId),
      id,
      content,
      activeWorkspace: activeWorkspace ?? null,
    }),

  setMemoryPinned: (
    id: number,
    pinned: boolean,
    activeWorkspace?: string | null,
    hostId?: string | null
  ) =>
    invoke<MemorySnapshotDto>("set_memory_pinned", {
      hostId: resolveHostForSidebar(hostId),
      id,
      pinned,
      activeWorkspace: activeWorkspace ?? null,
    }),

  setMemoryEnabled: (
    id: number,
    enabled: boolean,
    activeWorkspace?: string | null,
    hostId?: string | null
  ) =>
    invoke<MemorySnapshotDto>("set_memory_enabled", {
      hostId: resolveHostForSidebar(hostId),
      id,
      enabled,
      activeWorkspace: activeWorkspace ?? null,
    }),

  moveMemoryScope: (
    id: number,
    scope: "global" | "repo",
    directory?: string | null,
    activeWorkspace?: string | null,
    hostId?: string | null
  ) =>
    invoke<MemorySnapshotDto>("move_memory_scope", {
      hostId: resolveHostForSidebar(hostId),
      id,
      scope,
      directory: directory ?? null,
      activeWorkspace: activeWorkspace ?? null,
    }),

  deleteMemory: (
    id: number,
    activeWorkspace?: string | null,
    hostId?: string | null
  ) =>
    invoke<MemorySnapshotDto>("delete_memory", {
      hostId: resolveHostForSidebar(hostId),
      id,
      activeWorkspace: activeWorkspace ?? null,
    }),

  pickFolder: () => invoke<string | null>("pick_folder"),

  voiceStatus: (workspace?: string | null) =>
    invoke<VoiceStatusDto>("voice_status", { workspace: workspace ?? null }),

  voiceStart: (workspace?: string | null) =>
    invoke<void>("voice_start", { workspace: workspace ?? null }),

  voiceStop: () => invoke<void>("voice_stop"),

  voiceCancel: () => invoke<void>("voice_cancel"),

  voiceSetModel: (model: string, workspace?: string | null) =>
    invoke<VoiceStatusDto>("voice_set_model", {
      model,
      workspace: workspace ?? null,
    }),

  voiceInstallModel: (model: string, workspace?: string | null) =>
    invoke<VoiceStatusDto>("voice_install_model", {
      model,
      workspace: workspace ?? null,
    }),

  remoteStatus: () => invoke<RemoteStatusDto>("remote_status"),

  remoteStart: () => invoke<RemoteStatusDto>("remote_start"),

  remoteStop: () => invoke<RemoteStatusDto>("remote_stop"),

  remoteStartPair: (timeoutSecs?: number | null) =>
    invoke<PairTicketDto>("remote_start_pair", {
      timeoutSecs: timeoutSecs ?? null,
    }),

  remoteCancelPair: () => invoke<void>("remote_cancel_pair"),

  remoteRevokeDevice: (endpointId: string) =>
    invoke<RemoteStatusDto>("remote_revoke_device", { endpointId }),

  remoteSetService: (enabled: boolean) =>
    invoke<RemoteStatusDto>("remote_set_service", { enabled }),

  providerAuthStatus: (hostId?: string | null) =>
    invoke<ProviderAuthStatusDto>("provider_auth_status", {
      hostId: resolveHostForSidebar(hostId),
    }),

  providerStartLogin: (provider: string, hostId?: string | null) =>
    invoke<ProviderLoginStartDto>("provider_start_login", {
      hostId: resolveHostForSidebar(hostId),
      provider,
    }),

  providerCancelLogin: (hostId?: string | null) =>
    invoke<void>("provider_cancel_login", {
      hostId: resolveHostForSidebar(hostId),
    }),

  providerSetApiKey: (
    provider: string,
    apiKey: string,
    baseUrl?: string | null,
    hostId?: string | null
  ) =>
    invoke<ProviderAuthStatusDto>("provider_set_api_key", {
      hostId: resolveHostForSidebar(hostId),
      provider,
      apiKey,
      baseUrl: baseUrl ?? null,
    }),

  providerLogout: (provider: string, hostId?: string | null) =>
    invoke<ProviderAuthStatusDto>("provider_logout", {
      hostId: resolveHostForSidebar(hostId),
      provider,
    }),

  providerSetDefault: (provider: string, hostId?: string | null) =>
    invoke<ProviderAuthStatusDto>("provider_set_default", {
      hostId: resolveHostForSidebar(hostId),
      provider,
    }),

  setBrowserActive: (sessionId: string, generation: string, active: boolean) =>
    invoke<void>("set_browser_active", { sessionId, generation, active }),

  onOpenBrowser: (handler: (request: BrowserRequest) => void) =>
    getCurrentWebview().listen<BrowserRequest>("bob:open-browser", event => handler(event.payload)),

  browserSync: (
    owner: string, url: string, revision: number,
    bounds: { x: number; y: number; width: number; height: number } | null, localOnly: boolean,
  ) => invoke<void>("browser_sync", { owner, url, revision, bounds, localOnly }),

  browserClose: (owner: string) => invoke<void>("browser_close", { owner }),
  browserReload: (owner: string) => invoke<void>("browser_reload", { owner }),

  openExternalUrl: (url: string) => invoke<void>("open_external_url", { url }),

  onProviderAuthEvent: (
    handler: (event: ProviderAuthEventDto) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<ProviderAuthEventDto>("bob:provider-auth-event", (event) =>
      handler(event.payload)
    ),

  listMcpServers: (workspace?: string | null, sessionId?: string | null) =>
    invoke<McpSnapshotDto>("list_mcp_servers", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  saveMcpServer: (
    input: SaveMcpServerInput,
    workspace?: string | null,
    sessionId?: string | null
  ) =>
    invoke<McpSnapshotDto>("save_mcp_server", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      input,
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  removeMcpServer: (
    name: string,
    scope: string,
    workspace?: string | null,
    sessionId?: string | null
  ) =>
    invoke<McpSnapshotDto>("remove_mcp_server", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      name,
      scope,
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  reloadMcpServers: (
    serverName?: string | null,
    workspace?: string | null,
    sessionId?: string | null
  ) =>
    invoke<McpSnapshotDto>("reload_mcp_servers", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      serverName: serverName ?? null,
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  listLspServers: (workspace?: string | null, sessionId?: string | null) =>
    invoke<LspSnapshotDto>("list_lsp_servers", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  saveLspServer: (
    input: SaveLspServerInput,
    workspace?: string | null,
    sessionId?: string | null
  ) =>
    invoke<LspSnapshotDto>("save_lsp_server", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      input,
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  removeLspServer: (
    name: string,
    scope: string,
    workspace?: string | null,
    sessionId?: string | null
  ) =>
    invoke<LspSnapshotDto>("remove_lsp_server", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      name,
      scope,
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  reloadLspServers: (
    serverName?: string | null,
    workspace?: string | null,
    sessionId?: string | null
  ) =>
    invoke<LspSnapshotDto>("reload_lsp_servers", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      serverName: serverName ?? null,
      workspace: workspace ?? null,
      sessionId: sessionId ?? null,
    }),

  readConfigFile: (path: string, workspace?: string | null) =>
    invoke<ConfigFileDto>("read_config_file", {
      hostId: resolveHostForSession(),
      path,
      workspace: workspace ?? null,
    }),

  writeConfigFile: (
    path: string,
    content: string,
    workspace?: string | null,
    reloadServer?: string | null,
    sessionId?: string | null
  ) =>
    invoke<ConfigFileWriteResultDto>("write_config_file", {
      hostId: sessionId ? resolveHostForSession(sessionId) : resolveHostForSidebar(),
      path,
      content,
      workspace: workspace ?? null,
      reloadServer: reloadServer ?? null,
      sessionId: sessionId ?? null,
    }),

  onRemotePairEvent: (
    handler: (event: RemotePairEventDto) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<RemotePairEventDto>("bob:remote-pair-event", (event) =>
      handler(event.payload)
    ),

  getNotificationStatus: () => invoke<NotificationStatus>("get_notification_status"),

  openNotificationSettings: () => invoke<void>("open_notification_settings"),

  sendNotification: (
    title: string,
    body: string,
    options: boolean | SendNotificationOptions = false
  ) => {
    const opts: SendNotificationOptions =
      typeof options === "boolean" ? { urgent: options } : options;
    return invoke<boolean>("send_notification", {
      title,
      body,
      urgent: opts.urgent ?? false,
      sound: opts.sound ?? true,
      onlyWhenUnfocused: opts.onlyWhenUnfocused ?? false,
      force: opts.force ?? false,
    });
  },

  ptySpawn: (
    id: string,
    workspace: string,
    cols: number,
    rows: number,
    hostId?: string | null
  ) =>
    invoke<{ id: string; shell: string }>("pty_spawn", {
      hostId: resolveHostForSession(null, hostId),
      id,
      workspace,
      cols,
      rows,
    }),

  ptyWrite: (id: string, data: string) =>
    invoke<void>("pty_write", { id, data }),

  ptyResize: (id: string, cols: number, rows: number) =>
    invoke<void>("pty_resize", { id, cols, rows }),

  ptyKill: (id: string) => invoke<void>("pty_kill", { id }),

  onPtyOutput: (
    handler: (event: { id: string; data_base64: string }) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<{ id: string; data_base64: string }>("bob:pty-output", (event) =>
      handler(event.payload)
    ),

  onPtyExit: (
    handler: (event: { id: string; code: number | null }) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<{ id: string; code: number | null }>("bob:pty-exit", (event) =>
      handler(event.payload)
    ),

  syncWindowTheme: (theme: "dark" | "light" | "system", background: number[]) =>
    invoke<void>("sync_window_theme", { theme, background }),

  windowMinimize: () => invoke<void>("window_minimize"),

  windowToggleMaximize: () => invoke<boolean>("window_toggle_maximize"),

  windowIsMaximized: () => invoke<boolean>("window_is_maximized"),

  windowClose: () => invoke<void>("window_close"),

  onLiveSnapshot: (handler: (snapshot: LiveSnapshotDto) => void): Promise<UnlistenFn> =>
    getCurrentWebview().listen<LiveSnapshotDto>("bob:live", (event) => handler(event.payload)),

  onReadonlyTick: (handler: (tick: ReadonlyTickDto) => void): Promise<UnlistenFn> =>
    getCurrentWebview().listen<ReadonlyTickDto>("bob:readonly-tick", (event) => handler(event.payload)),

  onSessionStatus: (
    handler: (status: SessionStatusEventDto) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<SessionStatusEventDto>("bob:session-status", (event) => handler(event.payload)),

  onLspStatus: (
    handler: (status: LspStatusEventDto) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<LspStatusEventDto>("bob:lsp-status", (event) => handler(event.payload)),

  onVoiceEvent: (handler: (event: VoiceEventDto) => void): Promise<UnlistenFn> =>
    getCurrentWebview().listen<VoiceEventDto>("bob:voice-event", (event) => handler(event.payload)),

  onVoiceInstallProgress: (
    handler: (progress: VoiceInstallProgressDto) => void
  ): Promise<UnlistenFn> =>
    getCurrentWebview().listen<VoiceInstallProgressDto>("bob:voice-install-progress", (event) =>
      handler(event.payload)
    ),

  onDragDrop: (handler: (event: DragDropEvent) => void): Promise<UnlistenFn> =>
    getCurrentWebview().onDragDropEvent((event) => handler(event.payload)),
};
