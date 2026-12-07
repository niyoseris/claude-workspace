use chrono::DateTime;
use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    pub requests: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read_tokens: u64,
    pub cache_creation_tokens: u64,
    pub thinking_tokens: u64,
    pub total_tokens: u64,
    pub thinking_ms: u64,
    pub active_ms: u64,
    pub thinking_mode: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: String,
    pub title: String,
    pub started_at: Option<String>,
    pub last_active: i64,
    pub cwd: String,
    pub size: u64,
    pub effort: Option<String>,
    pub stats: SessionStats,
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

fn record_effort(record: &Value) -> Option<String> {
    record
        .get("effort")
        .and_then(|value| value.as_str())
        .or_else(|| {
            record
                .get("params")
                .and_then(|value| value.get("output_config"))
                .and_then(|value| value.get("effort"))
                .and_then(|value| value.as_str())
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

struct CachedStats {
    modified: i64,
    size: u64,
    stats: SessionStats,
}

fn stats_cache() -> &'static Mutex<HashMap<PathBuf, CachedStats>> {
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedStats>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn parse_timestamp(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|timestamp| timestamp.timestamp_millis())
}

/// Reads the whole session once, but only parses lines that can carry usage or
/// timing data. Results are cached by path + mtime + size.
fn compute_stats(path: &Path) -> SessionStats {
    let mut stats = SessionStats::default();
    let Ok(file) = File::open(path) else {
        return stats;
    };

    let mut request_at: HashMap<String, i64> = HashMap::new();
    let mut response_at: HashMap<String, i64> = HashMap::new();
    let mut seen_usage: HashSet<String> = HashSet::new();
    let mut seen_thinking: HashSet<String> = HashSet::new();
    let mut first_at: Option<i64> = None;
    let mut last_at: Option<i64> = None;

    for (line_number, line) in BufReader::new(file).lines().enumerate() {
        let Ok(line) = line else { break };
        if line.len() > 8_000_000 {
            continue;
        }
        if !(line.contains("\"usage\"")
            || line.contains("\"api-request\"")
            || line.contains("\"thinkingDurationMs\"")
            || line.contains("\"thinking\""))
        {
            continue;
        }
        let Ok(record) = serde_json::from_str::<Value>(&line) else {
            continue;
        };

        let timestamp = record
            .get("timestamp")
            .and_then(|value| value.as_str())
            .and_then(parse_timestamp);
        if let Some(value) = timestamp {
            first_at = Some(first_at.map_or(value, |old| old.min(value)));
            last_at = Some(last_at.map_or(value, |old| old.max(value)));
        }

        match record.get("type").and_then(|value| value.as_str()) {
            Some("api-request") => {
                if let (Some(id), Some(value)) = (
                    record.get("id").and_then(|value| value.as_str()),
                    timestamp,
                ) {
                    request_at.insert(id.to_string(), value);
                }
                if stats.thinking_mode.is_none() {
                    if let Some(params) = record.get("params") {
                        stats.thinking_mode = Some(
                            match params.get("thinking") {
                                None | Some(Value::Null) => "off",
                                Some(_) => "auto",
                            }
                            .to_string(),
                        );
                    }
                }
            }
            Some("assistant") => {
                let message = record.get("message");
                if let (Some(request_ref), Some(value)) = (
                    record.get("requestRef").and_then(|value| value.as_str()),
                    timestamp,
                ) {
                    response_at
                        .entry(request_ref.to_string())
                        .and_modify(|old| {
                            if value > *old {
                                *old = value;
                            }
                        })
                        .or_insert(value);
                }

                if let Some(usage) = message.and_then(|value| value.get("usage")) {
                    let key = message
                        .and_then(|value| value.get("id"))
                        .and_then(|value| value.as_str())
                        .or_else(|| record.get("uuid").and_then(|value| value.as_str()))
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("usage-{line_number}"));
                    if seen_usage.insert(key) {
                        stats.input_tokens += usage
                            .get("input_tokens")
                            .and_then(|value| value.as_u64())
                            .unwrap_or(0);
                        stats.output_tokens += usage
                            .get("output_tokens")
                            .and_then(|value| value.as_u64())
                            .unwrap_or(0);
                        stats.cache_read_tokens += usage
                            .get("cache_read_input_tokens")
                            .and_then(|value| value.as_u64())
                            .unwrap_or(0);
                        stats.cache_creation_tokens += usage
                            .get("cache_creation_input_tokens")
                            .and_then(|value| value.as_u64())
                            .unwrap_or(0);
                        stats.thinking_tokens += usage
                            .get("output_tokens_details")
                            .and_then(|value| value.get("thinking_tokens"))
                            .and_then(|value| value.as_u64())
                            .unwrap_or(0);
                    }
                }

                if let Some(duration) = record
                    .get("thinkingDurationMs")
                    .and_then(|value| value.as_u64())
                {
                    let key = message
                        .and_then(|value| value.get("id"))
                        .and_then(|value| value.as_str())
                        .or_else(|| record.get("uuid").and_then(|value| value.as_str()))
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("thinking-{line_number}"));
                    if seen_thinking.insert(key) {
                        stats.thinking_ms += duration;
                    }
                }
            }
            _ => {}
        }
    }

    stats.total_tokens = stats.input_tokens
        + stats.output_tokens
        + stats.cache_read_tokens
        + stats.cache_creation_tokens;
    stats.requests = request_at.len() as u32;

    let mut active_ms = 0_i64;
    for (id, start) in &request_at {
        if let Some(end) = response_at.get(id) {
            if *end > *start {
                active_ms += *end - *start;
            }
        }
    }
    if active_ms > 0 {
        stats.active_ms = active_ms as u64;
    } else if let (Some(first), Some(last)) = (first_at, last_at) {
        if last > first {
            stats.active_ms = (last - first) as u64;
        }
    }

    stats
}

fn stats_for(path: &Path, metadata: &fs::Metadata) -> SessionStats {
    let modified = metadata
        .modified()
        .ok()
        .and_then(|value| value.duration_since(UNIX_EPOCH).ok())
        .map(|value| value.as_millis() as i64)
        .unwrap_or(0);
    let size = metadata.len();

    if let Ok(cache) = stats_cache().lock() {
        if let Some(entry) = cache.get(path) {
            if entry.modified == modified && entry.size == size {
                return entry.stats.clone();
            }
        }
    }

    let stats = compute_stats(path);
    if let Ok(mut cache) = stats_cache().lock() {
        cache.insert(
            path.to_path_buf(),
            CachedStats {
                modified,
                size,
                stats: stats.clone(),
            },
        );
    }
    stats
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
    let stats = stats_for(path, &metadata);
    let file = File::open(path).ok()?;

    let mut cwd: Option<String> = None;
    let mut title: Option<String> = None;
    let mut started_at: Option<String> = None;
    let mut effort: Option<String> = None;

    for line in BufReader::new(file).lines().take(240) {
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

        if let Some(value) = record_effort(&record) {
            effort = Some(value);
        }

        if cwd.is_some() && title.is_some() && started_at.is_some() && effort.is_some() {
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
        effort,
        stats,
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

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character == '-')
}

fn find_session_file(root: &Path, source: &str, id: &str) -> Option<(PathBuf, PathBuf)> {
    let filename = format!("{id}.jsonl");
    let direct_dir = root.join(encode_project_dir(source));
    let direct_file = direct_dir.join(&filename);
    if direct_file.is_file() {
        return Some((direct_dir, direct_file));
    }

    for entry in fs::read_dir(root).ok()?.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let file = dir.join(&filename);
        if !file.is_file() {
            continue;
        }
        if let Some(session) = read_session(&file, Some(source)) {
            if session.id == id {
                return Some((dir, file));
            }
        }
    }
    None
}

fn rewrite_session_cwd(
    source_file: &Path,
    target_file: &Path,
    source_path: &str,
    target_path: &str,
) -> Result<(), String> {
    let reader = BufReader::new(
        File::open(source_file).map_err(|error| format!("Session açılamadı: {error}"))?,
    );
    let tmp = target_file.with_extension("jsonl.tmp");
    let mut writer = BufWriter::new(
        File::create(&tmp).map_err(|error| format!("Geçici dosya yazılamadı: {error}"))?,
    );

    for line in reader.lines() {
        let line = line.map_err(|error| format!("Session okunamadı: {error}"))?;
        if line.trim().is_empty() {
            writer
                .write_all(b"\n")
                .map_err(|error| error.to_string())?;
            continue;
        }

        match serde_json::from_str::<Value>(&line) {
            Ok(mut record) => {
                if record.is_object() {
                    if record.get("cwd").and_then(|value| value.as_str()) == Some(source_path) {
                        record["cwd"] = Value::String(target_path.to_string());
                    }
                    if record.get("project").and_then(|value| value.as_str()) == Some(source_path) {
                        record["project"] = Value::String(target_path.to_string());
                    }
                }
                let rewritten =
                    serde_json::to_string(&record).map_err(|error| error.to_string())?;
                writer
                    .write_all(rewritten.as_bytes())
                    .and_then(|_| writer.write_all(b"\n"))
                    .map_err(|error| error.to_string())?;
            }
            Err(_) => {
                writer
                    .write_all(line.as_bytes())
                    .and_then(|_| writer.write_all(b"\n"))
                    .map_err(|error| error.to_string())?;
            }
        }
    }

    writer
        .flush()
        .map_err(|error| format!("Session yazılamadı: {error}"))?;
    fs::rename(&tmp, target_file)
        .map_err(|error| format!("Session taşınamadı: {error}"))?;
    Ok(())
}

fn move_session_impl(
    root: &Path,
    source_workspace: &str,
    target_workspace: &str,
    session_id: &str,
) -> Result<(), String> {
    if !valid_session_id(session_id) {
        return Err("Geçersiz session kimliği".to_string());
    }
    if same_path(source_workspace, target_workspace) {
        return Err("Session zaten bu workspace'te".to_string());
    }
    let target_root = PathBuf::from(target_workspace)
        .canonicalize()
        .map_err(|error| format!("Hedef workspace bulunamadı: {error}"))?;
    if !target_root.is_dir() {
        return Err("Hedef workspace bir klasör değil".to_string());
    }

    let (source_dir, source_file) =
        find_session_file(root, source_workspace, session_id)
            .ok_or_else(|| "Session dosyası bulunamadı".to_string())?;
    let target_dir = root.join(encode_project_dir(target_workspace));
    fs::create_dir_all(&target_dir)
        .map_err(|error| format!("Hedef klasör oluşturulamadı: {error}"))?;

    let target_file = target_dir.join(format!("{session_id}.jsonl"));
    if target_file.exists() {
        return Err("Bu session hedef workspace'te zaten var".to_string());
    }
    let source_session_dir = source_dir.join(session_id);
    let target_session_dir = target_dir.join(session_id);
    if source_session_dir.is_dir() && target_session_dir.exists() {
        return Err("Hedefte aynı session klasörü zaten var".to_string());
    }

    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let backup = source_file.with_extension(format!("jsonl.bak.{timestamp}"));
    fs::copy(&source_file, &backup)
        .map_err(|error| format!("Yedek alınamadı: {error}"))?;

    rewrite_session_cwd(
        &source_file,
        &target_file,
        source_workspace,
        target_workspace,
    )?;

    if source_session_dir.is_dir() {
        fs::rename(&source_session_dir, &target_session_dir)
            .map_err(|error| format!("Session klasörü taşınamadı: {error}"))?;
    }

    fs::remove_file(&source_file)
        .map_err(|error| format!("Kaynak session silinemedi (hedefe kopyalandı): {error}"))?;
    Ok(())
}

#[tauri::command]
pub async fn move_session(
    source_workspace: String,
    target_workspace: String,
    session_id: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let root = projects_root().ok_or_else(|| "~/.claude/projects bulunamadı".to_string())?;
        move_session_impl(&root, &source_workspace, &target_workspace, &session_id)
    })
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
    fn moves_session_to_another_workspace_and_rewrites_cwd() {
        let base = std::env::temp_dir().join(format!("cw-move-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let source = base.join("old");
        let target = base.join("new");
        fs::create_dir_all(&source).unwrap();
        fs::create_dir_all(&target).unwrap();

        let id = "11111111-2222-3333-4444-555555555555";
        let source_string = source.to_string_lossy().to_string();
        let source_dir = base.join(encode_project_dir(&source_string));
        fs::create_dir_all(&source_dir).unwrap();
        let source_file = source_dir.join(format!("{id}.jsonl"));
        let content = format!(
            "{}\n{}\nnot json\n",
            serde_json::json!({"cwd": source_string, "x": 1}),
            serde_json::json!({"cwd": format!("{source_string}/sub")}),
        );
        fs::write(&source_file, content).unwrap();
        let source_session_dir = source_dir.join(id);
        fs::create_dir_all(&source_session_dir).unwrap();
        fs::write(source_session_dir.join("a.txt"), "x").unwrap();

        move_session_impl(
            &base,
            &source.to_string_lossy(),
            &target.to_string_lossy(),
            id,
        )
        .unwrap();

        assert!(!source_file.exists());
        let target_dir = base.join(encode_project_dir(&target.to_string_lossy()));
        let moved = fs::read_to_string(target_dir.join(format!("{id}.jsonl"))).unwrap();
        assert!(moved.contains(&format!("\"cwd\":\"{}\"", target.to_string_lossy())));
        assert!(moved.contains(&format!("\"cwd\":\"{}/sub\"", source.to_string_lossy())));
        assert!(target_dir.join(id).join("a.txt").is_file());
        assert!(fs::read_dir(&source_dir)
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().contains(".jsonl.bak.")));

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn computes_session_stats() {
        let base = std::env::temp_dir().join(format!("cw-stats-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let file = base.join("stats.jsonl");
        let content = [
            serde_json::json!({
                "type": "api-request",
                "id": "r1",
                "timestamp": "2026-12-07T12:00:00.000Z",
                "params": {"thinking": {"type": "adaptive"}}
            }),
            serde_json::json!({
                "type": "assistant",
                "timestamp": "2026-12-07T12:00:02.000Z",
                "requestRef": "r1",
                "message": {
                    "id": "m1",
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_read_input_tokens": 50,
                        "cache_creation_input_tokens": 10,
                        "output_tokens_details": {"thinking_tokens": 7}
                    }
                },
                "thinkingDurationMs": 1500
            }),
            serde_json::json!({
                "type": "assistant",
                "timestamp": "2026-12-07T12:00:02.000Z",
                "requestRef": "r1",
                "message": {
                    "id": "m1",
                    "usage": {
                        "input_tokens": 100,
                        "output_tokens": 20,
                        "cache_read_input_tokens": 50,
                        "cache_creation_input_tokens": 10,
                        "output_tokens_details": {"thinking_tokens": 7}
                    }
                },
                "thinkingDurationMs": 1500
            }),
            serde_json::json!({
                "type": "api-request",
                "id": "r2",
                "timestamp": "2026-12-07T12:00:04.000Z",
                "params": {"thinking": {"type": "adaptive"}}
            }),
            serde_json::json!({
                "type": "assistant",
                "timestamp": "2026-12-07T12:00:05.000Z",
                "requestRef": "r2",
                "message": {
                    "id": "m2",
                    "usage": {
                        "input_tokens": 5,
                        "output_tokens": 2,
                        "output_tokens_details": {"thinking_tokens": 0}
                    }
                }
            })
        ]
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join("\n");
        fs::write(&file, content).unwrap();

        let stats = compute_stats(&file);
        assert_eq!(stats.requests, 2);
        assert_eq!(stats.total_tokens, 187);
        assert_eq!(stats.thinking_tokens, 7);
        assert_eq!(stats.thinking_ms, 1500);
        assert_eq!(stats.active_ms, 3000);
        assert_eq!(stats.thinking_mode.as_deref(), Some("auto"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn reads_session_effort_from_file() {
        let base = std::env::temp_dir().join(format!("cw-effort-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let file = base.join("abc.jsonl");
        let content = format!(
            "{}\n{}\n",
            serde_json::json!({
                "type": "user",
                "origin": {"kind": "human"},
                "message": {"role": "user", "content": "merhaba"},
                "timestamp": "2026-12-02T10:00:00.000Z",
                "cwd": "/tmp/project"
            }),
            serde_json::json!({"type": "assistant", "effort": "high"})
        );
        fs::write(&file, content).unwrap();
        let session = read_session(&file, None).unwrap();
        assert_eq!(session.effort.as_deref(), Some("high"));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn reads_effort_from_session_records() {
        let direct: Value = serde_json::from_str(r#"{"effort":"high"}"#).unwrap();
        assert_eq!(record_effort(&direct).as_deref(), Some("high"));

        let nested: Value = serde_json::from_str(
            r#"{"params":{"output_config":{"effort":"low"}}}"#,
        )
        .unwrap();
        assert_eq!(record_effort(&nested).as_deref(), Some("low"));

        let missing: Value = serde_json::from_str(r#"{"type":"user"}"#).unwrap();
        assert_eq!(record_effort(&missing), None);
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
