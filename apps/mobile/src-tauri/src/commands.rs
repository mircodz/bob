use crate::state::{ConnectionStateEvent, DeviceInfoDto, MobileState};
use bob_p2p::PairedMachine;
use bob_rpc::{ImageAttachmentInput, RpcRequest};
use serde_json::Value;
use tauri::{AppHandle, State};

fn err_str(err: anyhow::Error) -> String {
    err.to_string()
}

// ---------------------------------------------------------------------------
// Machine & pairing management
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn mobile_device_info(state: State<'_, MobileState>) -> Result<DeviceInfoDto, String> {
    state.device_info().await.map_err(err_str)
}

#[tauri::command]
pub async fn list_machines(state: State<'_, MobileState>) -> Result<Vec<PairedMachine>, String> {
    state.list_machines().await.map_err(err_str)
}

#[tauri::command]
pub async fn connection_status(
    state: State<'_, MobileState>,
) -> Result<ConnectionStateEvent, String> {
    Ok(state.connection_status().await)
}

#[tauri::command]
pub async fn pair_machine(
    app: AppHandle,
    state: State<'_, MobileState>,
    ticket_uri: String,
    device_name: Option<String>,
) -> Result<ConnectionStateEvent, String> {
    state
        .pair_and_connect(&app, &ticket_uri, device_name)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn connect_machine(
    app: AppHandle,
    state: State<'_, MobileState>,
    endpoint_id: String,
) -> Result<ConnectionStateEvent, String> {
    state
        .connect_machine(&app, &endpoint_id)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn disconnect_machine(
    app: AppHandle,
    state: State<'_, MobileState>,
) -> Result<(), String> {
    state.disconnect(&app).await;
    Ok(())
}

#[tauri::command]
pub async fn remove_machine(
    app: AppHandle,
    state: State<'_, MobileState>,
    endpoint_id: String,
) -> Result<bool, String> {
    state
        .remove_machine(&app, &endpoint_id)
        .await
        .map_err(err_str)
}

// ---------------------------------------------------------------------------
// Remote bob RPC forwarding (matches Desktop command signatures & DTOs)
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_bootstrap(state: State<'_, MobileState>) -> Result<Value, String> {
    state.rpc(RpcRequest::GetBootstrap).await.map_err(err_str)
}

#[tauri::command]
pub async fn list_sessions(
    state: State<'_, MobileState>,
    search: Option<String>,
    workspace: Option<String>,
    before: Option<i64>,
    limit: Option<usize>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::ListSessions {
            search,
            workspace,
            before,
            limit,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn search_content(
    state: State<'_, MobileState>,
    query: String,
    workspace: Option<String>,
    session_id: Option<String>,
    thread_id: Option<String>,
    before_sequence: Option<i64>,
    limit: Option<usize>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::SearchContent {
            query,
            workspace,
            session_id,
            thread_id,
            before_sequence,
            limit,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn preview_session(
    state: State<'_, MobileState>,
    session_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::PreviewSession { session_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn open_session(
    state: State<'_, MobileState>,
    session_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::OpenSession { session_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn close_session(
    state: State<'_, MobileState>,
    session_id: String,
) -> Result<(), String> {
    state
        .rpc(RpcRequest::CloseSession { session_id })
        .await
        .map(|_| ())
        .map_err(err_str)
}

#[tauri::command]
pub async fn fork_session(
    state: State<'_, MobileState>,
    session_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::ForkSession { session_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn rename_session(
    state: State<'_, MobileState>,
    session_id: String,
    title: String,
) -> Result<String, String> {
    state
        .rpc(RpcRequest::RenameSession { session_id, title })
        .await
        .and_then(|v| serde_json::from_value(v).map_err(Into::into))
        .map_err(err_str)
}

#[tauri::command]
pub async fn delete_session(
    state: State<'_, MobileState>,
    session_id: String,
) -> Result<bool, String> {
    state
        .rpc(RpcRequest::DeleteSession { session_id })
        .await
        .map(|v| serde_json::from_value(v).unwrap_or(true))
        .map_err(err_str)
}

#[tauri::command]
pub async fn create_session(
    state: State<'_, MobileState>,
    workspace: String,
    model: Option<String>,
    reasoning: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::CreateSession {
            workspace,
            model,
            reasoning,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_view(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
    before: Option<i64>,
    after: Option<i64>,
    around: Option<i64>,
    limit: Option<usize>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetView {
            session_id,
            thread_id,
            before,
            after,
            around,
            limit,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_metadata(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetMetadata {
            session_id,
            thread_id,
            tracked: None,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_thread_turns(
    state: State<'_, MobileState>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetThreadTurns { thread_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_entry_text(
    state: State<'_, MobileState>,
    thread_id: String,
    sequence: i64,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetEntryText {
            thread_id,
            sequence,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_tool_input(
    state: State<'_, MobileState>,
    operation_id: String,
    host_id: Option<String>,
) -> Result<Value, String> {
    state
        .rpc_on(host_id, RpcRequest::GetToolInput { operation_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_tool_output(
    state: State<'_, MobileState>,
    operation_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetToolOutput { operation_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_attachment(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    attachment_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetAttachment {
            session_id,
            attachment_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_approval_options(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetApprovalOptions {
            session_id,
            operation_id,
            revision,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn submit_message(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
    text: String,
    steer: bool,
    attachments: Option<Vec<ImageAttachmentInput>>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::SubmitMessage {
            session_id,
            thread_id,
            text,
            steer,
            attachments,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn stop_thread(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::StopThread {
            session_id,
            thread_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn resume_thread(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::ResumeThread {
            session_id,
            thread_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn compact_thread(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::CompactThread {
            session_id,
            thread_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn clear_thread(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::ClearThread {
            session_id,
            thread_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn unwind_thread(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::UnwindThread {
            session_id,
            thread_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_job_output(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    job_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetJobOutput { session_id, job_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn stop_job(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    job_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::StopJob { session_id, job_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn decide_approval(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    approve: bool,
    grant: Option<Value>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::DecideApproval {
            session_id,
            operation_id,
            revision,
            approve,
            grant,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn answer_question(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    answer: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::AnswerQuestion {
            session_id,
            operation_id,
            revision,
            answer,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn decide_plan(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    operation_id: String,
    revision: i64,
    approve: bool,
    feedback: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::DecidePlan {
            session_id,
            operation_id,
            revision,
            approve,
            feedback,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn set_permission_mode(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    mode: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::SetPermissionMode { session_id, mode })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn set_yolo(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    enabled: bool,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::SetYolo {
            session_id,
            enabled,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn set_model(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: String,
    model: String,
    reasoning: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::SetModel {
            session_id,
            thread_id,
            model,
            reasoning,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_stats(state: State<'_, MobileState>, days: Option<u32>) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetStats { days })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_diagnose(
    state: State<'_, MobileState>,
    session_id: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetDiagnose { session_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn steer_submission(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: Option<String>,
    submission_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::SteerSubmission {
            session_id,
            thread_id,
            submission_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn recall_submission(
    state: State<'_, MobileState>,
    session_id: Option<String>,
    thread_id: Option<String>,
    submission_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::RecallSubmission {
            session_id,
            thread_id,
            submission_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_session_trace(
    state: State<'_, MobileState>,
    session_id: String,
    thread_id: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetSessionTrace {
            session_id,
            thread_id,
        })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_trace_manifest(
    state: State<'_, MobileState>,
    artifact_id: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetTraceManifest { artifact_id })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_git_status(
    state: State<'_, MobileState>,
    workspace: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetGitStatus { workspace })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn get_git_diff(
    state: State<'_, MobileState>,
    workspace: String,
    path: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::GetGitDiff { workspace, path })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn list_workspace_files(
    state: State<'_, MobileState>,
    workspace: String,
    query: String,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::ListWorkspaceFiles { workspace, query })
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn list_workspace_dir(
    state: State<'_, MobileState>,
    workspace: String,
    rel_path: Option<String>,
    host_id: Option<String>,
) -> Result<Value, String> {
    state
        .rpc_on(
            host_id,
            RpcRequest::ListWorkspaceDir {
                workspace,
                rel_path,
            },
        )
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn read_workspace_file(
    state: State<'_, MobileState>,
    workspace: String,
    rel_path: String,
    host_id: Option<String>,
) -> Result<Value, String> {
    state
        .rpc_on(
            host_id,
            RpcRequest::ReadWorkspaceFile {
                workspace,
                rel_path,
            },
        )
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn pty_spawn(
    app: AppHandle,
    state: State<'_, MobileState>,
    host_id: Option<String>,
    id: String,
    workspace: String,
    cols: u16,
    rows: u16,
) -> Result<Value, String> {
    state
        .pty_spawn(app, host_id, id, workspace, cols, rows)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn pty_write(
    app: AppHandle,
    state: State<'_, MobileState>,
    id: String,
    data: String,
) -> Result<(), String> {
    state.pty_write(&app, &id, data).await.map_err(err_str)
}

#[tauri::command]
pub async fn pty_resize(
    app: AppHandle,
    state: State<'_, MobileState>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state
        .pty_resize(&app, &id, cols, rows)
        .await
        .map_err(err_str)
}

#[tauri::command]
pub async fn pty_kill(state: State<'_, MobileState>, id: String) -> Result<(), String> {
    state.pty_kill(&id).await.map_err(err_str)
}

#[tauri::command]
pub async fn list_memories(
    state: State<'_, MobileState>,
    workspace: Option<String>,
) -> Result<Value, String> {
    state
        .rpc(RpcRequest::ListMemories { workspace })
        .await
        .map_err(err_str)
}
