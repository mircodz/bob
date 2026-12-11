#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod bridge;
mod dto;

use bob_kernel::{
    ApprovalOptions, Diagnosis, MetadataSnapshot, PermissionGrant, PermissionMode, Receipt, Stats,
    View,
};
use bridge::DesktopState;
use dto::{BootstrapDto, OpenedSessionDto, PreviewSessionDto, SessionListDto};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State, WindowEvent};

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
async fn get_view(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
    before: Option<i64>,
    limit: Option<usize>,
) -> CmdResult<View> {
    state.get_view(thread_id, before, limit).await.map_err(err)
}

#[tauri::command]
async fn get_metadata(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
) -> CmdResult<Option<MetadataSnapshot>> {
    state.get_metadata(thread_id).await.map_err(err)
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
async fn get_approval_options(
    state: State<'_, Arc<DesktopState>>,
    operation_id: String,
    revision: i64,
) -> CmdResult<ApprovalOptions> {
    state
        .get_approval_options(operation_id, revision)
        .await
        .map_err(err)
}

#[tauri::command]
async fn submit_message(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
    text: String,
    steer: bool,
) -> CmdResult<Receipt> {
    state
        .submit_message(thread_id, text, steer)
        .await
        .map_err(err)
}

#[tauri::command]
async fn stop_thread(state: State<'_, Arc<DesktopState>>, thread_id: String) -> CmdResult<Receipt> {
    state.stop_thread(thread_id).await.map_err(err)
}

#[tauri::command]
async fn resume_thread(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state.resume_thread(thread_id).await.map_err(err)
}

#[tauri::command]
async fn compact_thread(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
) -> CmdResult<Receipt> {
    state.compact_thread(thread_id).await.map_err(err)
}

#[tauri::command]
async fn stop_job(state: State<'_, Arc<DesktopState>>, job_id: String) -> CmdResult<Receipt> {
    state.stop_job(job_id).await.map_err(err)
}

#[tauri::command]
async fn decide_approval(
    state: State<'_, Arc<DesktopState>>,
    operation_id: String,
    revision: i64,
    approve: bool,
    grant: Option<PermissionGrant>,
) -> CmdResult<Receipt> {
    state
        .decide_approval(operation_id, revision, approve, grant)
        .await
        .map_err(err)
}

#[tauri::command]
async fn answer_question(
    state: State<'_, Arc<DesktopState>>,
    operation_id: String,
    revision: i64,
    answer: String,
) -> CmdResult<Receipt> {
    state
        .answer_question(operation_id, revision, answer)
        .await
        .map_err(err)
}

#[tauri::command]
async fn decide_plan(
    state: State<'_, Arc<DesktopState>>,
    operation_id: String,
    revision: i64,
    approve: bool,
    feedback: Option<String>,
) -> CmdResult<Receipt> {
    state
        .decide_plan(operation_id, revision, approve, feedback)
        .await
        .map_err(err)
}

#[tauri::command]
async fn set_permission_mode(
    state: State<'_, Arc<DesktopState>>,
    mode: PermissionMode,
) -> CmdResult<Receipt> {
    state.set_permission_mode(mode).await.map_err(err)
}

#[tauri::command]
async fn set_yolo(state: State<'_, Arc<DesktopState>>, enabled: bool) -> CmdResult<Receipt> {
    state.set_yolo(enabled).await.map_err(err)
}

#[tauri::command]
async fn set_model(
    state: State<'_, Arc<DesktopState>>,
    thread_id: String,
    model: String,
    reasoning: Option<String>,
) -> CmdResult<bob_kernel::SessionSnapshot> {
    state
        .set_model(thread_id, model, reasoning)
        .await
        .map_err(err)
}

#[tauri::command]
async fn get_stats(state: State<'_, Arc<DesktopState>>, days: Option<u32>) -> CmdResult<Stats> {
    state.get_stats(days).await.map_err(err)
}

#[tauri::command]
async fn get_diagnose(state: State<'_, Arc<DesktopState>>) -> CmdResult<Diagnosis> {
    state.get_diagnose().await.map_err(err)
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
        use std::os::windows::process::CommandExt;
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
    let state_for_close = state.clone();

    tauri::Builder::default()
        .manage(state)
        .on_window_event(move |window, event| {
            if let WindowEvent::CloseRequested { .. } = event {
                let state = state_for_close.clone();
                let handle = window.app_handle().clone();
                tauri::async_runtime::spawn(async move {
                    state.shutdown().await;
                    handle.exit(0);
                });
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_bootstrap,
            list_sessions,
            preview_session,
            open_session,
            create_session,
            get_view,
            get_metadata,
            get_entry_text,
            get_tool_output,
            get_approval_options,
            submit_message,
            stop_thread,
            resume_thread,
            compact_thread,
            stop_job,
            decide_approval,
            answer_question,
            decide_plan,
            set_permission_mode,
            set_yolo,
            set_model,
            get_stats,
            get_diagnose,
            pick_folder,
        ])
        .run(tauri::generate_context!())
        .expect("error while running bob desktop");
}
