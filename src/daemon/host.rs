use crate::host::dto::{SaveLspServerInput, SaveMcpServerInput};
use crate::host::{git, workspace, HostEvent, PtyEvent, PtyManager, SessionHost};
use crate::kernel::{PermissionGrant, PermissionMode};
use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use bob_p2p::{PeerContext, RecvStream, RpcHandler, SendStream};
use bob_rpc::{
    read_pty_client_frame, write_frame, write_pty_server_frame, MachineInfo, PtyClientFrame,
    PtyServerFrame, RpcEvent, RpcRequest, RpcResponse, StreamOpenRequest, StreamOpenResponse,
    PROTOCOL_VERSION,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

const IDLE_EVICT_SECS: u64 = 30 * 60;

pub struct DaemonHost {
    host: Arc<SessionHost>,
    pty: Arc<PtyManager>,
    owns_host: bool,
    machine_id: String,
    machine_name: String,
    events_tx: broadcast::Sender<RpcEvent>,
    event_bridge: JoinHandle<()>,
}

impl DaemonHost {
    pub fn new(
        database: PathBuf,
        default_workspace: PathBuf,
        machine_id: String,
        machine_name: String,
    ) -> Self {
        let host = Arc::new(SessionHost::new(database, default_workspace, true));
        let pty = Arc::new(PtyManager::new());
        Self::with_shared_host(host, pty, machine_id, machine_name, true)
    }

    pub fn with_shared_host(
        host: Arc<SessionHost>,
        pty: Arc<PtyManager>,
        machine_id: String,
        machine_name: String,
        owns_host: bool,
    ) -> Self {
        let (events_tx, _) = broadcast::channel(512);
        let mut host_rx = host.subscribe_events();
        let tx = events_tx.clone();
        let event_bridge = tokio::spawn(async move {
            loop {
                match host_rx.recv().await {
                    Ok(HostEvent::Live(dto)) => {
                        if let Ok(val) = serde_json::to_value(&dto) {
                            let _ = tx.send(RpcEvent::Live(val));
                        }
                    }
                    Ok(HostEvent::SessionStatus(dto)) => {
                        if let Ok(val) = serde_json::to_value(&dto) {
                            let _ = tx.send(RpcEvent::SessionStatus(val));
                        }
                    }
                    Ok(HostEvent::ReadonlyTick(dto)) => {
                        if let Ok(val) = serde_json::to_value(&dto) {
                            let _ = tx.send(RpcEvent::ReadonlyTick(val));
                        }
                    }
                    Ok(HostEvent::LspStatus(dto)) => {
                        if let Ok(val) = serde_json::to_value(&dto) {
                            let _ = tx.send(RpcEvent::LspStatus(val));
                        }
                    }
                    Ok(HostEvent::OpenBrowser { .. }) => continue,
                    Ok(HostEvent::ProviderAuth(dto)) => {
                        if let Ok(val) = serde_json::to_value(&dto) {
                            let _ = tx.send(RpcEvent::ProviderAuth(val));
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        Self {
            host,
            pty,
            owns_host,
            machine_id,
            machine_name,
            events_tx,
            event_bridge,
        }
    }

    pub async fn active_session_count(&self) -> usize {
        self.host.active_session_count().await
    }

    pub fn spawn_idle_reaper(self: &Arc<Self>) -> JoinHandle<()> {
        let host = Arc::clone(&self.host);
        let owns_host = self.owns_host;
        tokio::spawn(async move {
            if !owns_host {
                return;
            }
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
        self.event_bridge.abort();
        if self.owns_host {
            let pty = Arc::clone(&self.pty);
            let _ = tokio::task::spawn_blocking(move || pty.kill_all()).await;
            self.host.shutdown(false).await;
        }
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
            RpcRequest::GetBootstrap => {
                Ok(serde_json::to_value(self.host.bootstrap(false).await?)?)
            }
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
                self.host.open_session(session_id).await?,
            )?),
            RpcRequest::CloseSession { session_id } => {
                self.host.close_session(session_id, true).await?;
                Ok(serde_json::Value::Null)
            }
            RpcRequest::ForkSession { session_id } => Ok(serde_json::to_value(
                self.host.fork_session(session_id).await?,
            )?),
            RpcRequest::RenameSession { session_id, title } => Ok(serde_json::to_value(
                self.host.rename_session(session_id, title).await?,
            )?),
            RpcRequest::DeleteSession { session_id } => Ok(serde_json::to_value(
                self.host.delete_session(session_id).await?,
            )?),
            RpcRequest::CreateSession {
                workspace,
                model,
                reasoning,
            } => Ok(serde_json::to_value(
                self.host
                    .create_session(workspace, model, reasoning, true)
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
                tracked,
            } => Ok(serde_json::to_value(
                self.host
                    .get_metadata(session_id, thread_id, tracked)
                    .await?,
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
            RpcRequest::GetToolInput { operation_id } => Ok(serde_json::to_value(
                self.host.get_tool_input(operation_id).await?,
            )?),
            RpcRequest::GetToolOutput { operation_id } => Ok(serde_json::to_value(
                self.host.get_tool_output(operation_id).await?,
            )?),
            RpcRequest::GetArtifact {
                artifact_id,
                offset,
                limit,
            } => Ok(serde_json::to_value(
                self.host
                    .get_artifact(artifact_id, offset.unwrap_or(0), limit.unwrap_or(16384))
                    .await?,
            )?),
            RpcRequest::GetUsage { session_id } => Ok(serde_json::to_value(
                self.host.get_usage(session_id).await?,
            )?),
            RpcRequest::ListModels {
                session_id,
                refresh,
            } => Ok(serde_json::to_value(
                self.host.list_models(session_id, refresh).await?,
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
            RpcRequest::BackgroundThread {
                session_id,
                thread_id,
            } => Ok(serde_json::to_value(
                self.host.background_thread(session_id, thread_id).await?,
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
            RpcRequest::GetStorageStats => {
                Ok(serde_json::to_value(self.host.get_storage_stats().await?)?)
            }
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
            RpcRequest::ListWorkspaceDir {
                workspace,
                rel_path,
            } => Ok(serde_json::to_value(
                workspace::list_workspace_dir(workspace, rel_path).await?,
            )?),
            RpcRequest::ReadWorkspaceFile {
                workspace,
                rel_path,
            } => Ok(serde_json::to_value(
                workspace::read_workspace_file(workspace, rel_path).await?,
            )?),
            RpcRequest::ListHostDirectories { path } => Ok(serde_json::to_value(
                workspace::list_host_directories(path, self.host.default_workspace.clone()).await?,
            )?),
            RpcRequest::ListMemories { workspace } => Ok(serde_json::to_value(
                self.host.list_memories(workspace).await?,
            )?),
            RpcRequest::CreateMemory {
                scope,
                directory,
                content,
                pinned,
                enabled,
                active_workspace,
            } => Ok(serde_json::to_value(
                self.host
                    .create_memory(scope, directory, content, pinned, enabled, active_workspace)
                    .await?,
            )?),
            RpcRequest::UpdateMemory {
                id,
                content,
                active_workspace,
            } => Ok(serde_json::to_value(
                self.host
                    .update_memory(id, content, active_workspace)
                    .await?,
            )?),
            RpcRequest::SetMemoryPinned {
                id,
                pinned,
                active_workspace,
            } => Ok(serde_json::to_value(
                self.host
                    .set_memory_pinned(id, pinned, active_workspace)
                    .await?,
            )?),
            RpcRequest::SetMemoryEnabled {
                id,
                enabled,
                active_workspace,
            } => Ok(serde_json::to_value(
                self.host
                    .set_memory_enabled(id, enabled, active_workspace)
                    .await?,
            )?),
            RpcRequest::MoveMemoryScope {
                id,
                scope,
                directory,
                active_workspace,
            } => Ok(serde_json::to_value(
                self.host
                    .move_memory_scope(id, scope, directory, active_workspace)
                    .await?,
            )?),
            RpcRequest::DeleteMemory {
                id,
                active_workspace,
            } => Ok(serde_json::to_value(
                self.host.delete_memory(id, active_workspace).await?,
            )?),
            RpcRequest::ListMcpServers {
                workspace,
                session_id,
            } => Ok(serde_json::to_value(
                self.host.list_mcp_servers(workspace, session_id).await?,
            )?),
            RpcRequest::SaveMcpServer {
                input,
                workspace,
                session_id,
            } => {
                let parsed: SaveMcpServerInput =
                    serde_json::from_value(input).context("invalid save MCP server payload")?;
                Ok(serde_json::to_value(
                    self.host
                        .save_mcp_server(parsed, workspace, session_id)
                        .await?,
                )?)
            }
            RpcRequest::RemoveMcpServer {
                name,
                scope,
                workspace,
                session_id,
            } => Ok(serde_json::to_value(
                self.host
                    .remove_mcp_server(name, scope, workspace, session_id)
                    .await?,
            )?),
            RpcRequest::ReloadMcpServers {
                server_name,
                workspace,
                session_id,
            } => Ok(serde_json::to_value(
                self.host
                    .reload_mcp_servers(server_name, workspace, session_id)
                    .await?,
            )?),
            RpcRequest::ListLspServers {
                workspace,
                session_id,
            } => Ok(serde_json::to_value(
                self.host.list_lsp_servers(workspace, session_id).await?,
            )?),
            RpcRequest::SaveLspServer {
                input,
                workspace,
                session_id,
            } => {
                let parsed: SaveLspServerInput =
                    serde_json::from_value(input).context("invalid save LSP server payload")?;
                Ok(serde_json::to_value(
                    self.host
                        .save_lsp_server(parsed, workspace, session_id)
                        .await?,
                )?)
            }
            RpcRequest::RemoveLspServer {
                name,
                scope,
                workspace,
                session_id,
            } => Ok(serde_json::to_value(
                self.host
                    .remove_lsp_server(name, scope, workspace, session_id)
                    .await?,
            )?),
            RpcRequest::ReloadLspServers {
                server_name,
                workspace,
                session_id,
            } => Ok(serde_json::to_value(
                self.host
                    .reload_lsp_servers(server_name, workspace, session_id)
                    .await?,
            )?),
            RpcRequest::ReadConfigFile { path, workspace } => Ok(serde_json::to_value(
                self.host.read_config_file(path, workspace).await?,
            )?),
            RpcRequest::WriteConfigFile {
                path,
                content,
                workspace,
                reload_server,
                session_id,
            } => Ok(serde_json::to_value(
                self.host
                    .write_config_file(path, content, workspace, reload_server, session_id)
                    .await?,
            )?),
            RpcRequest::ProviderAuthStatus => {
                Ok(serde_json::to_value(self.host.provider_auth_status())?)
            }
            RpcRequest::ProviderStartLogin { provider } => Ok(serde_json::to_value(
                self.host.provider_start_login(provider, false).await?,
            )?),
            RpcRequest::ProviderCancelLogin => {
                self.host.provider_cancel_login().await?;
                Ok(serde_json::Value::Null)
            }
            RpcRequest::ProviderSetApiKey {
                provider,
                api_key,
                base_url,
            } => Ok(serde_json::to_value(
                self.host
                    .provider_set_api_key(provider, api_key, base_url)
                    .await?,
            )?),
            RpcRequest::ProviderLogout { provider } => Ok(serde_json::to_value(
                self.host.provider_logout(provider).await?,
            )?),
            RpcRequest::ProviderSetDefault { provider } => Ok(serde_json::to_value(
                self.host.provider_set_default(provider).await?,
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

    async fn handle_stream(
        &self,
        _peer: PeerContext,
        req: StreamOpenRequest,
        mut send: SendStream,
        mut recv: RecvStream,
    ) {
        let StreamOpenRequest::PtyAttach {
            id,
            workspace,
            cols,
            rows,
        } = req;
        let pty = Arc::clone(&self.pty);
        let ws = if workspace.trim().is_empty() {
            self.host.default_workspace.to_string_lossy().into_owned()
        } else {
            workspace
        };
        let spawned =
            tokio::task::spawn_blocking(move || pty.spawn_channel(id, &ws, cols, rows)).await;
        let (dto, mut pty_rx) = match spawned {
            Ok(Ok(pair)) => pair,
            Ok(Err(err)) => {
                let _ = write_frame(
                    &mut send,
                    &StreamOpenResponse::Err {
                        message: format!("{err:#}"),
                    },
                )
                .await;
                let _ = send.finish();
                return;
            }
            Err(err) => {
                let _ = write_frame(
                    &mut send,
                    &StreamOpenResponse::Err {
                        message: format!("pty spawn task panicked: {err}"),
                    },
                )
                .await;
                let _ = send.finish();
                return;
            }
        };

        let pty_id = dto.id.clone();
        if write_frame(
            &mut send,
            &StreamOpenResponse::Ok {
                id: dto.id,
                shell: dto.shell,
            },
        )
        .await
        .is_err()
        {
            let pty = Arc::clone(&self.pty);
            let kill_id = pty_id.clone();
            let _ = tokio::task::spawn_blocking(move || pty.kill(&kill_id)).await;
            return;
        }

        let pty_in = Arc::clone(&self.pty);
        let in_id = pty_id.clone();
        let reader_fut = async move {
            while let Ok(Some(frame)) = read_pty_client_frame(&mut recv).await {
                match frame {
                    PtyClientFrame::Data(bytes) => {
                        let pty = Arc::clone(&pty_in);
                        let id = in_id.clone();
                        let res =
                            tokio::task::spawn_blocking(move || pty.write_bytes(&id, &bytes)).await;
                        if !matches!(res, Ok(Ok(()))) {
                            break;
                        }
                    }
                    PtyClientFrame::Resize { cols, rows } => {
                        let pty = Arc::clone(&pty_in);
                        let id = in_id.clone();
                        let _ =
                            tokio::task::spawn_blocking(move || pty.resize(&id, cols, rows)).await;
                    }
                    PtyClientFrame::Kill => {
                        let pty = Arc::clone(&pty_in);
                        let id = in_id.clone();
                        let _ = tokio::task::spawn_blocking(move || pty.kill(&id)).await;
                        break;
                    }
                }
            }
        };

        let writer_fut = async move {
            while let Some(ev) = pty_rx.recv().await {
                match ev {
                    PtyEvent::Output(bytes) => {
                        if write_pty_server_frame(&mut send, &PtyServerFrame::Data(bytes))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    PtyEvent::Exit(code) => {
                        let _ =
                            write_pty_server_frame(&mut send, &PtyServerFrame::Exit(code)).await;
                        break;
                    }
                }
            }
            let _ = send.finish();
        };

        tokio::select! {
            _ = reader_fut => {}
            _ = writer_fut => {}
        }

        let pty = Arc::clone(&self.pty);
        let _ = tokio::task::spawn_blocking(move || pty.kill(&pty_id)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::dto::{
        BootstrapDto, HostDirListingDto, LspSnapshotDto, McpSnapshotDto, WorkspaceDirEntryDto,
        WorkspaceFileDto,
    };
    use bob_p2p::{P2pClient, P2pServer, PairingTicket, RemotePaths, ServerConfig};
    use bob_rpc::MachineInfo;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("bob-e2e-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn daemon_host_p2p_e2e_rpc_pty_and_revocation() {
        let dir = TempDir::new();
        let host_dir = dir.path().join("host-remote");
        let client_dir = dir.path().join("client-remote");
        let workspace_dir = dir.path().join("workspace");
        std::fs::create_dir_all(&workspace_dir).unwrap();
        std::fs::write(workspace_dir.join("hello.txt"), "hello from remote host\n").unwrap();
        let db_path = dir.path().join("sessions.sqlite");

        let host_paths = RemotePaths::in_dir(host_dir);
        let client_paths = RemotePaths::in_dir(client_dir);
        let host_secret = host_paths.load_or_create_identity().unwrap();
        let machine_id = host_secret.public().to_string();

        let daemon = Arc::new(DaemonHost::new(
            db_path,
            workspace_dir.clone(),
            machine_id.clone(),
            "test-host".into(),
        ));
        let server = Arc::new(
            P2pServer::bind(
                ServerConfig {
                    paths: host_paths,
                    machine_name: "test-host".into(),
                    use_n0_network: false,
                },
                daemon.clone(),
            )
            .await
            .unwrap(),
        );
        let client = P2pClient::bind(client_paths, false).await.unwrap();

        // 1. Pair using bobpair://v2 ticket URL roundtrip.
        let (ticket, _pair_rx) = server.start_pairing(Duration::from_secs(30)).await;
        let url = ticket.to_url();
        let parsed = PairingTicket::from_url(&url).unwrap();
        let paired = client.pair(&parsed, "e2e-cli").await.unwrap();
        assert_eq!(paired.name, "test-host");
        assert_eq!(paired.endpoint_id, machine_id);

        // 2. Connect authenticated QUIC session and exercise machine/workspace/host RPCs.
        let sess = client.connect_machine(&paired).await.unwrap();

        let info: MachineInfo =
            serde_json::from_value(sess.call(RpcRequest::GetMachineInfo).await.unwrap()).unwrap();
        assert_eq!(info.machine_name, "test-host");
        assert_eq!(info.machine_id, machine_id);

        let ping = sess.call(RpcRequest::Ping).await.unwrap();
        assert_eq!(ping.get("pong").and_then(|v| v.as_bool()), Some(true));

        let bootstrap: BootstrapDto =
            serde_json::from_value(sess.call(RpcRequest::GetBootstrap).await.unwrap()).unwrap();
        assert_eq!(
            bootstrap.default_workspace,
            workspace_dir.to_string_lossy().as_ref()
        );

        let listing: HostDirListingDto = serde_json::from_value(
            sess.call(RpcRequest::ListHostDirectories {
                path: Some(workspace_dir.to_string_lossy().into_owned()),
            })
            .await
            .unwrap(),
        )
        .unwrap();
        assert!(listing.path.ends_with("workspace"));

        let dir_entries: Vec<WorkspaceDirEntryDto> = serde_json::from_value(
            sess.call(RpcRequest::ListWorkspaceDir {
                workspace: workspace_dir.to_string_lossy().into_owned(),
                rel_path: None,
            })
            .await
            .unwrap(),
        )
        .unwrap();
        assert!(dir_entries.iter().any(|e| e.name == "hello.txt"));

        let file: WorkspaceFileDto = serde_json::from_value(
            sess.call(RpcRequest::ReadWorkspaceFile {
                workspace: workspace_dir.to_string_lossy().into_owned(),
                rel_path: "hello.txt".into(),
            })
            .await
            .unwrap(),
        )
        .unwrap();
        assert_eq!(file.content, "hello from remote host\n");

        let mcp: McpSnapshotDto = serde_json::from_value(
            sess.call(RpcRequest::ListMcpServers {
                workspace: Some(workspace_dir.to_string_lossy().into_owned()),
                session_id: None,
            })
            .await
            .unwrap(),
        )
        .unwrap();
        assert!(!mcp.has_live_session);

        let lsp: LspSnapshotDto = serde_json::from_value(
            sess.call(RpcRequest::ListLspServers {
                workspace: Some(workspace_dir.to_string_lossy().into_owned()),
                session_id: None,
            })
            .await
            .unwrap(),
        )
        .unwrap();
        assert!(!lsp.has_live_session);

        let stats: crate::kernel::Stats = serde_json::from_value(
            sess.call(RpcRequest::GetStats { days: Some(7) })
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(stats.requests, 0);

        // 3. Exercise real binary PTY streaming over bob/stream/v1 (Unix; hosted Windows CI ConPTY is flaky).
        #[cfg(unix)]
        {
            let (pty_handle, mut pty_rx) = sess
                .open_pty(
                    "e2e-pty".into(),
                    workspace_dir.to_string_lossy().into_owned(),
                    80,
                    24,
                )
                .await
                .unwrap();
            pty_handle
                .write(b"echo BOB_E2E_PTY_MARKER\nexit 0\n".to_vec())
                .await
                .unwrap();

            let mut output = String::new();
            let saw_marker = tokio::time::timeout(Duration::from_secs(10), async {
                while let Some(frame) = pty_rx.recv().await {
                    match frame {
                        PtyServerFrame::Data(bytes) => {
                            output.push_str(&String::from_utf8_lossy(&bytes));
                            if output.contains("BOB_E2E_PTY_MARKER") {
                                return true;
                            }
                        }
                        PtyServerFrame::Exit(_) => break,
                    }
                }
                output.contains("BOB_E2E_PTY_MARKER")
            })
            .await
            .unwrap();
            assert!(
                saw_marker,
                "remote PTY did not echo marker; got: {output:?}"
            );
            drop(pty_handle);
        }

        // 4. Revoke device and verify active QUIC connection disconnects immediately.
        server.revoke_device("e2e-cli").unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            sess.call(RpcRequest::Ping).await.is_err(),
            "revoked device should be disconnected immediately"
        );

        client.close().await;
        server.shutdown().await;
        daemon.shutdown().await;
    }
}
