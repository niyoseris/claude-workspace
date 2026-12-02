use portable_pty::{
    native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize,
};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, State};

struct PtyHandle {
    writer: Box<dyn Write + Send>,
    master: Box<dyn MasterPty + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
}

#[derive(Default)]
pub struct PtyState {
    sessions: Mutex<HashMap<String, PtyHandle>>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DataPayload {
    id: String,
    data: Vec<u8>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct ExitPayload {
    id: String,
    code: Option<i32>,
}

fn ollama_bin() -> String {
    const CANDIDATES: &[&str] = &[
        "/usr/local/bin/ollama",
        "/opt/homebrew/bin/ollama",
        "/Applications/Ollama.app/Contents/Resources/ollama",
    ];
    for candidate in CANDIDATES {
        if Path::new(candidate).exists() {
            return (*candidate).to_string();
        }
    }
    "ollama".to_string()
}

fn path_environment() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    format!(
        "{home}/.local/bin:{home}/go/bin:/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"
    )
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[derive(Default)]
pub struct TaskState {
    unread: AtomicUsize,
}

/// Writes the shared event hook and returns a per-session Claude Code settings
/// file. The hook appends the session id when the agent finishes a turn; the
/// app turns that into a Dock badge and an in-app banner.
fn write_task_hook_settings(app: &AppHandle, session_id: &str) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_data_dir()
        .map_err(|error| error.to_string())?
        .join("hooks");
    write_task_hook_settings_to(&base, session_id)
}

fn write_task_hook_settings_to(base: &Path, session_id: &str) -> Result<PathBuf, String> {
    fs::create_dir_all(base).map_err(|error| error.to_string())?;
    let _ = fs::remove_file(base.join("notify.applescript"));

    let script = base.join("notify.sh");
    let script_body = r#"#!/bin/sh
session="$1"
dir=$(CDPATH= cd "$(dirname "$0")" && pwd)
printf '%s\n' "$session" >> "$dir/events.log"
exit 0
"#;
    fs::write(&script, script_body).map_err(|error| error.to_string())?;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .map_err(|error| error.to_string())?;

    let command = format!(
        "/bin/sh {} {}",
        shell_quote(&script.to_string_lossy()),
        shell_quote(session_id)
    );
    let settings = serde_json::json!({
        "hooks": {
            "Stop": [
                {
                    "matcher": "*",
                    "hooks": [
                        { "type": "command", "command": command }
                    ]
                }
            ]
        }
    });
    let path = base.join(format!("settings-{session_id}.json"));
    let payload =
        serde_json::to_string_pretty(&settings).map_err(|error| error.to_string())?;
    fs::write(&path, payload).map_err(|error| error.to_string())?;
    Ok(path)
}

/// Watches the hook's event file and turns completions into a Dock badge,
/// a Dock bounce and a `task:done` event for the webview.
pub fn start_task_event_watcher(app: AppHandle) {
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_millis(500));
        let Ok(base) = app
            .path()
            .app_data_dir()
            .map(|dir| dir.join("hooks"))
        else {
            continue;
        };
        let events = base.join("events.log");
        if !events.is_file() {
            continue;
        }
        let drained = base.join(format!("events.drain.{}", std::process::id()));
        if fs::rename(&events, &drained).is_err() {
            continue;
        }
        let Ok(text) = fs::read_to_string(&drained) else {
            let _ = fs::remove_file(&drained);
            continue;
        };
        let _ = fs::remove_file(&drained);

        for session_id in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            let _ = app.emit("task:done", session_id.to_string());
            let count = app.state::<TaskState>().unread.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.set_badge_count(Some(count as i64));
                let _ = window
                    .request_user_attention(Some(tauri::UserAttentionType::Informational));
            }
        }
    });
}

#[tauri::command]
pub fn set_dock_badge(
    app: AppHandle,
    state: State<'_, TaskState>,
    count: i64,
) -> Result<(), String> {
    let count = count.max(0) as usize;
    state.unread.store(count, Ordering::SeqCst);
    if let Some(window) = app.get_webview_window("main") {
        window
            .set_badge_count(if count > 0 { Some(count as i64) } else { None })
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

#[tauri::command]
pub fn pty_spawn(
    app: AppHandle,
    state: State<'_, PtyState>,
    id: String,
    workspace: String,
    model: String,
    effort: String,
    resume: Option<String>,
    cols: u16,
    rows: u16,
) -> Result<String, String> {
    if id.trim().is_empty() {
        return Err("Oturum kimliği boş olamaz".to_string());
    }
    if state.sessions.lock().unwrap().contains_key(&id) {
        return Err("Bu oturum kimliği zaten kullanılıyor".to_string());
    }
    let workspace_path = PathBuf::from(&workspace);
    if !workspace_path.is_dir() {
        return Err(format!("Klasör bulunamadı: {workspace}"));
    }

    let pty_system = native_pty_system();
    let pair = pty_system
        .openpty(PtySize {
            rows: rows.max(8),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| format!("Terminal açılamadı: {error}"))?;

    let mut command = CommandBuilder::new(ollama_bin());
    for (key, value) in std::env::vars() {
        command.env(key, value);
    }
    command.env("PATH", path_environment());
    command.env("TERM", "xterm-256color");
    command.env("COLORTERM", "truecolor");

    let settings_path = write_task_hook_settings(&app, &id).ok();

    command.arg("launch");
    command.arg("claude");
    command.arg("--yes");
    command.arg("--model");
    command.arg(&model);
    command.arg("--");
    command.arg("--effort");
    command.arg(&effort);
    if let Some(session) = resume.as_deref().map(str::trim).filter(|value| !value.is_empty()) {
        command.arg("--resume");
        command.arg(session);
    }
    if let Some(settings) = settings_path.as_ref() {
        command.arg("--settings");
        command.arg(settings);
    }
    command.cwd(&workspace_path);

    let mut child = pair
        .slave
        .spawn_command(command)
        .map_err(|error| format!("Claude Code başlatılamadı: {error}"))?;
    let killer = child.clone_killer();
    let mut reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| format!("Terminal okunamadı: {error}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| format!("Terminal yazılamadı: {error}"))?;
    drop(pair.slave);

    state.sessions.lock().unwrap().insert(
        id.clone(),
        PtyHandle {
            writer,
            master: pair.master,
            killer,
        },
    );

    let event_app = app.clone();
    let event_id = id.clone();
    let settings_cleanup = settings_path;
    std::thread::spawn(move || {
        let mut buffer = [0_u8; 8192];
        loop {
            match reader.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    let _ = event_app.emit(
                        "pty:data",
                        DataPayload {
                            id: event_id.clone(),
                            data: buffer[..count].to_vec(),
                        },
                    );
                }
                Err(_) => break,
            }
        }

        let code = child.wait().ok().map(|status| status.exit_code() as i32);
        if let Some(path) = settings_cleanup {
            let _ = fs::remove_file(path);
        }
        if let Some(managed) = event_app.try_state::<PtyState>() {
            if let Ok(mut sessions) = managed.sessions.lock() {
                sessions.remove(&event_id);
            }
        }
        let _ = event_app.emit("pty:exit", ExitPayload { id: event_id, code });
    });

    Ok(id)
}

#[tauri::command]
pub fn pty_write(state: State<'_, PtyState>, id: String, data: String) -> Result<(), String> {
    let mut sessions = state.sessions.lock().unwrap();
    let handle = sessions
        .get_mut(&id)
        .ok_or_else(|| "Oturum bulunamadı".to_string())?;
    handle
        .writer
        .write_all(data.as_bytes())
        .map_err(|error| format!("Terminale yazılamadı: {error}"))?;
    handle
        .writer
        .flush()
        .map_err(|error| format!("Terminal temizlenemedi: {error}"))
}

#[tauri::command]
pub fn pty_resize(
    state: State<'_, PtyState>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let sessions = state.sessions.lock().unwrap();
    let handle = sessions
        .get(&id)
        .ok_or_else(|| "Oturum bulunamadı".to_string())?;
    handle
        .master
        .resize(PtySize {
            rows: rows.max(8),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| format!("Terminal boyutlandırılamadı: {error}"))
}

#[tauri::command]
pub fn pty_kill(state: State<'_, PtyState>, id: String) -> Result<(), String> {
    if let Some(mut handle) = state.sessions.lock().unwrap().remove(&id) {
        let _ = handle.killer.kill();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_shell_arguments() {
        assert_eq!(shell_quote("simple"), "'simple'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn writes_task_hook_settings_and_event() {
        let base = std::env::temp_dir().join(format!("cw-task-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let path = write_task_hook_settings_to(&base, "session-1").unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        let command = settings["hooks"]["Stop"][0]["hooks"][0]["command"]
            .as_str()
            .unwrap();
        assert!(command.contains("'session-1'"));
        assert!(base.join("notify.sh").is_file());
        let mode = fs::metadata(base.join("notify.sh"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o111, 0o111);

        let status = std::process::Command::new("/bin/sh")
            .arg(base.join("notify.sh"))
            .arg("session-1")
            .status()
            .unwrap();
        assert!(status.success());
        let events = fs::read_to_string(base.join("events.log")).unwrap();
        assert_eq!(events.trim(), "session-1");
        let _ = fs::remove_dir_all(&base);
    }
}
