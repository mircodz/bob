import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ApprovalOptions,
  BootstrapDto,
  Diagnosis,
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
  Stats,
  View,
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

  getView: (threadId: string, before?: number | null, limit?: number) =>
    invoke<View>("get_view", {
      threadId,
      before: before ?? null,
      limit: limit ?? null,
    }),

  getMetadata: (threadId: string) =>
    invoke<MetadataSnapshot | null>("get_metadata", { threadId }),

  getEntryText: (threadId: string, sequence: number) =>
    invoke<string>("get_entry_text", { threadId, sequence }),

  getToolOutput: (operationId: string) =>
    invoke<string>("get_tool_output", { operationId }),

  getApprovalOptions: (operationId: string, revision: number) =>
    invoke<ApprovalOptions>("get_approval_options", { operationId, revision }),

  submitMessage: (threadId: string, text: string, steer = false) =>
    invoke<Receipt>("submit_message", { threadId, text, steer }),

  stopThread: (threadId: string) => invoke<Receipt>("stop_thread", { threadId }),

  resumeThread: (threadId: string) =>
    invoke<Receipt>("resume_thread", { threadId }),

  compactThread: (threadId: string) =>
    invoke<Receipt>("compact_thread", { threadId }),

  stopJob: (jobId: string) => invoke<Receipt>("stop_job", { jobId }),

  decideApproval: (
    operationId: string,
    revision: number,
    approve: boolean,
    grant: PermissionGrant | null = null
  ) =>
    invoke<Receipt>("decide_approval", {
      operationId,
      revision,
      approve,
      grant,
    }),

  answerQuestion: (operationId: string, revision: number, answer: string) =>
    invoke<Receipt>("answer_question", { operationId, revision, answer }),

  decidePlan: (
    operationId: string,
    revision: number,
    approve: boolean,
    feedback: string | null = null
  ) =>
    invoke<Receipt>("decide_plan", {
      operationId,
      revision,
      approve,
      feedback,
    }),

  setPermissionMode: (mode: PermissionMode) =>
    invoke<Receipt>("set_permission_mode", { mode }),

  setYolo: (enabled: boolean) => invoke<Receipt>("set_yolo", { enabled }),

  setModel: (threadId: string, model: string, reasoning?: string) =>
    invoke<SessionSnapshot>("set_model", {
      threadId,
      model,
      reasoning: reasoning ?? null,
    }),

  getStats: (days?: number | null) =>
    invoke<Stats>("get_stats", { days: days ?? null }),

  getDiagnose: () => invoke<Diagnosis>("get_diagnose"),

  pickFolder: () => invoke<string | null>("pick_folder"),

  onLiveSnapshot: (handler: (snapshot: LiveSnapshotDto) => void): Promise<UnlistenFn> =>
    listen<LiveSnapshotDto>("bob:live", (event) => handler(event.payload)),

  onReadonlyTick: (handler: (tick: ReadonlyTickDto) => void): Promise<UnlistenFn> =>
    listen<ReadonlyTickDto>("bob:readonly-tick", (event) => handler(event.payload)),
};
