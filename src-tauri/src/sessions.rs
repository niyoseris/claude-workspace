use serde::Serialize;
use serde_json::Value;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub started_at: Option<String>,
    pub last_active: i64,
    pub cwd: String,
    pub size: u64,
}

/// Claude Code stores a project's sessions under a directory named after the
/// absolute path, with every non-alphanumeric character replaced by a dash.
pub fn encode_project_dir(path: &str) -> String {
    path.chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' {
                character
            } else {
                '-'
            }
        })
        .collect()
}

fn projects_root() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .map(|home| home.join(".claude").join("projects"))
}

fn same_path(left: &str, right: &str) -> bool {
    if left == right {
        return true;
    }
    match (fs::canonicalize(left), fs::canonicalize(right)) {
        (Ok(left), Ok(right)) => left == right,
        _ => left.trim_end_matches('/') == right.trim_end_matches('/'),
    }
}

fn human_text(record: &Value) -> Option<String> {
    let origin = record.get("origin").and_then(|value| value.get("kind"));
    if let Some(kind) = origin.and_then(|value| value.as_str()) {
        if kind != "human" {
            return None;
        }
    }

    let content = record.get("message")?.get("content")?;
    let text = match content {
        Value::String(text) => text.clone(),
        Value::Array(items) => {
            let mut parts = Vec::new();
            for item in items {
                match item.get("type").and_then(|value| value.as_str()) {
                    Some("text") => {
                        if let Some(text) = item.get("text").and_then(|value| value.as_str()) {
                            parts.push(text.to_string());
                        }
                    }
                    Some("tool_result") => return None,
                    _ => {}
                }
            }
            parts.join(" ")
        }
        _ => return None,
    };

    let trimmed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with('<') && trimmed.contains("command-") {
        return None;
    }

    let mut title: String = trimmed.chars().take(140).collect();
    if trimmed.chars().count() > 140 {
        title.push('…');
    }
    Some(title)
}

fn read_session(path: &Path, workspace_filter: Option<&str>) -> Option<SessionInfo> {
    let metadata = fs::metadata(path).ok()?;
    let last_active = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()?
        .as_millis() as i64;
    let size = metadata.len();
    let file = File::open(path).ok()?;

    let mut cwd: Option<String> = None;
    let mut title: Option<String> = None;
    let mut started_at: Option<String> = None;

    for line in BufReader::new(file).lines().take(800) {
        let Ok(line) = line else { break };
        if line.len() > 4_000_000 {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };

        if cwd.is_none() {
            if let Some(value) = record.get("cwd").and_then(|value| value.as_str()) {
                if !value.is_empty() {
                    cwd = Some(value.to_string());
                }
            }
        }

        if started_at.is_none() {
            if let Some(value) = record.get("timestamp").and_then(|value| value.as_str()) {
                started_at = Some(value.to_string());
            }
        }

        if title.is_none() && record.get("type").and_then(|value| value.as_str()) == Some("user") {
            title = human_text(&record);
        }

        if cwd.is_some() && title.is_some() && started_at.is_some() {
            break;
        }
    }

    let cwd = cwd.unwrap_or_default();
    if let Some(filter) = workspace_filter {
        if !same_path(&cwd, filter) {
            return None;
        }
    }

    let id = path.file_stem()?.to_string_lossy().to_string();
    Some(SessionInfo {
        id,
        title: title.unwrap_or_else(|| "Yeni session".to_string()),
        started_at,
        last_active,
        cwd,
        size,
    })
}

fn scan_dir(dir: &Path, filter: Option<&str>, out: &mut Vec<SessionInfo>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("jsonl") {
            continue;
        }
        if let Some(session) = read_session(&path, filter) {
            out.push(session);
        }
    }
}

fn collect_sessions(workspace: &str) -> Result<Vec<SessionInfo>, String> {
    let root = projects_root().ok_or_else(|| "~/.claude/projects bulunamadı".to_string())?;
    if !root.is_dir() {
        return Ok(Vec::new());
    }

    let direct = root.join(encode_project_dir(workspace));
    let mut out = Vec::new();
    if direct.is_dir() {
        scan_dir(&direct, None, &mut out);
    } else {
        for entry in fs::read_dir(&root).map_err(|error| error.to_string())?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan_dir(&path, Some(workspace), &mut out);
            }
        }
    }

    out.sort_by(|left, right| right.last_active.cmp(&left.last_active));
    Ok(out)
}

#[tauri::command]
pub async fn list_sessions(workspace: String) -> Result<Vec<SessionInfo>, String> {
    tauri::async_runtime::spawn_blocking(move || collect_sessions(&workspace))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_claude_project_directories() {
        assert_eq!(
            encode_project_dir("/Users/alice/Projects/app"),
            "-Users-alice-Projects-app"
        );
        assert_eq!(
            encode_project_dir("/Users/alice/Projects/My App 2026-2027"),
            "-Users-alice-Projects-My-App-2026-2027"
        );
    }

    #[test]
    fn extracts_human_prompt_and_skips_tool_results() {
        let record: Value = serde_json::from_str(
            r#"{"type":"user","origin":{"kind":"human"},"message":{"role":"user","content":"  merhaba   dünya  "}}"#,
        )
        .unwrap();
        assert_eq!(human_text(&record).as_deref(), Some("merhaba dünya"));

        let tool: Value = serde_json::from_str(
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"x"}]}}"#,
        )
        .unwrap();
        assert_eq!(human_text(&tool), None);
    }
}
