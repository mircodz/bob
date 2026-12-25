import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { BobTransport } from "@bob/ui";
import type {
  ApprovalOptions,
  AttachmentData,
  BootstrapDto,
  ContentSearchPage,
  Diagnosis,
  GitStatusDto,
  ImageAttachmentInput,
  LiveSnapshotDto,
  MemorySnapshotDto,
  MetadataSnapshot,
  OpenedSessionDto,
  PermissionGrant,
  PermissionMode,
  PreviewSessionDto,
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
  WorkspaceDirEntryDto,
  WorkspaceFileDto,
} from "@bob/ui/types/bob";

export interface PairedMachine {
  endpoint_id: string;
  name: string;
  relay_url: string | null;
  direct_addrs: string[];
  paired_at: number;
  last_connected_at: number;
}

export interface MachineInfo {
  machine_id: string;
  machine_name: string;
  os: string;
  version: string;
  protocol_version: number;
}

export interface ConnectionStateEvent {
  state: "connected" | "connecting" | "disconnected";
  machine: PairedMachine | null;
  machine_info: MachineInfo | null;
  error: string | null;
}

export interface DeviceInfoDto {
  endpoint_id: string;
  default_device_name: string;
}

export const remoteApi = {
  // Mobile P2P & pairing management
  mobileDeviceInfo: () => invoke<DeviceInfoDto>("mobile_device_info"),

  listMachines: () => invoke<PairedMachine[]>("list_machines"),

  connectionStatus: () => invoke<ConnectionStateEvent>("connection_status"),

  pairMachine: (ticketUri: string, deviceName?: string | null) =>
    invoke<ConnectionStateEvent>("pair_machine", {
      ticketUri,
      deviceName: deviceName ?? null,
    }),

  connectMachine: (endpointId: string) =>
    invoke<ConnectionStateEvent>("connect_machine", { endpointId }),

  disconnectMachine: () => invoke<void>("disconnect_machine"),

  removeMachine: (endpointId: string) =>
    invoke<boolean>("remove_machine", { endpointId }),

  // Remote bob RPC methods (exact Desktop parity + BobTransport)
  getBootstrap: () => invoke<BootstrapDto>("get_bootstrap"),

  listSessions: (params?: {
    search?: string;
    workspace?: string;
    before?: number;
    limit?: number;
  }) =>
    invoke<SessionListDto>("list_sessions", {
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
  }) =>
    invoke<ContentSearchPage>("search_content", {
      query: params.query,
      workspace: params.workspace ?? null,
      sessionId: params.sessionId ?? null,
      threadId: params.threadId ?? null,
      beforeSequence: params.beforeSequence ?? null,
      limit: params.limit ?? null,
    }),

  previewSession: (sessionId: string) =>
    invoke<PreviewSessionDto>("preview_session", { sessionId }),

  openSession: (sessionId: string) =>
    invoke<OpenedSessionDto | null>("open_session", { sessionId }),

  closeSession: (sessionId: string) =>
    invoke<void>("close_session", { sessionId }),

  forkSession: (sessionId: string) =>
    invoke<OpenedSessionDto>("fork_session", { sessionId }),

  renameSession: (sessionId: string, title: string) =>
    invoke<string>("rename_session", { sessionId, title }),

  deleteSession: (sessionId: string) =>
    invoke<boolean>("delete_session", { sessionId }),

  createSession: (params: {
    workspace: string;
    model?: string;
    reasoning?: string;
  }) =>
    invoke<OpenedSessionDto>("create_session", {
      workspace: params.workspace,
      model: params.model ?? null,
      reasoning: params.reasoning ?? null,
    }),

  getView: (
    threadId: string,
    before?: number | null,
    limit?: number,
    sessionId?: string | null,
    opts?: { after?: number | null; around?: number | null }
  ) =>
    invoke<View>("get_view", {
      sessionId: sessionId ?? null,
      threadId,
      before: before ?? null,
      after: opts?.after ?? null,
      around: opts?.around ?? null,
      limit: limit ?? null,
    }),

  getMetadata: (threadId: string, sessionId?: string | null) =>
    invoke<MetadataSnapshot | null>("get_metadata", {
      sessionId: sessionId ?? null,
      threadId,
    }),

  getThreadTurns: (threadId: string) =>
    invoke<ThreadTurn[]>("get_thread_turns", { threadId }),

  getEntryText: (threadId: string, sequence: number) =>
    invoke<string>("get_entry_text", { threadId, sequence }),

  getToolInput: (
    operationId: string,
    _sessionId?: string | null,
    hostId?: string | null
  ) => invoke<unknown>("get_tool_input", { operationId, hostId: hostId ?? null }),

  getToolOutput: (operationId: string) =>
    invoke<string>("get_tool_output", { operationId }),

  getAttachment: (attachmentId: string, sessionId?: string | null) =>
    invoke<AttachmentData>("get_attachment", {
      sessionId: sessionId ?? null,
      attachmentId,
    }),

  getApprovalOptions: (
    operationId: string,
    revision: number,
    sessionId?: string | null
  ) =>
    invoke<ApprovalOptions>("get_approval_options", {
      sessionId: sessionId ?? null,
      operationId,
      revision,
    }),

  submitMessage: (
    threadId: string,
    text: string,
    steer = false,
    sessionId?: string | null,
    attachments?: ImageAttachmentInput[]
  ) =>
    invoke<Receipt>("submit_message", {
      sessionId: sessionId ?? null,
      threadId,
      text,
      steer,
      attachments: attachments && attachments.length > 0 ? attachments : null,
    }),

  stopThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("stop_thread", { sessionId: sessionId ?? null, threadId }),

  resumeThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("resume_thread", { sessionId: sessionId ?? null, threadId }),

  compactThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("compact_thread", { sessionId: sessionId ?? null, threadId }),

  clearThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("clear_thread", { sessionId: sessionId ?? null, threadId }),

  unwindThread: (threadId: string, sessionId?: string | null) =>
    invoke<Receipt>("unwind_thread", { sessionId: sessionId ?? null, threadId }),

  getJobOutput: (jobId: string, sessionId?: string | null) =>
    invoke<string>("get_job_output", { sessionId: sessionId ?? null, jobId }),

  stopJob: (jobId: string, sessionId?: string | null) =>
    invoke<Receipt>("stop_job", { sessionId: sessionId ?? null, jobId }),

  decideApproval: (
    operationId: string,
    revision: number,
    approve: boolean,
    grant: PermissionGrant | null = null,
    sessionId?: string | null
  ) =>
    invoke<Receipt>("decide_approval", {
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
      sessionId: sessionId ?? null,
      operationId,
      revision,
      approve,
      feedback,
    }),

  setPermissionMode: (mode: PermissionMode, sessionId?: string | null) =>
    invoke<Receipt>("set_permission_mode", {
      sessionId: sessionId ?? null,
      mode,
    }),

  setYolo: (enabled: boolean, sessionId?: string | null) =>
    invoke<Receipt>("set_yolo", { sessionId: sessionId ?? null, enabled }),

  setModel: (
    threadId: string,
    model: string,
    reasoning?: string,
    sessionId?: string | null
  ) =>
    invoke<SessionSnapshot>("set_model", {
      sessionId: sessionId ?? null,
      threadId,
      model,
      reasoning: reasoning ?? null,
    }),

  getStats: (days?: number | null) =>
    invoke<Stats>("get_stats", { days: days ?? null }),

  getDiagnose: (sessionId?: string | null) =>
    invoke<Diagnosis>("get_diagnose", { sessionId: sessionId ?? null }),

  steerSubmission: (
    threadId: string,
    submissionId: string,
    sessionId?: string | null
  ) =>
    invoke<Receipt>("steer_submission", {
      sessionId: sessionId ?? null,
      threadId,
      submissionId,
    }),

  recallSubmission: (
    threadId: string,
    submissionId: string,
    sessionId?: string | null
  ) =>
    invoke<Receipt>("recall_submission", {
      sessionId: sessionId ?? null,
      threadId,
      submissionId,
    }),

  getSessionTrace: (sessionId: string, threadId?: string | null) =>
    invoke<SessionTrace>("get_session_trace", {
      sessionId,
      threadId: threadId ?? null,
    }),

  getTraceManifest: (artifactId: string) =>
    invoke<TraceManifestDto>("get_trace_manifest", { artifactId }),

  getGitStatus: (workspace: string) =>
    invoke<GitStatusDto>("get_git_status", { workspace }),

  getGitDiff: (workspace: string, path?: string | null) =>
    invoke<string>("get_git_diff", { workspace, path: path ?? null }),

  listWorkspaceFiles: (workspace: string, query: string) =>
    invoke<string[]>("list_workspace_files", { workspace, query }),

  listWorkspaceDir: (
    workspace: string,
    relPath?: string | null,
    hostId?: string | null
  ) =>
    invoke<WorkspaceDirEntryDto[]>("list_workspace_dir", {
      workspace,
      relPath: relPath ?? null,
      hostId: hostId ?? null,
    }),

  readWorkspaceFile: (workspace: string, relPath: string, hostId?: string | null) =>
    invoke<WorkspaceFileDto>("read_workspace_file", {
      workspace,
      relPath,
      hostId: hostId ?? null,
    }),

  listMemories: (workspace?: string | null) =>
    invoke<MemorySnapshotDto>("list_memories", { workspace: workspace ?? null }),

  ptySpawn: (
    id: string,
    workspace: string,
    cols: number,
    rows: number,
    hostId?: string | null
  ) =>
    invoke<{ id: string; shell: string }>("pty_spawn", {
      id,
      workspace,
      cols,
      rows,
      hostId: hostId ?? null,
    }),

  ptyWrite: (id: string, data: string) =>
    invoke<void>("pty_write", { id, data }),

  ptyResize: (id: string, cols: number, rows: number) =>
    invoke<void>("pty_resize", { id, cols, rows }),

  ptyKill: (id: string) => invoke<void>("pty_kill", { id }),

  // Pushed events from P2P daemon
  onPtyOutput: (
    handler: (event: { id: string; data_base64: string }) => void
  ): Promise<UnlistenFn> =>
    listen<{ id: string; data_base64: string }>("bob:pty-output", (e) =>
      handler(e.payload)
    ),

  onPtyExit: (
    handler: (event: { id: string; code: number | null }) => void
  ): Promise<UnlistenFn> =>
    listen<{ id: string; code: number | null }>("bob:pty-exit", (e) =>
      handler(e.payload)
    ),

  onConnectionState: (
    handler: (ev: ConnectionStateEvent) => void
  ): Promise<UnlistenFn> =>
    listen<ConnectionStateEvent>("bob:connection-state", (e) => handler(e.payload)),

  onMachineInfo: (handler: (info: MachineInfo) => void): Promise<UnlistenFn> =>
    listen<MachineInfo>("bob:machine-info", (e) => handler(e.payload)),

  onLiveSnapshot: (
    handler: (snapshot: LiveSnapshotDto) => void
  ): Promise<UnlistenFn> =>
    listen<LiveSnapshotDto>("bob:live", (e) => handler(e.payload)),

  onReadonlyTick: (
    handler: (tick: ReadonlyTickDto) => void
  ): Promise<UnlistenFn> =>
    listen<ReadonlyTickDto>("bob:readonly-tick", (e) => handler(e.payload)),

  onSessionStatus: (
    handler: (status: SessionStatusEventDto) => void
  ): Promise<UnlistenFn> =>
    listen<SessionStatusEventDto>("bob:session-status", (e) => handler(e.payload)),
} satisfies BobTransport & Record<string, unknown>;
