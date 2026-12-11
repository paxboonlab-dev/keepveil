//! Local IPC server (`keepveil-agent.sock` / Windows named pipe) and reverse proxy lifecycle
//! for AI agent CLI integrations.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use interprocess::local_socket::tokio::{prelude::*, Listener, Stream};
use interprocess::local_socket::ListenerOptions;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;
use url::Url;
use uuid::Uuid;
use vault_agent::{ReverseProxy, SecretMetadata};
use vault_core::api_cred::normalize_slug;
use vault_core::ApiCredentialSpec;
use vault_ipc::{agent_socket_name, read_frame, write_frame};

use crate::commands::focus_main_window;
use crate::settings::SyncMode;
use crate::state::{AppState, CredentialRequestOutcome, PushEvent, UnlockWaitPrompt};

fn effective_proxy_port(configured: u16) -> Option<u16> {
    if let Ok(raw) = std::env::var("KEEPVEIL_AGENT_PROXY_PORT") {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("off") || trimmed.eq_ignore_ascii_case("disabled") {
            return None;
        }
        if let Ok(p) = trimmed.parse::<u16>() {
            return Some(p);
        }
    }
    Some(configured)
}

pub async fn start_proxy_if_enabled<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<AppState>();
    let cfg = state.settings.lock().await.agent.clone();
    if !cfg.enabled {
        return;
    }
    let Some(port) = effective_proxy_port(cfg.proxy_port) else {
        return;
    };

    let mut proxy_guard = state.agent_proxy.lock().await;
    if proxy_guard.is_some() {
        return;
    }

    let addr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    match ReverseProxy::bind_with_ca(addr, state.agent.clone(), state.agent_ca.clone()).await {
        Ok(handle) => {
            tracing::info!("agent blind proxy listening on {}", handle.base_url());
            *proxy_guard = Some(handle);
            drop(proxy_guard);
            let _ = app.emit("agent:changed", ());
        }
        Err(e) => {
            tracing::warn!("failed to bind agent proxy on {addr}: {e}");
        }
    }
}

pub fn register_approval_handler<R: Runtime>(app: AppHandle<R>) {
    let state = app.state::<AppState>();
    let app_handle = app.clone();
    state.agent.set_approval_handler(Arc::new(move |req| {
        let app = app_handle.clone();
        Box::pin(async move {
            let state = app.state::<AppState>();
            let request_id = req.request_id.clone();
            let scope = vault_agent::ApprovalScope::new(&req.slug, &req.upstream_host, &req.method);
            let (tx, rx) = oneshot::channel();
            {
                let mut map = state.action_approvals.lock().await;
                if state.agent.is_temp_approved(&req.slug, &req.upstream_host, &req.method) {
                    return true;
                }
                map.insert(
                    request_id.clone(),
                    crate::state::PendingActionApproval { scope, tx },
                );
            }
            focus_main_window(&app);
            let _ = app.emit("agent:action-approval", &req);
            match tokio::time::timeout(Duration::from_secs(120), rx).await {
                Ok(Ok(approved)) => approved,
                _ => {
                    if state.action_approvals.lock().await.remove(&request_id).is_some() {
                        let _ = app.emit("agent:action-approval-resolved", vec![request_id]);
                    }
                    false
                }
            }
        })
    }));
}

pub async fn restart_proxy<R: Runtime>(app: &AppHandle<R>) {
    let state = app.state::<AppState>();
    let old = state.agent_proxy.lock().await.take();
    if let Some(handle) = old {
        handle.stop().await;
    }
    start_proxy_if_enabled(app).await;
    let _ = app.emit("agent:changed", ());
}

pub fn spawn_change_forwarder<R: Runtime>(app: AppHandle<R>) {
    let state = app.state::<AppState>();
    let mut rx = state.agent.subscribe();
    tauri::async_runtime::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(()) => {
                    let _ = app.emit("agent:changed", ());
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    let _ = app.emit("agent:changed", ());
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

pub fn spawn_ipc<R: Runtime>(app: AppHandle<R>) {
    tauri::async_runtime::spawn(async move {
        let name = match agent_socket_name() {
            Ok(n) => n,
            Err(e) => {
                tracing::error!("cannot build agent socket name: {e}");
                return;
            }
        };
        #[cfg(unix)]
        {
            let sock = vault_ipc::agent_socket_path();
            let _ = std::fs::remove_file(&sock);
        }
        let listener = match ListenerOptions::new().name(name).create_tokio() {
            Ok(l) => l,
            Err(e) => {
                tracing::error!("cannot listen on agent IPC socket: {e}");
                return;
            }
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let sock = vault_ipc::agent_socket_path();
            if let Err(e) = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600)) {
                tracing::warn!("failed to chmod agent socket 0600: {e}");
            }
        }
        tracing::info!("agent IPC listening");
        serve(app, listener).await;
    });
}

async fn serve<R: Runtime>(app: AppHandle<R>, listener: Listener) {
    loop {
        match listener.accept().await {
            Ok(conn) => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(e) = handle_connection(app, conn).await {
                        tracing::debug!("agent IPC connection ended: {e}");
                    }
                });
            }
            Err(e) => {
                tracing::warn!("agent IPC accept failed: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
    }
}

async fn handle_connection<R: Runtime>(app: AppHandle<R>, conn: Stream) -> std::io::Result<()> {
    let (mut rx, mut tx) = conn.split();
    while let Some(frame) = read_frame(&mut rx).await? {
        let req: Value = match serde_json::from_slice(&frame) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({ "ok": false, "code": "bad-json", "message": e.to_string() });
                write_frame(&mut tx, err.to_string().as_bytes()).await?;
                continue;
            }
        };
        let resp = handle_rpc(&app, req).await;
        write_frame(&mut tx, resp.to_string().as_bytes()).await?;
    }
    let _ = tx.shutdown().await;
    Ok(())
}

async fn proxy_base_url<R: Runtime>(app: &AppHandle<R>) -> Option<String> {
    let state = app.state::<AppState>();
    let guard = state.agent_proxy.lock().await;
    guard.as_ref().map(|h| h.base_url())
}

async fn unlock_wait_timeout_secs() -> u64 {
    std::env::var("KEEPVEIL_UNLOCK_WAIT_SECS")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(120)
}

async fn wait_for_unlock_if_locked<R: Runtime>(
    app: &AppHandle<R>,
    client_name: &str,
    reason: &str,
) -> std::result::Result<(), Value> {
    let state = app.state::<AppState>();
    if state.vault.lock().await.is_some() {
        return Ok(());
    }

    let configured = {
        let s = state.settings.lock().await;
        match s.vault.mode {
            SyncMode::Folder => s.vault_file(&state.paths.data_dir).is_some_and(|p| p.exists()),
            SyncMode::Webdav => s.vault.webdav.as_ref().is_some_and(|w| !w.url.is_empty()),
        }
    };
    if !configured {
        return Err(json!({ "ok": false, "code": "no-vault", "message": "no vault configured" }));
    }

    let timeout_secs = unlock_wait_timeout_secs().await;
    if timeout_secs == 0 {
        return Err(json!({ "ok": false, "code": "locked", "message": "vault is locked" }));
    }

    let mut push_rx = state.push.subscribe();
    let mut cancel_rx = state.unlock_cancel.subscribe();

    if state.vault.lock().await.is_some() {
        return Ok(());
    }

    let prompt = UnlockWaitPrompt {
        client_name: if client_name.trim().is_empty() {
            "AI Agent".to_string()
        } else {
            client_name.trim().to_string()
        },
        reason: reason.trim().to_string(),
    };
    *state.unlock_prompt.lock().await = Some(prompt.clone());
    focus_main_window(app);
    let _ = app.emit("agent:unlock-requested", &prompt);

    let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
    let result = loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => {
                break Err(json!({ "ok": false, "code": "locked", "message": "timed out waiting for Keepveil unlock" }));
            }
            ev = push_rx.recv() => {
                match ev {
                    Ok(PushEvent::Unlocked) => break Ok(()),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => {
                        break Err(json!({ "ok": false, "code": "locked", "message": "vault is locked" }));
                    }
                    _ => {}
                }
            }
            _ = cancel_rx.recv() => {
                break Err(json!({ "ok": false, "code": "cancelled", "message": "user cancelled unlock request" }));
            }
        }
    };

    *state.unlock_prompt.lock().await = None;
    let _ = app.emit("agent:unlock-cleared", ());
    result
}

async fn collect_exposed_specs<R: Runtime>(app: &AppHandle<R>) -> std::result::Result<Vec<ApiCredentialSpec>, Value> {
    let state = app.state::<AppState>();
    let guard = state.vault.lock().await;
    let Some(u) = guard.as_ref() else {
        return Err(json!({ "ok": false, "code": "locked", "message": "vault is locked" }));
    };
    let specs = u
        .vault
        .items()
        .iter()
        .filter_map(ApiCredentialSpec::from_item)
        .filter(|s| s.agent_exposed)
        .collect();
    Ok(specs)
}

async fn handle_rpc<R: Runtime>(app: &AppHandle<R>, req: Value) -> Value {
    let state = app.state::<AppState>();
    let op = req.get("op").and_then(Value::as_str).unwrap_or("");

    match op {
        "status" => {
            let unlocked = state.vault.lock().await.is_some();
            let cfg = state.settings.lock().await.agent.clone();
            let base = proxy_base_url(app).await;
            let running = base.is_some();
            let port = base
                .as_deref()
                .and_then(|u| u.rsplit(':').next())
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(cfg.proxy_port);
            json!({
                "ok": true,
                "unlocked": unlocked,
                "enabled": cfg.enabled,
                "proxyRunning": running,
                "proxyPort": port,
                "proxyBaseUrl": base.unwrap_or_else(|| format!("http://127.0.0.1:{}", cfg.proxy_port)),
            })
        }
        "list_secrets" => {
            let client_name = req.get("clientName").and_then(Value::as_str).unwrap_or("AI Agent");
            if let Err(err) = wait_for_unlock_if_locked(app, client_name, "Listing available API credentials").await {
                return err;
            }
            let specs = match collect_exposed_specs(app).await {
                Ok(s) => s,
                Err(err) => return err,
            };
            let cfg_port = state.settings.lock().await.agent.proxy_port;
            let base = proxy_base_url(app)
                .await
                .unwrap_or_else(|| format!("http://127.0.0.1:{cfg_port}"));
            let secrets: Vec<SecretMetadata> = specs
                .iter()
                .map(|s| SecretMetadata::from_spec(s, &base))
                .collect();
            json!({
                "ok": true,
                "proxyBaseUrl": base,
                "secrets": secrets,
            })
        }
        "create_lease" => {
            let label = req.get("label").and_then(Value::as_str).unwrap_or("cli");
            if let Err(err) = wait_for_unlock_if_locked(app, label, "Requesting a temporary API credential lease").await {
                return err;
            }
            let Some(base) = proxy_base_url(app).await else {
                return json!({
                    "ok": false,
                    "code": "proxy-stopped",
                    "message": "agent reverse proxy is disabled or failed to bind"
                });
            };
            let specs = match collect_exposed_specs(app).await {
                Ok(s) => s,
                Err(err) => return err,
            };
            let slugs: Vec<String> = req
                .get("slugs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.trim().to_ascii_lowercase())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            if slugs.is_empty() {
                return json!({
                    "ok": false,
                    "code": "invalid-argument",
                    "message": "at least one credential slug is required"
                });
            }

            let mut selected = Vec::new();
            for want in &slugs {
                match specs.iter().find(|s| s.slug.eq_ignore_ascii_case(want)) {
                    Some(s) => selected.push(s.clone()),
                    None => {
                        return json!({
                            "ok": false,
                            "code": "not-found",
                            "message": format!("API credential '{want}' not found or not exposed to AI agents")
                        });
                    }
                }
            }

            let ttl = req.get("ttlSeconds").and_then(Value::as_u64).unwrap_or(3600);
            let grant = state.agent.create_lease(label, &selected, ttl, &base);
            let ca_paths = state.agent_ca.write_ca_files(&state.paths.data_dir).ok();
            json!({
                "ok": true,
                "lease": grant,
                "caCertPath": ca_paths.as_ref().map(|p| p.ca_cert_path.to_string_lossy().into_owned()),
                "caBundlePath": ca_paths.as_ref().map(|p| p.ca_bundle_path.to_string_lossy().into_owned()),
            })
        }
        "revoke_lease" => {
            let raw = req.get("leaseId").and_then(Value::as_str).unwrap_or("");
            let Ok(id) = Uuid::parse_str(raw) else {
                return json!({ "ok": false, "code": "invalid-argument", "message": "invalid leaseId" });
            };
            let revoked = state.agent.revoke_lease(id);
            json!({ "ok": true, "revoked": revoked })
        }
        "request_credential" => handle_request_credential(app, req).await,
        "http_request" => handle_http_request(app, req).await,
        _ => json!({ "ok": false, "code": "unknown-op", "message": format!("unknown op '{op}'") }),
    }
}

async fn handle_request_credential<R: Runtime>(app: &AppHandle<R>, req: Value) -> Value {
    // Hard security invariant: raw secrets must never enter via MCP / AI requests.
    if req.get("secret").and_then(Value::as_str).is_some_and(|s| !s.is_empty()) {
        return json!({
            "ok": false,
            "code": "secret-forbidden",
            "message": "secrets must not be supplied via MCP; the user enters the secret directly in the Keepveil UI"
        });
    }

    let state = app.state::<AppState>();
    let client_name = req.get("clientName").and_then(Value::as_str).unwrap_or("AI Agent");
    let reason = req.get("reason").and_then(Value::as_str).unwrap_or("");
    let title = req.get("title").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let raw_slug = req.get("slug").and_then(Value::as_str).unwrap_or("").trim();
    let slug = normalize_slug(if raw_slug.is_empty() { &title } else { raw_slug });
    let base_url = req.get("baseUrl").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if title.is_empty() || base_url.is_empty() {
        return json!({
            "ok": false,
            "code": "invalid-argument",
            "message": "title and baseUrl are required"
        });
    }

    let wait_reason = if reason.is_empty() {
        format!("Requesting to add API credential '{title}'")
    } else {
        reason.to_string()
    };
    if let Err(err) = wait_for_unlock_if_locked(app, client_name, &wait_reason).await {
        return err;
    }

    let cfg_port = state.settings.lock().await.agent.proxy_port;
    let base_proxy = proxy_base_url(app)
        .await
        .unwrap_or_else(|| format!("http://127.0.0.1:{cfg_port}"));

    // Check vault state and ensure we never overwrite an existing slug.
    let existing = {
        let guard = state.vault.lock().await;
        let Some(u) = guard.as_ref() else {
            focus_main_window(app);
            return json!({ "ok": false, "code": "locked", "message": "vault is locked; please unlock Keepveil first" });
        };
        u.vault
            .items()
            .iter()
            .filter_map(ApiCredentialSpec::from_item)
            .find(|s| s.slug.eq_ignore_ascii_case(&slug))
    };

    if let Some(spec) = existing {
        if spec.agent_exposed {
            return json!({
                "ok": true,
                "alreadyExists": true,
                "secret": SecretMetadata::from_spec(&spec, &base_proxy),
            });
        }
        return json!({
            "ok": false,
            "code": "already-exists-private",
            "message": format!("API credential '{slug}' already exists and is kept private from AI agents")
        });
    }

    let allowed_hosts: Vec<String> = match req.get("allowedHosts") {
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => s
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect(),
        _ => {
            Url::parse(&base_url)
                .ok()
                .and_then(|u| u.host_str().map(|h| vec![h.to_ascii_lowercase()]))
                .unwrap_or_default()
        }
    };

    let auth_type = req
        .get("authType")
        .and_then(Value::as_str)
        .map(vault_core::AuthType::parse)
        .unwrap_or(vault_core::AuthType::Bearer);
    let auth_param = req.get("authParam").and_then(Value::as_str).unwrap_or("").trim().to_string();
    let env_var = req
        .get("envVar")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| vault_core::api_cred::default_env_var(&slug));
    let base_url_env_var = req
        .get("baseUrlEnvVar")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| vault_core::api_cred::default_base_url_env_var(&slug));

    let public_fields: Vec<Value> = req
        .get("publicFields")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    let name = v.get("name").and_then(Value::as_str)?.trim();
                    if name.is_empty() {
                        return None;
                    }
                    let value = v.get("value").and_then(Value::as_str).unwrap_or("");
                    let placeholder = v.get("placeholder").and_then(Value::as_str).unwrap_or("");
                    Some(json!({ "name": name, "value": value, "placeholder": placeholder }))
                })
                .collect()
        })
        .unwrap_or_default();

    let request_id = Uuid::new_v4().to_string();
    let (tx, rx) = oneshot::channel();
    state.cred_requests.lock().await.insert(request_id.clone(), tx);

    let payload = json!({
        "requestId": request_id,
        "clientName": req.get("clientName").and_then(Value::as_str).unwrap_or("AI Agent"),
        "reason": req.get("reason").and_then(Value::as_str).unwrap_or(""),
        "title": title,
        "slug": slug,
        "baseUrl": base_url,
        "allowedHosts": allowed_hosts,
        "authType": auth_type.as_str(),
        "authParam": auth_param,
        "envVar": env_var,
        "baseUrlEnvVar": base_url_env_var,
        "tokenUrl": req.get("tokenUrl").and_then(Value::as_str).unwrap_or("").trim(),
        "tokenBodyTemplate": req.get("tokenBodyTemplate").and_then(Value::as_str).unwrap_or(""),
        "tokenJsonPath": req.get("tokenJsonPath").and_then(Value::as_str).unwrap_or("access_token").trim(),
        "tokenExpiryPath": req.get("tokenExpiryPath").and_then(Value::as_str).unwrap_or("expires_in").trim(),
        "allowedMethods": req.get("allowedMethods").and_then(Value::as_array).cloned().unwrap_or_default(),
        "writePolicy": req.get("writePolicy").and_then(Value::as_str).unwrap_or("allow"),
        "publicFields": public_fields,
        "notes": req.get("notes").and_then(Value::as_str).unwrap_or(""),
    });

    focus_main_window(app);
    let _ = app.emit("agent:credential-request", payload);

    match tokio::time::timeout(Duration::from_secs(300), rx).await {
        Ok(Ok(CredentialRequestOutcome::Approved(meta))) => json!({
            "ok": true,
            "alreadyExists": false,
            "secret": meta,
        }),
        Ok(Ok(CredentialRequestOutcome::Denied(msg))) => json!({
            "ok": false,
            "code": "denied",
            "message": msg,
        }),
        Ok(Err(_)) => json!({
            "ok": false,
            "code": "cancelled",
            "message": "credential request was cancelled",
        }),
        Err(_) => {
            state.cred_requests.lock().await.remove(&request_id);
            json!({
                "ok": false,
                "code": "timeout",
                "message": "timed out waiting for user confirmation in Keepveil",
            })
        }
    }
}

async fn handle_http_request<R: Runtime>(app: &AppHandle<R>, req: Value) -> Value {
    let label = req.get("label").and_then(Value::as_str).unwrap_or("mcp-http");
    if let Err(err) = wait_for_unlock_if_locked(app, label, "Invoking an API via Keepveil blind proxy").await {
        return err;
    }
    let Some(base) = proxy_base_url(app).await else {
        return json!({
            "ok": false,
            "code": "proxy-stopped",
            "message": "agent reverse proxy is disabled or not running"
        });
    };
    let specs = match collect_exposed_specs(app).await {
        Ok(s) => s,
        Err(err) => return err,
    };

    let slug = req.get("slug").and_then(Value::as_str).unwrap_or("").trim().to_ascii_lowercase();
    let Some(spec) = specs.into_iter().find(|s| s.slug.eq_ignore_ascii_case(&slug)) else {
        return json!({
            "ok": false,
            "code": "not-found",
            "message": format!("API credential '{slug}' not found or not exposed to AI agents")
        });
    };

    let method_str = req.get("method").and_then(Value::as_str).unwrap_or("GET").trim().to_ascii_uppercase();
    let Ok(method) = reqwest::Method::from_bytes(method_str.as_bytes()) else {
        return json!({ "ok": false, "code": "invalid-argument", "message": format!("invalid HTTP method '{method_str}'") });
    };

    let raw_path = req.get("path").and_then(Value::as_str).unwrap_or("/").trim();
    let path = if raw_path.is_empty() {
        String::new()
    } else if raw_path.starts_with('/') {
        raw_path.to_string()
    } else {
        format!("/{raw_path}")
    };

    let mut target = match Url::parse(&format!("{}/p/{}{}", base.trim_end_matches('/'), spec.slug, path)) {
        Ok(u) => u,
        Err(e) => return json!({ "ok": false, "code": "invalid-argument", "message": format!("invalid path: {e}") }),
    };

    if let Some(q_obj) = req.get("query").and_then(Value::as_object) {
        let mut pairs = target.query_pairs_mut();
        for (k, v) in q_obj {
            let val = match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            pairs.append_pair(k, &val);
        }
    }

    let state = app.state::<AppState>();
    let label = req.get("label").and_then(Value::as_str).unwrap_or("mcp-http");
    let lease = state.agent.create_lease(label, &[spec], 60, &base);

    let client = match reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(60))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            state.agent.revoke_lease(lease.lease_id);
            return json!({ "ok": false, "code": "http-client", "message": e.to_string() });
        }
    };

    let mut builder = client
        .request(method, target)
        .header("x-keepveil-lease", lease.lease_id.to_string());

    if let Some(hdrs) = req.get("headers").and_then(Value::as_object) {
        for (k, v) in hdrs {
            if let Some(vs) = v.as_str() {
                builder = builder.header(k.as_str(), vs);
            }
        }
    }
    if let Some(body) = req.get("body").and_then(Value::as_str) {
        if !body.is_empty() {
            builder = builder.body(body.to_string());
        }
    }

    let result = builder.send().await;
    state.agent.revoke_lease(lease.lease_id);

    match result {
        Ok(resp) => {
            let status = resp.status().as_u16();
            let mut resp_headers = serde_json::Map::new();
            for (k, v) in resp.headers() {
                if let Ok(vs) = v.to_str() {
                    resp_headers.insert(k.to_string(), Value::String(vs.to_string()));
                }
            }
            let body = resp.text().await.unwrap_or_default();
            json!({
                "ok": true,
                "status": status,
                "headers": resp_headers,
                "body": body,
            })
        }
        Err(e) => json!({
            "ok": false,
            "code": "http-error",
            "message": e.to_string(),
        }),
    }
}
