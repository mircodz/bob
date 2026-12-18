use crate::core::lsp::Health;
use crate::kernel::{
    LiveAttempt, LiveSnapshot, MetadataSnapshot, ModelActivity, ModelInfo, SessionPage,
    SessionSnapshot, View,
};
use serde::Serialize;
use std::collections::HashMap;

pub use bob_rpc::ImageAttachmentInput;

#[derive(Clone, Debug, Serialize)]
pub struct WorkspaceGroupDto {
    pub group_key: String,
    pub group_name: String,
    pub workspace_label: Option<String>,
    pub branch: Option<String>,
    pub is_worktree: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct BootstrapCoreDto {
    pub database: String,
    pub database_exists: bool,
    pub default_workspace: String,
    pub sessions: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspaces: Vec<String>,
    pub workspace_groups: HashMap<String, WorkspaceGroupDto>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionListDto {
    pub page: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspace_groups: HashMap<String, WorkspaceGroupDto>,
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

#[derive(Clone, Debug, Serialize)]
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
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionStatusEventDto {
    pub session_id: String,
    pub status: String,
    pub waiting_count: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ReadonlyTickDto {
    pub session_id: String,
    pub sequence: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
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
