mod files;
mod models;
mod proxy;
mod pty;
mod sessions;
mod store;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(pty::PtyState::default())
        .manage(pty::TaskState::default())
        .setup(|app| {
            let _ = proxy::start_proxy();
            pty::start_task_event_watcher(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            store::load_state,
            store::save_state,
            store::debug_log,
            store::smoke_mode,
            models::list_models,
            models::model_thinking,
            sessions::list_sessions,
            sessions::move_session,
            files::list_dir,
            files::read_file,
            pty::pty_spawn,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_kill,
            pty::set_dock_badge,
            pty::session_processes,
            pty::open_privacy_settings,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Claude Workspace");
}
