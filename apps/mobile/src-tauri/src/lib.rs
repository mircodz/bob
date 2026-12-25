mod commands;
mod state;

use state::MobileState;
use std::path::PathBuf;
use tauri::Manager;

fn resolve_data_dir(app: &tauri::App) -> PathBuf {
    if let Ok(override_dir) = std::env::var("BOB_MOBILE_DATA_DIR") {
        if !override_dir.trim().is_empty() {
            return PathBuf::from(override_dir);
        }
    }
    if let Ok(dir) = app.path().app_data_dir() {
        return dir.join("remote");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".bob")
        .join("mobile")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(mobile)]
    let builder = builder.plugin(tauri_plugin_barcode_scanner::init());

    builder
        .setup(|app| {
            let data_dir = resolve_data_dir(app);
            app.manage(MobileState::new(data_dir));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::mobile_device_info,
            commands::list_machines,
            commands::connection_status,
            commands::pair_machine,
            commands::connect_machine,
            commands::disconnect_machine,
            commands::remove_machine,
            commands::get_bootstrap,
            commands::list_sessions,
            commands::search_content,
            commands::preview_session,
            commands::open_session,
            commands::close_session,
            commands::fork_session,
            commands::rename_session,
            commands::delete_session,
            commands::create_session,
            commands::get_view,
            commands::get_metadata,
            commands::get_thread_turns,
            commands::get_entry_text,
            commands::get_tool_input,
            commands::get_tool_output,
            commands::get_attachment,
            commands::get_approval_options,
            commands::submit_message,
            commands::steer_submission,
            commands::recall_submission,
            commands::stop_thread,
            commands::resume_thread,
            commands::compact_thread,
            commands::clear_thread,
            commands::unwind_thread,
            commands::get_job_output,
            commands::stop_job,
            commands::decide_approval,
            commands::answer_question,
            commands::decide_plan,
            commands::set_permission_mode,
            commands::set_yolo,
            commands::set_model,
            commands::get_stats,
            commands::get_diagnose,
            commands::get_session_trace,
            commands::get_trace_manifest,
            commands::get_git_status,
            commands::get_git_diff,
            commands::list_workspace_files,
            commands::list_workspace_dir,
            commands::read_workspace_file,
            commands::pty_spawn,
            commands::pty_write,
            commands::pty_resize,
            commands::pty_kill,
            commands::list_memories,
        ])
        .run(tauri::generate_context!())
        .expect("error while running bob Remote");
}
