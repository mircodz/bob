use crate::host::{git, HostEvent, HostEventSink, SessionHost};
use crate::kernel::{PermissionGrant, PermissionMode};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use bob_p2p::{PeerContext, RpcHandler};
use bob_rpc::{MachineInfo, RpcEvent, RpcRequest, RpcResponse, PROTOCOL_VERSION};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

const IDLE_EVICT_SECS: u64 = 30 * 60;

pub struct DaemonHost {
    host: Arc<SessionHost>,
    machine_id: String,
    machine_name: String,
    events_tx: broadcast::Sender<RpcEvent>,
}

impl DaemonHost {
    pub fn new(
        database: PathBuf,
        default_workspace: PathBuf,
        machine_id: String,
        machine_name: String,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        Self {
            host: Arc::new(SessionHost::new(database, default_workspace, true)),
            machine_id,
            machine_name,
            events_tx,
        }
    }

    pub async fn active_session_count(&self) -> usize {
        self.host.active_session_count().await
    }

    pub fn spawn_idle_reaper(self: &Arc<Self>) -> JoinHandle<()> {
        let host = Arc::clone(&self.host);
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            loop {
                interval.tick().await;
                if host.is_shutting_down() {
                    break;
                }
                host.evict_idle_sessions(Duration::from_secs(IDLE_EVICT_SECS))
                    .await;
            }
        })
    }

    pub async fn shutdown(&self) {
        self.host.shutdown(false).await;
    }

    fn event_sink(&self) -> HostEventSink {
        let tx = self.events_tx.clone();
        Arc::new(move |event| match event {
            HostEvent::Live(dto) => {
                if let Ok(val) = serde_json::to_value(&dto) {
                    let _ = tx.send(RpcEvent::Live(val));
                }
            }
            HostEvent::SessionStatus(dto) => {
                if let Ok(val) = serde_json::to_value(&dto) {
                    let _ = tx.send(RpcEvent::SessionStatus(val));
                }
            }
            HostEvent::ReadonlyTick(dto) => {
                if let Ok(val) = serde_json::to_value(&dto) {
                    let _ = tx.send(RpcEvent::ReadonlyTick(val));
                }
            }
            HostEvent::LspStatus(_) => {}
        })
    }

    fn machine_info(&self) -> MachineInfo {
        MachineInfo {
            machine_id: self.machine_id.clone(),
            machine_name: self.machine_name.clone(),
            os: std::env::consts::OS.into(),
            version: env!("CARGO_PKG_VERSION").into(),
            protocol_version: PROTOCOL_VERSION,
        }
    }

    async fn dispatch(&self, peer: PeerContext, req: RpcRequest) -> Result<serde_json::Value> {
        match req {
            RpcRequest::Ping => Ok(serde_json::json!({
                "pong": true,
                "machine_id": self.machine_id,
                "device": peer.device.name,
            })),
            RpcRequest::GetMachineInfo => Ok(serde_json::to_value(self.machine_info())?),
            RpcRequest::GetBootstrap => Ok(serde_json::to_value(
                self.host.bootstrap_core(false).await?,
            )?),
            RpcRequest::ListSessions {
                search,
                workspace,
                before,
                limit,
            } => Ok(serde_json::to_value(
                self.host
                    .list_sessions(search, workspace, before, limit)
                    .await?,
            )?),
            RpcRequest::SearchContent {
                query,
                workspace,
                session_id,
                thread_id,
                before_sequence,
                limit,
            } => Ok(serde_json::to_value(
                self.host
                    .search_content(
                        query,
                        workspace,
                        session_id,
                        thread_id,
                        before_sequence,
                        limit,
                    )
                    .await?,
            )?),
            RpcRequest::PreviewSession { session_id } => Ok(serde_json::to_value(
                self.host.preview_session(session_id).await?,
            )?),
            RpcRequest::OpenSession { session_id } => Ok(serde_json::to_value(
                self.host
                    .open_session(session_id, self.event_sink())
                    .await?,
            )?),
            RpcRequest::CloseSession { session_id } => {
                self.host.close_session(session_id, true).await?;
                Ok(serde_json::Value::Null)
            }
            RpcRequest::CreateSession {
                workspace,
                model,
                reasoning,
            } => Ok(serde_json::to_value(
                self.host
                    .create_session(workspace, model, reasoning, true, self.event_sink())
                    .await?,
            )?),
            RpcRequest::GetView {
                session_id,
                thread_id,
                before,
                after,
                around,
                limit,
            } => Ok(serde_json::to_value(
                self.host
                    .get_view(session_id, thread_id, before, after, around, limit)
                    .await?,
            )?),
            RpcRequest::GetMetadata {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.get_metadata(session_id, thread_id).await?,
            )?),
            RpcRequest::GetThreadTurns { thread_id } => Ok(serde_json::to_value(
                self.host.get_thread_turns(thread_id).await?,
            )?),
            RpcRequest::GetEntryText {
                thread_id,
                sequence,
            } => Ok(serde_json::to_value(
                self.host.get_entry_text(thread_id, sequence).await?,
            )?),
            RpcRequest::GetToolOutput { operation_id } => Ok(serde_json::to_value(
                self.host.get_tool_output(operation_id).await?,
            )?),
            RpcRequest::GetAttachment {
                session_id,
                attachment_id,
            } => Ok(serde_json::to_value(
                self.host.get_attachment(session_id, attachment_id).await?,
            )?),
            RpcRequest::GetApprovalOptions {
                session_id,
                operation_id,
                revision,
            } => Ok(serde_json::to_value(
                self.host
                    .get_approval_options(session_id, operation_id, revision)
                    .await?,
            )?),
            RpcRequest::SubmitMessage {
                session_id,
                thread_id,
                text,
                steer,
                attachments,
            } => Ok(serde_json::to_value(
                self.host
                    .submit_message(session_id, thread_id, text, steer, attachments)
                    .await?,
            )?),
            RpcRequest::SteerSubmission {
                session_id,
                thread_id: _,
                submission_id,
            } => Ok(serde_json::to_value(
                self.host
                    .steer_submission(session_id, submission_id)
                    .await?,
            )?),
            RpcRequest::RecallSubmission {
                session_id,
                thread_id: _,
                submission_id,
            } => Ok(serde_json::to_value(
                self.host
                    .recall_submission(session_id, submission_id)
                    .await?,
            )?),
            RpcRequest::StopThread {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.stop_thread(session_id, thread_id).await?,
            )?),
            RpcRequest::ResumeThread {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.resume_thread(session_id, thread_id).await?,
            )?),
            RpcRequest::CompactThread {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.compact_thread(session_id, thread_id).await?,
            )?),
            RpcRequest::ClearThread {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.clear_thread(session_id, thread_id).await?,
            )?),
            RpcRequest::UnwindThread {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.unwind_thread(session_id, thread_id).await?,
            )?),
            RpcRequest::GetJobOutput { session_id, job_id } => Ok(serde_json::to_value(
                self.host.get_job_output(session_id, job_id).await?,
            )?),
            RpcRequest::StopJob { session_id, job_id } => Ok(serde_json::to_value(
                self.host.stop_job(session_id, job_id).await?,
            )?),
            RpcRequest::DecideApproval {
                session_id,
                operation_id,
                revision,
                approve,
                grant,
            } => {
                let parsed_grant: Option<PermissionGrant> = grant
                    .map(serde_json::from_value)
                    .transpose()
                    .context("invalid permission grant payload")?;
                Ok(serde_json::to_value(
                    self.host
                        .decide_approval(session_id, operation_id, revision, approve, parsed_grant)
                        .await?,
                )?)
            }
            RpcRequest::AnswerQuestion {
                session_id,
                operation_id,
                revision,
                answer,
            } => Ok(serde_json::to_value(
                self.host
                    .answer_question(session_id, operation_id, revision, answer)
                    .await?,
            )?),
            RpcRequest::DecidePlan {
                session_id,
                operation_id,
                revision,
                approve,
                feedback,
            } => Ok(serde_json::to_value(
                self.host
                    .decide_plan(session_id, operation_id, revision, approve, feedback)
                    .await?,
            )?),
            RpcRequest::SetPermissionMode { session_id, mode } => {
                let parsed: PermissionMode =
                    serde_json::from_value(serde_json::Value::String(mode))
                        .context("invalid permission mode")?;
                Ok(serde_json::to_value(
                    self.host.set_permission_mode(session_id, parsed).await?,
                )?)
            }
            RpcRequest::SetYolo {
                session_id,
                enabled,
            } => {
                if enabled && !peer.device.allow_yolo {
                    bail!(
                        "YOLO mode is disabled for paired device '{}'",
                        peer.device.name
                    );
                }
                Ok(serde_json::to_value(
                    self.host.set_yolo(session_id, enabled).await?,
                )?)
            }
            RpcRequest::SetModel {
                session_id,
                thread_id,
                model,
                reasoning,
            } => Ok(serde_json::to_value(
                self.host
                    .set_model(session_id, thread_id, model, reasoning)
                    .await?,
            )?),
            RpcRequest::GetStats { days } => {
                Ok(serde_json::to_value(self.host.get_stats(days).await?)?)
            }
            RpcRequest::GetDiagnose { session_id } => Ok(serde_json::to_value(
                self.host.get_diagnose(session_id).await?,
            )?),
            RpcRequest::GetSessionTrace {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.get_session_trace(session_id, thread_id).await?,
            )?),
            RpcRequest::GetTraceManifest { artifact_id } => Ok(serde_json::to_value(
                self.host.get_trace_manifest(artifact_id).await?,
            )?),
            RpcRequest::GetGitStatus { workspace } => {
                Ok(serde_json::to_value(git::git_status_for(&workspace).await)?)
            }
            RpcRequest::GetGitDiff { workspace, path } => Ok(serde_json::to_value(
                git::git_diff_for(&workspace, path.as_deref()).await,
            )?),
            RpcRequest::ListWorkspaceFiles { workspace, query } => Ok(serde_json::to_value(
                git::list_workspace_files(&workspace, &query).await,
            )?),
            RpcRequest::ListMemories { workspace } => Ok(serde_json::to_value(
                self.host.list_memories(workspace).await?,
            )?),
        }
    }
}

#[async_trait]
impl RpcHandler for DaemonHost {
    async fn handle(&self, peer: PeerContext, req: RpcRequest) -> RpcResponse {
        match self.dispatch(peer, req).await {
            Ok(data) => RpcResponse::Ok { data },
            Err(err) => RpcResponse::err(format!("{err:#}")),
        }
    }

    fn subscribe_events(&self) -> broadcast::Receiver<RpcEvent> {
        self.events_tx.subscribe()
    }
}
