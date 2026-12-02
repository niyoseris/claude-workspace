mod files;
mod models;
mod pty;
mod sessions;
mod store;

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(pty::PtyState::default())
        .invoke_handler(tauri::generate_handler![
            store::load_state,
            store::save_state,
            store::debug_log,
            store::smoke_mode,
            models::list_models,
            sessions::list_sessions,
            sessions::move_session,
            files::list_dir,
            files::read_file,
            pty::pty_spawn,
            pty::pty_write,
            pty::pty_resize,
            pty::pty_kill,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Claude Workspace");
}
