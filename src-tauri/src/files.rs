use serde::Serialize;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

const PREVIEW_LIMIT: u64 = 256 * 1024;
const SKIP_NAMES: &[&str] = &[
    ".DS_Store",
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    ".next",
    ".cache",
];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePreview {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub text: Option<String>,
    pub binary: bool,
    pub truncated: bool,
}

fn workspace_root(workspace: &str) -> Result<PathBuf, String> {
    let root = PathBuf::from(workspace)
        .canonicalize()
        .map_err(|error| format!("Workspace bulunamadı: {error}"))?;
    if !root.is_dir() {
        return Err("Workspace bir klasör değil".to_string());
    }
    Ok(root)
}

fn safe_join(root: &Path, relative: &str) -> Result<PathBuf, String> {
    let relative = relative.trim().trim_start_matches('/');
    let candidate = Path::new(relative);
    for component in candidate.components() {
        match component {
            Component::Normal(_) | Component::CurDir => {}
            _ => return Err("Geçersiz dosya yolu".to_string()),
        }
    }
    let joined = root.join(candidate);
    let canonical = joined
        .canonicalize()
        .map_err(|error| format!("Yol bulunamadı: {error}"))?;
    if !canonical.starts_with(root) {
        return Err("Workspace dışına çıkılamaz".to_string());
    }
    Ok(canonical)
}

fn relative_string(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn modified_ms(metadata: &fs::Metadata) -> Option<i64> {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
}

fn list_directory(workspace: &str, relative: &str) -> Result<Vec<FileEntry>, String> {
    let root = workspace_root(workspace)?;
    let directory = safe_join(&root, relative)?;
    if !directory.is_dir() {
        return Err("Bu yol bir klasör değil".to_string());
    }

    let mut entries = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|error| error.to_string())? {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if SKIP_NAMES.contains(&name.as_str()) {
            continue;
        }

        let entry_path = entry.path();
        let Ok(metadata) = fs::metadata(&entry_path) else {
            continue;
        };
        // Symlinks that escape the workspace are not exposed.
        let Ok(canonical) = entry_path.canonicalize() else {
            continue;
        };
        if !canonical.starts_with(&root) {
            continue;
        }

        entries.push(FileEntry {
            name,
            path: relative_string(&root, &canonical),
            is_dir: metadata.is_dir(),
            size: if metadata.is_dir() { 0 } else { metadata.len() },
            modified: modified_ms(&metadata),
        });
    }

    entries.sort_by(|left, right| {
        right
            .is_dir
            .cmp(&left.is_dir)
            .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
    });
    Ok(entries)
}

fn read_text_file(workspace: &str, relative: &str) -> Result<FilePreview, String> {
    let root = workspace_root(workspace)?;
    let path = safe_join(&root, relative)?;
    let metadata = fs::metadata(&path).map_err(|error| error.to_string())?;
    if metadata.is_dir() {
        return Err("Klasör önizlenemez".to_string());
    }

    let mut bytes = Vec::new();
    File::open(&path)
        .map_err(|error| format!("Dosya açılamadı: {error}"))?
        .take(PREVIEW_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("Dosya okunamadı: {error}"))?;

    let truncated = bytes.len() as u64 > PREVIEW_LIMIT;
    if truncated {
        bytes.truncate(PREVIEW_LIMIT as usize);
    }
    let binary = bytes.iter().take(8192).any(|byte| *byte == 0);
    let text = if binary {
        None
    } else {
        Some(String::from_utf8_lossy(&bytes).to_string())
    };

    Ok(FilePreview {
        name: path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| relative.to_string()),
        path: relative_string(&root, &path),
        size: metadata.len(),
        text,
        binary,
        truncated,
    })
}

#[tauri::command]
pub async fn list_dir(workspace: String, relative: String) -> Result<Vec<FileEntry>, String> {
    tauri::async_runtime::spawn_blocking(move || list_directory(&workspace, &relative))
        .await
        .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn read_file(workspace: String, relative: String) -> Result<FilePreview, String> {
    tauri::async_runtime::spawn_blocking(move || read_text_file(&workspace, &relative))
        .await
        .map_err(|error| error.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal() {
        let root = std::env::temp_dir().join("cw-files-test");
        let _ = fs::create_dir_all(&root);
        let root = root.canonicalize().unwrap();
        assert!(safe_join(&root, "../etc/passwd").is_err());
        assert!(safe_join(&root, "a/../../etc").is_err());
    }

    #[test]
    fn lists_files_and_previews_text() {
        let base = std::env::temp_dir().join(format!("cw-files-list-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("sub")).unwrap();
        fs::create_dir_all(base.join("node_modules")).unwrap();
        fs::write(base.join("a.txt"), "hello").unwrap();
        fs::write(base.join("sub").join("b.txt"), "world").unwrap();
        fs::write(base.join(".DS_Store"), "x").unwrap();
        fs::write(base.join("node_modules").join("x.js"), "x").unwrap();
        fs::write(base.join("blob.bin"), [0_u8, 1, 2, 3]).unwrap();

        let root = base.to_string_lossy().to_string();
        let entries = list_directory(&root, "").unwrap();
        let names: Vec<_> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["sub", "a.txt", "blob.bin"]);

        let children = list_directory(&root, "sub").unwrap();
        assert_eq!(children[0].name, "b.txt");

        let preview = read_text_file(&root, "a.txt").unwrap();
        assert_eq!(preview.text.as_deref(), Some("hello"));
        assert!(!preview.binary);

        let binary = read_text_file(&root, "blob.bin").unwrap();
        assert!(binary.binary);
        assert!(binary.text.is_none());

        let _ = fs::remove_dir_all(&base);
    }
}
