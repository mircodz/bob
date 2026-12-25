use crate::core::lsp::Health;
use crate::kernel::{
    LiveAttempt, LiveSnapshot, MetadataSnapshot, ModelActivity, ModelInfo, OperationId,
    ReasoningPreview, RunId, SessionPage, SessionSnapshot, ThreadId, View,
};
use crate::types::ReasoningKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub use bob_rpc::ImageAttachmentInput;

#[derive(Default, Serialize)]
pub struct StorageStatsDto {
    pub database_bytes: u64,
    pub sessions: u64,
    pub messages: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceGroupDto {
    pub group_key: String,
    pub group_name: String,
    pub workspace_label: Option<String>,
    pub branch: Option<String>,
    pub is_worktree: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BootstrapDto {
    pub database: String,
    pub database_exists: bool,
    pub default_workspace: String,
    pub auth: ProviderAuthStatusDto,
    pub sessions: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspaces: Vec<String>,
    pub workspace_groups: HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionListDto {
    pub page: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspace_groups: HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PreviewSessionDto {
    pub session: SessionSnapshot,
    pub view: View,
    pub in_use: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OpenedSessionDto {
    pub mode: String,
    pub session: SessionSnapshot,
    pub view: View,
    pub metadata: Option<MetadataSnapshot>,
    pub models: Vec<ModelInfo>,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReasoningPreviewDto {
    pub block_id: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveAttemptDto {
    pub thread: String,
    pub run: String,
    pub operation: String,
    pub revision: u64,
    pub activity: String,
    pub text: String,
    pub reasoning: Vec<ReasoningPreviewDto>,
    pub truncated: bool,
    pub elapsed_ms: u64,
    pub compacting: bool,
    pub stopping: bool,
    pub settled_sequence: Option<i64>,
    pub error: Option<String>,
}

impl From<&LiveAttempt> for LiveAttemptDto {
    fn from(attempt: &LiveAttempt) -> Self {
        let activity = match attempt.activity {
            ModelActivity::Waiting => "waiting",
            ModelActivity::Thinking => "thinking",
            ModelActivity::Answering => "answering",
            ModelActivity::ToolCall => "tool_call",
        };
        Self {
            thread: attempt.thread.0.clone(),
            run: attempt.run.0.clone(),
            operation: attempt.operation.0.clone(),
            revision: attempt.revision,
            activity: activity.into(),
            text: attempt.text.clone(),
            reasoning: attempt
                .reasoning
                .iter()
                .map(|r| ReasoningPreviewDto {
                    block_id: r.block_id.clone(),
                    text: r.text.clone(),
                })
                .collect(),
            truncated: attempt.truncated,
            elapsed_ms: attempt.started_at.elapsed().as_millis() as u64,
            compacting: attempt.compacting,
            stopping: attempt.stopping,
            settled_sequence: attempt.settled_sequence,
            error: attempt.error.clone(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveSnapshotDto {
    pub session_id: String,
    pub instance: String,
    pub revision: u64,
    pub sequence: i64,
    pub attempts: Vec<LiveAttemptDto>,
    pub error: Option<String>,
}

impl LiveSnapshotDto {
    pub fn from_snapshot(session_id: String, snapshot: &LiveSnapshot) -> Self {
        Self {
            session_id,
            instance: snapshot.instance.clone(),
            revision: snapshot.revision,
            sequence: snapshot.sequence,
            attempts: snapshot
                .attempts
                .iter()
                .map(|a| LiveAttemptDto::from(a.as_ref()))
                .collect(),
            error: snapshot.error.clone(),
        }
    }

    pub fn into_live_snapshot(self) -> LiveSnapshot {
        let now = Instant::now();
        LiveSnapshot {
            instance: self.instance,
            revision: self.revision,
            sequence: self.sequence,
            attempts: self
                .attempts
                .into_iter()
                .map(|a| {
                    let activity = match a.activity.as_str() {
                        "thinking" => ModelActivity::Thinking,
                        "answering" => ModelActivity::Answering,
                        "tool_call" => ModelActivity::ToolCall,
                        _ => ModelActivity::Waiting,
                    };
                    let started_at = now
                        .checked_sub(Duration::from_millis(a.elapsed_ms))
                        .unwrap_or(now);
                    Arc::new(LiveAttempt {
                        thread: ThreadId(a.thread),
                        run: RunId(a.run),
                        operation: OperationId(a.operation),
                        revision: a.revision,
                        activity,
                        text: a.text,
                        reasoning: a
                            .reasoning
                            .into_iter()
                            .map(|r| ReasoningPreview {
                                block_id: r.block_id,
                                kind: ReasoningKind::Thinking,
                                text: r.text,
                            })
                            .collect(),
                        truncated: a.truncated,
                        started_at,
                        compacting: a.compacting,
                        stopping: a.stopping,
                        settled_sequence: a.settled_sequence,
                        error: a.error,
                    })
                })
                .collect(),
            error: self.error,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SessionStatusEventDto {
    pub session_id: String,
    pub status: String,
    pub waiting_count: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReadonlyTickDto {
    pub session_id: String,
    pub sequence: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspServerHealthDto {
    pub name: String,
    pub state: String,
    pub progress: Option<u8>,
    pub message: Option<String>,
}

impl LspServerHealthDto {
    pub fn from_health(name: String, health: &Health) -> Self {
        match health {
            Health::Starting => Self {
                name,
                state: "starting".into(),
                progress: None,
                message: None,
            },
            Health::Indexing(pct) => Self {
                name,
                state: "indexing".into(),
                progress: *pct,
                message: None,
            },
            Health::Ready => Self {
                name,
                state: "ready".into(),
                progress: None,
                message: None,
            },
            Health::Failed(reason) => Self {
                name,
                state: "failed".into(),
                progress: None,
                message: Some(reason.clone()),
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LspStatusEventDto {
    pub session_id: String,
    pub servers: Vec<LspServerHealthDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct GitFileDto {
    pub path: String,
    pub status: String,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct GitStatusDto {
    pub is_repo: bool,
    pub branch: String,
    pub ahead: u32,
    pub behind: u32,
    pub dirty: usize,
    pub files: Vec<GitFileDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TraceManifestDto {
    pub artifact_id: String,
    pub model: Option<String>,
    pub workspace: Option<String>,
    pub reasoning: Option<String>,
    pub max_tokens: Option<u64>,
    pub system_bytes: usize,
    pub messages_count: usize,
    pub tools_count: usize,
    pub tool_names: Vec<String>,
    pub preview_json: String,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemoryItemDto {
    pub id: i64,
    pub scope: String,
    pub directory: Option<String>,
    pub content: String,
    pub pinned: bool,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
    pub in_prompt: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MemorySnapshotDto {
    pub active_repo: Option<String>,
    pub context_limit_chars: usize,
    pub context_used_chars: usize,
    pub max_entry_chars: usize,
    pub entries: Vec<MemoryItemDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceDirEntryDto {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub ignored: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkspaceFileDto {
    pub path: String,
    pub content: String,
    pub size: u64,
    pub line_count: usize,
    pub truncated: bool,
    pub is_binary: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostDirEntryDto {
    pub name: String,
    pub path: String,
    pub is_git_repo: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HostDirListingDto {
    pub path: String,
    pub parent: Option<String>,
    pub home: Option<String>,
    pub entries: Vec<HostDirEntryDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PtySpawnDto {
    pub id: String,
    pub shell: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpServerViewDto {
    pub name: String,
    pub scope: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: BTreeMap<String, String>,
    pub url: Option<String>,
    pub oauth: Option<crate::core::config::McpOAuthConfig>,
    pub config_file: Option<String>,
    pub has_auth: bool,
    pub state: String,
    pub tools: usize,
    pub tool_names: Vec<String>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpPresetDto {
    pub name: String,
    pub label: String,
    pub description: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub command_available: bool,
    pub already_configured: bool,
    pub requires_setup: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct McpSnapshotDto {
    pub global_config_path: String,
    pub project_config_path: Option<String>,
    pub has_live_session: bool,
    pub servers: Vec<McpServerViewDto>,
    #[serde(default)]
    pub presets: Vec<McpPresetDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SaveMcpServerInput {
    pub name: String,
    #[serde(default)]
    pub previous_name: Option<String>,
    #[serde(default = "default_mcp_scope")]
    pub scope: String,
    #[serde(default = "default_mcp_transport")]
    pub transport: String,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub oauth: Option<crate::core::config::McpOAuthConfig>,
    #[serde(default)]
    pub config_file: Option<String>,
    #[serde(default)]
    pub bearer_token: Option<String>,
    #[serde(default)]
    pub clear_auth: bool,
}

fn default_mcp_scope() -> String {
    "global".to_string()
}

fn default_mcp_transport() -> String {
    "stdio".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LspServerViewDto {
    pub name: String,
    pub scope: String,
    pub command: String,
    pub args: Vec<String>,
    pub extensions: Vec<String>,
    pub root: String,
    pub command_available: bool,
    pub state: String,
    pub progress: Option<u8>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LspPresetDto {
    pub name: String,
    pub label: String,
    pub command: String,
    pub args: Vec<String>,
    pub extensions: Vec<String>,
    pub root: String,
    pub command_available: bool,
    pub detected_in_workspace: bool,
    pub already_configured: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LspSnapshotDto {
    pub global_config_path: String,
    pub project_config_path: Option<String>,
    pub has_live_session: bool,
    pub servers: Vec<LspServerViewDto>,
    pub presets: Vec<LspPresetDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SaveLspServerInput {
    pub name: String,
    #[serde(default)]
    pub previous_name: Option<String>,
    #[serde(default = "default_lsp_scope")]
    pub scope: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default = "default_lsp_root")]
    pub root: String,
}

fn default_lsp_scope() -> String {
    "project".to_string()
}

fn default_lsp_root() -> String {
    ".".to_string()
}

#[derive(Clone, Debug, Serialize)]
pub struct ConfigFileDto {
    pub path: String,
    pub resolved_path: String,
    pub exists: bool,
    pub content: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ConfigFileWriteResultDto {
    pub file: ConfigFileDto,
    pub mcp: Option<McpSnapshotDto>,
    pub lsp: Option<LspSnapshotDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderAuthEntryDto {
    pub id: String,
    pub label: String,
    pub connected: bool,
    pub method: Option<String>,
    pub supports_oauth: bool,
    pub supports_api_key: bool,
    pub base_url: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderAuthStatusDto {
    pub default_provider: Option<String>,
    pub has_any_auth: bool,
    pub isolated_home: bool,
    pub providers: Vec<ProviderAuthEntryDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ProviderLoginStartDto {
    pub provider: String,
    pub flow: String,
    pub verification_uri: String,
    pub user_code: Option<String>,
    pub browser_opened: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderAuthEventDto {
    Completed {
        provider: String,
        status: ProviderAuthStatusDto,
    },
    Error {
        provider: String,
        message: String,
    },
}
