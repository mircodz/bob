#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod dto;
mod pty;

use bob::kernel::{
    ApprovalOptions, AttachmentData, ContentSearchPage, Diagnosis, MetadataSnapshot,
    PermissionGrant, PermissionMode, Receipt, SessionTrace, Stats, ThreadTurn, View,
};
use bridge::DesktopState;
use dto::{
    BootstrapDto, ClipboardImageDto, ClipboardReadDto, ConfigFileDto, ConfigFileWriteResultDto,
    GitStatusDto, ImageAttachmentInput, LspSnapshotDto, McpSnapshotDto, MemorySnapshotDto,
    OpenedSessionDto, PreviewSessionDto, ProviderAuthStatusDto, ProviderLoginStartDto,
    SaveLspServerInput, SaveMcpServerInput, SessionListDto, TraceManifestDto, VoiceStatusDto,
    WorkspaceDirEntryDto, WorkspaceFileDto,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{
    window::Color, AppHandle, Manager, RunEvent, State, Theme, WebviewWindow, WindowEvent,
};

type CmdResult<T> = Result<T, String>;

fn err(error: anyhow::Error) -> String {
    format!("{error:#}")
}

#[tauri::command]
async fn get_bootstrap(state: State<'_, Arc<DesktopState>>) -> CmdResult<BootstrapDto> {
    state.bootstrap().await.map_err(err)
}

#[tauri::command]
async fn list_sessions(
    state: State<'_, Arc<DesktopState>>,
    search: Option<String>,
    workspace: Option<String>,
    before: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<SessionListDto> {
    state
        .list_sessions(search, workspace, before, limit)
        .await
        .map_err(err)
}

#[tauri::command]
async fn preview_session(
    state: State<'_, Arc<DesktopState>>,
    session_id: String,
) -> CmdResult<PreviewSessionDto> {
    state.preview_session(session_id).await.map_err(err)
}

#[tauri::command]
async fn open_session(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    session_id: String,
) -> CmdResult<Option<OpenedSessionDto>> {
    state.open_session(&app, session_id).await.map_err(err)
}

#[tauri::command]
async fn close_session(state: State<'_, Arc<DesktopState>>, session_id: String) -> CmdResult<()> {
    state.close_session(session_id).await.map_err(err)
}

#[tauri::command]
async fn create_session(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    workspace: String,
    model: Option<String>,
    reasoning: Option<String>,
) -> CmdResult<OpenedSessionDto> {
    state
        .create_session(&app, workspace, model, reasoning)
        .await
        .map_err(err)
}

#[tauri::command]
async fn search_content(
    state: State<'_, Arc<DesktopState>>,
    query: String,
    workspace: Option<String>,
    session_id: Option<String>,
    thread_id: Option<String>,
    before_sequence: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<ContentSearchPage> {
    state
        .search_content(
            query,
            workspace,
            session_id,
            thread_id,
            before_sequence,
            limit,
        )
        .await
        .map_err(err)
}

#[tauri::command]
async fn read_clipboard(state: State<'_, Arc<DesktopState>>) -> CmdResult<ClipboardReadDto> {
    state.read_clipboard().await.map_err(err)
}

#[tauri::command]
async fn read_image_files(
    state: State<'_, Arc<DesktopState>>,
    paths: Vec<String>,
) -> CmdResult<Vec<ClipboardImageDto>> {
    state.read_image_files(paths).await.map_err(err)
}

#[tauri::command]
async fn get_view(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
    before: Option<i64>,
    after: Option<i64>,
    around: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<View> {
    state
        .get_view(session_id, thread_id, before, after, around, limit)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_metadata(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Option<MetadataSnapshot>> {
    state.get_metadata(session_id, thread_id).await.map_err(err)
}

#[tauri::command]
async fn get_thread_turns(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
) -> CmdResult<Vec<ThreadTurn>> {
    state.get_thread_turns(thread_id).await.map_err(err)
}

#[tauri::command]
async fn get_entry_text(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
    sequence: i64,
) -> CmdResult<String> {
    state.get_entry_text(thread_id, sequence).await.map_err(err)
}

#[tauri::command]
async fn get_tool_output(
    state: State<'_, Arc<DesktopState>>,
    operation_id: String,
) -> CmdResult<String> {
    state.get_tool_output(operation_id).await.map_err(err)
}

#[tauri::command]
async fn get_attachment(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    attachment_id: String,
) -> CmdResult<AttachmentData> {
    state
        .get_attachment(session_id, attachment_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_approval_options(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
) -> CmdResult<ApprovalOptions> {
    state
        .get_approval_options(session_id, operation_id, revision)
        .await
        .map_err(err)
}

#[tauri::command]
async fn submit_message(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
    text: String,
    steer: bool,
    attachments: Option<Vec<ImageAttachmentInput>>,
) -> CmdResult<Receipt> {
    state
        .submit_message(session_id, thread_id, text, steer, attachments)
        .await
        .map_err(err)
}

#[tauri::command]
async fn steer_submission(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    submission_id: String,
) -> CmdResult<Receipt> {
    state
        .steer_submission(session_id, submission_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn recall_submission(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    submission_id: String,
) -> CmdResult<Receipt> {
    state
        .recall_submission(session_id, submission_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn stop_thread(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state.stop_thread(session_id, thread_id).await.map_err(err)
}

#[tauri::command]
async fn resume_thread(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state
        .resume_thread(session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn compact_thread(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state
        .compact_thread(session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn clear_thread(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state.clear_thread(session_id, thread_id).await.map_err(err)
}

#[tauri::command]
async fn unwind_thread(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state
        .unwind_thread(session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_job_output(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    job_id: String,
) -> CmdResult<String> {
    state.get_job_output(session_id, job_id).await.map_err(err)
}

#[tauri::command]
async fn stop_job(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    job_id: String,
) -> CmdResult<Receipt> {
    state.stop_job(session_id, job_id).await.map_err(err)
}

#[tauri::command]
async fn decide_approval(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    approve: bool,
    grant: Option<PermissionGrant>,
) -> CmdResult<Receipt> {
    state
        .decide_approval(session_id, operation_id, revision, approve, grant)
        .await
        .map_err(err)
}

#[tauri::command]
async fn answer_question(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    answer: String,
) -> CmdResult<Receipt> {
    state
        .answer_question(session_id, operation_id, revision, answer)
        .await
        .map_err(err)
}

#[tauri::command]
async fn decide_plan(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    approve: bool,
    feedback: Option<String>,
) -> CmdResult<Receipt> {
    state
        .decide_plan(session_id, operation_id, revision, approve, feedback)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_permission_mode(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    mode: PermissionMode,
) -> CmdResult<Receipt> {
    state
        .set_permission_mode(session_id, mode)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_yolo(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    enabled: bool,
) -> CmdResult<Receipt> {
    state.set_yolo(session_id, enabled).await.map_err(err)
}

#[tauri::command]
async fn set_model(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
    thread_id: String,
    model: String,
    reasoning: Option<String>,
) -> CmdResult<bob::kernel::SessionSnapshot> {
    state
        .set_model(session_id, thread_id, model, reasoning)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_stats(state: State<'_, Arc<DesktopState>>, days: Option<u32>) -> CmdResult<Stats> {
    state.get_stats(days).await.map_err(err)
}

#[tauri::command]
async fn get_diagnose(
    state: State<'_, Arc<DesktopState>>,
    session_id: Option<String>,
) -> CmdResult<Diagnosis> {
    state.get_diagnose(session_id).await.map_err(err)
}

#[tauri::command]
async fn get_session_trace(
    state: State<'_, Arc<DesktopState>>,
    session_id: String,
    thread_id: Option<String>,
) -> CmdResult<SessionTrace> {
    state
        .get_session_trace(session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_trace_manifest(
    state: State<'_, Arc<DesktopState>>,
    artifact_id: String,
) -> CmdResult<TraceManifestDto> {
    state.get_trace_manifest(artifact_id).await.map_err(err)
}

#[tauri::command]
async fn voice_status(
    state: State<'_, Arc<DesktopState>>,
    workspace: Option<String>,
) -> CmdResult<VoiceStatusDto> {
    state.voice_status(workspace).await.map_err(err)
}

#[tauri::command]
async fn voice_start(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    workspace: Option<String>,
) -> CmdResult<()> {
    state.voice_start(&app, workspace).await.map_err(err)
}

#[tauri::command]
async fn voice_stop(state: State<'_, Arc<DesktopState>>) -> CmdResult<()> {
    state.voice_stop().map_err(err)
}

#[tauri::command]
async fn voice_cancel(state: State<'_, Arc<DesktopState>>) -> CmdResult<()> {
    state.voice_cancel().map_err(err)
}

#[tauri::command]
async fn voice_set_model(
    state: State<'_, Arc<DesktopState>>,
    model: String,
    workspace: Option<String>,
) -> CmdResult<VoiceStatusDto> {
    state.voice_set_model(model, workspace).await.map_err(err)
}

#[tauri::command]
async fn voice_install_model(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    model: String,
    workspace: Option<String>,
) -> CmdResult<VoiceStatusDto> {
    state
        .voice_install_model(&app, model, workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn remote_status(
    state: State<'_, Arc<DesktopState>>,
) -> CmdResult<bob::daemon::RemoteStatusInfo> {
    state.remote_status().await.map_err(err)
}

#[tauri::command]
async fn remote_start(
    state: State<'_, Arc<DesktopState>>,
) -> CmdResult<bob::daemon::RemoteStatusInfo> {
    state.remote_start().await.map_err(err)
}

#[tauri::command]
async fn remote_stop(
    state: State<'_, Arc<DesktopState>>,
) -> CmdResult<bob::daemon::RemoteStatusInfo> {
    state.remote_stop().await.map_err(err)
}

#[tauri::command]
async fn remote_start_pair(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    timeout_secs: Option<u64>,
) -> CmdResult<bob::daemon::PairTicketInfo> {
    state
        .remote_start_pair(&app, timeout_secs)
        .await
        .map_err(err)
}

#[tauri::command]
async fn remote_cancel_pair(state: State<'_, Arc<DesktopState>>) -> CmdResult<()> {
    state.remote_cancel_pair().await.map_err(err)
}

#[tauri::command]
async fn remote_revoke_device(
    state: State<'_, Arc<DesktopState>>,
    endpoint_id: String,
) -> CmdResult<bob::daemon::RemoteStatusInfo> {
    state.remote_revoke_device(endpoint_id).await.map_err(err)
}

#[tauri::command]
async fn remote_set_service(
    state: State<'_, Arc<DesktopState>>,
    enabled: bool,
) -> CmdResult<bob::daemon::RemoteStatusInfo> {
    state.remote_set_service(enabled).await.map_err(err)
}

#[tauri::command]
async fn provider_auth_status(
    state: State<'_, Arc<DesktopState>>,
) -> CmdResult<ProviderAuthStatusDto> {
    Ok(state.provider_auth_status())
}

#[tauri::command]
async fn provider_start_login(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    provider: String,
) -> CmdResult<ProviderLoginStartDto> {
    state
        .provider_start_login(&app, provider)
        .await
        .map_err(err)
}

#[tauri::command]
async fn provider_cancel_login(state: State<'_, Arc<DesktopState>>) -> CmdResult<()> {
    state.provider_cancel_login().await.map_err(err)
}

#[tauri::command]
async fn provider_set_api_key(
    state: State<'_, Arc<DesktopState>>,
    provider: String,
    api_key: String,
    base_url: Option<String>,
) -> CmdResult<ProviderAuthStatusDto> {
    state
        .provider_set_api_key(provider, api_key, base_url)
        .await
        .map_err(err)
}

#[tauri::command]
async fn provider_logout(
    state: State<'_, Arc<DesktopState>>,
    provider: String,
) -> CmdResult<ProviderAuthStatusDto> {
    state.provider_logout(provider).await.map_err(err)
}

#[tauri::command]
async fn provider_set_default(
    state: State<'_, Arc<DesktopState>>,
    provider: String,
) -> CmdResult<ProviderAuthStatusDto> {
    state.provider_set_default(provider).await.map_err(err)
}

#[tauri::command]
fn open_external_url(url: String) -> CmdResult<()> {
    bridge::open_external_url(&url).map_err(err)
}

#[tauri::command]
async fn send_notification(
    window: WebviewWindow,
    title: String,
    body: String,
    urgent: Option<bool>,
) -> CmdResult<()> {
    let focused = window.is_focused().unwrap_or(false);
    if !focused && urgent.unwrap_or(false) {
        let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
    #[cfg(target_os = "macos")]
    {
        let script = r#"
set t to system attribute "BOB_NOTIFY_TITLE"
set b to system attribute "BOB_NOTIFY_BODY"
display notification b with title t
"#;
        let _ = tokio::process::Command::new("osascript")
            .args(["-e", script])
            .env("BOB_NOTIFY_TITLE", &title)
            .env("BOB_NOTIFY_BODY", &body)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$n = New-Object System.Windows.Forms.NotifyIcon
$n.Icon = [System.Drawing.SystemIcons]::Information
$n.BalloonTipTitle = $env:BOB_NOTIFY_TITLE
$n.BalloonTipText = $env:BOB_NOTIFY_BODY
$n.Visible = $true
$n.ShowBalloonTip(5000)
Start-Sleep -Milliseconds 5200
$n.Dispose()
"#;
        let _ = tokio::process::Command::new("powershell")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
            .env("BOB_NOTIFY_TITLE", &title)
            .env("BOB_NOTIFY_BODY", &body)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        let _ = tokio::process::Command::new("notify-send")
            .args(["--app-name=bob", "--", &title, &body])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await;
    }
    Ok(())
}

#[tauri::command]
async fn get_git_status(
    state: State<'_, Arc<DesktopState>>,
    workspace: String,
) -> CmdResult<GitStatusDto> {
    state.get_git_status(workspace).await.map_err(err)
}

#[tauri::command]
async fn get_git_diff(
    state: State<'_, Arc<DesktopState>>,
    workspace: String,
    path: Option<String>,
) -> CmdResult<String> {
    state.get_git_diff(workspace, path).await.map_err(err)
}

#[tauri::command]
async fn list_workspace_files(
    state: State<'_, Arc<DesktopState>>,
    workspace: String,
    query: String,
) -> CmdResult<Vec<String>> {
    state
        .list_workspace_files(workspace, query)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_workspace_dir(
    state: State<'_, Arc<DesktopState>>,
    workspace: String,
    rel_path: Option<String>,
) -> CmdResult<Vec<WorkspaceDirEntryDto>> {
    state
        .list_workspace_dir(workspace, rel_path)
        .await
        .map_err(err)
}

#[tauri::command]
async fn read_workspace_file(
    state: State<'_, Arc<DesktopState>>,
    workspace: String,
    rel_path: String,
) -> CmdResult<WorkspaceFileDto> {
    state
        .read_workspace_file(workspace, rel_path)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_memories(
    state: State<'_, Arc<DesktopState>>,
    workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state.list_memories(workspace).await.map_err(err)
}

#[tauri::command]
async fn create_memory(
    state: State<'_, Arc<DesktopState>>,
    scope: String,
    directory: Option<String>,
    content: String,
    pinned: Option<bool>,
    enabled: Option<bool>,
    active_workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state
        .create_memory(scope, directory, content, pinned, enabled, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn update_memory(
    state: State<'_, Arc<DesktopState>>,
    id: i64,
    content: String,
    active_workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state
        .update_memory(id, content, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_memory_pinned(
    state: State<'_, Arc<DesktopState>>,
    id: i64,
    pinned: bool,
    active_workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state
        .set_memory_pinned(id, pinned, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_memory_enabled(
    state: State<'_, Arc<DesktopState>>,
    id: i64,
    enabled: bool,
    active_workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state
        .set_memory_enabled(id, enabled, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn move_memory_scope(
    state: State<'_, Arc<DesktopState>>,
    id: i64,
    scope: String,
    directory: Option<String>,
    active_workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state
        .move_memory_scope(id, scope, directory, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn delete_memory(
    state: State<'_, Arc<DesktopState>>,
    id: i64,
    active_workspace: Option<String>,
) -> CmdResult<MemorySnapshotDto> {
    state.delete_memory(id, active_workspace).await.map_err(err)
}

#[tauri::command]
async fn pick_folder() -> CmdResult<Option<String>> {
    #[cfg(target_os = "macos")]
    {
        let output = tokio::process::Command::new("osascript")
            .args([
                "-e",
                "POSIX path of (choose folder with prompt \"Select workspace folder\")",
            ])
            .output()
            .await
            .map_err(|e| format!("folder picker failed: {e}"))?;
        if !output.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if path.is_empty() {
            Ok(None)
        } else {
            Ok(Some(path.trim_end_matches('/').to_string()))
        }
    }
    #[cfg(target_os = "windows")]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let script = "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; $d.Description = 'Select workspace folder'; if ($d.ShowDialog() -eq 'OK') { [Console]::Out.Write($d.SelectedPath) }";
        let output = tokio::process::Command::new("powershell")
            .args(["-NoProfile", "-STA", "-Command", script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .await
            .map_err(|e| format!("folder picker failed: {e}"))?;
        if !output.status.success() {
            return Ok(None);
        }
        let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if path.is_empty() {
            Ok(None)
        } else {
            Ok(Some(path))
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        Ok(None)
    }
}

#[tauri::command]
async fn list_mcp_servers(
    state: State<'_, Arc<DesktopState>>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<McpSnapshotDto> {
    state
        .list_mcp_servers(workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn save_mcp_server(
    state: State<'_, Arc<DesktopState>>,
    input: SaveMcpServerInput,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<McpSnapshotDto> {
    state
        .save_mcp_server(input, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn remove_mcp_server(
    state: State<'_, Arc<DesktopState>>,
    name: String,
    scope: String,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<McpSnapshotDto> {
    state
        .remove_mcp_server(name, scope, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn reload_mcp_servers(
    state: State<'_, Arc<DesktopState>>,
    server_name: Option<String>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<McpSnapshotDto> {
    state
        .reload_mcp_servers(server_name, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_lsp_servers(
    state: State<'_, Arc<DesktopState>>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<LspSnapshotDto> {
    state
        .list_lsp_servers(workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn save_lsp_server(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    input: SaveLspServerInput,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<LspSnapshotDto> {
    state
        .save_lsp_server(&app, input, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn remove_lsp_server(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    name: String,
    scope: String,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<LspSnapshotDto> {
    state
        .remove_lsp_server(&app, name, scope, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn reload_lsp_servers(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    server_name: Option<String>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<LspSnapshotDto> {
    state
        .reload_lsp_servers(&app, server_name, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn read_config_file(
    state: State<'_, Arc<DesktopState>>,
    path: String,
    workspace: Option<String>,
) -> CmdResult<ConfigFileDto> {
    state.read_config_file(path, workspace).await.map_err(err)
}

#[tauri::command]
async fn write_config_file(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    path: String,
    content: String,
    workspace: Option<String>,
    reload_server: Option<String>,
    session_id: Option<String>,
) -> CmdResult<ConfigFileWriteResultDto> {
    state
        .write_config_file(&app, path, content, workspace, reload_server, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn pty_spawn(
    app: AppHandle,
    pty: State<'_, Arc<pty::PtyManager>>,
    id: String,
    workspace: String,
    cols: u16,
    rows: u16,
) -> CmdResult<pty::PtySpawnDto> {
    let pty = Arc::clone(pty.inner());
    tokio::task::spawn_blocking(move || pty.spawn(app, id, &workspace, cols, rows))
        .await
        .map_err(|e| format!("pty spawn task failed: {e}"))?
        .map_err(err)
}

#[tauri::command]
async fn pty_write(
    pty: State<'_, Arc<pty::PtyManager>>,
    id: String,
    data: String,
) -> CmdResult<()> {
    let pty = Arc::clone(pty.inner());
    tokio::task::spawn_blocking(move || pty.write(&id, &data))
        .await
        .map_err(|e| format!("pty write task failed: {e}"))?
        .map_err(err)
}

#[tauri::command]
async fn pty_resize(
    pty: State<'_, Arc<pty::PtyManager>>,
    id: String,
    cols: u16,
    rows: u16,
) -> CmdResult<()> {
    let pty = Arc::clone(pty.inner());
    tokio::task::spawn_blocking(move || pty.resize(&id, cols, rows))
        .await
        .map_err(|e| format!("pty resize task failed: {e}"))?
        .map_err(err)
}

#[tauri::command]
async fn pty_kill(pty: State<'_, Arc<pty::PtyManager>>, id: String) -> CmdResult<()> {
    let pty = Arc::clone(pty.inner());
    tokio::task::spawn_blocking(move || pty.kill(&id))
        .await
        .map_err(|e| format!("pty kill task failed: {e}"))?;
    Ok(())
}

#[tauri::command]
fn sync_window_theme(window: WebviewWindow, theme: String) -> CmdResult<()> {
    let (tauri_theme, bg) = if theme == "light" {
        (Theme::Light, Color(239, 241, 245, 255))
    } else {
        (Theme::Dark, Color(23, 27, 34, 255))
    };
    let _ = window.set_theme(Some(tauri_theme));
    let _ = window.set_background_color(Some(bg));
    Ok(())
}

#[tauri::command]
fn window_minimize(window: WebviewWindow) -> CmdResult<()> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_toggle_maximize(window: WebviewWindow) -> CmdResult<bool> {
    let maximized = window.is_maximized().map_err(|e| e.to_string())?;
    if maximized {
        window.unmaximize().map_err(|e| e.to_string())?;
        Ok(false)
    } else {
        window.maximize().map_err(|e| e.to_string())?;
        Ok(true)
    }
}

#[tauri::command]
fn window_is_maximized(window: WebviewWindow) -> CmdResult<bool> {
    window.is_maximized().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_close(window: WebviewWindow) -> CmdResult<()> {
    window.close().map_err(|e| e.to_string())
}

fn ensure_helper_env() {
    if std::env::var_os("BOB_EXEC_HELPER").is_some() {
        return;
    }
    let name = if cfg!(windows) {
        "bob-exec.exe"
    } else {
        "bob-exec"
    };
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join(name));
        }
    }
    if let Some(repo) = manifest
        .parent()
        .and_then(|p| p.parent())
        .and_then(|p| p.parent())
    {
        candidates.push(repo.join("target/debug").join(name));
        candidates.push(repo.join("target/release").join(name));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".cargo/bin").join(name));
    }
    for candidate in candidates {
        if candidate.is_file() {
            if let Ok(canonical) = std::fs::canonicalize(&candidate) {
                std::env::set_var("BOB_EXEC_HELPER", canonical);
                break;
            }
        }
    }
}

fn main() {
    ensure_helper_env();
    let state = Arc::new(DesktopState::new().expect("initialize bob desktop state"));
    let pty_manager = Arc::new(pty::PtyManager::new());
    let state_for_close = state.clone();
    let pty_for_close = pty_manager.clone();
    let pty_for_exit = pty_manager.clone();

    let closing = Arc::new(AtomicBool::new(false));
    tauri::Builder::default()
        .manage(state)
        .manage(pty_manager)
        .setup(|app| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_background_color(Some(Color(23, 27, 34, 255)));
                #[cfg(target_os = "windows")]
                {
                    let _ = window.set_decorations(false);
                    let _ = window.set_shadow(true);
                }
            }
            Ok(())
        })
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if !closing.swap(true, Ordering::SeqCst) {
                    api.prevent_close();
                    let state = state_for_close.clone();
                    let pty = pty_for_close.clone();
                    let handle = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = tokio::task::spawn_blocking(move || pty.kill_all()).await;
                        state.shutdown().await;
                        handle.exit(0);
                    });
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap,
            list_sessions,
            search_content,
            read_clipboard,
            read_image_files,
            preview_session,
            open_session,
            close_session,
            create_session,
            get_view,
            get_metadata,
            get_thread_turns,
            get_entry_text,
            get_tool_output,
            get_attachment,
            get_approval_options,
            submit_message,
            steer_submission,
            recall_submission,
            stop_thread,
            resume_thread,
            compact_thread,
            clear_thread,
            unwind_thread,
            get_job_output,
            stop_job,
            decide_approval,
            answer_question,
            decide_plan,
            set_permission_mode,
            set_yolo,
            set_model,
            get_stats,
            get_diagnose,
            get_session_trace,
            get_trace_manifest,
            get_git_status,
            get_git_diff,
            list_workspace_files,
            list_workspace_dir,
            read_workspace_file,
            list_memories,
            create_memory,
            update_memory,
            set_memory_pinned,
            set_memory_enabled,
            move_memory_scope,
            delete_memory,
            pick_folder,
            voice_status,
            voice_start,
            voice_stop,
            voice_cancel,
            voice_set_model,
            voice_install_model,
            remote_status,
            remote_start,
            remote_stop,
            remote_start_pair,
            remote_cancel_pair,
            remote_revoke_device,
            remote_set_service,
            provider_auth_status,
            provider_start_login,
            provider_cancel_login,
            provider_set_api_key,
            provider_logout,
            provider_set_default,
            open_external_url,
            list_mcp_servers,
            save_mcp_server,
            remove_mcp_server,
            reload_mcp_servers,
            list_lsp_servers,
            save_lsp_server,
            remove_lsp_server,
            reload_lsp_servers,
            read_config_file,
            write_config_file,
            pty_spawn,
            pty_write,
            pty_resize,
            pty_kill,
            send_notification,
            sync_window_theme,
            window_minimize,
            window_toggle_maximize,
            window_is_maximized,
            window_close,
        ])
        .build(tauri::generate_context!())
        .expect("error while building bob desktop")
        .run(move |_app_handle, event| {
            if let RunEvent::Exit = event {
                pty_for_exit.kill_all();
            }
        });
}
