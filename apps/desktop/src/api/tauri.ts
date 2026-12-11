import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ApprovalOptions,
  AttachmentData,
  BootstrapDto,
  Diagnosis,
  GitStatusDto,
  ImageAttachmentInput,
  LiveSnapshotDto,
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
  Stats,
  View,
  VoiceEventDto,
  VoiceInstallProgressDto,
  VoiceStatusDto,
} from "../types/bob";

export const api = {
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

  previewSession: (sessionId: string) =>
    invoke<PreviewSessionDto>("preview_session", { sessionId }),

  openSession: (sessionId: string) =>
    invoke<OpenedSessionDto | null>("open_session", { sessionId }),

  closeSession: (sessionId: string) => invoke<void>("close_session", { sessionId }),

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
    sessionId?: string | null
  ) =>
    invoke<View>("get_view", {
      sessionId: sessionId ?? null,
      threadId,
      before: before ?? null,
      limit: limit ?? null,
    }),

  getMetadata: (threadId: string, sessionId?: string | null) =>
    invoke<MetadataSnapshot | null>("get_metadata", {
      sessionId: sessionId ?? null,
      threadId,
    }),

  getEntryText: (threadId: string, sequence: number) =>
    invoke<string>("get_entry_text", { threadId, sequence }),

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

  getGitStatus: (workspace: string) =>
    invoke<GitStatusDto>("get_git_status", { workspace }),

  getGitDiff: (workspace: string, path?: string | null) =>
    invoke<string>("get_git_diff", { workspace, path: path ?? null }),

  listWorkspaceFiles: (workspace: string, query: string) =>
    invoke<string[]>("list_workspace_files", { workspace, query }),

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

  sendNotification: (title: string, body: string, urgent = false) =>
    invoke<void>("send_notification", { title, body, urgent }),

  onLiveSnapshot: (handler: (snapshot: LiveSnapshotDto) => void): Promise<UnlistenFn> =>
    listen<LiveSnapshotDto>("bob:live", (event) => handler(event.payload)),

  onReadonlyTick: (handler: (tick: ReadonlyTickDto) => void): Promise<UnlistenFn> =>
    listen<ReadonlyTickDto>("bob:readonly-tick", (event) => handler(event.payload)),

  onSessionStatus: (
    handler: (status: SessionStatusEventDto) => void
  ): Promise<UnlistenFn> =>
    listen<SessionStatusEventDto>("bob:session-status", (event) => handler(event.payload)),

  onVoiceEvent: (handler: (event: VoiceEventDto) => void): Promise<UnlistenFn> =>
    listen<VoiceEventDto>("bob:voice-event", (event) => handler(event.payload)),

  onVoiceInstallProgress: (
    handler: (progress: VoiceInstallProgressDto) => void
  ): Promise<UnlistenFn> =>
    listen<VoiceInstallProgressDto>("bob:voice-install-progress", (event) =>
      handler(event.payload)
    ),
};
