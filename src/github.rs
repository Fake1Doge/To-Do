use crate::models::{merge_stores, GitHubConfig, TodoStore};
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fmt;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{Headers, Request, RequestCache, RequestInit, RequestMode, Response};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    Unconfigured,
    Offline,
    Unauthorized(String),
    Conflict,
    Network(String),
    Parse(String),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::Unconfigured => write!(f, "GitHub sync is not configured"),
            SyncError::Offline => write!(f, "Device is offline — saved locally"),
            SyncError::Unauthorized(msg) => write!(f, "GitHub auth failed: {msg}"),
            SyncError::Conflict => write!(f, "Remote changed concurrently; retrying merge"),
            SyncError::Network(msg) => write!(f, "Network error: {msg}"),
            SyncError::Parse(msg) => write!(f, "Invalid data from GitHub: {msg}"),
        }
    }
}

#[derive(Deserialize)]
struct GitHubContentResponse {
    content: String,
    sha: String,
}

#[derive(Serialize)]
struct PutFileBody<'a> {
    message: &'a str,
    content: String,
    branch: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sha: Option<&'a str>,
}

#[derive(Deserialize)]
struct PutFileResponse {
    content: PutFileContent,
}

#[derive(Deserialize)]
struct PutFileContent {
    sha: String,
}

#[derive(Deserialize)]
struct GitHubApiErrorBody {
    message: Option<String>,
}

fn contents_url(config: &GitHubConfig, include_ref: bool) -> String {
    let owner = config.owner.trim();
    let repo = config.repo.trim();
    let branch = config.branch.trim();
    let path = config.path.trim().trim_start_matches('/');
    if include_ref {
        format!("https://api.github.com/repos/{owner}/{repo}/contents/{path}?ref={branch}")
    } else {
        format!("https://api.github.com/repos/{owner}/{repo}/contents/{path}")
    }
}

fn ensure_online() -> Result<(), SyncError> {
    let window = web_sys::window().ok_or_else(|| SyncError::Network("No window".into()))?;
    if !window.navigator().on_line() {
        return Err(SyncError::Offline);
    }
    Ok(())
}

fn build_headers(token: &str, include_json_content_type: bool) -> Result<Headers, SyncError> {
    let headers = Headers::new().map_err(|e| SyncError::Network(format!("{e:?}")))?;
    headers
        .set("Authorization", &format!("Bearer {}", token.trim()))
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;
    headers
        .set("Accept", "application/vnd.github+json")
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;
    headers
        .set("X-GitHub-Api-Version", "2022-11-28")
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;
    if include_json_content_type {
        headers
            .set("Content-Type", "application/json")
            .map_err(|e| SyncError::Network(format!("{e:?}")))?;
    }
    Ok(headers)
}

async fn send_request(request: Request) -> Result<(u16, String), SyncError> {
    let window = web_sys::window().ok_or_else(|| SyncError::Network("No window".into()))?;
    let resp_val = JsFuture::from(window.fetch_with_request(&request))
        .await
        .map_err(|e| {
            if !window.navigator().on_line() {
                SyncError::Offline
            } else {
                SyncError::Network(format!("{e:?}"))
            }
        })?;

    let resp: Response = resp_val
        .dyn_into()
        .map_err(|_| SyncError::Network("Invalid fetch response".into()))?;
    let status = resp.status();

    let text_promise = resp
        .text()
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;
    let text_val = JsFuture::from(text_promise)
        .await
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;
    let body = text_val.as_string().unwrap_or_default();
    Ok((status, body))
}

fn extract_api_message(body: &str, status: u16) -> String {
    serde_json::from_str::<GitHubApiErrorBody>(body)
        .ok()
        .and_then(|b| b.message)
        .unwrap_or_else(|| format!("HTTP {status}"))
}

pub async fn fetch_remote(
    config: &GitHubConfig,
) -> Result<Option<(TodoStore, String)>, SyncError> {
    if !config.is_configured() {
        return Err(SyncError::Unconfigured);
    }
    ensure_online()?;

    let opts = RequestInit::new();
    opts.set_method("GET");
    opts.set_mode(RequestMode::Cors);
    opts.set_cache(RequestCache::NoStore);
    let headers = build_headers(&config.token, false)?;
    opts.set_headers(&headers);

    let url = contents_url(config, true);
    let request = Request::new_with_str_and_init(&url, &opts)
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;

    let (status, body) = send_request(request).await?;
    match status {
        200 => {
            let parsed: GitHubContentResponse =
                serde_json::from_str(&body).map_err(|e| SyncError::Parse(e.to_string()))?;
            let cleaned_b64: String = parsed
                .content
                .chars()
                .filter(|c| !c.is_ascii_whitespace())
                .collect();
            let decoded_bytes = STANDARD
                .decode(&cleaned_b64)
                .map_err(|e| SyncError::Parse(format!("Base64 decode error: {e}")))?;
            let json_str = String::from_utf8(decoded_bytes)
                .map_err(|e| SyncError::Parse(format!("UTF-8 decode error: {e}")))?;
            let store = if json_str.trim().is_empty() {
                TodoStore::default()
            } else {
                serde_json::from_str::<TodoStore>(&json_str)
                    .map_err(|e| SyncError::Parse(format!("JSON parse error: {e}")))?
            };
            Ok(Some((store, parsed.sha)))
        }
        404 => Ok(None),
        401 | 403 => Err(SyncError::Unauthorized(extract_api_message(&body, status))),
        _ => Err(SyncError::Network(extract_api_message(&body, status))),
    }
}

pub async fn push_remote(
    config: &GitHubConfig,
    store: &TodoStore,
    sha: Option<&str>,
    message: &str,
) -> Result<String, SyncError> {
    if !config.is_configured() {
        return Err(SyncError::Unconfigured);
    }
    ensure_online()?;

    let json_text =
        serde_json::to_string_pretty(store).map_err(|e| SyncError::Parse(e.to_string()))?;
    let encoded = STANDARD.encode(json_text.as_bytes());
    let payload = PutFileBody {
        message,
        content: encoded,
        branch: config.branch.trim(),
        sha,
    };
    let body_str =
        serde_json::to_string(&payload).map_err(|e| SyncError::Parse(e.to_string()))?;

    let opts = RequestInit::new();
    opts.set_method("PUT");
    opts.set_mode(RequestMode::Cors);
    opts.set_cache(RequestCache::NoStore);
    opts.set_body(&wasm_bindgen::JsValue::from_str(&body_str));
    let headers = build_headers(&config.token, true)?;
    opts.set_headers(&headers);

    let url = contents_url(config, false);
    let request = Request::new_with_str_and_init(&url, &opts)
        .map_err(|e| SyncError::Network(format!("{e:?}")))?;

    let (status, body) = send_request(request).await?;
    match status {
        200 | 201 => {
            let parsed: PutFileResponse =
                serde_json::from_str(&body).map_err(|e| SyncError::Parse(e.to_string()))?;
            Ok(parsed.content.sha)
        }
        409 => Err(SyncError::Conflict),
        401 | 403 => Err(SyncError::Unauthorized(extract_api_message(&body, status))),
        _ => Err(SyncError::Network(extract_api_message(&body, status))),
    }
}

/// Pulls latest from GitHub and merges with local. If local had unsynced edits
/// or additions (`has_pending` or merged differs from remote), pushes merged state.
pub async fn pull_and_sync(
    config: &GitHubConfig,
    local: &TodoStore,
    has_pending: bool,
) -> Result<(TodoStore, bool), SyncError> {
    match fetch_remote(config).await? {
        Some((remote_store, remote_sha)) => {
            let merged = merge_stores(local, &remote_store);
            if has_pending || merged != remote_store {
                match push_remote(config, &merged, Some(&remote_sha), "Sync todos").await {
                    Ok(_) => Ok((merged, true)),
                    Err(SyncError::Conflict) => {
                        let (remote2, sha2) = fetch_remote(config)
                            .await?
                            .ok_or_else(|| SyncError::Network("Remote disappeared".into()))?;
                        let merged2 = merge_stores(&merged, &remote2);
                        push_remote(config, &merged2, Some(&sha2), "Sync todos (merged)").await?;
                        Ok((merged2, true))
                    }
                    Err(e) => Err(e),
                }
            } else {
                Ok((merged, false))
            }
        }
        None => {
            if !local.items.is_empty() || has_pending {
                push_remote(config, local, None, "Initialize todos.json").await?;
                Ok((local.clone(), true))
            } else {
                Ok((local.clone(), false))
            }
        }
    }
}

/// Always pulls remote first, merges local changes on top, then pushes with fresh SHA.
pub async fn pull_merge_and_push(
    config: &GitHubConfig,
    local: &TodoStore,
    commit_msg: &str,
) -> Result<TodoStore, SyncError> {
    for attempt in 0..2 {
        match fetch_remote(config).await? {
            Some((remote_store, remote_sha)) => {
                let merged = merge_stores(local, &remote_store);
                match push_remote(config, &merged, Some(&remote_sha), commit_msg).await {
                    Ok(_) => return Ok(merged),
                    Err(SyncError::Conflict) if attempt == 0 => continue,
                    Err(e) => return Err(e),
                }
            }
            None => match push_remote(config, local, None, commit_msg).await {
                Ok(_) => return Ok(local.clone()),
                Err(SyncError::Conflict) if attempt == 0 => continue,
                Err(e) => return Err(e),
            },
        }
    }
    Err(SyncError::Conflict)
}
