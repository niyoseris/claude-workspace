use serde::Serialize;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub name: String,
    pub modified: Option<String>,
    pub source: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelsResponse {
    pub models: Vec<ModelInfo>,
    pub warning: Option<String>,
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn add_model(
    out: &mut Vec<ModelInfo>,
    seen: &mut HashSet<String>,
    name: &str,
    modified: Option<String>,
    source: &str,
) {
    let name = name.trim();
    if name.is_empty() || !seen.insert(name.to_string()) {
        return;
    }
    out.push(ModelInfo {
        name: name.to_string(),
        modified,
        source: source.to_string(),
    });
}

fn configured_models(out: &mut Vec<ModelInfo>, seen: &mut HashSet<String>) {
    let Some(home) = home() else { return };
    let Ok(text) = fs::read_to_string(home.join(".ollama").join("config.json")) else {
        return;
    };
    let Ok(config) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    let Some(integrations) = config.get("integrations").and_then(|value| value.as_object()) else {
        return;
    };

    for (integration, settings) in integrations {
        if let Some(models) = settings.get("models").and_then(|value| value.as_array()) {
            for model in models {
                if let Some(name) = model.as_str() {
                    add_model(out, seen, name, None, "config");
                }
            }
        }
        // The Claude Desktop integration stores route -> model assignments in
        // aliases. The Claude Code integration's "fast"/"primary" aliases are
        // legacy, so only Desktop aliases are surfaced here.
        if integration == "claude-desktop" {
            if let Some(aliases) = settings.get("aliases").and_then(|value| value.as_object()) {
                for model in aliases.values() {
                    if let Some(name) = model.as_str() {
                        add_model(out, seen, name, None, "config");
                    }
                }
            }
        }
    }
}

fn known_models(out: &mut Vec<ModelInfo>, seen: &mut HashSet<String>) {
    const KNOWN: &[(&str, &str)] = &[
        ("deepseek-v4.1-flash:cloud", "2026-09-10"),
        ("deepseek-v4-pro", "2026-08-13"),
        ("glm-5.3-flash:cloud", "2026-08-26"),
        ("glm-5.3", "2026-08-28"),
        ("kimi-k3.1-pro:cloud", "2026-11-04"),
        ("kimi-k3", "2026-07-27"),
        ("gemma4:31b-cloud", "2026-04-02"),
        ("minimax-m3.1-flash", "2026-10-19"),
        ("qwen3.8:27b", "2026-09-18"),
        ("qwen3.5:4b", "2026-09-22"),
    ];
    for (name, modified) in KNOWN {
        add_model(out, seen, name, Some((*modified).to_string()), "known");
    }
}

fn api_key() -> Option<String> {
    let home = home()?;
    let key = fs::read_to_string(home.join(".ollama").join("api_key")).ok()?;
    let key = key.trim().to_string();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

fn fetch_models() -> ModelsResponse {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut warning = None;

    configured_models(&mut out, &mut seen);
    known_models(&mut out, &mut seen);

    let Some(key) = api_key() else {
        return ModelsResponse {
            models: out,
            warning: Some("~/.ollama/api_key bulunamadı; bilinen modeller gösteriliyor.".to_string()),
        };
    };

    let Ok(client) = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(8))
        .user_agent("ClaudeWorkspace/0.1")
        .build()
    else {
        return ModelsResponse {
            models: out,
            warning: Some("Model istemcisi oluşturulamadı.".to_string()),
        };
    };

    let recommendations = client
        .get("https://ollama.com/api/experimental/model-recommendations?app=claude-desktop")
        .bearer_auth(&key)
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.json::<Value>());

    match recommendations {
        Ok(value) => {
            if let Some(items) = value.get("recommendations").and_then(|value| value.as_array()) {
                for item in items {
                    if let Some(name) = item.get("model").and_then(|value| value.as_str()) {
                        add_model(
                            &mut out,
                            &mut seen,
                            name,
                            item.get("modified_at")
                                .and_then(|value| value.as_str())
                                .map(str::to_string),
                            "recommended",
                        );
                    }
                }
            }
        }
        Err(error) => {
            warning = Some(format!("Önerilen modeller alınamadı: {error}"));
        }
    }

    let tags = client
        .get("https://ollama.com/api/tags")
        .bearer_auth(&key)
        .send()
        .and_then(|response| response.error_for_status())
        .and_then(|response| response.json::<Value>());

    match tags {
        Ok(value) => {
            if let Some(items) = value.get("models").and_then(|value| value.as_array()) {
                for item in items {
                    let supports_tools = item
                        .get("capabilities")
                        .and_then(|value| value.as_array())
                        .map(|capabilities| {
                            capabilities
                                .iter()
                                .any(|capability| capability.as_str() == Some("tools"))
                        })
                        .unwrap_or(false);
                    if !supports_tools {
                        continue;
                    }
                    if let Some(name) = item.get("name").and_then(|value| value.as_str()) {
                        add_model(
                            &mut out,
                            &mut seen,
                            name,
                            item.get("modified_at")
                                .and_then(|value| value.as_str())
                                .map(str::to_string),
                            "cloud",
                        );
                    }
                }
            }
        }
        Err(error) => {
            if warning.is_none() {
                warning = Some(format!("Bulut model listesi alınamadı: {error}"));
            }
        }
    }

    ModelsResponse {
        models: out,
        warning,
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingInfo {
    pub values: Vec<Value>,
    pub default: Option<Value>,
}

#[tauri::command]
pub async fn model_thinking(model: String) -> Result<ThinkingInfo, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|error| error.to_string())?;
        let response = client
            .post("http://127.0.0.1:11434/api/show")
            .json(&serde_json::json!({ "model": model }))
            .send()
            .map_err(|error| error.to_string())?;
        let value: Value = response
            .error_for_status()
            .map_err(|error| error.to_string())?
            .json()
            .map_err(|error| error.to_string())?;
        let thinking = value.get("thinking");
        Ok(ThinkingInfo {
            values: thinking
                .and_then(|value| value.get("values"))
                .and_then(|value| value.as_array())
                .cloned()
                .unwrap_or_default(),
            default: thinking.and_then(|value| value.get("default")).cloned(),
        })
    })
    .await
    .map_err(|error| error.to_string())?
}

#[tauri::command]
pub async fn list_models() -> ModelsResponse {
    tauri::async_runtime::spawn_blocking(fetch_models)
        .await
        .unwrap_or_else(|error| ModelsResponse {
            models: Vec::new(),
            warning: Some(format!("Model listesi alınamadı: {error}")),
        })
}
