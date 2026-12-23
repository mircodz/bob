use crate::kernel::{ArtifactId, ModelInfo, OperationId, Policy, Profile, SessionId, ThreadId};
use crate::types::Usage;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelCapabilities {
    pub max_input_tokens: Option<usize>,
    pub max_output_tokens: u32,
    pub preferred_output_tokens: u32,
}
impl Default for ModelCapabilities {
    fn default() -> Self {
        Self {
            max_input_tokens: None,
            max_output_tokens: 16_384,
            preferred_output_tokens: 4096,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelCatalogEntry {
    pub model: ModelInfo,
    pub capabilities: ModelCapabilities,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelFailureKind {
    Fatal,
    Transient,
    ContextOverflow,
    ThinkingBinding,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolCapabilities {
    pub mutates_state: bool,
    pub mutates_workspace: bool,
    pub executes_process: bool,
    pub external_access: bool,
    pub plan_safe: bool,
    pub requires_approval: bool,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    Normal,
    AutoAccept,
    Plan,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleDecision {
    Allow,
    #[default]
    Ask,
    RequireApproval,
    Deny,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PermissionRule {
    pub tool: String,
    pub decision: RuleDecision,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PermissionGrant {
    pub tool: String,
    pub path_prefix: Option<String>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell_command: Option<ShellCommandGrant>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShellCommandGrant {
    pub dialect: String,
    pub program: String,
}
impl ShellCommandGrant {
    pub(crate) fn well_formed(&self) -> bool {
        self.dialect == "bash"
            && self.program.len() <= 64
            && self
                .program
                .as_bytes()
                .first()
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            && self
                .program
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalOptions {
    pub operation: OperationId,
    pub thread: ThreadId,
    pub revision: i64,
    pub options: Vec<ApprovalOption>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ApprovalOption {
    pub label: String,
    pub approve: bool,
    pub grant: Option<PermissionGrant>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionPolicy {
    pub default: RuleDecision,
    pub mode: PermissionMode,
    pub rules: Vec<PermissionRule>,
    pub grants: Vec<PermissionGrant>,
    pub allow_bash: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionQuery {
    pub search: Option<String>,
    pub workspace: Option<String>,
    pub before: Option<i64>,
    pub limit: usize,
    #[serde(default)]
    pub exclude_empty: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSummary {
    pub id: SessionId,
    pub thread: ThreadId,
    pub ordinal: i64,
    pub workspace: String,
    pub model: String,
    pub preview: String,
    pub title: String,
    pub message_count: usize,
    pub updated_at: i64,
    pub human_previews: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionPage {
    pub sessions: Vec<SessionSummary>,
    pub next_before: Option<i64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ContentSearchQuery {
    pub query: String,
    pub workspace: Option<String>,
    pub session: Option<SessionId>,
    pub thread: Option<ThreadId>,
    pub before_sequence: Option<i64>,
    pub limit: usize,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContentSearchMatch {
    pub session_id: SessionId,
    pub thread_id: ThreadId,
    pub thread_name: String,
    pub is_root_thread: bool,
    pub sequence: Option<i64>,
    pub kind: String,
    pub title: String,
    pub workspace: String,
    pub updated_at: i64,
    pub snippet: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContentSearchPage {
    pub query: String,
    pub matches: Vec<ContentSearchMatch>,
    pub next_before_sequence: Option<i64>,
    pub has_more: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ThreadTurn {
    pub index: usize,
    pub sequence: i64,
    pub preview: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub id: SessionId,
    pub title: String,
    pub title_revision: i64,
    pub thread: ThreadId,
    pub workspace: String,
    pub profile: Profile,
    pub profile_revision: i64,
    pub context_epoch: i64,
    pub policy: Policy,
    pub permissions: PermissionPolicy,
    pub policy_revision: i64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ContextBudget {
    pub context_window: usize,
    pub input_limit: usize,
    pub output_reserve: u32,
    pub estimated_input_tokens: usize,
    pub measured_input_tokens: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ContextSnapshot {
    pub profile: Profile,
    pub thread: ThreadId,
    pub epoch: i64,
    pub revision: i64,
    pub profile_revision: i64,
    pub message_count: usize,
    pub checkpoint: Option<OperationId>,
    pub compact_pending: bool,
    pub budget: ContextBudget,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UsageSnapshot {
    pub requests: u64,
    pub compaction_requests: u64,
    pub usage: Usage,
}
/// Health evidence for one session, read from durable state for /diagnose.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Diagnosis {
    pub threads: u64,
    pub held_threads: u64,
    pub unknown_operations: u64,
    pub pending_approvals: u64,
    pub model_requests: u64,
    pub failed_model_requests: u64,
    pub retries: u64,
    pub tool_calls: u64,
    /// Milliseconds to first streamed output and to completion over the latest timed
    /// requests, as sorted samples.
    pub first_output_ms: Vec<u64>,
    pub request_ms: Vec<u64>,
    /// The slowest tool calls: name, a short detail and milliseconds.
    pub slow_tools: Vec<(String, String, u64)>,
    /// Tools with failed or unknown outcomes, most frequent first.
    pub failing_tools: Vec<(String, u64)>,
    pub last_problem: Option<String>,
    pub database: Option<String>,
    pub database_bytes: u64,
}
/// Usage history across every session in the database, for /stats. Counts cover the
/// requested range; work from before schema 11 recorded times counts only toward all
/// time. Times marked local are seconds since 1970-01-01 in local time.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Stats {
    /// Today, as a local day number (local seconds / 86400).
    pub today: i64,
    /// The local day of the first request with a recorded time.
    pub timed_since: Option<i64>,
    pub sessions: u64,
    pub prompts: u64,
    pub requests: u64,
    pub compactions: u64,
    pub tool_calls: u64,
    pub agents: u64,
    pub usage: Usage,
    /// All-time model requests per local day and hour: (day, hour, count). Days before
    /// request times were recorded count shell jobs and session updates instead.
    pub activity: Vec<(i64, u8, u64)>,
    /// Daily activity broken down by model for the requested range.
    #[serde(default)]
    pub model_activity: Vec<DailyModelActivity>,
    #[serde(default)]
    pub avg_first_output_ms: Option<u64>,
    #[serde(default)]
    pub avg_request_ms: Option<u64>,
    #[serde(default)]
    pub avg_tool_ms: Option<u64>,
    pub models: Vec<ModelStats>,
    pub tools: Vec<ToolStats>,
    pub projects: Vec<ProjectStats>,
    /// Sessions active in the range, most recent first, with all-time totals.
    pub session_list: Vec<SessionStats>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DailyModelActivity {
    pub day: i64,
    pub model: String,
    pub requests: u64,
    pub tokens: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ModelStats {
    pub model: String,
    pub requests: u64,
    pub failed: u64,
    pub usage: Usage,
    #[serde(default)]
    pub avg_first_output_ms: Option<u64>,
    #[serde(default)]
    pub avg_duration_ms: Option<u64>,
    #[serde(default)]
    pub p95_duration_ms: Option<u64>,
    #[serde(default)]
    pub output_tokens_per_sec: Option<f64>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolStats {
    pub name: String,
    pub calls: u64,
    pub failed: u64,
    #[serde(default)]
    pub avg_duration_ms: Option<u64>,
    #[serde(default)]
    pub total_duration_ms: u64,
    #[serde(default)]
    pub timed_calls: u64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ProjectStats {
    pub workspace: String,
    pub sessions: u64,
    pub requests: u64,
    pub tokens: u64,
    pub last_active: i64,
    #[serde(default)]
    pub avg_request_ms: Option<u64>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionStats {
    pub id: SessionId,
    pub title: String,
    pub workspace: String,
    pub last_active: i64,
    pub prompts: u64,
    pub requests: u64,
    pub tokens: u64,
    pub agents: u64,
}

/// Conversation-level diagnostics & turn-by-turn timing trace for one session thread.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SessionTrace {
    pub session_id: SessionId,
    pub thread_id: ThreadId,
    pub thread_name: String,
    pub is_root_thread: bool,
    pub model: String,
    pub threads: Vec<TraceThreadSummary>,
    pub database_bytes: u64,
    pub total_wall_ms: u64,
    pub ttft_ms_total: u64,
    pub stream_ms_total: u64,
    pub tool_exec_ms_total: u64,
    pub wait_ms_total: u64,
    pub p50_first_output_ms: Option<u64>,
    pub p95_request_ms: Option<u64>,
    pub total_requests: u64,
    pub failed_requests: u64,
    pub retries: u64,
    pub compactions: u64,
    pub total_tool_calls: u64,
    pub failed_tool_calls: u64,
    pub usage: Usage,
    pub requests: Vec<TraceRequestPoint>,
    pub turns: Vec<TraceTurn>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceThreadSummary {
    pub id: ThreadId,
    pub name: String,
    pub is_root: bool,
    pub model: String,
    pub requests: u64,
    pub tool_calls: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceRequestPoint {
    pub index: u32,
    pub turn_index: u32,
    pub operation_id: OperationId,
    pub model: String,
    pub is_compact: bool,
    pub failed: bool,
    pub ttft_ms: u64,
    pub stream_ms: u64,
    pub total_ms: u64,
    pub cache_hit_pct: Option<f64>,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceTurn {
    pub index: u32,
    pub run_id: String,
    pub prompt: String,
    pub state: String,
    pub started_at_ms: i64,
    pub total_ms: u64,
    pub requests: u64,
    pub tool_calls: u64,
    pub retries: u64,
    pub errors: u64,
    pub cache_hit_pct: Option<f64>,
    pub tokens: u64,
    pub spans: Vec<TraceSpan>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TraceSpan {
    pub operation_id: OperationId,
    pub kind: String,
    pub name: String,
    pub detail: String,
    pub state: String,
    pub failed: bool,
    pub offset_ms: u64,
    pub duration_ms: u64,
    pub ttft_ms: Option<u64>,
    pub wait_ms: u64,
    pub model: Option<String>,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_write_tokens: u64,
    pub output_tokens: u64,
    pub cache_hit_pct: Option<f64>,
    pub output_tokens_per_sec: Option<f64>,
    pub estimated_input_tokens: Option<u64>,
    pub measured_input_tokens: Option<u64>,
    pub exit_code: Option<i64>,
    pub error: Option<String>,
    pub manifest_artifact: Option<ArtifactId>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HumanQuestion {
    pub operation: OperationId,
    pub revision: i64,
    pub question: String,
    pub detail: Option<String>,
    pub options: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PlanProposal {
    pub operation: OperationId,
    pub revision: i64,
    pub plan: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TodoItem {
    pub content: String,
    pub active_form: Option<String>,
    pub status: TodoStatus,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TodoStatus {
    Pending,
    InProgress,
    Completed,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ThreadDetails {
    pub thread: ThreadId,
    pub depth: usize,
    pub launch_sequence: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ControlSnapshot {
    pub questions: Vec<HumanQuestion>,
    pub plans: Vec<PlanProposal>,
    pub todos: Vec<TodoItem>,
}
