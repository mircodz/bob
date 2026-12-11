use bob_kernel::{
    LiveAttempt, LiveSnapshot, MetadataSnapshot, ModelActivity, ModelInfo, SessionPage,
    SessionSnapshot, View,
};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct BootstrapDto {
    pub database: String,
    pub database_exists: bool,
    pub default_workspace: String,
    pub sessions: SessionPage,
    pub active_session_ids: Vec<String>,
    pub workspaces: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionListDto {
    pub page: SessionPage,
    pub active_session_ids: Vec<String>,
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
    pub instance: String,
    pub revision: u64,
    pub sequence: i64,
    pub attempts: Vec<LiveAttemptDto>,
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

impl From<&LiveSnapshot> for LiveSnapshotDto {
    fn from(snapshot: &LiveSnapshot) -> Self {
        Self {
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
