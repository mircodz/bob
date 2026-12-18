mod auth;
mod config;
mod lsp;
mod mcp;
mod memory;
mod remote;
mod voice;
mod workspace;

pub use auth::open_external_url;

use crate::dto::{
    BootstrapDto, ClipboardImageDto, ClipboardReadDto, GitStatusDto, ImageAttachmentInput,
    OpenedSessionDto, PreviewSessionDto, SessionListDto, TraceManifestDto,
};
use anyhow::{Context, Result};
use bob::host::{git, lsp_status_event, HostEvent, HostEventSink, LiveSessionInfo, SessionHost};
use bob::kernel::{
    ApprovalOptions, AttachmentData, ContentSearchPage, Diagnosis, MetadataSnapshot,
    PermissionGrant, PermissionMode, Receipt, SessionSnapshot, SessionTrace, Stats, ThreadTurn,
    View,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex;
use tokio::task::JoinHandle;

fn tauri_event_sink(app: &AppHandle) -> HostEventSink {
    let emitter = app.clone();
    Arc::new(move |event| match event {
        HostEvent::Live(dto) => {
            let _ = emitter.emit("bob:live", &dto);
        }
        HostEvent::SessionStatus(dto) => {
            let _ = emitter.emit("bob:session-status", &dto);
        }
        HostEvent::ReadonlyTick(dto) => {
            let _ = emitter.emit("bob:readonly-tick", &dto);
        }
        HostEvent::LspStatus(dto) => {
            let _ = emitter.emit("bob:lsp-status", &dto);
        }
    })
}

pub struct DesktopState {
    host: SessionHost,
    #[cfg(any(target_os = "macos", windows))]
    voice_recorder: StdMutex<Option<(String, bob::voice::Recorder)>>,
    voice_installing: Arc<StdMutex<Option<String>>>,
    embedded_daemon: Mutex<Option<bob::daemon::EmbeddedDaemonHandle>>,
    pair_watcher: Mutex<Option<JoinHandle<()>>>,
    auth_watcher: Mutex<Option<JoinHandle<()>>>,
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
        Ok(Self {
            host: SessionHost::new(database, default_workspace, false),
            #[cfg(any(target_os = "macos", windows))]
            voice_recorder: StdMutex::new(None),
            voice_installing: Arc::new(StdMutex::new(None)),
            embedded_daemon: Mutex::new(None),
            pair_watcher: Mutex::new(None),
            auth_watcher: Mutex::new(None),
        })
    }

    pub async fn shutdown(&self) {
        if let Some(watcher) = self.pair_watcher.lock().await.take() {
            watcher.abort();
        }
        if let Some(watcher) = self.auth_watcher.lock().await.take() {
            watcher.abort();
        }
        if let Some(daemon) = self.embedded_daemon.lock().await.take() {
            daemon.stop().await;
        }
        #[cfg(any(target_os = "macos", windows))]
        {
            if let Ok(mut guard) = self.voice_recorder.lock() {
                *guard = None;
            }
        }
        self.host.shutdown(true).await;
    }

    pub async fn close_session(&self, session_id: String) -> Result<()> {
        self.host.close_session(session_id, true).await
    }

    pub async fn bootstrap(&self) -> Result<BootstrapDto> {
        let auth = self.provider_auth_status();
        let core = self.host.bootstrap_core(true).await?;
        Ok(BootstrapDto {
            database: core.database,
            database_exists: core.database_exists,
            default_workspace: core.default_workspace,
            auth,
            sessions: core.sessions,
            active_session_ids: core.active_session_ids,
            workspaces: core.workspaces,
            workspace_groups: core.workspace_groups,
        })
    }

    pub async fn list_sessions(
        &self,
        search: Option<String>,
        workspace: Option<String>,
        before: Option<i64>,
        limit: Option<usize>,
    ) -> Result<SessionListDto> {
        self.host
            .list_sessions(search, workspace, before, limit)
            .await
    }

    pub async fn preview_session(&self, session_id: String) -> Result<PreviewSessionDto> {
        self.host.preview_session(session_id).await
    }

    pub async fn open_session(
        &self,
        tauri_app: &AppHandle,
        session_id: String,
    ) -> Result<Option<OpenedSessionDto>> {
        self.host
            .open_session(session_id, tauri_event_sink(tauri_app))
            .await
    }

    pub async fn create_session(
        &self,
        tauri_app: &AppHandle,
        workspace: String,
        model: Option<String>,
        reasoning: Option<String>,
    ) -> Result<OpenedSessionDto> {
        self.host
            .create_session(
                workspace,
                model,
                reasoning,
                false,
                tauri_event_sink(tauri_app),
            )
            .await
    }

    pub async fn search_content(
        &self,
        query: String,
        workspace: Option<String>,
        session_id: Option<String>,
        thread_id: Option<String>,
        before_sequence: Option<i64>,
        limit: Option<usize>,
    ) -> Result<ContentSearchPage> {
        self.host
            .search_content(
                query,
                workspace,
                session_id,
                thread_id,
                before_sequence,
                limit,
            )
            .await
    }

    pub async fn get_view(
        &self,
        session_id: Option<String>,
        thread_id: String,
        before: Option<i64>,
        after: Option<i64>,
        around: Option<i64>,
        limit: Option<usize>,
    ) -> Result<View> {
        self.host
            .get_view(session_id, thread_id, before, after, around, limit)
            .await
    }

    pub async fn get_metadata(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Option<MetadataSnapshot>> {
        self.host.get_metadata(session_id, thread_id).await
    }

    pub async fn get_thread_turns(&self, thread_id: String) -> Result<Vec<ThreadTurn>> {
        self.host.get_thread_turns(thread_id).await
    }

    pub async fn get_entry_text(&self, thread_id: String, sequence: i64) -> Result<String> {
        self.host.get_entry_text(thread_id, sequence).await
    }

    pub async fn get_tool_output(&self, operation_id: String) -> Result<String> {
        self.host.get_tool_output(operation_id).await
    }

    pub async fn get_attachment(
        &self,
        session_id: Option<String>,
        attachment_id: String,
    ) -> Result<AttachmentData> {
        self.host.get_attachment(session_id, attachment_id).await
    }

    pub async fn get_approval_options(
        &self,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
    ) -> Result<ApprovalOptions> {
        self.host
            .get_approval_options(session_id, operation_id, revision)
            .await
    }

    pub async fn submit_message(
        &self,
        session_id: Option<String>,
        thread_id: String,
        text: String,
        steer: bool,
        attachments: Option<Vec<ImageAttachmentInput>>,
    ) -> Result<Receipt> {
        self.host
            .submit_message(session_id, thread_id, text, steer, attachments)
            .await
    }

    pub async fn steer_submission(
        &self,
        session_id: Option<String>,
        submission_id: String,
    ) -> Result<Receipt> {
        self.host.steer_submission(session_id, submission_id).await
    }

    pub async fn recall_submission(
        &self,
        session_id: Option<String>,
        submission_id: String,
    ) -> Result<Receipt> {
        self.host.recall_submission(session_id, submission_id).await
    }

    pub async fn stop_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        self.host.stop_thread(session_id, thread_id).await
    }

    pub async fn resume_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        self.host.resume_thread(session_id, thread_id).await
    }

    pub async fn compact_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        self.host.compact_thread(session_id, thread_id).await
    }

    pub async fn clear_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        self.host.clear_thread(session_id, thread_id).await
    }

    pub async fn unwind_thread(
        &self,
        session_id: Option<String>,
        thread_id: String,
    ) -> Result<Receipt> {
        self.host.unwind_thread(session_id, thread_id).await
    }

    pub async fn get_job_output(
        &self,
        session_id: Option<String>,
        job_id: String,
    ) -> Result<String> {
        self.host.get_job_output(session_id, job_id).await
    }

    pub async fn stop_job(&self, session_id: Option<String>, job_id: String) -> Result<Receipt> {
        self.host.stop_job(session_id, job_id).await
    }

    pub async fn decide_approval(
        &self,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        grant: Option<PermissionGrant>,
    ) -> Result<Receipt> {
        self.host
            .decide_approval(session_id, operation_id, revision, approve, grant)
            .await
    }

    pub async fn answer_question(
        &self,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        answer: String,
    ) -> Result<Receipt> {
        self.host
            .answer_question(session_id, operation_id, revision, answer)
            .await
    }

    pub async fn decide_plan(
        &self,
        session_id: Option<String>,
        operation_id: String,
        revision: i64,
        approve: bool,
        feedback: Option<String>,
    ) -> Result<Receipt> {
        self.host
            .decide_plan(session_id, operation_id, revision, approve, feedback)
            .await
    }

    pub async fn set_permission_mode(
        &self,
        session_id: Option<String>,
        mode: PermissionMode,
    ) -> Result<Receipt> {
        self.host.set_permission_mode(session_id, mode).await
    }

    pub async fn set_yolo(&self, session_id: Option<String>, enabled: bool) -> Result<Receipt> {
        self.host.set_yolo(session_id, enabled).await
    }

    pub async fn set_model(
        &self,
        session_id: Option<String>,
        thread_id: String,
        model: String,
        reasoning: Option<String>,
    ) -> Result<SessionSnapshot> {
        self.host
            .set_model(session_id, thread_id, model, reasoning)
            .await
    }

    pub async fn get_stats(&self, days: Option<u32>) -> Result<Stats> {
        self.host.get_stats(days).await
    }

    pub async fn get_diagnose(&self, session_id: Option<String>) -> Result<Diagnosis> {
        self.host.get_diagnose(session_id).await
    }

    pub async fn get_session_trace(
        &self,
        session_id: String,
        thread_id: Option<String>,
    ) -> Result<SessionTrace> {
        self.host.get_session_trace(session_id, thread_id).await
    }

    pub async fn get_trace_manifest(&self, artifact_id: String) -> Result<TraceManifestDto> {
        self.host.get_trace_manifest(artifact_id).await
    }

    pub async fn get_git_status(&self, workspace: String) -> Result<GitStatusDto> {
        Ok(git::git_status_for(&workspace).await)
    }

    pub async fn get_git_diff(&self, workspace: String, path: Option<String>) -> Result<String> {
        Ok(git::git_diff_for(&workspace, path.as_deref()).await)
    }

    pub async fn list_workspace_files(
        &self,
        workspace: String,
        query: String,
    ) -> Result<Vec<String>> {
        Ok(git::list_workspace_files(&workspace, &query).await)
    }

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

    async fn matching_live_session(
        &self,
        session_id: Option<&str>,
        workspace: Option<&str>,
    ) -> Option<LiveSessionInfo> {
        let live = self.host.live_sessions().await;
        if let Some(sid) = session_id {
            if let Some(found) = live.iter().find(|s| s.session_id.0 == sid) {
                return Some(LiveSessionInfo {
                    session_id: found.session_id.clone(),
                    session_workspace: found.session_workspace.clone(),
                    workspace: found.workspace.clone(),
                    services: found.services.clone(),
                    handle: found.handle.clone(),
                });
            }
        }
        if let Some(ws) = workspace {
            let target = std::fs::canonicalize(ws).ok();
            if let Some(found) = live.iter().find(|s| {
                target.as_deref().is_some_and(|t| t == s.workspace) || s.session_workspace == ws
            }) {
                return Some(LiveSessionInfo {
                    session_id: found.session_id.clone(),
                    session_workspace: found.session_workspace.clone(),
                    workspace: found.workspace.clone(),
                    services: found.services.clone(),
                    handle: found.handle.clone(),
                });
            }
        }
        live.into_iter().next()
    }

    async fn hot_reload_mcp_sessions(
        &self,
        only_workspace: Option<&str>,
        mode: bob::services::McpReloadMode,
    ) -> Result<()> {
        let target_ws = only_workspace.and_then(|w| std::fs::canonicalize(w).ok());
        let targets: Vec<LiveSessionInfo> = self
            .host
            .live_sessions()
            .await
            .into_iter()
            .filter(|s| {
                target_ws
                    .as_ref()
                    .is_none_or(|filter| filter == &s.workspace)
            })
            .collect();
        for target in targets {
            let ws = target.workspace.clone();
            let cfg = tokio::task::spawn_blocking(move || bob::core::config::load_config(&ws))
                .await
                .context("reload config task failed")??;
            target
                .services
                .reload_mcp(&cfg.mcp_servers, mode.clone())
                .await;
            let _ = target.handle.refresh_tools().await;
        }
        Ok(())
    }

    async fn hot_reload_lsp_sessions(
        &self,
        app: &AppHandle,
        only_workspace: Option<&str>,
        force_target: Option<&str>,
    ) -> Result<()> {
        let target_ws = only_workspace.and_then(|w| std::fs::canonicalize(w).ok());
        let targets: Vec<LiveSessionInfo> = self
            .host
            .live_sessions()
            .await
            .into_iter()
            .filter(|s| {
                target_ws
                    .as_ref()
                    .is_none_or(|filter| filter == &s.workspace)
            })
            .collect();
        for target in targets {
            let ws = target.workspace.clone();
            let cfg = tokio::task::spawn_blocking(move || bob::core::config::load_config(&ws))
                .await
                .context("reload config task failed")??;
            target.services.reload_lsp(&cfg.lsp_servers, force_target);
            let _ = target.handle.refresh_tools().await;
            let event = lsp_status_event(&target.session_id.0, &target.services);
            let _ = app.emit("bob:lsp-status", &event);
        }
        Ok(())
    }
}
