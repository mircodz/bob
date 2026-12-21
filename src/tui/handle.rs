use anyhow::{bail, Context, Result};
use bob::host::dto::{
    LiveSnapshotDto, LspServerHealthDto, LspSnapshotDto, LspStatusEventDto, McpSnapshotDto,
    MemorySnapshotDto, OpenedSessionDto, ReadonlyTickDto,
};
use bob::kernel::{
    ApprovalOptions, ArtifactId, Command, CommandId, ContextSnapshot, Diagnosis, Handle, JobId,
    JobSummary, LiveSnapshot, MetadataSnapshot, ModelCapabilities, ModelCatalogEntry, ModelInfo,
    OperationId, PermissionMode, QueuedInput, Receipt, SessionId, SessionSnapshot, Stats, TextPage,
    ThreadId, UsageSnapshot, View,
};
use bob_p2p::{P2pClient, P2pSession};
use bob_rpc::{ImageAttachmentInput, RpcEvent, RpcRequest};
use serde::de::DeserializeOwned;
use std::sync::Arc;
use tokio::sync::{broadcast, watch, Mutex, RwLock};
use tokio::task::JoinHandle;

/// Unified session handle for the TUI, backed either by an in-process kernel
/// `Handle` (local mode) or an authenticated `bob_p2p::P2pSession` (remote mode).
#[derive(Clone)]
pub(super) enum TuiHandle {
    Local(Handle),
    Remote(RemoteHandle),
}

impl From<Handle> for TuiHandle {
    fn from(handle: Handle) -> Self {
        Self::Local(handle)
    }
}

#[derive(Clone)]
pub(super) struct RemoteHandle {
    inner: Arc<RemoteHandleInner>,
}

struct RemoteHandleInner {
    client: Arc<P2pClient>,
    session: Arc<P2pSession>,
    machine_name: String,
    active_session: Arc<RwLock<SessionId>>,
    active_thread: Arc<RwLock<ThreadId>>,
    remote_lsp: Arc<std::sync::RwLock<Vec<LspServerHealthDto>>>,
    live_tx: watch::Sender<Arc<LiveSnapshot>>,
    live_rx: watch::Receiver<Arc<LiveSnapshot>>,
    event_task: Mutex<Option<JoinHandle<()>>>,
}

impl RemoteHandle {
    pub(super) fn new(
        client: Arc<P2pClient>,
        session: Arc<P2pSession>,
        machine_name: String,
        initial_session: SessionId,
        initial_thread: ThreadId,
        initial_sequence: i64,
    ) -> Self {
        let initial_snapshot = Arc::new(LiveSnapshot {
            instance: format!("remote:{}", session.remote_id()),
            revision: 0,
            sequence: initial_sequence,
            attempts: Vec::new(),
            error: None,
        });
        let (live_tx, live_rx) = watch::channel(initial_snapshot);
        let active_session = Arc::new(RwLock::new(initial_session));
        let active_thread = Arc::new(RwLock::new(initial_thread));
        let remote_lsp = Arc::new(std::sync::RwLock::new(Vec::new()));

        let mut events_rx = session.subscribe_events();
        let active_sid = Arc::clone(&active_session);
        let lsp_slot = Arc::clone(&remote_lsp);
        let tx = live_tx.clone();
        let event_task = tokio::spawn(async move {
            loop {
                match events_rx.recv().await {
                    Ok(RpcEvent::Live(val)) => {
                        if let Ok(dto) = serde_json::from_value::<LiveSnapshotDto>(val) {
                            let current = active_sid.read().await.0.clone();
                            if dto.session_id == current {
                                let _ = tx.send(Arc::new(dto.into_live_snapshot()));
                            }
                        }
                    }
                    Ok(RpcEvent::ReadonlyTick(val)) => {
                        if let Ok(dto) = serde_json::from_value::<ReadonlyTickDto>(val) {
                            let current = active_sid.read().await.0.clone();
                            if dto.session_id == current {
                                let mut next = (*tx.borrow()).as_ref().clone();
                                if dto.sequence > next.sequence {
                                    next.sequence = dto.sequence;
                                    next.revision = next.revision.wrapping_add(1);
                                    let _ = tx.send(Arc::new(next));
                                }
                            }
                        }
                    }
                    Ok(RpcEvent::LspStatus(val)) => {
                        if let Ok(dto) = serde_json::from_value::<LspStatusEventDto>(val) {
                            let current = active_sid.read().await.0.clone();
                            if dto.session_id == current {
                                if let Ok(mut guard) = lsp_slot.write() {
                                    *guard = dto.servers;
                                }
                                let mut next = (*tx.borrow()).as_ref().clone();
                                next.revision = next.revision.wrapping_add(1);
                                let _ = tx.send(Arc::new(next));
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => {
                        let mut next = (*tx.borrow()).as_ref().clone();
                        next.error = Some("Remote connection closed".into());
                        next.revision = next.revision.wrapping_add(1);
                        let _ = tx.send(Arc::new(next));
                        break;
                    }
                }
            }
        });

        Self {
            inner: Arc::new(RemoteHandleInner {
                client,
                session,
                machine_name,
                active_session,
                active_thread,
                remote_lsp,
                live_tx,
                live_rx,
                event_task: Mutex::new(Some(event_task)),
            }),
        }
    }

    pub(super) fn machine_name(&self) -> &str {
        &self.inner.machine_name
    }

    async fn session_id_str(&self) -> String {
        self.inner.active_session.read().await.0.clone()
    }

    async fn thread_id_str(&self) -> String {
        self.inner.active_thread.read().await.0.clone()
    }

    async fn call<T: DeserializeOwned>(&self, req: RpcRequest) -> Result<T> {
        let value = self.inner.session.call(req).await?;
        serde_json::from_value(value).context("decode remote RPC response")
    }

    async fn call_raw(&self, req: RpcRequest) -> Result<serde_json::Value> {
        self.inner.session.call(req).await
    }

    fn bump_sequence(&self, sequence: i64) {
        let mut next = (*self.inner.live_tx.borrow()).as_ref().clone();
        if sequence > next.sequence {
            next.sequence = sequence;
            next.revision = next.revision.wrapping_add(1);
            let _ = self.inner.live_tx.send(Arc::new(next));
        }
    }
}

impl TuiHandle {
    pub(super) fn is_remote(&self) -> bool {
        matches!(self, Self::Remote(_))
    }

    pub(super) fn remote_lsp_statuses(&self) -> Vec<LspServerHealthDto> {
        match self {
            Self::Local(_) => Vec::new(),
            Self::Remote(remote) => remote
                .inner
                .remote_lsp
                .read()
                .map(|guard| guard.clone())
                .unwrap_or_default(),
        }
    }

    pub(super) fn subscribe(&self) -> watch::Receiver<Arc<LiveSnapshot>> {
        match self {
            Self::Local(handle) => handle.subscribe(),
            Self::Remote(remote) => remote.inner.live_rx.clone(),
        }
    }

    pub(super) async fn view(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<View> {
        match self {
            Self::Local(handle) => handle.view(thread, before, limit).await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                let tid = match thread {
                    Some(t) => t.0,
                    None => remote.thread_id_str().await,
                };
                remote
                    .call(RpcRequest::GetView {
                        session_id: Some(sid),
                        thread_id: tid,
                        before,
                        after: None,
                        around: None,
                        limit: Some(limit),
                    })
                    .await
            }
        }
    }

    pub(super) async fn transcript(
        &self,
        thread: Option<ThreadId>,
        before: Option<i64>,
        limit: usize,
    ) -> Result<View> {
        match self {
            Self::Local(handle) => handle.transcript(thread, before, limit).await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                let tid = match thread {
                    Some(t) => t.0,
                    None => remote.thread_id_str().await,
                };
                remote
                    .call(RpcRequest::GetView {
                        session_id: Some(sid),
                        thread_id: tid,
                        before,
                        after: None,
                        around: None,
                        limit: Some(limit),
                    })
                    .await
            }
        }
    }

    pub(super) async fn transcript_after(
        &self,
        thread: Option<ThreadId>,
        after: i64,
        limit: usize,
    ) -> Result<View> {
        match self {
            Self::Local(handle) => handle.transcript_after(thread, after, limit).await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                let tid = match thread {
                    Some(t) => t.0,
                    None => remote.thread_id_str().await,
                };
                remote
                    .call(RpcRequest::GetView {
                        session_id: Some(sid),
                        thread_id: tid,
                        before: None,
                        after: Some(after),
                        around: None,
                        limit: Some(limit),
                    })
                    .await
            }
        }
    }

    pub(super) async fn metadata_snapshot(
        &self,
        session: SessionId,
        thread: ThreadId,
        tracked: Vec<CommandId>,
    ) -> Result<MetadataSnapshot> {
        match self {
            Self::Local(handle) => handle.metadata_snapshot(session, thread, tracked).await,
            Self::Remote(remote) => {
                let tracked_strs = if tracked.is_empty() {
                    None
                } else {
                    Some(tracked.into_iter().map(|s| s.0).collect())
                };
                let snapshot: Option<MetadataSnapshot> = remote
                    .call(RpcRequest::GetMetadata {
                        session_id: Some(session.0),
                        thread_id: thread.0,
                        tracked: tracked_strs,
                    })
                    .await?;
                snapshot.context("Remote session metadata is unavailable")
            }
        }
    }

    pub(super) async fn approval_options(
        &self,
        operation: OperationId,
        revision: i64,
    ) -> Result<ApprovalOptions> {
        match self {
            Self::Local(handle) => handle.approval_options(operation, revision).await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                remote
                    .call(RpcRequest::GetApprovalOptions {
                        session_id: Some(sid),
                        operation_id: operation.0,
                        revision,
                    })
                    .await
            }
        }
    }

    pub(super) async fn command(&self, command: Command) -> Result<Receipt> {
        match self {
            Self::Local(handle) => handle.command(command).await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                let req = match command {
                    Command::Submit { thread, text, .. } => RpcRequest::SubmitMessage {
                        session_id: Some(sid),
                        thread_id: thread.0,
                        text,
                        steer: false,
                        attachments: None,
                    },
                    Command::SubmitWithAttachments {
                        thread,
                        text,
                        attachments,
                        ..
                    } => RpcRequest::SubmitMessage {
                        session_id: Some(sid),
                        thread_id: thread.0,
                        text,
                        steer: false,
                        attachments: Some(
                            attachments
                                .into_iter()
                                .map(|a| ImageAttachmentInput {
                                    media_type: a.media_type,
                                    filename: a.filename,
                                    data_base64: a.data_base64,
                                })
                                .collect(),
                        ),
                    },
                    Command::Steer { thread, text, .. } => RpcRequest::SubmitMessage {
                        session_id: Some(sid),
                        thread_id: thread.0,
                        text,
                        steer: true,
                        attachments: None,
                    },
                    Command::SteerWithAttachments {
                        thread,
                        text,
                        attachments,
                        ..
                    } => RpcRequest::SubmitMessage {
                        session_id: Some(sid),
                        thread_id: thread.0,
                        text,
                        steer: true,
                        attachments: Some(
                            attachments
                                .into_iter()
                                .map(|a| ImageAttachmentInput {
                                    media_type: a.media_type,
                                    filename: a.filename,
                                    data_base64: a.data_base64,
                                })
                                .collect(),
                        ),
                    },
                    Command::StopThread { thread, .. } => RpcRequest::StopThread {
                        session_id: Some(sid),
                        thread_id: thread.0,
                    },
                    Command::Resume { thread, .. } => RpcRequest::ResumeThread {
                        session_id: Some(sid),
                        thread_id: thread.0,
                    },
                    Command::ClearContext { thread, .. } => RpcRequest::ClearThread {
                        session_id: Some(sid),
                        thread_id: thread.0,
                    },
                    Command::Compact { thread, .. } => RpcRequest::CompactThread {
                        session_id: Some(sid),
                        thread_id: thread.0,
                    },
                    Command::Unwind { thread, .. } => RpcRequest::UnwindThread {
                        session_id: Some(sid),
                        thread_id: thread.0,
                    },
                    Command::Decide {
                        operation,
                        revision,
                        approve,
                        ..
                    } => RpcRequest::DecideApproval {
                        session_id: Some(sid),
                        operation_id: operation.0,
                        revision,
                        approve,
                        grant: None,
                    },
                    Command::DecideWithGrant {
                        operation,
                        revision,
                        approve,
                        grant,
                        ..
                    } => RpcRequest::DecideApproval {
                        session_id: Some(sid),
                        operation_id: operation.0,
                        revision,
                        approve,
                        grant: grant.map(serde_json::to_value).transpose()?,
                    },
                    Command::AnswerQuestion {
                        operation,
                        revision,
                        answer,
                        ..
                    } => RpcRequest::AnswerQuestion {
                        session_id: Some(sid),
                        operation_id: operation.0,
                        revision,
                        answer,
                    },
                    Command::DecidePlan {
                        operation,
                        revision,
                        approve,
                        feedback,
                        ..
                    } => RpcRequest::DecidePlan {
                        session_id: Some(sid),
                        operation_id: operation.0,
                        revision,
                        approve,
                        feedback,
                    },
                    Command::SetPolicy {
                        session, policy, ..
                    } => RpcRequest::SetYolo {
                        session_id: Some(session.0),
                        enabled: policy.yolo,
                    },
                    Command::SetPermissions {
                        session,
                        permissions,
                        ..
                    } => {
                        let mode = match permissions.mode {
                            PermissionMode::Normal => "normal",
                            PermissionMode::AutoAccept => "auto_accept",
                            PermissionMode::Plan => "plan",
                        };
                        RpcRequest::SetPermissionMode {
                            session_id: Some(session.0),
                            mode: mode.into(),
                        }
                    }
                    Command::UpdateProfile {
                        thread, profile, ..
                    } => RpcRequest::SetModel {
                        session_id: Some(sid),
                        thread_id: thread.0,
                        model: profile.model,
                        reasoning: Some(profile.reasoning.label().into()),
                    },
                    Command::StopJob { job, .. } => RpcRequest::StopJob {
                        session_id: Some(sid),
                        job_id: job.0,
                    },
                    Command::Background { thread, .. } => RpcRequest::BackgroundThread {
                        session_id: Some(sid),
                        thread_id: thread.0,
                    },
                    Command::RecallSubmission { submission, .. } => RpcRequest::RecallSubmission {
                        session_id: Some(sid),
                        thread_id: None,
                        submission_id: submission.0,
                    },
                    Command::SteerSubmission { submission, .. } => RpcRequest::SteerSubmission {
                        session_id: Some(sid),
                        thread_id: None,
                        submission_id: submission.0,
                    },
                    _ => bail!("This command is not supported on a remote session yet"),
                };
                let receipt: Receipt = remote.call(req).await?;
                remote.bump_sequence(receipt.sequence);
                Ok(receipt)
            }
        }
    }

    pub(super) async fn tool_input(&self, operation: OperationId) -> Result<serde_json::Value> {
        match self {
            Self::Local(handle) => handle.tool_input(operation).await,
            Self::Remote(remote) => {
                remote
                    .call(RpcRequest::GetToolInput {
                        operation_id: operation.0,
                    })
                    .await
            }
        }
    }

    pub(super) async fn tool_output(
        &self,
        operation: OperationId,
        offset: usize,
        limit: usize,
    ) -> Result<TextPage> {
        match self {
            Self::Local(handle) => handle.tool_output(operation, offset, limit).await,
            Self::Remote(remote) => {
                let text: String = remote
                    .call(RpcRequest::GetToolOutput {
                        operation_id: operation.0,
                    })
                    .await?;
                Ok(slice_text_page(&text, offset, limit))
            }
        }
    }

    pub(super) async fn entry_text(
        &self,
        thread: ThreadId,
        sequence: i64,
        offset: usize,
        limit: usize,
    ) -> Result<TextPage> {
        match self {
            Self::Local(handle) => handle.entry_text(thread, sequence, offset, limit).await,
            Self::Remote(remote) => {
                let text: String = remote
                    .call(RpcRequest::GetEntryText {
                        thread_id: thread.0,
                        sequence,
                    })
                    .await?;
                Ok(slice_text_page(&text, offset, limit))
            }
        }
    }

    pub(super) async fn job_output(
        &self,
        job: JobId,
        offset: usize,
        limit: usize,
    ) -> Result<TextPage> {
        match self {
            Self::Local(handle) => handle.job_output(job, offset, limit).await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                let text: String = remote
                    .call(RpcRequest::GetJobOutput {
                        session_id: Some(sid),
                        job_id: job.0,
                    })
                    .await?;
                Ok(slice_text_page(&text, offset, limit))
            }
        }
    }

    pub(super) async fn artifact(
        &self,
        id: ArtifactId,
        offset: usize,
        limit: usize,
    ) -> Result<String> {
        match self {
            Self::Local(handle) => handle.artifact(id, offset, limit).await,
            Self::Remote(remote) => {
                remote
                    .call(RpcRequest::GetArtifact {
                        artifact_id: id.0,
                        offset: Some(offset),
                        limit: Some(limit),
                    })
                    .await
            }
        }
    }

    pub(super) async fn session(&self, session: SessionId) -> Result<SessionSnapshot> {
        match self {
            Self::Local(handle) => handle.session(session).await,
            Self::Remote(remote) => {
                let thread = ThreadId(remote.thread_id_str().await);
                Ok(self
                    .metadata_snapshot(session, thread, Vec::new())
                    .await?
                    .session)
            }
        }
    }

    pub(super) async fn context(&self, thread: ThreadId) -> Result<ContextSnapshot> {
        match self {
            Self::Local(handle) => handle.context(thread).await,
            Self::Remote(remote) => {
                let session = SessionId(remote.session_id_str().await);
                Ok(self
                    .metadata_snapshot(session, thread, Vec::new())
                    .await?
                    .context)
            }
        }
    }

    pub(super) async fn jobs(&self, session: SessionId) -> Result<Vec<JobSummary>> {
        match self {
            Self::Local(handle) => handle.jobs(session).await,
            Self::Remote(remote) => {
                let thread = ThreadId(remote.thread_id_str().await);
                Ok(self
                    .metadata_snapshot(session, thread, Vec::new())
                    .await?
                    .jobs)
            }
        }
    }

    pub(super) async fn queue(&self, thread: ThreadId) -> Result<Vec<QueuedInput>> {
        match self {
            Self::Local(handle) => handle.queue(thread).await,
            Self::Remote(remote) => {
                let session = SessionId(remote.session_id_str().await);
                Ok(self
                    .metadata_snapshot(session, thread, Vec::new())
                    .await?
                    .queue
                    .pending)
            }
        }
    }

    pub(super) async fn usage(&self, session: SessionId) -> Result<UsageSnapshot> {
        match self {
            Self::Local(handle) => handle.usage(session).await,
            Self::Remote(remote) => {
                remote
                    .call(RpcRequest::GetUsage {
                        session_id: Some(session.0),
                    })
                    .await
            }
        }
    }

    pub(super) async fn usage_all(&self) -> Result<UsageSnapshot> {
        match self {
            Self::Local(handle) => handle.usage_all().await,
            Self::Remote(remote) => remote.call(RpcRequest::GetUsage { session_id: None }).await,
        }
    }

    pub(super) async fn diagnose(&self, session: SessionId) -> Result<Diagnosis> {
        match self {
            Self::Local(handle) => handle.diagnose(session).await,
            Self::Remote(remote) => {
                remote
                    .call(RpcRequest::GetDiagnose {
                        session_id: Some(session.0),
                    })
                    .await
            }
        }
    }

    pub(super) async fn stats(&self, days: Option<u32>) -> Result<Stats> {
        match self {
            Self::Local(_) => bail!("local stats read via SessionCatalog"),
            Self::Remote(remote) => remote.call(RpcRequest::GetStats { days }).await,
        }
    }

    pub(super) async fn refresh_models(&self) -> Result<Vec<ModelCatalogEntry>> {
        match self {
            Self::Local(handle) => handle.refresh_models().await,
            Self::Remote(remote) => {
                let sid = remote.session_id_str().await;
                let models: Vec<ModelInfo> = remote
                    .call(RpcRequest::ListModels {
                        session_id: Some(sid),
                        refresh: true,
                    })
                    .await?;
                Ok(models
                    .into_iter()
                    .map(|model| ModelCatalogEntry {
                        model,
                        capabilities: ModelCapabilities::default(),
                    })
                    .collect())
            }
        }
    }

    pub(super) async fn refresh_tools(&self) -> Result<usize> {
        match self {
            Self::Local(handle) => handle.refresh_tools().await,
            Self::Remote(_) => Ok(0),
        }
    }

    pub(super) async fn create_new_session(&self, current: &SessionSnapshot) -> Result<Receipt> {
        match self {
            Self::Local(handle) => bob::application::new_session(handle, current).await,
            Self::Remote(remote) => {
                let opened: OpenedSessionDto = remote
                    .call(RpcRequest::CreateSession {
                        workspace: current.workspace.clone(),
                        model: Some(current.profile.model.clone()),
                        reasoning: Some(current.profile.reasoning.label().into()),
                    })
                    .await?;
                *remote.inner.active_session.write().await = opened.session.id.clone();
                *remote.inner.active_thread.write().await = opened.session.thread.clone();
                remote.bump_sequence(opened.view.sequence);
                Ok(Receipt {
                    session: opened.session.id,
                    thread: opened.session.thread,
                    sequence: opened.view.sequence,
                    detail: "Created remote session".into(),
                })
            }
        }
    }

    pub(super) async fn fork_session(&self, session: &SessionId) -> Result<SessionSnapshot> {
        match self {
            Self::Local(handle) => {
                let db = handle.database_path().to_path_buf();
                let sid = session.clone();
                tokio::task::spawn_blocking(move || bob::kernel::fork_session(&db, &sid))
                    .await
                    .context("fork session task failed")?
            }
            Self::Remote(remote) => {
                let opened: OpenedSessionDto = remote
                    .call(RpcRequest::ForkSession {
                        session_id: session.0.clone(),
                    })
                    .await?;
                Ok(opened.session)
            }
        }
    }

    pub(super) async fn rename_session(&self, session: &SessionId, title: &str) -> Result<String> {
        match self {
            Self::Local(handle) => {
                let db = handle.database_path().to_path_buf();
                let sid = session.clone();
                let title = title.to_owned();
                tokio::task::spawn_blocking(move || bob::kernel::rename_session(&db, &sid, &title))
                    .await
                    .context("rename session task failed")?
            }
            Self::Remote(remote) => {
                remote
                    .call(RpcRequest::RenameSession {
                        session_id: session.0.clone(),
                        title: title.to_owned(),
                    })
                    .await
            }
        }
    }

    pub(super) async fn remote_memories(
        &self,
        workspace: Option<String>,
    ) -> Result<MemorySnapshotDto> {
        let Self::Remote(remote) = self else {
            bail!("not a remote handle");
        };
        remote.call(RpcRequest::ListMemories { workspace }).await
    }

    pub(super) async fn remote_mcp(
        &self,
        workspace: Option<String>,
        reload: Option<Option<String>>,
    ) -> Result<McpSnapshotDto> {
        let Self::Remote(remote) = self else {
            bail!("not a remote handle");
        };
        let sid = remote.session_id_str().await;
        match reload {
            Some(server_name) => {
                remote
                    .call(RpcRequest::ReloadMcpServers {
                        server_name,
                        workspace,
                        session_id: Some(sid),
                    })
                    .await
            }
            None => {
                remote
                    .call(RpcRequest::ListMcpServers {
                        workspace,
                        session_id: Some(sid),
                    })
                    .await
            }
        }
    }

    pub(super) async fn remote_lsp(
        &self,
        workspace: Option<String>,
        reload: Option<Option<String>>,
    ) -> Result<LspSnapshotDto> {
        let Self::Remote(remote) = self else {
            bail!("not a remote handle");
        };
        let sid = remote.session_id_str().await;
        match reload {
            Some(server_name) => {
                remote
                    .call(RpcRequest::ReloadLspServers {
                        server_name,
                        workspace,
                        session_id: Some(sid),
                    })
                    .await
            }
            None => {
                remote
                    .call(RpcRequest::ListLspServers {
                        workspace,
                        session_id: Some(sid),
                    })
                    .await
            }
        }
    }

    pub(super) async fn remote_git_branch(&self, workspace: &str) -> Option<String> {
        let Self::Remote(remote) = self else {
            return None;
        };
        let val = remote
            .call_raw(RpcRequest::GetGitStatus {
                workspace: workspace.to_owned(),
            })
            .await
            .ok()?;
        let is_repo = val
            .get("is_repo")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        if !is_repo {
            return None;
        }
        val.get("branch")
            .and_then(serde_json::Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    }

    pub(super) async fn remote_workspace_files(&self, workspace: &str) -> Vec<String> {
        let Self::Remote(remote) = self else {
            return Vec::new();
        };
        remote
            .call(RpcRequest::ListWorkspaceFiles {
                workspace: workspace.to_owned(),
                query: String::new(),
            })
            .await
            .unwrap_or_default()
    }

    pub(super) async fn shutdown(&self) -> Result<()> {
        match self {
            Self::Local(handle) => handle.shutdown().await,
            Self::Remote(remote) => {
                if let Some(task) = remote.inner.event_task.lock().await.take() {
                    task.abort();
                }
                remote.inner.session.close();
                // Keep Arc<P2pClient> alive until session finishes closing cleanly; endpoint closes on drop.
                let _ = &remote.inner.client;
                Ok(())
            }
        }
    }
}

fn slice_text_page(full: &str, offset: usize, limit: usize) -> TextPage {
    let total_bytes = full.len();
    if offset >= total_bytes || limit == 0 {
        return TextPage {
            text: String::new(),
            next_offset: None,
            total_bytes,
        };
    }
    let mut start = offset.min(total_bytes);
    while start < total_bytes && !full.is_char_boundary(start) {
        start += 1;
    }
    let mut end = start.saturating_add(limit).min(total_bytes);
    while end > start && !full.is_char_boundary(end) {
        end -= 1;
    }
    let next_offset = (end < total_bytes).then_some(end);
    TextPage {
        text: full[start..end].to_owned(),
        next_offset,
        total_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::slice_text_page;

    #[test]
    fn slice_text_page_respects_utf8_boundaries() {
        let text = "hello 🚀 world";
        let page1 = slice_text_page(text, 0, 8);
        assert_eq!(page1.text, "hello ");
        assert_eq!(page1.next_offset, Some(6));
        let page2 = slice_text_page(text, page1.next_offset.unwrap(), 8);
        assert_eq!(page2.text, "🚀 wor");
        assert!(page2.next_offset.is_some());
        let page3 = slice_text_page(text, page2.next_offset.unwrap(), 100);
        assert_eq!(page3.text, "ld");
        assert_eq!(page3.next_offset, None);
    }
}
