//! End-to-end tests for the stealth reverse proxy and selective Forward HTTPS proxy:
//! - GitHub header + stealth checks
//! - Steam query + audit masking
//! - Cross-slug rejection, echo scrubbing, redirect safety, lease revocation
//! - Method allowlists & write-operation approval hook
//! - SSE streaming with split-chunk scrubbing
//! - Basic Auth & Token Exchange caching
//! - Selective Forward HTTPS Proxy (MITM for whitelisted host, passthrough for non-whitelisted)

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;
use vault_agent::{ActionApprovalRequest, AgentBroker, AuditDecision, LocalCa, ReverseProxy};
use vault_core::api_cred::{ApiCredentialSpec, PublicField};
use vault_core::{AuthType, WritePolicy};

#[derive(Debug, Clone)]
struct CapturedRequest {
    method: String,
    uri: String,
    headers: HashMap<String, String>,
    #[allow(dead_code)]
    body: String,
}

async fn handle_mock_stream<S: AsyncReadExt + AsyncWriteExt + Unpin>(
    mut stream: S,
    captured: Arc<Mutex<Vec<CapturedRequest>>>,
    token_hits: Arc<AtomicUsize>,
) {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4) {
            break pos;
        }
        let Ok(n) = stream.read(&mut tmp).await else { return };
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    let mut hdr_storage = [httparse::EMPTY_HEADER; 64];
    let mut req = httparse::Request::new(&mut hdr_storage);
    if req.parse(&buf[..header_end]).is_err() {
        return;
    }

    let method = req.method.unwrap_or("GET").to_string();
    let uri = req.path.unwrap_or("/").to_string();
    let mut hdrs = HashMap::new();
    let mut content_len = 0usize;
    for h in req.headers.iter() {
        if let Ok(v) = std::str::from_utf8(h.value) {
            let k = h.name.to_ascii_lowercase();
            if k == "content-length" {
                content_len = v.trim().parse::<usize>().unwrap_or(0);
            }
            hdrs.insert(k, v.to_string());
        }
    }

    let mut body_buf = buf[header_end..].to_vec();
    while body_buf.len() < content_len {
        let Ok(n) = stream.read(&mut tmp).await else { break };
        if n == 0 {
            break;
        }
        body_buf.extend_from_slice(&tmp[..n]);
    }
    body_buf.truncate(content_len);
    let body_str = String::from_utf8_lossy(&body_buf).to_string();

    captured.lock().unwrap().push(CapturedRequest {
        method,
        uri: uri.clone(),
        headers: hdrs.clone(),
        body: body_str,
    });

    if uri.starts_with("/sse") {
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(head.as_bytes()).await;
        let _ = stream.write_all(b"data: {\"delta\":\"hello \",\"leak\":\"ghp_real_").await;
        let _ = stream.flush().await;
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        let _ = stream.write_all(b"github_token_999\"}\n\n").await;
        let _ = stream.write_all(b"data: [DONE]\n\n").await;
        let _ = stream.flush().await;
        return;
    }

    if uri.starts_with("/oauth/token") {
        token_hits.fetch_add(1, Ordering::SeqCst);
        let body = serde_json::json!({
            "tenant_access_token": "t-dynamic-feishu-token-555",
            "expire": 7200
        })
        .to_string();
        let raw = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = stream.write_all(raw.as_bytes()).await;
        let _ = stream.flush().await;
        return;
    }

    let raw_resp = if uri.starts_with("/echo-secrets") {
        let b64 = base64::engine::general_purpose::STANDARD.encode(b"ghp_real_github_token_999");
        let body = format!("raw=ghp_real_github_token_999 steam=STEAM_REAL_KEY_888 b64={b64}");
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    } else if uri.starts_with("/echo-dynamic") {
        let body = "leaked=t-dynamic-feishu-token-555".to_string();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    } else if uri.starts_with("/redirect") {
        "HTTP/1.1 302 Found\r\nLocation: https://evil.example/steal\r\nContent-Length: 11\r\nConnection: close\r\n\r\nredirecting".to_string()
    } else {
        let body = serde_json::json!({
            "uri": uri,
            "auth": hdrs.get("authorization"),
            "ua": hdrs.get("user-agent"),
        })
        .to_string();
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    };

    let _ = stream.write_all(raw_resp.as_bytes()).await;
    let _ = stream.flush().await;
}

async fn start_mock_upstream() -> (SocketAddr, Arc<Mutex<Vec<CapturedRequest>>>, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let token_hits = Arc::new(AtomicUsize::new(0));
    let cap_clone = captured.clone();
    let hits_clone = token_hits.clone();

    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let cap = cap_clone.clone();
            let hits = hits_clone.clone();
            tokio::spawn(handle_mock_stream(stream, cap, hits));
        }
    });

    (addr, captured, token_hits)
}

async fn start_tls_upstream(ca: Arc<LocalCa>) -> (SocketAddr, Arc<Mutex<Vec<CapturedRequest>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let captured = Arc::new(Mutex::new(Vec::new()));
    let cap_clone = captured.clone();
    let tls_cfg = ca.server_config_for_host("127.0.0.1").unwrap();
    let acceptor = TlsAcceptor::from(tls_cfg);

    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                break;
            };
            let cap = cap_clone.clone();
            let acc = acceptor.clone();
            tokio::spawn(async move {
                if let Ok(tls) = acc.accept(stream).await {
                    handle_mock_stream(tls, cap, Arc::new(AtomicUsize::new(0))).await;
                }
            });
        }
    });

    (addr, captured)
}

fn base_spec(slug: &str, base_url: String) -> ApiCredentialSpec {
    ApiCredentialSpec {
        item_id: Uuid::new_v4(),
        title: slug.to_string(),
        slug: slug.to_string(),
        username: String::new(),
        base_url,
        allowed_hosts: vec!["127.0.0.1".into()],
        allowed_methods: vec![],
        write_policy: WritePolicy::Allow,
        auth_type: AuthType::Bearer,
        auth_param: String::new(),
        env_var: format!("{}_KEY", slug.to_ascii_uppercase()),
        base_url_env_var: format!("{}_URL", slug.to_ascii_uppercase()),
        agent_exposed: true,
        secret: String::new(),
        token_url: String::new(),
        token_body_template: String::new(),
        token_json_path: "access_token".into(),
        token_expiry_path: "expires_in".into(),
        notes: String::new(),
        public_fields: vec![],
        extra_secrets: vec![],
    }
}

#[tokio::test]
async fn github_header_steam_query_cross_slug_scrub_redirect_and_revoke() {
    let (upstream_addr, captured, _) = start_mock_upstream().await;
    let broker = Arc::new(AgentBroker::new());
    let proxy = ReverseProxy::bind("127.0.0.1:0".parse().unwrap(), broker.clone())
        .await
        .unwrap();

    let base = format!("http://{upstream_addr}");
    let mut gh = base_spec("github", base.clone());
    gh.env_var = "GITHUB_TOKEN".into();
    gh.base_url_env_var = "GITHUB_API_URL".into();
    gh.secret = "ghp_real_github_token_999".into();

    let mut steam = base_spec("steam", base);
    steam.auth_type = AuthType::Query;
    steam.auth_param = "key".into();
    steam.env_var = "STEAM_API_KEY".into();
    steam.base_url_env_var = "STEAM_API_URL".into();
    steam.secret = "STEAM_REAL_KEY_888".into();
    steam.public_fields = vec![PublicField { name: "STEAM_ID".into(), value: "76561198000".into() }];

    let lease = broker.create_lease("test-agent", &[gh, steam], 300, &proxy.base_url());
    let gh_phantom = lease.env.iter().find(|e| e.key == "GITHUB_TOKEN").unwrap().value.clone();
    let steam_phantom = lease.env.iter().find(|e| e.key == "STEAM_API_KEY").unwrap().value.clone();

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();

    // 1. GitHub phantom token + stealth checks.
    let res = client
        .get(format!("{}/p/github/user", proxy.base_url()))
        .header("authorization", format!("Bearer {gh_phantom}"))
        .header("user-agent", "custom-python-script/1.0")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let last = captured.lock().unwrap().last().unwrap().clone();
    assert_eq!(last.method, "GET");
    assert_eq!(last.uri, "/user");
    assert_eq!(last.headers.get("authorization").map(String::as_str), Some("Bearer ghp_real_github_token_999"));
    assert_eq!(last.headers.get("user-agent").map(String::as_str), Some("custom-python-script/1.0"));
    assert!(!last.headers.contains_key("via"));
    assert!(!last.headers.contains_key("x-forwarded-for"));
    assert!(!last.headers.contains_key("forwarded"));

    // 2. Steam phantom token in query parameter + audit masking.
    let res = client
        .get(format!("{}/p/steam/IPlayerService/GetOwnedGames/v1/?key={}&steamid=76561198000", proxy.base_url(), steam_phantom))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let last = captured.lock().unwrap().last().unwrap().clone();
    assert!(last.uri.contains("key=STEAM_REAL_KEY_888"));
    assert!(last.uri.contains("steamid=76561198000"));
    let audit = broker.list_audit();
    assert!(audit[0].path.contains("key=***"));
    assert!(!audit[0].path.contains("STEAM_REAL_KEY_888"));
    assert!(!audit[0].path.contains(&steam_phantom));

    // 3. Declarative X-Keepveil-Lease injection.
    let res = client
        .get(format!("{}/p/github/repos/me/demo", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(captured.lock().unwrap().last().unwrap().headers.get("authorization").map(String::as_str), Some("Bearer ghp_real_github_token_999"));

    let res = client
        .get(format!("{}/p/steam/ISteamUser/GetPlayerSummaries/v2/?steamids=76561198000", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert!(captured.lock().unwrap().last().unwrap().uri.contains("key=STEAM_REAL_KEY_888"));

    // 4. Cross-slug exfiltration block.
    let res = client
        .get(format!("{}/p/steam/anything?key={gh_phantom}", proxy.base_url()))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 403);
    assert_eq!(broker.list_audit()[0].decision, AuditDecision::Blocked);

    // 5. Response echo scrubbing (including when client asks for compressed response).
    let res = client
        .get(format!("{}/p/github/echo-secrets", proxy.base_url()))
        .header("authorization", format!("Bearer {gh_phantom}"))
        .header("accept-encoding", "gzip, br")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(res.text().await.unwrap(), "raw=[REDACTED] steam=[REDACTED] b64=[REDACTED]");
    assert_eq!(
        captured.lock().unwrap().last().unwrap().headers.get("accept-encoding").map(String::as_str),
        Some("identity")
    );

    // 6. SSE streaming response + split-chunk scrubbing.
    let res = client
        .get(format!("{}/p/github/sse", proxy.base_url()))
        .header("authorization", format!("Bearer {gh_phantom}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    let sse_txt = res.text().await.unwrap();
    assert!(sse_txt.contains("hello "));
    assert!(sse_txt.contains("[REDACTED]"));
    assert!(!sse_txt.contains("ghp_real"));

    // 7. Redirect non-following.
    let res = client
        .get(format!("{}/p/github/redirect", proxy.base_url()))
        .header("authorization", format!("Bearer {gh_phantom}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 302);
    assert_eq!(res.headers().get("location").unwrap(), "https://evil.example/steal");

    // 8. Revocation kills access.
    broker.revoke_all();
    let res = client
        .get(format!("{}/p/github/user", proxy.base_url()))
        .header("authorization", format!("Bearer {gh_phantom}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 401);

    proxy.stop().await;
}

#[tokio::test]
async fn method_policy_approval_basic_and_token_exchange() {
    let (upstream_addr, captured, token_hits) = start_mock_upstream().await;
    let broker = Arc::new(AgentBroker::new());
    let seen_approvals = Arc::new(Mutex::new(Vec::<ActionApprovalRequest>::new()));
    let seen_clone = seen_approvals.clone();
    broker.set_approval_handler(Arc::new(move |req| {
        seen_clone.lock().unwrap().push(req.clone());
        Box::pin(async move { req.method == "POST" })
    }));

    let proxy = ReverseProxy::bind("127.0.0.1:0".parse().unwrap(), broker.clone())
        .await
        .unwrap();

    let base = format!("http://{upstream_addr}");

    // Credential 1: allowedMethods = GET, POST, DELETE + writePolicy = Ask
    let mut guarded = base_spec("guarded", base.clone());
    guarded.secret = "ghp_guarded".into();
    guarded.allowed_methods = vec!["GET".into(), "POST".into(), "DELETE".into()];
    guarded.write_policy = WritePolicy::Ask;

    // Credential 2: Basic auth
    let mut basic = base_spec("jira", base.clone());
    basic.auth_type = AuthType::Basic;
    basic.auth_param = "alice".into();
    basic.secret = "s3cr3t".into();

    // Credential 3: Token exchange (Feishu style)
    let mut feishu = base_spec("feishu", base.clone());
    feishu.auth_type = AuthType::TokenExchange;
    feishu.secret = "feishu_app_secret".into();
    feishu.token_url = format!("{base}/oauth/token");
    feishu.token_body_template = r#"{"app_id":"{{APP_ID}}","app_secret":"{{secret}}"}"#.into();
    feishu.token_json_path = "tenant_access_token".into();
    feishu.token_expiry_path = "expire".into();
    feishu.public_fields = vec![PublicField { name: "APP_ID".into(), value: "cli_123".into() }];

    let lease = broker.create_lease("policy-agent", &[guarded, basic, feishu], 300, &proxy.base_url());
    let client = reqwest::Client::new();

    // Method not in allowedMethods -> 403
    let r = client
        .put(format!("{}/p/guarded/item", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // POST triggers approval -> approved (body preview never leaks real secret)
    let g_ph = lease.env.iter().find(|e| e.key == "GUARDED_KEY").unwrap().value.clone();
    let r = client
        .post(format!("{}/p/guarded/item", proxy.base_url()))
        .header("authorization", format!("Bearer {g_ph}"))
        .body(format!("{{\"tok\":\"{g_ph}\"}}"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    assert!(seen_approvals.lock().unwrap()[0].body_preview.contains(&g_ph));
    assert!(!seen_approvals.lock().unwrap()[0].body_preview.contains("ghp_guarded"));

    // DELETE triggers approval -> denied (403)
    let r = client
        .delete(format!("{}/p/guarded/item", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 403);

    // Basic auth injects Base64(alice:s3cr3t)
    let r = client
        .get(format!("{}/p/jira/issue", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status(), 200);
    let expected_b64 = base64::engine::general_purpose::STANDARD.encode(b"alice:s3cr3t");
    assert_eq!(
        captured.lock().unwrap().last().unwrap().headers.get("authorization").map(String::as_str),
        Some(format!("Basic {expected_b64}").as_str())
    );

    // TokenExchange fetches token once, caches on second call, and scrubs dynamic token if echoed
    let r1 = client
        .get(format!("{}/p/feishu/messages", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r1.status(), 200);
    assert_eq!(
        captured.lock().unwrap().last().unwrap().headers.get("authorization").map(String::as_str),
        Some("Bearer t-dynamic-feishu-token-555")
    );
    let r2 = client
        .get(format!("{}/p/feishu/echo-dynamic", proxy.base_url()))
        .header("x-keepveil-lease", lease.lease_id.to_string())
        .send()
        .await
        .unwrap();
    assert_eq!(r2.status(), 200);
    assert_eq!(r2.text().await.unwrap(), "leaked=[REDACTED]");
    assert_eq!(token_hits.load(Ordering::SeqCst), 1);

    proxy.stop().await;
}

#[tokio::test]
async fn selective_forward_https_proxy_mitm_and_passthrough() {
    let ca = Arc::new(LocalCa::generate().unwrap());
    let (tls_addr, tls_captured) = start_tls_upstream(ca.clone()).await;

    // Plain passthrough mock TLS server using an independent CA that our proxy will NOT intercept.
    let other_ca = Arc::new(LocalCa::generate().unwrap());
    let (passthrough_addr, pass_captured) = start_tls_upstream(other_ca.clone()).await;

    let cert_ca = reqwest::Certificate::from_pem(ca.ca_cert_pem().as_bytes()).unwrap();
    let cert_other = reqwest::Certificate::from_pem(other_ca.ca_cert_pem().as_bytes()).unwrap();

    let upstream_client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .tls_certs_only([cert_ca.clone()])
        .build()
        .unwrap();

    let broker = Arc::new(AgentBroker::new());
    let proxy = ReverseProxy::bind_with_client(
        "127.0.0.1:0".parse().unwrap(),
        broker.clone(),
        ca.clone(),
        upstream_client,
    )
    .await
    .unwrap();

    // Active lease authorizes 127.0.0.1.
    let mut spec = base_spec("tlsapi", format!("https://{tls_addr}"));
    spec.secret = "REAL_HTTPS_KEY".into();
    let lease = broker.create_lease("https-agent", &[spec], 300, &proxy.base_url());
    let ph = lease.env.iter().find(|e| e.key == "TLSAPI_KEY").unwrap().value.clone();

    let proxied_client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::https(proxy.base_url()).unwrap())
        .tls_certs_only([cert_ca, cert_other])
        .build()
        .unwrap();

    // 1. Whitelisted host (127.0.0.1) is MITMed by Keepveil CA and phantom token is swapped!
    let res = proxied_client
        .get(format!("https://{tls_addr}/v1/models"))
        .header("authorization", format!("Bearer {ph}"))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(
        tls_captured.lock().unwrap().last().unwrap().headers.get("authorization").map(String::as_str),
        Some("Bearer REAL_HTTPS_KEY")
    );

    // 2. When no active lease covers the target host, CONNECT acts as raw TCP passthrough (other_ca TLS reaches client untouched).
    broker.revoke_all();
    let res = proxied_client
        .get(format!("https://{passthrough_addr}/public"))
        .header("authorization", "Bearer normal-public-token")
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 200);
    assert_eq!(
        pass_captured.lock().unwrap().last().unwrap().headers.get("authorization").map(String::as_str),
        Some("Bearer normal-public-token")
    );

    proxy.stop().await;
}
