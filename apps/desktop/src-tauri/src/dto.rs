use bob_kernel::{
    LiveAttempt, LiveSnapshot, MetadataSnapshot, ModelActivity, ModelInfo, SessionPage,
    SessionSnapshot, View,
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceGroupDto {
    pub group_key: String,
    pub group_name: String,
    pub workspace_label: Option<String>,
    pub branch: Option<String>,
    pub is_worktree: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct BootstrapDto {
    pub database: String,
    pub database_exists: bool,
    pub default_workspace: String,
    pub auth: ProviderAuthStatusDto,
    pub sessions: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspaces: Vec<String>,
    pub workspace_groups: std::collections::HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionListDto {
    pub page: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspace_groups: std::collections::HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct PreviewSessionDto {
    pub session: SessionSnapshot,
    pub view: View,
    pub in_use: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct OpenedSessionDto {
    pub mode: String,
    pub session: SessionSnapshot,
    pub view: View,
    pub metadata: Option<MetadataSnapshot>,
    pub models: Vec<ModelInfo>,
    pub warning: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReasoningPreviewDto {
    pub block_id: String,
    pub text: String,
}

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
pub struct LiveSnapshotDto {
    pub session_id: String,
    pub instance: String,
    pub revision: u64,
    pub sequence: i64,
    pub attempts: Vec<LiveAttemptDto>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionStatusEventDto {
    pub session_id: String,
    pub status: String,
    pub waiting_count: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ImageAttachmentInput {
    pub media_type: String,
    pub filename: Option<String>,
    pub data_base64: String,
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceEventDto {
    Loading,
    Listening,
    Level { rms: f32 },
    Transcribing,
    Text { text: String },
    Idle,
    Error { message: String },
}

#[cfg(any(target_os = "macos", windows))]
#[derive(Clone, Debug, Serialize)]
pub struct VoiceInstallProgressDto {
    pub model: String,
    pub phase: String,
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub message: Option<String>,
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
#[derive(Clone, Debug, Serialize)]
pub struct VoiceModelDto {
    pub name: String,
    pub summary: String,
    pub bytes: u64,
    pub installed: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct VoiceStatusDto {
    pub supported: bool,
    pub installed_models: Vec<String>,
    pub available_models: Vec<VoiceModelDto>,
    pub active_model: Option<String>,
    pub configured_model: Option<String>,
    pub installing_model: Option<String>,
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
}

#[derive(Clone, Debug, Serialize)]
pub struct ReadonlyTickDto {
    pub session_id: String,
    pub sequence: i64,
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
pub struct WorkspaceDirEntryDto {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub ignored: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceFileDto {
    pub path: String,
    pub content: String,
    pub size: u64,
    pub line_count: usize,
    pub truncated: bool,
    pub is_binary: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClipboardImageDto {
    pub filename: String,
    pub media_type: String,
    pub data_base64: String,
    pub bytes: usize,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ClipboardReadDto {
    Empty,
    Images { images: Vec<ClipboardImageDto> },
    Text { text: String },
}

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
pub struct MemorySnapshotDto {
    pub active_repo: Option<String>,
    pub context_limit_chars: usize,
    pub context_used_chars: usize,
    pub max_entry_chars: usize,
    pub entries: Vec<MemoryItemDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct McpServerViewDto {
    pub name: String,
    pub scope: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub url: Option<String>,
    pub oauth: Option<bob_core::core::config::McpOAuthConfig>,
    pub config_file: Option<String>,
    pub has_auth: bool,
    pub state: String,
    pub tools: usize,
    pub tool_names: Vec<String>,
    pub message: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct McpSnapshotDto {
    pub global_config_path: String,
    pub project_config_path: Option<String>,
    pub has_live_session: bool,
    pub servers: Vec<McpServerViewDto>,
}

#[derive(Clone, Debug, Deserialize)]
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
    pub env: std::collections::HashMap<String, String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub oauth: Option<bob_core::core::config::McpOAuthConfig>,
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
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderAuthEntryDto {
    pub id: String,
    pub label: String,
    pub connected: bool,
    pub method: Option<String>,
    pub supports_oauth: bool,
    pub supports_api_key: bool,
    pub base_url: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderAuthStatusDto {
    pub default_provider: Option<String>,
    pub has_any_auth: bool,
    pub isolated_home: bool,
    pub providers: Vec<ProviderAuthEntryDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ProviderLoginStartDto {
    pub provider: String,
    pub flow: String,
    pub verification_uri: String,
    pub user_code: Option<String>,
    pub browser_opened: bool,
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
