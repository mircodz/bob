mod prompts;
mod remote;
mod voice;

pub use bob::host::open_external_url;
pub use prompts::PromptCatalog;

use crate::dto::{
    ClipboardImageDto, ClipboardReadDto, ImageAttachmentInput, PtySpawnDto, SaveLspServerInput,
    SaveMcpServerInput,
};
use anyhow::{Context, Result};
use bob::host::{git, workspace, HostEvent, PtyEvent, PtyManager, SessionHost};
use bob::kernel::{PermissionGrant, PermissionMode};
use bob_p2p::{MachinePool, MachineStatusDto, PoolEvent, RemotePtyHandle};
use bob_rpc::{PtyServerFrame, RpcEvent, RpcRequest};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::{broadcast, Mutex};
use tokio::task::JoinHandle;

trait MainEmitter {
    fn emit_main<S: Serialize + Clone>(&self, event: &str, payload: S) -> tauri::Result<()>;
}

impl MainEmitter for AppHandle {
    fn emit_main<S: Serialize + Clone>(&self, event: &str, payload: S) -> tauri::Result<()> {
        self.emit_to(tauri::EventTarget::webview("main"), event, payload)
    }
}

#[derive(Clone, Debug, Serialize)]
struct PtyOutputEvent {
    id: String,
    data_base64: String,
}

#[derive(Clone, Debug, Serialize)]
struct PtyExitEvent {
    id: String,
    code: Option<u32>,
}

fn remote_host(host_id: Option<&str>) -> Option<&str> {
    host_id
        .map(str::trim)
        .filter(|id| !id.is_empty() && *id != "local")
}

fn attach_host_id(mut val: Value, host_id: &str) -> Value {
    if let Some(obj) = val.as_object_mut() {
        obj.insert("host_id".to_string(), Value::String(host_id.to_string()));
    }
    val
}

pub struct DesktopState {
    pub(crate) host: Arc<SessionHost>,
    pub(crate) pty: Arc<PtyManager>,
    machines: Arc<MachinePool>,
    remote_ptys: Arc<Mutex<HashMap<String, Arc<RemotePtyHandle>>>>,
    event_tasks: Mutex<Vec<tauri::async_runtime::JoinHandle<()>>>,
    #[cfg(any(target_os = "macos", windows))]
    voice_recorder: StdMutex<Option<(String, bob::voice::Recorder)>>,
    voice_installing: Arc<StdMutex<Option<String>>>,
    embedded_daemon: Mutex<Option<bob::daemon::EmbeddedDaemonHandle>>,
    pair_watcher: Mutex<Option<JoinHandle<()>>>,
}

impl DesktopState {
    pub fn new() -> Result<Self> {
        let explicit = std::env::var_os("BOB_DATABASE").map(PathBuf::from);
        let database = bob::storage::resolve_database(explicit.as_deref(), dirs::home_dir)?;
        let default_workspace = std::env::current_dir()
            .ok()
            .filter(|dir| dir.parent().is_some())
            .map(|dir| {
                let mut cur = dir.as_path();
                while let Some(parent) = cur.parent() {
                    if cur.join(".git").exists() {
                        return cur.to_path_buf();
                    }
                    cur = parent;
                }
                dir
            })
            .or_else(|| {
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .and_then(|p| p.parent())
                    .and_then(|p| p.parent())
                    .filter(|p| p.is_dir())
                    .map(Path::to_path_buf)
            })
            .or_else(dirs::home_dir)
            .unwrap_or_else(|| PathBuf::from("/"));
        let machines = Arc::new(MachinePool::default_client()?);
        Ok(Self {
            host: Arc::new(SessionHost::new(database, default_workspace, false)),
            pty: Arc::new(PtyManager::new()),
            machines,
            remote_ptys: Arc::new(Mutex::new(HashMap::new())),
            event_tasks: Mutex::new(Vec::new()),
            #[cfg(any(target_os = "macos", windows))]
            voice_recorder: StdMutex::new(None),
            voice_installing: Arc::new(StdMutex::new(None)),
            embedded_daemon: Mutex::new(None),
            pair_watcher: Mutex::new(None),
        })
    }

    /// Start background event bridges forwarding both local `SessionHost` events and
    /// remote `MachinePool` events to the Tauri webview.
    pub fn start_event_bridges(self: &Arc<Self>, app: AppHandle) {
        let mut local_rx = self.host.subscribe_events();
        let app_local = app.clone();
        let local_task = tauri::async_runtime::spawn(async move {
            loop {
                match local_rx.recv().await {
                    Ok(HostEvent::OpenBrowser {
                        session_id,
                        generation,
                        operation_id,
                        url,
                    }) => {
                        let _ = app_local.emit_main(
                            "bob:open-browser",
                            serde_json::json!({
                                "sessionId": session_id,
                                "generation": generation,
                                "operationId": operation_id,
                                "url": url,
                            }),
                        );
                    }
                    Ok(HostEvent::Live(dto)) => {
                        if let Ok(v) = serde_json::to_value(&dto) {
                            let _ = app_local.emit_main("bob:live", attach_host_id(v, "local"));
                        }
                    }
                    Ok(HostEvent::SessionStatus(dto)) => {
                        if let Ok(v) = serde_json::to_value(&dto) {
                            let _ = app_local
                                .emit_main("bob:session-status", attach_host_id(v, "local"));
                        }
                    }
                    Ok(HostEvent::ReadonlyTick(dto)) => {
                        if let Ok(v) = serde_json::to_value(&dto) {
                            let _ = app_local
                                .emit_main("bob:readonly-tick", attach_host_id(v, "local"));
                        }
                    }
                    Ok(HostEvent::LspStatus(dto)) => {
                        if let Ok(v) = serde_json::to_value(&dto) {
                            let _ =
                                app_local.emit_main("bob:lsp-status", attach_host_id(v, "local"));
                        }
                    }
                    Ok(HostEvent::ProviderAuth(dto)) => {
                        if let Ok(v) = serde_json::to_value(&dto) {
                            let _ = app_local
                                .emit_main("bob:provider-auth-event", attach_host_id(v, "local"));
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let mut pool_rx = self.machines.subscribe();
        let app_remote = app;
        let remote_task = tauri::async_runtime::spawn(async move {
            loop {
                match pool_rx.recv().await {
                    Ok(PoolEvent::MachineState(status)) => {
                        let _ = app_remote.emit_main("bob:machine-state", &status);
                    }
                    Ok(PoolEvent::Rpc { host_id, event }) => match event {
                        RpcEvent::Live(v) => {
                            let _ = app_remote.emit_main("bob:live", attach_host_id(v, &host_id));
                        }
                        RpcEvent::SessionStatus(v) => {
                            let _ = app_remote
                                .emit_main("bob:session-status", attach_host_id(v, &host_id));
                        }
                        RpcEvent::ReadonlyTick(v) => {
                            let _ = app_remote
                                .emit_main("bob:readonly-tick", attach_host_id(v, &host_id));
                        }
                        RpcEvent::LspStatus(v) => {
                            let _ =
                                app_remote.emit_main("bob:lsp-status", attach_host_id(v, &host_id));
                        }
                        RpcEvent::ProviderAuth(v) => {
                            let _ = app_remote
                                .emit_main("bob:provider-auth-event", attach_host_id(v, &host_id));
                        }
                        RpcEvent::MachineInfo(info) => {
                            let _ = app_remote.emit_main("bob:machine-info", &info);
                        }
                    },
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let state = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let mut guard = state.event_tasks.lock().await;
            guard.push(local_task);
            guard.push(remote_task);
        });
    }

    pub async fn shutdown(&self) {
        for task in self.event_tasks.lock().await.drain(..) {
            task.abort();
        }
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        {
            let drained: Vec<Arc<RemotePtyHandle>> = self
                .remote_ptys
                .lock()
                .await
                .drain()
                .map(|(_, h)| h)
                .collect();
            for handle in drained {
                handle.kill().await;
            }
        }
        self.machines.shutdown().await;
        if let Some(daemon) = self.embedded_daemon.lock().await.take() {
            daemon.stop().await;
        }
        let pty = Arc::clone(&self.pty);
        let _ = tokio::task::spawn_blocking(move || pty.kill_all()).await;
        #[cfg(any(target_os = "macos", windows))]
        {
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
        }
        self.host.shutdown(true).await;
    }

    // -----------------------------------------------------------------------
    // Multi-machine client management
    // -----------------------------------------------------------------------

    pub async fn list_machines(&self) -> Result<Vec<MachineStatusDto>> {
        self.machines.list_machines().await
    }

    pub async fn pair_machine(
        &self,
        ticket_uri: String,
        device_name: Option<String>,
    ) -> Result<MachineStatusDto> {
        self.machines.pair_machine(&ticket_uri, device_name).await
    }

    pub async fn connect_machine(&self, endpoint_id: String) -> Result<MachineStatusDto> {
        self.machines.connect_machine(&endpoint_id).await
    }

    pub async fn disconnect_machine(&self, endpoint_id: String) {
        self.machines.disconnect_machine(&endpoint_id).await;
    }

    pub async fn remove_machine(&self, endpoint_id: String) -> Result<bool> {
        self.machines.remove_machine(&endpoint_id).await
    }

    // -----------------------------------------------------------------------
    // Routed machine operations (local `SessionHost` or remote `MachinePool`)
    // -----------------------------------------------------------------------

    pub async fn bootstrap(&self, host_id: Option<String>) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self.machines.rpc(rid, RpcRequest::GetBootstrap).await;
        }
        Ok(serde_json::to_value(self.host.bootstrap(true).await?)?)
    }

    pub async fn list_sessions(
        &self,
        host_id: Option<String>,
        search: Option<String>,
        workspace: Option<String>,
        before: Option<i64>,
        limit: Option<usize>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ListSessions {
                        search,
                        workspace,
                        before,
                        limit,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .list_sessions(search, workspace, before, limit)
                .await?,
        )?)
    }

    pub async fn preview_session(
        &self,
        host_id: Option<String>,
        session_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::PreviewSession { session_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.preview_session(session_id).await?,
        )?)
    }

    pub async fn open_session(&self, host_id: Option<String>, session_id: String) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::OpenSession { session_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.open_session(session_id).await?,
        )?)
    }

    pub async fn close_session(&self, host_id: Option<String>, session_id: String) -> Result<()> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let _ = self
                .machines
                .rpc(rid, RpcRequest::CloseSession { session_id })
                .await?;
            return Ok(());
        }
        self.host.close_session(session_id, true).await
    }

    pub async fn fork_session(&self, host_id: Option<String>, session_id: String) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ForkSession { session_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.fork_session(session_id).await?,
        )?)
    }

    pub async fn rename_session(
        &self,
        host_id: Option<String>,
        session_id: String,
        title: String,
    ) -> Result<String> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let val = self
                .machines
                .rpc(rid, RpcRequest::RenameSession { session_id, title })
                .await?;
            return Ok(serde_json::from_value(val)?);
        }
        self.host.rename_session(session_id, title).await
    }

    pub async fn delete_session(
        &self,
        host_id: Option<String>,
        session_id: String,
    ) -> Result<bool> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let val = self
                .machines
                .rpc(rid, RpcRequest::DeleteSession { session_id })
                .await?;
            return Ok(serde_json::from_value(val).unwrap_or(true));
        }
        self.host.delete_session(session_id).await
    }

    pub async fn create_session(
        &self,
        host_id: Option<String>,
        workspace: String,
        model: Option<String>,
        reasoning: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::CreateSession {
                        workspace,
                        model,
                        reasoning,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .create_session(workspace, model, reasoning, false)
                .await?,
        )?)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn search_content(
        &self,
        host_id: Option<String>,
        query: String,
        workspace: Option<String>,
        session_id: Option<String>,
        thread_id: Option<String>,
        before_sequence: Option<i64>,
        limit: Option<usize>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SearchContent {
                        query,
                        workspace,
                        session_id,
                        thread_id,
                        before_sequence,
                        limit,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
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
        )?)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn get_view(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
        before: Option<i64>,
        after: Option<i64>,
        around: Option<i64>,
        limit: Option<usize>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::GetView {
                        session_id,
                        thread_id,
                        before,
                        after,
                        around,
                        limit,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .get_view(session_id, thread_id, before, after, around, limit)
                .await?,
        )?)
    }

    pub async fn get_metadata(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::GetMetadata {
                        session_id,
                        thread_id,
                        tracked: None,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_metadata(session_id, thread_id, None).await?,
        )?)
    }

    pub async fn get_thread_turns(
        &self,
        host_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetThreadTurns { thread_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_thread_turns(thread_id).await?,
        )?)
    }

    pub async fn get_entry_text(
        &self,
        host_id: Option<String>,
        thread_id: String,
        sequence: i64,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::GetEntryText {
                        thread_id,
                        sequence,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_entry_text(thread_id, sequence).await?,
        )?)
    }

    pub async fn get_tool_input(
        &self,
        host_id: Option<String>,
        operation_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetToolInput { operation_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_tool_input(operation_id).await?,
        )?)
    }

    pub async fn get_tool_output(
        &self,
        host_id: Option<String>,
        operation_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetToolOutput { operation_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_tool_output(operation_id).await?,
        )?)
    }

    pub async fn get_attachment(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        attachment_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::GetAttachment {
                        session_id,
                        attachment_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_attachment(session_id, attachment_id).await?,
        )?)
    }

    pub async fn get_approval_options(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::GetApprovalOptions {
                        session_id,
                        operation_id,
                        revision,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .get_approval_options(session_id, operation_id, revision)
                .await?,
        )?)
    }

    pub async fn submit_message(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
        text: String,
        steer: bool,
        attachments: Option<Vec<ImageAttachmentInput>>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SubmitMessage {
                        session_id,
                        thread_id,
                        text,
                        steer,
                        attachments,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .submit_message(session_id, thread_id, text, steer, attachments)
                .await?,
        )?)
    }

    pub async fn steer_submission(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        submission_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SteerSubmission {
                        session_id,
                        thread_id: None,
                        submission_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .steer_submission(session_id, submission_id)
                .await?,
        )?)
    }

    pub async fn recall_submission(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        submission_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::RecallSubmission {
                        session_id,
                        thread_id: None,
                        submission_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .recall_submission(session_id, submission_id)
                .await?,
        )?)
    }

    pub async fn stop_thread(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::StopThread {
                        session_id,
                        thread_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.stop_thread(session_id, thread_id).await?,
        )?)
    }

    pub async fn resume_thread(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ResumeThread {
                        session_id,
                        thread_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.resume_thread(session_id, thread_id).await?,
        )?)
    }

    pub async fn compact_thread(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::CompactThread {
                        session_id,
                        thread_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.compact_thread(session_id, thread_id).await?,
        )?)
    }

    pub async fn clear_thread(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ClearThread {
                        session_id,
                        thread_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.clear_thread(session_id, thread_id).await?,
        )?)
    }

    pub async fn unwind_thread(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::UnwindThread {
                        session_id,
                        thread_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.unwind_thread(session_id, thread_id).await?,
        )?)
    }

    pub async fn get_job_output(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        job_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetJobOutput { session_id, job_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_job_output(session_id, job_id).await?,
        )?)
    }

    pub async fn stop_job(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        job_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::StopJob { session_id, job_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.stop_job(session_id, job_id).await?,
        )?)
    }

    pub async fn decide_approval(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        grant: Option<PermissionGrant>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let grant_val = grant.map(serde_json::to_value).transpose()?;
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::DecideApproval {
                        session_id,
                        operation_id,
                        revision,
                        approve,
                        grant: grant_val,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .decide_approval(session_id, operation_id, revision, approve, grant)
                .await?,
        )?)
    }

    pub async fn answer_question(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        answer: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::AnswerQuestion {
                        session_id,
                        operation_id,
                        revision,
                        answer,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .answer_question(session_id, operation_id, revision, answer)
                .await?,
        )?)
    }

    pub async fn decide_plan(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::DecidePlan {
                        session_id,
                        operation_id,
                        revision,
                        approve,
                        feedback,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .decide_plan(session_id, operation_id, revision, approve, feedback)
                .await?,
        )?)
    }

    pub async fn set_permission_mode(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        mode: PermissionMode,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let mode_str = match serde_json::to_value(mode)? {
                Value::String(s) => s,
                other => other.to_string(),
            };
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SetPermissionMode {
                        session_id,
                        mode: mode_str,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.set_permission_mode(session_id, mode).await?,
        )?)
    }

    pub async fn set_yolo(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        enabled: bool,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SetYolo {
                        session_id,
                        enabled,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.set_yolo(session_id, enabled).await?,
        )?)
    }

    pub async fn list_models(
        &self,
        host_id: Option<String>,
        session_id: String,
        refresh: bool,
    ) -> Result<Value> {
        let session_id = Some(session_id);
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ListModels {
                        session_id,
                        refresh,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.list_models(session_id, refresh).await?,
        )?)
    }

    pub async fn set_model(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
        thread_id: String,
        model: String,
        reasoning: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SetModel {
                        session_id,
                        thread_id,
                        model,
                        reasoning,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .set_model(session_id, thread_id, model, reasoning)
                .await?,
        )?)
    }

    pub async fn get_storage_stats(&self, host_id: Option<String>) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self.machines.rpc(rid, RpcRequest::GetStorageStats).await;
        }
        Ok(serde_json::to_value(self.host.get_storage_stats().await?)?)
    }

    pub async fn get_stats(&self, host_id: Option<String>, days: Option<u32>) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self.machines.rpc(rid, RpcRequest::GetStats { days }).await;
        }
        Ok(serde_json::to_value(self.host.get_stats(days).await?)?)
    }

    pub async fn get_diagnose(
        &self,
        host_id: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetDiagnose { session_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_diagnose(session_id).await?,
        )?)
    }

    pub async fn get_session_trace(
        &self,
        host_id: Option<String>,
        session_id: String,
        thread_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::GetSessionTrace {
                        session_id,
                        thread_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_session_trace(session_id, thread_id).await?,
        )?)
    }

    pub async fn get_trace_manifest(
        &self,
        host_id: Option<String>,
        artifact_id: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetTraceManifest { artifact_id })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.get_trace_manifest(artifact_id).await?,
        )?)
    }

    pub async fn get_git_status(
        &self,
        host_id: Option<String>,
        workspace: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetGitStatus { workspace })
                .await;
        }
        Ok(serde_json::to_value(git::git_status_for(&workspace).await)?)
    }

    pub async fn get_git_diff(
        &self,
        host_id: Option<String>,
        workspace: String,
        path: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::GetGitDiff { workspace, path })
                .await;
        }
        Ok(serde_json::to_value(
            git::git_diff_for(&workspace, path.as_deref()).await,
        )?)
    }

    pub async fn list_workspace_files(
        &self,
        host_id: Option<String>,
        workspace: String,
        query: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ListWorkspaceFiles { workspace, query })
                .await;
        }
        Ok(serde_json::to_value(
            git::list_workspace_files(&workspace, &query).await,
        )?)
    }

    pub async fn list_workspace_dir(
        &self,
        host_id: Option<String>,
        workspace: String,
        rel_path: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ListWorkspaceDir {
                        workspace,
                        rel_path,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            workspace::list_workspace_dir(workspace, rel_path).await?,
        )?)
    }

    pub async fn read_workspace_file(
        &self,
        host_id: Option<String>,
        workspace: String,
        rel_path: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ReadWorkspaceFile {
                        workspace,
                        rel_path,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            workspace::read_workspace_file(workspace, rel_path).await?,
        )?)
    }

    pub async fn list_host_directories(
        &self,
        host_id: Option<String>,
        path: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ListHostDirectories { path })
                .await;
        }
        Ok(serde_json::to_value(
            workspace::list_host_directories(path, self.host.default_workspace.clone()).await?,
        )?)
    }

    pub async fn list_memories(
        &self,
        host_id: Option<String>,
        workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ListMemories { workspace })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.list_memories(workspace).await?,
        )?)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn create_memory(
        &self,
        host_id: Option<String>,
        scope: String,
        directory: Option<String>,
        content: String,
        pinned: Option<bool>,
        enabled: Option<bool>,
        active_workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::CreateMemory {
                        scope,
                        directory,
                        content,
                        pinned,
                        enabled,
                        active_workspace,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .create_memory(scope, directory, content, pinned, enabled, active_workspace)
                .await?,
        )?)
    }

    pub async fn update_memory(
        &self,
        host_id: Option<String>,
        id: i64,
        content: String,
        active_workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::UpdateMemory {
                        id,
                        content,
                        active_workspace,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .update_memory(id, content, active_workspace)
                .await?,
        )?)
    }

    pub async fn set_memory_pinned(
        &self,
        host_id: Option<String>,
        id: i64,
        pinned: bool,
        active_workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SetMemoryPinned {
                        id,
                        pinned,
                        active_workspace,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .set_memory_pinned(id, pinned, active_workspace)
                .await?,
        )?)
    }

    pub async fn set_memory_enabled(
        &self,
        host_id: Option<String>,
        id: i64,
        enabled: bool,
        active_workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SetMemoryEnabled {
                        id,
                        enabled,
                        active_workspace,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .set_memory_enabled(id, enabled, active_workspace)
                .await?,
        )?)
    }

    pub async fn move_memory_scope(
        &self,
        host_id: Option<String>,
        id: i64,
        scope: String,
        directory: Option<String>,
        active_workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::MoveMemoryScope {
                        id,
                        scope,
                        directory,
                        active_workspace,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .move_memory_scope(id, scope, directory, active_workspace)
                .await?,
        )?)
    }

    pub async fn delete_memory(
        &self,
        host_id: Option<String>,
        id: i64,
        active_workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::DeleteMemory {
                        id,
                        active_workspace,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.delete_memory(id, active_workspace).await?,
        )?)
    }

    pub async fn list_mcp_servers(
        &self,
        host_id: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ListMcpServers {
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.list_mcp_servers(workspace, session_id).await?,
        )?)
    }

    pub async fn save_mcp_server(
        &self,
        host_id: Option<String>,
        input: SaveMcpServerInput,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SaveMcpServer {
                        input: serde_json::to_value(input)?,
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .save_mcp_server(input, workspace, session_id)
                .await?,
        )?)
    }

    pub async fn remove_mcp_server(
        &self,
        host_id: Option<String>,
        name: String,
        scope: String,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::RemoveMcpServer {
                        name,
                        scope,
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .remove_mcp_server(name, scope, workspace, session_id)
                .await?,
        )?)
    }

    pub async fn reload_mcp_servers(
        &self,
        host_id: Option<String>,
        server_name: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ReloadMcpServers {
                        server_name,
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .reload_mcp_servers(server_name, workspace, session_id)
                .await?,
        )?)
    }

    pub async fn list_lsp_servers(
        &self,
        host_id: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ListLspServers {
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host.list_lsp_servers(workspace, session_id).await?,
        )?)
    }

    pub async fn save_lsp_server(
        &self,
        host_id: Option<String>,
        input: SaveLspServerInput,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::SaveLspServer {
                        input: serde_json::to_value(input)?,
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .save_lsp_server(input, workspace, session_id)
                .await?,
        )?)
    }

    pub async fn remove_lsp_server(
        &self,
        host_id: Option<String>,
        name: String,
        scope: String,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::RemoveLspServer {
                        name,
                        scope,
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .remove_lsp_server(name, scope, workspace, session_id)
                .await?,
        )?)
    }

    pub async fn reload_lsp_servers(
        &self,
        host_id: Option<String>,
        server_name: Option<String>,
        workspace: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ReloadLspServers {
                        server_name,
                        workspace,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .reload_lsp_servers(server_name, workspace, session_id)
                .await?,
        )?)
    }

    pub async fn read_config_file(
        &self,
        host_id: Option<String>,
        path: String,
        workspace: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ReadConfigFile { path, workspace })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.read_config_file(path, workspace).await?,
        )?)
    }

    pub async fn write_config_file(
        &self,
        host_id: Option<String>,
        path: String,
        content: String,
        workspace: Option<String>,
        reload_server: Option<String>,
        session_id: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::WriteConfigFile {
                        path,
                        content,
                        workspace,
                        reload_server,
                        session_id,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .write_config_file(path, content, workspace, reload_server, session_id)
                .await?,
        )?)
    }

    pub async fn provider_auth_status(&self, host_id: Option<String>) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self.machines.rpc(rid, RpcRequest::ProviderAuthStatus).await;
        }
        Ok(serde_json::to_value(self.host.provider_auth_status())?)
    }

    pub async fn provider_start_login(
        &self,
        host_id: Option<String>,
        provider: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let mut val = self
                .machines
                .rpc(rid, RpcRequest::ProviderStartLogin { provider })
                .await?;
            // For device-code OAuth flows, open the verification URL in the user's local browser.
            if val.get("flow").and_then(|v| v.as_str()) == Some("device_code") {
                if let Some(uri) = val.get("verification_uri").and_then(|v| v.as_str()) {
                    if open_external_url(uri).is_ok() {
                        if let Some(obj) = val.as_object_mut() {
                            obj.insert("browser_opened".into(), Value::Bool(true));
                        }
                    }
                }
            }
            return Ok(val);
        }
        Ok(serde_json::to_value(
            self.host.provider_start_login(provider, true).await?,
        )?)
    }

    pub async fn provider_cancel_login(&self, host_id: Option<String>) -> Result<()> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let _ = self
                .machines
                .rpc(rid, RpcRequest::ProviderCancelLogin)
                .await?;
            return Ok(());
        }
        self.host.provider_cancel_login().await
    }

    pub async fn provider_set_api_key(
        &self,
        host_id: Option<String>,
        provider: String,
        api_key: String,
        base_url: Option<String>,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(
                    rid,
                    RpcRequest::ProviderSetApiKey {
                        provider,
                        api_key,
                        base_url,
                    },
                )
                .await;
        }
        Ok(serde_json::to_value(
            self.host
                .provider_set_api_key(provider, api_key, base_url)
                .await?,
        )?)
    }

    pub async fn provider_logout(
        &self,
        host_id: Option<String>,
        provider: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ProviderLogout { provider })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.provider_logout(provider).await?,
        )?)
    }

    pub async fn provider_set_default(
        &self,
        host_id: Option<String>,
        provider: String,
    ) -> Result<Value> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            return self
                .machines
                .rpc(rid, RpcRequest::ProviderSetDefault { provider })
                .await;
        }
        Ok(serde_json::to_value(
            self.host.provider_set_default(provider).await?,
        )?)
    }

    // -----------------------------------------------------------------------
    // Routed PTY sessions (local `PtyManager` or remote `bob/stream/v1`)
    // -----------------------------------------------------------------------

    pub async fn pty_spawn(
        &self,
        app: &AppHandle,
        host_id: Option<String>,
        id: String,
        workspace: String,
        cols: u16,
        rows: u16,
    ) -> Result<PtySpawnDto> {
        if let Some(rid) = remote_host(host_id.as_deref()) {
            let (handle, mut rx) = self
                .machines
                .open_pty(rid, id, workspace, cols, rows)
                .await?;
            let pty_id = handle.id.clone();
            let shell = handle.shell.clone();
            let handle = Arc::new(handle);
            let replaced = self
                .remote_ptys
                .lock()
                .await
                .insert(pty_id.clone(), Arc::clone(&handle));
            if let Some(old) = replaced {
                old.kill().await;
            }
            let emitter = app.clone();
            let remote_ptys = Arc::clone(&self.remote_ptys);
            let task_id = pty_id.clone();
            let handle_ref = Arc::clone(&handle);
            tokio::spawn(async move {
                while let Some(frame) = rx.recv().await {
                    match frame {
                        PtyServerFrame::Data(bytes) => {
                            let _ = emitter.emit_main(
                                "bob:pty-output",
                                PtyOutputEvent {
                                    id: task_id.clone(),
                                    data_base64: bob::kernel::base64_encode(&bytes),
                                },
                            );
                        }
                        PtyServerFrame::Exit(code) => {
                            let mut map = remote_ptys.lock().await;
                            let is_current = map
                                .get(&task_id)
                                .is_some_and(|h| Arc::ptr_eq(h, &handle_ref));
                            if is_current {
                                map.remove(&task_id);
                                drop(map);
                                let _ = emitter.emit_main(
                                    "bob:pty-exit",
                                    PtyExitEvent {
                                        id: task_id.clone(),
                                        code,
                                    },
                                );
                            }
                            break;
                        }
                    }
                }
            });
            return Ok(PtySpawnDto { id: pty_id, shell });
        }

        let pty = Arc::clone(&self.pty);
        let (dto, mut rx) =
            tokio::task::spawn_blocking(move || pty.spawn_channel(id, &workspace, cols, rows))
                .await
                .context("pty spawn task failed")??;
        let emitter = app.clone();
        let task_id = dto.id.clone();
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                match ev {
                    PtyEvent::Output(bytes) => {
                        let _ = emitter.emit_main(
                            "bob:pty-output",
                            PtyOutputEvent {
                                id: task_id.clone(),
                                data_base64: bob::kernel::base64_encode(&bytes),
                            },
                        );
                    }
                    PtyEvent::Exit(code) => {
                        let _ = emitter.emit_main(
                            "bob:pty-exit",
                            PtyExitEvent {
                                id: task_id.clone(),
                                code,
                            },
                        );
                        break;
                    }
                }
            }
        });
        Ok(dto)
    }

    pub async fn pty_write(&self, id: String, data: String) -> Result<()> {
        let remote = self.remote_ptys.lock().await.get(&id).cloned();
        if let Some(handle) = remote {
            return handle.write(data.into_bytes()).await;
        }
        let pty = Arc::clone(&self.pty);
        tokio::task::spawn_blocking(move || pty.write(&id, &data))
            .await
            .context("pty write task failed")?
    }

    pub async fn pty_resize(&self, id: String, cols: u16, rows: u16) -> Result<()> {
        let remote = self.remote_ptys.lock().await.get(&id).cloned();
        if let Some(handle) = remote {
            return handle.resize(cols, rows).await;
        }
        let pty = Arc::clone(&self.pty);
        tokio::task::spawn_blocking(move || pty.resize(&id, cols, rows))
            .await
            .context("pty resize task failed")?
    }

    pub async fn pty_kill(&self, id: String) -> Result<()> {
        let remote = self.remote_ptys.lock().await.remove(&id);
        if let Some(handle) = remote {
            handle.kill().await;
            return Ok(());
        }
        let pty = Arc::clone(&self.pty);
        tokio::task::spawn_blocking(move || pty.kill(&id))
            .await
            .context("pty kill task failed")?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Local-only Desktop device utilities (clipboard, local files)
    // -----------------------------------------------------------------------

    pub async fn read_clipboard(&self) -> Result<ClipboardReadDto> {
        let content = tokio::task::spawn_blocking(bob::clipboard::read)
            .await
            .context("clipboard read task panicked")??;
        Ok(match content {
            bob::clipboard::ClipboardContent::Empty => ClipboardReadDto::Empty,
            bob::clipboard::ClipboardContent::Text(text) => ClipboardReadDto::Text { text },
            bob::clipboard::ClipboardContent::Images(images) => ClipboardReadDto::Images {
                images: images
                    .into_iter()
                    .map(|img| ClipboardImageDto {
                        bytes: img.bytes.len(),
                        data_base64: bob::clipboard::base64_encode(&img.bytes),
                        filename: img.filename,
                        media_type: img.media_type,
                    })
                    .collect(),
            },
        })
    }

    pub async fn read_image_files(&self, paths: Vec<String>) -> Result<Vec<ClipboardImageDto>> {
        let images = tokio::task::spawn_blocking(move || bob::clipboard::read_image_files(&paths))
            .await
            .context("image file read task panicked")??;
        Ok(images
            .into_iter()
            .map(|img| ClipboardImageDto {
                bytes: img.bytes.len(),
                data_base64: bob::clipboard::base64_encode(&img.bytes),
                filename: img.filename,
                media_type: img.media_type,
            })
            .collect())
    }
}
