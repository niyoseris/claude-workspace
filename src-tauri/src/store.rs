use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: String,
    pub path: String,
    pub name: String,
    #[serde(default)]
    pub last_used: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    #[serde(default)]
    pub workspaces: Vec<Workspace>,
    #[serde(default)]
    pub last_model: Option<String>,
    #[serde(default)]
    pub last_effort: Option<String>,
    #[serde(default)]
    pub last_thinking: Option<String>,
    #[serde(default)]
    pub last_workspace_id: Option<String>,
}

fn state_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|error| format!("Uygulama veri klasörü bulunamadı: {error}"))?;
    fs::create_dir_all(&dir).map_err(|error| format!("Klasör oluşturulamadı: {error}"))?;
    Ok(dir.join("state.json"))
}

#[tauri::command]
pub fn load_state(app: AppHandle) -> AppState {
    let Ok(path) = state_path(&app) else {
        return AppState::default();
    };
    let Ok(text) = fs::read_to_string(path) else {
        return AppState::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

#[tauri::command]
pub fn smoke_mode() -> bool {
    std::env::var("CLAUDE_WORKSPACE_SMOKE")
        .map(|value| value == "1")
        .unwrap_or(false)
}

#[tauri::command]
pub fn debug_log(app: AppHandle, line: String) {
    let Ok(dir) = app.path().app_data_dir() else {
        return;
    };
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("boot.log");
    if line == "module loaded" {
        let _ = fs::write(&path, "");
    }
    if let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(path) {
        use std::io::Write;
        let _ = writeln!(file, "{line}");
    }
}

#[tauri::command]
pub fn save_state(app: AppHandle, state: AppState) -> Result<(), String> {
    let path = state_path(&app)?;
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(&state).map_err(|error| error.to_string())?;
    fs::write(&tmp, text).map_err(|error| format!("Ayarlar yazılamadı: {error}"))?;
    fs::rename(&tmp, &path).map_err(|error| format!("Ayarlar taşınamadı: {error}"))?;
    Ok(())
}
