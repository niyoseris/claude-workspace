use portable_pty::{
    native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize,
};
use serde::Serialize;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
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
