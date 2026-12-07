use serde_json::{json, Value};
use std::sync::{Arc, OnceLock};
use tiny_http::{Header, Response, Server, StatusCode};
use std::time::Duration;

static PORT: OnceLock<u16> = OnceLock::new();

/// Starts a local Anthropic-compatible proxy in front of Ollama. Requests under
/// `/off/<session>/...` get `thinking: {"type":"disabled"}` injected, because
/// Claude Code omits that field for custom endpoints.
pub fn start_proxy() -> Result<u16, String> {
    if let Some(port) = PORT.get() {
        return Ok(*port);
    }

    let server = Server::http("127.0.0.1:0").map_err(|error| error.to_string())?;
    let port = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| "Proxy adresi alınamadı".to_string())?
        .port();
    let client = Arc::new(
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(1800))
            .build()
            .map_err(|error| error.to_string())?,
    );
    let server = Arc::new(server);
    let server_thread = server.clone();

    std::thread::spawn(move || {
        for request in server_thread.incoming_requests() {
            let client = client.clone();
            std::thread::spawn(move || {
                let _ = forward(request, client);
            });
        }
    });

    let _ = PORT.set(port);
    Ok(port)
}

pub fn proxy_port() -> Option<u16> {
    PORT.get().copied()
}

fn split_off_path(url: &str) -> (bool, String) {
    let (path, query) = match url.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (url, None),
    };
    let Some(rest) = path.strip_prefix("/off/") else {
        return (false, url.to_string());
    };
    let path = match rest.split_once('/') {
        Some((_session, tail)) => format!("/{tail}"),
        None => "/".to_string(),
    };
    let url = match query {
        Some(query) => format!("{path}?{query}"),
        None => path,
    };
    (true, url)
}

fn forward(
    mut request: tiny_http::Request,
    client: Arc<reqwest::blocking::Client>,
) -> Result<(), String> {
    let url = request.url().to_string();
    let (disable_thinking, forward_url) = split_off_path(&url);
    let method = request.method().clone();

    let mut body = Vec::new();
    request
        .as_reader()
        .read_to_end(&mut body)
        .map_err(|error| error.to_string())?;

    if disable_thinking
        && method == tiny_http::Method::Post
        && forward_url.starts_with("/v1/messages")
    {
        if let Ok(mut payload) = serde_json::from_slice::<Value>(&body) {
            if payload.is_object() {
                payload["thinking"] = json!({ "type": "disabled" });
                body = serde_json::to_vec(&payload).map_err(|error| error.to_string())?;
            }
        }
    }

    let target = format!("http://127.0.0.1:11434{forward_url}");
    let method = reqwest::Method::from_bytes(method.as_str().as_bytes())
        .map_err(|error| error.to_string())?;
    let mut upstream = client.request(method, target);

    for header in request.headers() {
        let name = header.field.as_str().to_string();
        let lower = name.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "host" | "content-length" | "connection" | "transfer-encoding" | "accept-encoding"
        ) {
            continue;
        }
        upstream = upstream.header(name, header.value.as_str());
    }

    let response = upstream
        .body(body)
        .send()
        .map_err(|error| error.to_string())?;
    let status = StatusCode(response.status().as_u16());
    let mut headers = Vec::new();
    for (name, value) in response.headers() {
        let lower = name.as_str().to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "content-length" | "transfer-encoding" | "connection" | "content-encoding"
        ) {
            continue;
        }
        if let Ok(header) = Header::from_bytes(name.as_str().as_bytes(), value.as_bytes()) {
            headers.push(header);
        }
    }

    request
        .respond(Response::new(
            status,
            headers,
            Box::new(response),
            None,
            None,
        ))
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::split_off_path;

    #[test]
    #[ignore]
    fn proxies_with_thinking_disabled() {
        let port = super::start_proxy().unwrap();
        let client = reqwest::blocking::Client::new();
        let response = client
            .post(format!("http://127.0.0.1:{port}/off/test/v1/messages"))
            .json(&serde_json::json!({
                "model": "deepseek-v4.1-flash:cloud",
                "max_tokens": 64,
                "stream": false,
                "output_config": {"effort": "max"},
                "messages": [{"role": "user", "content": "2+2? Sadece sayı yaz."}]
            }))
            .send()
            .unwrap();
        let text = response.text().unwrap();
        println!("{text}");
        assert!(!text.contains("\"type\":\"thinking\""));
    }

    #[test]
    fn strips_off_prefix_and_keeps_query() {
        assert_eq!(
            split_off_path("/off/session-1/v1/messages?beta=true"),
            (true, "/v1/messages?beta=true".to_string())
        );
        assert_eq!(
            split_off_path("/v1/messages"),
            (false, "/v1/messages".to_string())
        );
    }
}
