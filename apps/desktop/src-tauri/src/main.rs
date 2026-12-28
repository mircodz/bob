#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod browser;
mod dto;

use bob::kernel::{PermissionGrant, PermissionMode};
use bob_p2p::MachineStatusDto;
use bridge::DesktopState;
use dto::{
    ClipboardImageDto, ClipboardReadDto, ImageAttachmentInput, PtySpawnDto, SaveLspServerInput,
    SaveMcpServerInput, VoiceStatusDto,
};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tauri::{window::Color, AppHandle, Manager, RunEvent, State, Theme, Window, WindowEvent};

#[cfg(target_os = "macos")]
extern "C" {
    fn bob_macos_set_app_icon(bytes: *const u8, len: usize);
    fn bob_macos_init_notifications();
    fn bob_macos_notification_status() -> std::ffi::c_int;
    fn bob_macos_send_notification(
        title: *const std::ffi::c_char,
        body: *const std::ffi::c_char,
        play_sound: std::ffi::c_int,
    ) -> std::ffi::c_int;
}

#[cfg(target_os = "macos")]
const MACOS_DOCK_ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

type CmdResult<T> = Result<T, String>;

fn err(error: anyhow::Error) -> String {
    format!("{error:#}")
}

// ---------------------------------------------------------------------------
// Multi-machine client management
// ---------------------------------------------------------------------------

#[tauri::command]
async fn list_machines(state: State<'_, Arc<DesktopState>>) -> CmdResult<Vec<MachineStatusDto>> {
    state.list_machines().await.map_err(err)
}

#[tauri::command]
async fn pair_machine(
    state: State<'_, Arc<DesktopState>>,
    ticket_uri: String,
    device_name: Option<String>,
) -> CmdResult<MachineStatusDto> {
    state
        .pair_machine(ticket_uri, device_name)
        .await
        .map_err(err)
}

#[tauri::command]
async fn connect_machine(
    state: State<'_, Arc<DesktopState>>,
    endpoint_id: String,
) -> CmdResult<MachineStatusDto> {
    state.connect_machine(endpoint_id).await.map_err(err)
}

#[tauri::command]
async fn disconnect_machine(
    state: State<'_, Arc<DesktopState>>,
    endpoint_id: String,
) -> CmdResult<()> {
    state.disconnect_machine(endpoint_id).await;
    Ok(())
}

#[tauri::command]
async fn remove_machine(
    state: State<'_, Arc<DesktopState>>,
    endpoint_id: String,
) -> CmdResult<bool> {
    state.remove_machine(endpoint_id).await.map_err(err)
}

// ---------------------------------------------------------------------------
// Routed machine commands (local or remote via optional `host_id`)
// ---------------------------------------------------------------------------

#[tauri::command]
async fn get_bootstrap(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
) -> CmdResult<Value> {
    state.bootstrap(host_id).await.map_err(err)
}

#[tauri::command]
async fn list_sessions(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    search: Option<String>,
    workspace: Option<String>,
    before: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<Value> {
    state
        .list_sessions(host_id, search, workspace, before, limit)
        .await
        .map_err(err)
}

#[tauri::command]
async fn preview_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
) -> CmdResult<Value> {
    state
        .preview_session(host_id, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn open_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
) -> CmdResult<Value> {
    state.open_session(host_id, session_id).await.map_err(err)
}

#[tauri::command]
async fn close_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
) -> CmdResult<()> {
    state.close_session(host_id, session_id).await.map_err(err)
}

#[tauri::command]
async fn fork_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
) -> CmdResult<Value> {
    state.fork_session(host_id, session_id).await.map_err(err)
}

#[tauri::command]
async fn rename_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
    title: String,
) -> CmdResult<String> {
    state
        .rename_session(host_id, session_id, title)
        .await
        .map_err(err)
}

#[tauri::command]
async fn delete_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
) -> CmdResult<bool> {
    state.delete_session(host_id, session_id).await.map_err(err)
}

#[tauri::command]
async fn create_session(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: String,
    model: Option<String>,
    reasoning: Option<String>,
) -> CmdResult<Value> {
    state
        .create_session(host_id, workspace, model, reasoning)
        .await
        .map_err(err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn search_content(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    query: String,
    workspace: Option<String>,
    session_id: Option<String>,
    thread_id: Option<String>,
    before_sequence: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<Value> {
    state
        .search_content(
            host_id,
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
#[allow(clippy::too_many_arguments)]
async fn get_view(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
    before: Option<i64>,
    after: Option<i64>,
    around: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<Value> {
    state
        .get_view(host_id, session_id, thread_id, before, after, around, limit)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_metadata(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .get_metadata(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_thread_turns(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .get_thread_turns(host_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_entry_text(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    thread_id: String,
    sequence: i64,
) -> CmdResult<Value> {
    state
        .get_entry_text(host_id, thread_id, sequence)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_tool_input(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    operation_id: String,
) -> CmdResult<Value> {
    state
        .get_tool_input(host_id, operation_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_tool_output(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    operation_id: String,
) -> CmdResult<Value> {
    state
        .get_tool_output(host_id, operation_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_attachment(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    attachment_id: String,
) -> CmdResult<Value> {
    state
        .get_attachment(host_id, session_id, attachment_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_approval_options(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
) -> CmdResult<Value> {
    state
        .get_approval_options(host_id, session_id, operation_id, revision)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_prompt_commands(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
) -> CmdResult<bridge::PromptCatalog> {
    state
        .list_prompt_commands(host_id.as_deref(), &session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn expand_prompt_command(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
    name: String,
    args: String,
) -> CmdResult<Option<String>> {
    state
        .expand_prompt_command(host_id.as_deref(), &session_id, &name, &args)
        .await
        .map_err(err)
}

#[tauri::command]
async fn submit_message(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
    text: String,
    steer: bool,
    attachments: Option<Vec<ImageAttachmentInput>>,
) -> CmdResult<Value> {
    state
        .submit_message(host_id, session_id, thread_id, text, steer, attachments)
        .await
        .map_err(err)
}

#[tauri::command]
async fn steer_submission(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    submission_id: String,
) -> CmdResult<Value> {
    state
        .steer_submission(host_id, session_id, submission_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn recall_submission(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    submission_id: String,
) -> CmdResult<Value> {
    state
        .recall_submission(host_id, session_id, submission_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn stop_thread(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .stop_thread(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn resume_thread(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .resume_thread(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn compact_thread(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .compact_thread(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn clear_thread(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .clear_thread(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn unwind_thread(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
) -> CmdResult<Value> {
    state
        .unwind_thread(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_job_output(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    job_id: String,
) -> CmdResult<Value> {
    state
        .get_job_output(host_id, session_id, job_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn stop_job(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    job_id: String,
) -> CmdResult<Value> {
    state
        .stop_job(host_id, session_id, job_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn decide_approval(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    approve: bool,
    grant: Option<PermissionGrant>,
) -> CmdResult<Value> {
    state
        .decide_approval(host_id, session_id, operation_id, revision, approve, grant)
        .await
        .map_err(err)
}

#[tauri::command]
async fn answer_question(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    answer: String,
) -> CmdResult<Value> {
    state
        .answer_question(host_id, session_id, operation_id, revision, answer)
        .await
        .map_err(err)
}

#[tauri::command]
async fn decide_plan(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    approve: bool,
    feedback: Option<String>,
) -> CmdResult<Value> {
    state
        .decide_plan(
            host_id,
            session_id,
            operation_id,
            revision,
            approve,
            feedback,
        )
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_permission_mode(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    mode: PermissionMode,
) -> CmdResult<Value> {
    state
        .set_permission_mode(host_id, session_id, mode)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_yolo(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    enabled: bool,
) -> CmdResult<Value> {
    state
        .set_yolo(host_id, session_id, enabled)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_models(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
    refresh: bool,
) -> CmdResult<Value> {
    state
        .list_models(host_id, session_id, refresh)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_model(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
    thread_id: String,
    model: String,
    reasoning: Option<String>,
) -> CmdResult<Value> {
    state
        .set_model(host_id, session_id, thread_id, model, reasoning)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_storage_stats(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
) -> CmdResult<Value> {
    state.get_storage_stats(host_id).await.map_err(err)
}

#[tauri::command]
async fn get_stats(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    days: Option<u32>,
) -> CmdResult<Value> {
    state.get_stats(host_id, days).await.map_err(err)
}

#[tauri::command]
async fn get_diagnose(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state.get_diagnose(host_id, session_id).await.map_err(err)
}

#[tauri::command]
async fn get_session_trace(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    session_id: String,
    thread_id: Option<String>,
) -> CmdResult<Value> {
    state
        .get_session_trace(host_id, session_id, thread_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_trace_manifest(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    artifact_id: String,
) -> CmdResult<Value> {
    state
        .get_trace_manifest(host_id, artifact_id)
        .await
        .map_err(err)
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
    host_id: Option<String>,
) -> CmdResult<Value> {
    state.provider_auth_status(host_id).await.map_err(err)
}

#[tauri::command]
async fn provider_start_login(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    provider: String,
) -> CmdResult<Value> {
    state
        .provider_start_login(host_id, provider)
        .await
        .map_err(err)
}

#[tauri::command]
async fn provider_cancel_login(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
) -> CmdResult<()> {
    state.provider_cancel_login(host_id).await.map_err(err)
}

#[tauri::command]
async fn provider_set_api_key(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    provider: String,
    api_key: String,
    base_url: Option<String>,
) -> CmdResult<Value> {
    state
        .provider_set_api_key(host_id, provider, api_key, base_url)
        .await
        .map_err(err)
}

#[tauri::command]
async fn provider_logout(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    provider: String,
) -> CmdResult<Value> {
    state.provider_logout(host_id, provider).await.map_err(err)
}

#[tauri::command]
async fn provider_set_default(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    provider: String,
) -> CmdResult<Value> {
    state
        .provider_set_default(host_id, provider)
        .await
        .map_err(err)
}

#[tauri::command]
fn open_external_url(url: String) -> CmdResult<()> {
    bridge::open_external_url(&url).map_err(err)
}

#[tauri::command]
async fn get_notification_status() -> CmdResult<String> {
    #[cfg(target_os = "macos")]
    {
        let code = tokio::task::spawn_blocking(|| unsafe { bob_macos_notification_status() })
            .await
            .unwrap_or(0);
        let status = match code {
            3 => "authorized",
            2 => "denied",
            1 => "not_determined",
            _ => "fallback",
        };
        Ok(status.to_string())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Ok("supported".to_string())
    }
}

#[tauri::command]
async fn open_notification_settings() -> CmdResult<()> {
    #[cfg(target_os = "macos")]
    {
        let _ = tokio::process::Command::new("open")
            .arg("x-apple.systempreferences:com.apple.Notifications-Settings.extension")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    Ok(())
}

#[tauri::command]
async fn send_notification(
    window: Window,
    title: String,
    body: String,
    urgent: Option<bool>,
    sound: Option<bool>,
    only_when_unfocused: Option<bool>,
    force: Option<bool>,
) -> CmdResult<bool> {
    let focused = window.is_focused().unwrap_or(false);
    let forced = force.unwrap_or(false);
    if !forced && only_when_unfocused.unwrap_or(false) && focused {
        return Ok(false);
    }
    if !focused && urgent.unwrap_or(false) {
        let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = sound;
    #[cfg(target_os = "macos")]
    {
        let play_sound = sound.unwrap_or(true);
        let c_title = std::ffi::CString::new(title.replace('\0', " "))
            .unwrap_or_else(|_| std::ffi::CString::new("bob").unwrap());
        let c_body = std::ffi::CString::new(body.replace('\0', " "))
            .unwrap_or_else(|_| std::ffi::CString::new("").unwrap());
        let handled = unsafe {
            bob_macos_send_notification(c_title.as_ptr(), c_body.as_ptr(), i32::from(play_sound))
        };
        if handled == 0 {
            let script = if play_sound {
                r#"
set t to system attribute "BOB_NOTIFY_TITLE"
set b to system attribute "BOB_NOTIFY_BODY"
display notification b with title t sound name "Glass"
"#
            } else {
                r#"
set t to system attribute "BOB_NOTIFY_TITLE"
set b to system attribute "BOB_NOTIFY_BODY"
display notification b with title t
"#
            };
            let _ = tokio::process::Command::new("osascript")
                .args(["-e", script])
                .env("BOB_NOTIFY_TITLE", &title)
                .env("BOB_NOTIFY_BODY", &body)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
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
        let mut cmd = tokio::process::Command::new("notify-send");
        cmd.arg("--app-name=bob");
        if urgent.unwrap_or(false) {
            cmd.arg("--urgency=critical");
        }
        let _ = cmd
            .args(["--", &title, &body])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    Ok(true)
}

#[tauri::command]
async fn get_git_status(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: String,
) -> CmdResult<Value> {
    state.get_git_status(host_id, workspace).await.map_err(err)
}

#[tauri::command]
async fn get_git_diff(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: String,
    path: Option<String>,
) -> CmdResult<Value> {
    state
        .get_git_diff(host_id, workspace, path)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_workspace_files(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: String,
    query: String,
) -> CmdResult<Value> {
    state
        .list_workspace_files(host_id, workspace, query)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_workspace_dir(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: String,
    rel_path: Option<String>,
) -> CmdResult<Value> {
    state
        .list_workspace_dir(host_id, workspace, rel_path)
        .await
        .map_err(err)
}

#[tauri::command]
async fn read_workspace_file(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: String,
    rel_path: String,
) -> CmdResult<Value> {
    state
        .read_workspace_file(host_id, workspace, rel_path)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_host_directories(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    path: Option<String>,
) -> CmdResult<Value> {
    state
        .list_host_directories(host_id, path)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_memories(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: Option<String>,
) -> CmdResult<Value> {
    state.list_memories(host_id, workspace).await.map_err(err)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn create_memory(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    scope: String,
    directory: Option<String>,
    content: String,
    pinned: Option<bool>,
    enabled: Option<bool>,
    active_workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .create_memory(
            host_id,
            scope,
            directory,
            content,
            pinned,
            enabled,
            active_workspace,
        )
        .await
        .map_err(err)
}

#[tauri::command]
async fn update_memory(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    id: i64,
    content: String,
    active_workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .update_memory(host_id, id, content, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_memory_pinned(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    id: i64,
    pinned: bool,
    active_workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .set_memory_pinned(host_id, id, pinned, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_memory_enabled(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    id: i64,
    enabled: bool,
    active_workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .set_memory_enabled(host_id, id, enabled, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn move_memory_scope(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    id: i64,
    scope: String,
    directory: Option<String>,
    active_workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .move_memory_scope(host_id, id, scope, directory, active_workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn delete_memory(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    id: i64,
    active_workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .delete_memory(host_id, id, active_workspace)
        .await
        .map_err(err)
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
    host_id: Option<String>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .list_mcp_servers(host_id, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn save_mcp_server(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    input: SaveMcpServerInput,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .save_mcp_server(host_id, input, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn remove_mcp_server(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    name: String,
    scope: String,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .remove_mcp_server(host_id, name, scope, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn reload_mcp_servers(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    server_name: Option<String>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .reload_mcp_servers(host_id, server_name, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn list_lsp_servers(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .list_lsp_servers(host_id, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn save_lsp_server(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    input: SaveLspServerInput,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .save_lsp_server(host_id, input, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn remove_lsp_server(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    name: String,
    scope: String,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .remove_lsp_server(host_id, name, scope, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn reload_lsp_servers(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    server_name: Option<String>,
    workspace: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .reload_lsp_servers(host_id, server_name, workspace, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn read_config_file(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    path: String,
    workspace: Option<String>,
) -> CmdResult<Value> {
    state
        .read_config_file(host_id, path, workspace)
        .await
        .map_err(err)
}

#[tauri::command]
async fn write_config_file(
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    path: String,
    content: String,
    workspace: Option<String>,
    reload_server: Option<String>,
    session_id: Option<String>,
) -> CmdResult<Value> {
    state
        .write_config_file(host_id, path, content, workspace, reload_server, session_id)
        .await
        .map_err(err)
}

#[tauri::command]
async fn pty_spawn(
    app: AppHandle,
    state: State<'_, Arc<DesktopState>>,
    host_id: Option<String>,
    id: String,
    workspace: String,
    cols: u16,
    rows: u16,
) -> CmdResult<PtySpawnDto> {
    state
        .pty_spawn(&app, host_id, id, workspace, cols, rows)
        .await
        .map_err(err)
}

#[tauri::command]
async fn pty_write(state: State<'_, Arc<DesktopState>>, id: String, data: String) -> CmdResult<()> {
    state.pty_write(id, data).await.map_err(err)
}

#[tauri::command]
async fn pty_resize(
    state: State<'_, Arc<DesktopState>>,
    id: String,
    cols: u16,
    rows: u16,
) -> CmdResult<()> {
    state.pty_resize(id, cols, rows).await.map_err(err)
}

#[tauri::command]
async fn pty_kill(state: State<'_, Arc<DesktopState>>, id: String) -> CmdResult<()> {
    state.pty_kill(id).await.map_err(err)
}

#[tauri::command]
async fn set_browser_active(
    state: State<'_, Arc<DesktopState>>,
    session_id: String,
    generation: String,
    active: bool,
) -> CmdResult<()> {
    state
        .host
        .set_browser_active(session_id, generation, active)
        .await
        .map_err(err)
}

#[tauri::command]
fn sync_window_theme(window: Window, theme: String, background: [u8; 3]) -> CmdResult<()> {
    let appearance = match theme.as_str() {
        "system" => None,
        "light" => Some(Theme::Light),
        _ => Some(Theme::Dark),
    };
    let [r, g, b] = background;
    let _ = window.set_theme(appearance);
    window
        .set_background_color(Some(Color(r, g, b, 255)))
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn window_minimize(window: Window) -> CmdResult<()> {
    window.minimize().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_toggle_maximize(window: Window) -> CmdResult<bool> {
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
fn window_is_maximized(window: Window) -> CmdResult<bool> {
    window.is_maximized().map_err(|e| e.to_string())
}

#[tauri::command]
fn window_close(window: Window) -> CmdResult<()> {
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

// Capabilities alone do not restrict custom application commands.
fn main_webview_only(
    handler: impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static,
) -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
    move |invoke| {
        if invoke.message.webview().label() != "main" {
            invoke.resolver.reject("Unavailable in the preview");
            return true;
        }
        handler(invoke)
    }
}

fn main() {
    ensure_helper_env();
    let state = Arc::new(DesktopState::new().expect("initialize bob desktop state"));
    let state_for_setup = state.clone();
    let state_for_close = state.clone();
    let state_for_exit = state.clone();

    let closing = Arc::new(AtomicBool::new(false));
    tauri::Builder::default()
        .manage(state)
        .manage(browser::BrowserState::default())
        .on_page_load(browser::on_page_load)
        .setup(move |app| {
            state_for_setup.start_event_bridges(app.handle().clone());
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
                    let handle = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move {
                        state.shutdown().await;
                        handle.exit(0);
                    });
                }
            }
        })
        .invoke_handler(main_webview_only(tauri::generate_handler![
            set_browser_active,
            browser::browser_sync,
            browser::browser_reload,
            browser::browser_close,
            list_machines,
            pair_machine,
            connect_machine,
            disconnect_machine,
            remove_machine,
            get_bootstrap,
            list_sessions,
            search_content,
            read_clipboard,
            read_image_files,
            preview_session,
            open_session,
            close_session,
            fork_session,
            rename_session,
            delete_session,
            create_session,
            get_view,
            get_metadata,
            get_thread_turns,
            get_entry_text,
            get_tool_input,
            get_tool_output,
            get_attachment,
            get_approval_options,
            list_prompt_commands,
            expand_prompt_command,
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
            list_models,
            set_model,
            get_storage_stats,
            get_stats,
            get_diagnose,
            get_session_trace,
            get_trace_manifest,
            get_git_status,
            get_git_diff,
            list_workspace_files,
            list_workspace_dir,
            read_workspace_file,
            list_host_directories,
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
            get_notification_status,
            open_notification_settings,
            send_notification,
            sync_window_theme,
            window_minimize,
            window_toggle_maximize,
            window_is_maximized,
            window_close,
        ]))
        .build(tauri::generate_context!())
        .expect("error while building bob desktop")
        .run(move |_app_handle, event| match event {
            RunEvent::Ready => {
                #[cfg(target_os = "macos")]
                unsafe {
                    bob_macos_set_app_icon(MACOS_DOCK_ICON_PNG.as_ptr(), MACOS_DOCK_ICON_PNG.len());
                    bob_macos_init_notifications();
                }
            }
            RunEvent::Exit => {
                state_for_exit.pty.kill_all();
            }
            _ => {}
        });
}
