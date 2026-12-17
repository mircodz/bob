export type PermissionMode = "normal" | "auto_accept" | "plan";

export type ReasoningEffort = "off" | "low" | "medium" | "high" | "max";

export type ThreadState =
  | "idle"
  | "held"
  | "active"
  | "stopping"
  | "interrupted"
  | "completed"
  | "failed"
  | "cancelled";

export type OperationState =
  | "pending"
  | "preparing"
  | "ready"
  | "approval"
  | "started"
  | "waiting"
  | "done"
  | "failed"
  | "cancelled"
  | "unknown"
  | "resolved"
  | "interrupted";

export type EntryKind =
  | "submission"
  | "assistant"
  | "tool_call"
  | "tool_result"
  | "tool_error"
  | "coordination"
  | "recovery"
  | "notice"
  | "agent_started";

export type ThreadActivity =
  | { kind: "model" }
  | { kind: "tool"; name: string }
  | { kind: "approval" }
  | { kind: "agent" };

export interface ModelInfo {
  id: string;
  context_window: number;
}

export interface Profile {
  model: string;
  instructions: string;
  read_only: boolean;
  max_requests: number;
  reasoning: ReasoningEffort;
}

export interface Policy {
  yolo: boolean;
  plan: boolean;
  denied_tools: string[];
}

export interface ShellCommandGrant {
  dialect: string;
  program: string;
}

export interface PermissionGrant {
  tool: string;
  path_prefix: string | null;
  command?: string | null;
  shell_command?: ShellCommandGrant | null;
}

export interface PermissionRule {
  tool: string;
  decision: "allow" | "ask" | "require_approval" | "deny";
}

export interface PermissionPolicy {
  default: "allow" | "ask" | "require_approval" | "deny";
  mode: PermissionMode;
  rules: PermissionRule[];
  grants: PermissionGrant[];
  allow_bash: string[];
}

export interface SessionSummary {
  id: string;
  thread: string;
  ordinal: number;
  workspace: string;
  model: string;
  preview: string;
  title: string;
  message_count: number;
  updated_at: number;
  human_previews: string[];
}

export interface SessionPage {
  sessions: SessionSummary[];
  next_before: number | null;
}

export interface SessionSnapshot {
  id: string;
  title: string;
  title_revision: number;
  thread: string;
  workspace: string;
  profile: Profile;
  profile_revision: number;
  context_epoch: number;
  policy: Policy;
  permissions: PermissionPolicy;
  policy_revision: number;
}

export interface ThreadSummary {
  id: string;
  session: string;
  parent_run: string | null;
  parent_thread: string | null;
  needs_approval: boolean;
  activity: ThreadActivity | null;
  name: string;
  model: string;
  state: ThreadState;
  run: string | null;
}

export interface ToolResultPresentation {
  summary: string | null;
  body_preview: string | null;
  exit_code: number | null;
}

export type ToolBody =
  | { kind: "text"; text: string }
  | { kind: "command"; command: string }
  | { kind: "edit"; old_string: string; new_string: string }
  | { kind: "create"; content: string };

export interface ToolPresentation {
  title: string;
  target: string | null;
  body: ToolBody;
  details: string[];
}

export interface ToolSummary {
  id: string;
  name: string;
  state: OperationState;
  input_preview: Record<string, unknown>;
  result: string | null;
  presentation: ToolResultPresentation | null;
}

export interface EntrySender {
  thread: string;
  name?: string | null;
}

export interface ThreadTurn {
  index: number;
  sequence: number;
  preview: string;
}

export interface EntrySubmission {
  id: string;
  state: "pending" | "consumed" | "recalled" | "cancelled";
  ordinal: number;
  sequence: number;
}

export interface AttachmentSummary {
  id: string;
  media_type: string;
  filename?: string | null;
  bytes: number;
}

export interface AttachmentData {
  id: string;
  media_type: string;
  filename?: string | null;
  bytes: number;
  data_base64: string;
}

export interface ImageAttachmentInput {
  media_type: string;
  filename?: string | null;
  data_base64: string;
}

export interface Entry {
  sequence: number;
  thread: string;
  kind: EntryKind;
  sender?: EntrySender | null;
  parent_guidance?: boolean;
  submission?: EntrySubmission | null;
  text: string;
  artifact: string | null;
  operation: string | null;
  tool: ToolSummary | null;
  is_preview: boolean;
  visible_text_bytes?: number | null;
  thinking?: string | null;
  attachments?: AttachmentSummary[];
}

export interface Decision {
  operation: string;
  thread: string;
  name: string;
  revision: number;
  preview: string;
  presentation: ToolPresentation | null;
}

export interface OperationSummary {
  id: string;
  run: string;
  name: string;
  state: OperationState;
  specification: Record<string, unknown>;
  result: string | null;
}

export interface View {
  policies: Array<{ session: string; policy: Policy; revision: number }>;
  sequence: number;
  entry_sequence: number;
  threads: ThreadSummary[];
  entries: Entry[];
  decisions: Decision[];
  operations: OperationSummary[];
  error: string | null;
}

export interface ContextBudget {
  context_window: number;
  input_limit: number;
  output_reserve: number;
  estimated_input_tokens: number;
  measured_input_tokens: number | null;
}

export interface ContextSnapshot {
  profile: Profile;
  thread: string;
  epoch: number;
  revision: number;
  profile_revision: number;
  message_count: number;
  checkpoint: string | null;
  compact_pending: boolean;
  budget: ContextBudget;
}

export interface HumanQuestion {
  operation: string;
  revision: number;
  question: string;
  detail: string | null;
  options: string[];
}

export interface PlanProposal {
  operation: string;
  revision: number;
  plan: string;
}

export interface TodoItem {
  content: string;
  active_form: string | null;
  status: "pending" | "in_progress" | "completed";
}

export interface ControlSnapshot {
  questions: HumanQuestion[];
  plans: PlanProposal[];
  todos: TodoItem[];
}

export interface ThreadDetails {
  thread: string;
  depth: number;
  launch_sequence: number;
}

export interface JobSummary {
  id: string;
  session: string;
  thread: string;
  operation: string | null;
  run: string | null;
  kind: "shell" | "task" | "turn";
  state:
    | "queued"
    | "running"
    | "stopping"
    | "completed"
    | "failed"
    | "cancelled"
    | "unknown";
  title: string;
  result: string | null;
  started_at: number;
  background: boolean;
}

export interface QueueSnapshot {
  sequence: number;
  pending: Array<{ id: string; thread: string; text: string }>;
  submissions: EntrySubmission[];
}

export interface MetadataSnapshot {
  sequence: number;
  context: ContextSnapshot;
  controls: ControlSnapshot;
  threads: ThreadDetails[];
  jobs: JobSummary[];
  queue: QueueSnapshot;
  session: SessionSnapshot;
}

export interface ApprovalOption {
  label: string;
  approve: boolean;
  grant: PermissionGrant | null;
}

export interface ApprovalOptions {
  operation: string;
  thread: string;
  revision: number;
  options: ApprovalOption[];
}

export interface Usage {
  input_tokens: number;
  output_tokens: number;
  cache_creation_input_tokens: number;
  cache_read_input_tokens: number;
}

export interface DailyModelActivity {
  day: number;
  model: string;
  requests: number;
  tokens: number;
}

export interface ModelStats {
  model: string;
  requests: number;
  failed: number;
  usage: Usage;
  avg_first_output_ms?: number | null;
  avg_duration_ms?: number | null;
  p95_duration_ms?: number | null;
  output_tokens_per_sec?: number | null;
}

export interface ToolStats {
  name: string;
  calls: number;
  failed: number;
  avg_duration_ms?: number | null;
  total_duration_ms?: number;
  timed_calls?: number;
}

export interface ProjectStats {
  workspace: string;
  sessions: number;
  requests: number;
  tokens: number;
  last_active: number;
  avg_request_ms?: number | null;
}

export interface SessionStats {
  id: string;
  title: string;
  workspace: string;
  last_active: number;
  prompts: number;
  requests: number;
  tokens: number;
  agents: number;
}

export interface Stats {
  today: number;
  timed_since: number | null;
  sessions: number;
  prompts: number;
  requests: number;
  compactions: number;
  tool_calls: number;
  agents: number;
  usage: Usage;
  activity: Array<[number, number, number]>;
  model_activity?: DailyModelActivity[];
  avg_first_output_ms?: number | null;
  avg_request_ms?: number | null;
  avg_tool_ms?: number | null;
  models: ModelStats[];
  tools: ToolStats[];
  projects: ProjectStats[];
  session_list: SessionStats[];
}

export interface TraceThreadSummary {
  id: string;
  name: string;
  is_root: boolean;
  model: string;
  requests: number;
  tool_calls: number;
}

export interface TraceRequestPoint {
  index: number;
  turn_index: number;
  operation_id: string;
  model: string;
  is_compact: boolean;
  failed: boolean;
  ttft_ms: number;
  stream_ms: number;
  total_ms: number;
  cache_hit_pct: number | null;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  error: string | null;
}

export interface TraceSpan {
  operation_id: string;
  kind: "model" | "compact" | "tool" | string;
  name: string;
  detail: string;
  state: string;
  failed: boolean;
  offset_ms: number;
  duration_ms: number;
  ttft_ms: number | null;
  wait_ms: number;
  model: string | null;
  input_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  output_tokens: number;
  cache_hit_pct: number | null;
  output_tokens_per_sec: number | null;
  estimated_input_tokens: number | null;
  measured_input_tokens: number | null;
  exit_code: number | null;
  error: string | null;
  manifest_artifact: string | null;
}

export interface TraceTurn {
  index: number;
  run_id: string;
  prompt: string;
  state: string;
  started_at_ms: number;
  total_ms: number;
  requests: number;
  tool_calls: number;
  retries: number;
  errors: number;
  cache_hit_pct: number | null;
  tokens: number;
  spans: TraceSpan[];
}

export interface SessionTrace {
  session_id: string;
  thread_id: string;
  thread_name: string;
  is_root_thread: boolean;
  model: string;
  threads: TraceThreadSummary[];
  database_bytes: number;
  total_wall_ms: number;
  ttft_ms_total: number;
  stream_ms_total: number;
  tool_exec_ms_total: number;
  wait_ms_total: number;
  p50_first_output_ms: number | null;
  p95_request_ms: number | null;
  total_requests: number;
  failed_requests: number;
  retries: number;
  compactions: number;
  total_tool_calls: number;
  failed_tool_calls: number;
  usage: Usage;
  requests: TraceRequestPoint[];
  turns: TraceTurn[];
}

export interface TraceManifestDto {
  artifact_id: string;
  model: string | null;
  workspace: string | null;
  reasoning: string | null;
  max_tokens: number | null;
  system_bytes: number;
  messages_count: number;
  tools_count: number;
  tool_names: string[];
  preview_json: string;
  truncated: boolean;
}

export interface Diagnosis {
  threads: number;
  held_threads: number;
  unknown_operations: number;
  pending_approvals: number;
  model_requests: number;
  failed_model_requests: number;
  retries: number;
  tool_calls: number;
  first_output_ms: number[];
  request_ms: number[];
  slow_tools: Array<[string, string, number]>;
  failing_tools: Array<[string, number]>;
  last_problem: string | null;
  database: string | null;
  database_bytes: number;
}

export interface LiveAttemptDto {
  thread: string;
  run: string;
  operation: string;
  revision: number;
  activity: "waiting" | "thinking" | "answering" | "tool_call";
  text: string;
  reasoning: Array<{ block_id: string; text: string }>;
  truncated: boolean;
  elapsed_ms: number;
  compacting: boolean;
  stopping: boolean;
  settled_sequence: number | null;
  error: string | null;
}

export interface LiveSnapshotDto {
  session_id: string;
  instance: string;
  revision: number;
  sequence: number;
  attempts: LiveAttemptDto[];
  error: string | null;
}

export type SessionTabStatus = "idle" | "working" | "waiting" | "failed";

export interface SessionStatusEventDto {
  session_id: string;
  status: SessionTabStatus;
  waiting_count: number;
  error: string | null;
}

export type VoiceEventDto =
  | { kind: "loading" }
  | { kind: "listening" }
  | { kind: "level"; rms: number }
  | { kind: "transcribing" }
  | { kind: "text"; text: string }
  | { kind: "idle" }
  | { kind: "error"; message: string };

export interface VoiceInstallProgressDto {
  model: string;
  phase: "downloading" | "verifying" | "done" | "error";
  done_bytes: number;
  total_bytes: number;
  message: string | null;
}

export interface VoiceModelDto {
  name: string;
  summary: string;
  bytes: number;
  installed: boolean;
}

export interface VoiceStatusDto {
  supported: boolean;
  installed_models: string[];
  available_models: VoiceModelDto[];
  active_model: string | null;
  configured_model: string | null;
  installing_model: string | null;
}

export interface ReadonlyTickDto {
  session_id: string;
  sequence: number;
}

export interface WorkspaceGroupDto {
  group_key: string;
  group_name: string;
  workspace_label: string | null;
  branch: string | null;
  is_worktree: boolean;
}

export interface BootstrapDto {
  database: string;
  database_exists: boolean;
  default_workspace: string;
  auth?: ProviderAuthStatusDto;
  sessions: SessionPage;
  active_session_ids: string[];
  workspaces: string[];
  workspace_groups?: Record<string, WorkspaceGroupDto>;
}

export interface SessionListDto {
  page: SessionPage;
  active_session_ids: string[];
  workspace_groups?: Record<string, WorkspaceGroupDto>;
}

export interface MemoryItemDto {
  id: number;
  scope: "global" | "repo";
  directory: string | null;
  content: string;
  pinned: boolean;
  enabled: boolean;
  created_at: number;
  updated_at: number;
  in_prompt: boolean;
}

export interface MemorySnapshotDto {
  active_repo: string | null;
  context_limit_chars: number;
  context_used_chars: number;
  max_entry_chars: number;
  entries: MemoryItemDto[];
}

export interface PreviewSessionDto {
  session: SessionSnapshot;
  view: View;
  in_use: boolean;
}

export interface OpenedSessionDto {
  mode: "live" | "read_only" | "connecting";
  session: SessionSnapshot;
  view: View;
  metadata: MetadataSnapshot | null;
  models: ModelInfo[];
  warning: string | null;
}

export interface Receipt {
  session: string;
  thread: string;
  sequence: number;
  detail: string;
}

export interface GitFileDto {
  path: string;
  status: string;
  staged: boolean;
  unstaged: boolean;
  untracked: boolean;
}

export interface GitStatusDto {
  is_repo: boolean;
  branch: string;
  ahead: number;
  behind: number;
  dirty: number;
  files: GitFileDto[];
}

export interface WorkspaceDirEntryDto {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  ignored: boolean;
}

export interface WorkspaceFileDto {
  path: string;
  content: string;
  size: number;
  line_count: number;
  truncated: boolean;
  is_binary: boolean;
}

export interface ContentSearchMatch {
  session_id: string;
  thread_id: string;
  thread_name: string;
  is_root_thread: boolean;
  sequence: number | null;
  kind: string;
  title: string;
  workspace: string;
  updated_at: number;
  snippet: string;
}

export interface ContentSearchPage {
  query: string;
  matches: ContentSearchMatch[];
  next_before_sequence: number | null;
  has_more: boolean;
}

export interface ClipboardImageDto {
  filename: string;
  media_type: string;
  data_base64: string;
  bytes: number;
}

export type ClipboardReadDto =
  | { kind: "empty" }
  | { kind: "images"; images: ClipboardImageDto[] }
  | { kind: "text"; text: string };

export type ProviderId = "copilot" | "anthropic" | "openai" | "deepseek";

export interface ProviderAuthEntryDto {
  id: ProviderId | string;
  label: string;
  connected: boolean;
  method: "oauth" | "api_key" | "env" | null;
  supports_oauth: boolean;
  supports_api_key: boolean;
  base_url: string | null;
}

export interface ProviderAuthStatusDto {
  default_provider: string | null;
  has_any_auth: boolean;
  isolated_home: boolean;
  providers: ProviderAuthEntryDto[];
}

export interface ProviderLoginStartDto {
  provider: string;
  flow: "device_code" | "oauth_browser";
  verification_uri: string;
  user_code: string | null;
  browser_opened: boolean;
}

export type ProviderAuthEventDto =
  | { kind: "completed"; provider: string; status: ProviderAuthStatusDto }
  | { kind: "error"; provider: string; message: string };
