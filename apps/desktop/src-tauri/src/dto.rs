pub use bob::host::dto::{
    GitStatusDto, ImageAttachmentInput, MemorySnapshotDto, OpenedSessionDto, PreviewSessionDto,
    SessionListDto, TraceManifestDto, WorkspaceGroupDto,
};
use bob::kernel::SessionPage;
use serde::{Deserialize, Serialize};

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
pub struct McpServerViewDto {
    pub name: String,
    pub scope: String,
    pub transport: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: std::collections::BTreeMap<String, String>,
    pub url: Option<String>,
    pub oauth: Option<bob::core::config::McpOAuthConfig>,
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
    pub oauth: Option<bob::core::config::McpOAuthConfig>,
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

#[derive(Clone, Debug, Serialize)]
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
}

#[derive(Clone, Debug, Serialize)]
pub struct LspSnapshotDto {
    pub global_config_path: String,
    pub project_config_path: Option<String>,
    pub has_live_session: bool,
    pub servers: Vec<LspServerViewDto>,
    pub presets: Vec<LspPresetDto>,
}

#[derive(Clone, Debug, Deserialize)]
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
