//! Stealth local reverse proxy (`127.0.0.1:<port>/p/<slug>/...`) and selective Forward HTTPS
//! proxy (`CONNECT host:port`).
//!
//! Enforces host & method allowlists, write-operation approvals, Basic/Bearer/Header/Query/
//! TokenExchange injection, streaming SSE response scrubbing, and zero proxy-identifying headers.

use std::io;
use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use bytes::Bytes;
use chrono::Utc;
use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;
use url::Url;
use uuid::Uuid;
use vault_core::{is_write_method, AuthType, WritePolicy};

use crate::audit::{sanitize_path_for_audit, AuditDecision, AuditEvent};
use crate::ca::LocalCa;
use crate::lease::{ActionApprovalRequest, AgentBroker, ResolveError, PHANTOM_PREFIX};
use crate::scrub::{Scrubber, StreamScrubber};

const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_BODY_BYTES: usize = 16 * 1024 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 1024;
const HOP_BY_HOP_HEADERS: &[&str] = &[
    "host",
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailers",
    "transfer-encoding",
    "upgrade",
    "content-length",
    "accept-encoding",
    "x-keepveil-lease",
];

pub struct ProxyHandle {
    addr: SocketAddr,
    shutdown: Option<oneshot::Sender<()>>,
    task: Option<JoinHandle<()>>,
}

impl ProxyHandle {
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub async fn stop(mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for ProxyHandle {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown.take() {
            let _ = tx.send(());
        }
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

pub struct ReverseProxy;

impl ReverseProxy {
    pub async fn bind(addr: SocketAddr, broker: Arc<AgentBroker>) -> io::Result<ProxyHandle> {
        let ca = Arc::new(LocalCa::generate()?);
        Self::bind_with_ca(addr, broker, ca).await
    }

    pub async fn bind_with_ca(
        addr: SocketAddr,
        broker: Arc<AgentBroker>,
        ca: Arc<LocalCa>,
    ) -> io::Result<ProxyHandle> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(io::Error::other)?;
        Self::bind_with_client(addr, broker, ca, client).await
    }

    pub async fn bind_with_client(
        addr: SocketAddr,
        broker: Arc<AgentBroker>,
        ca: Arc<LocalCa>,
        client: reqwest::Client,
    ) -> io::Result<ProxyHandle> {
        let listener = TcpListener::bind(addr).await?;
        let bound_addr = listener.local_addr()?;

        let (tx, mut rx) = oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut rx => break,
                    accept = listener.accept() => {
                        let Ok((stream, _)) = accept else {
                            continue;
                        };
                        let broker = broker.clone();
                        let client = client.clone();
                        let ca = ca.clone();
                        tokio::spawn(async move {
                            if let Err(err) = serve_connection(stream, broker, client, ca).await {
                                tracing::debug!("proxy connection ended: {err}");
                            }
                        });
                    }
                }
            }
        });

        Ok(ProxyHandle {
            addr: bound_addr,
            shutdown: Some(tx),
            task: Some(task),
        })
    }
}

struct ParsedHttpRequest {
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
}

enum ReadReqError {
    Eof,
    TooLarge(String),
    BadRequest(String),
}

#[derive(Clone)]
enum TargetMode {
    Reverse,
    ForwardHttps { host: String, port: u16 },
}

async fn serve_connection(
    mut stream: TcpStream,
    broker: Arc<AgentBroker>,
    client: reqwest::Client,
    ca: Arc<LocalCa>,
) -> io::Result<()> {
    let first = match read_http_request(&mut stream).await {
        Ok(req) => req,
        Err(ReadReqError::Eof) => return Ok(()),
        Err(ReadReqError::TooLarge(msg)) => {
            write_simple_error(&mut stream, StatusCode::PAYLOAD_TOO_LARGE, "payload-too-large", &msg).await?;
            return Ok(());
        }
        Err(ReadReqError::BadRequest(msg)) => {
            write_simple_error(&mut stream, StatusCode::BAD_REQUEST, "bad-request", &msg).await?;
            return Ok(());
        }
    };

    if first.method == Method::CONNECT {
        return handle_connect(stream, first, broker, client, ca).await;
    }

    handle_http_and_respond(&mut stream, first, TargetMode::Reverse, &broker, &client).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

async fn handle_connect(
    mut stream: TcpStream,
    req: ParsedHttpRequest,
    broker: Arc<AgentBroker>,
    client: reqwest::Client,
    ca: Arc<LocalCa>,
) -> io::Result<()> {
    let authority = req
        .uri
        .authority()
        .map(|a| a.as_str().to_string())
        .unwrap_or_else(|| req.uri.to_string());
    let (host, port) = parse_host_port(&authority, 443);
    if host.is_empty() {
        write_simple_error(&mut stream, StatusCode::BAD_REQUEST, "bad-connect", "invalid CONNECT target").await?;
        return Ok(());
    }

    if !broker.is_host_in_active_leases(&host) {
        let mut upstream = match TcpStream::connect((host.as_str(), port)).await {
            Ok(u) => u,
            Err(e) => {
                write_simple_error(&mut stream, StatusCode::BAD_GATEWAY, "connect-failed", &e.to_string()).await?;
                return Ok(());
            }
        };
        stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await?;
        stream.flush().await?;
        let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
        return Ok(());
    }

    let server_cfg = match ca.server_config_for_host(&host) {
        Ok(cfg) => cfg,
        Err(e) => {
            write_simple_error(&mut stream, StatusCode::INTERNAL_SERVER_ERROR, "ca-error", &e).await?;
            return Ok(());
        }
    };

    stream.write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n").await?;
    stream.flush().await?;

    let acceptor = TlsAcceptor::from(server_cfg);
    let mut tls = acceptor.accept(stream).await?;

    let inner_req = match read_http_request(&mut tls).await {
        Ok(r) => r,
        Err(ReadReqError::Eof) => return Ok(()),
        Err(ReadReqError::TooLarge(msg)) => {
            write_simple_error(&mut tls, StatusCode::PAYLOAD_TOO_LARGE, "payload-too-large", &msg).await?;
            return Ok(());
        }
        Err(ReadReqError::BadRequest(msg)) => {
            write_simple_error(&mut tls, StatusCode::BAD_REQUEST, "bad-request", &msg).await?;
            return Ok(());
        }
    };

    handle_http_and_respond(
        &mut tls,
        inner_req,
        TargetMode::ForwardHttps { host, port },
        &broker,
        &client,
    )
    .await?;
    let _ = tls.shutdown().await;
    Ok(())
}

fn parse_host_port(authority: &str, default_port: u16) -> (String, u16) {
    let trimmed = authority.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((ip, tail)) = rest.split_once(']') {
            let port = tail
                .strip_prefix(':')
                .and_then(|p| p.parse::<u16>().ok())
                .unwrap_or(default_port);
            return (ip.to_ascii_lowercase(), port);
        }
    }
    match trimmed.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => {
            let port = p.parse::<u16>().unwrap_or(default_port);
            (h.to_ascii_lowercase(), port)
        }
        _ => (trimmed.to_ascii_lowercase(), default_port),
    }
}

async fn read_http_request<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
) -> std::result::Result<ParsedHttpRequest, ReadReqError> {
    let mut buf = Vec::with_capacity(4096);
    let mut tmp = [0u8; 4096];
    let header_end;

    loop {
        if let Some(pos) = find_header_end(&buf) {
            header_end = pos;
            break;
        }
        if buf.len() >= MAX_HEADER_BYTES {
            return Err(ReadReqError::TooLarge("request headers exceeded limit".into()));
        }
        let n = stream
            .read(&mut tmp)
            .await
            .map_err(|e| ReadReqError::BadRequest(format!("read failed: {e}")))?;
        if n == 0 {
            if buf.is_empty() {
                return Err(ReadReqError::Eof);
            }
            return Err(ReadReqError::BadRequest("unexpected EOF reading headers".into()));
        }
        buf.extend_from_slice(&tmp[..n]);
        if buf.len() > MAX_HEADER_BYTES {
            return Err(ReadReqError::TooLarge("request headers exceeded limit".into()));
        }
    }

    let mut hdr_storage = [httparse::EMPTY_HEADER; 128];
    let mut req = httparse::Request::new(&mut hdr_storage);
    let parsed = req
        .parse(&buf[..header_end])
        .map_err(|e| ReadReqError::BadRequest(format!("invalid HTTP request: {e}")))?;
    if parsed.is_partial() {
        return Err(ReadReqError::BadRequest("incomplete HTTP headers".into()));
    }

    let method = Method::from_str(req.method.unwrap_or("GET"))
        .map_err(|_| ReadReqError::BadRequest("invalid HTTP method".into()))?;
    let raw_target = req.path.unwrap_or("/");
    let uri = Uri::from_str(raw_target)
        .map_err(|_| ReadReqError::BadRequest("invalid request target".into()))?;

    let mut headers = HeaderMap::new();
    let mut content_length: Option<usize> = None;
    let mut is_chunked = false;
    let mut expect_continue = false;

    for h in req.headers.iter() {
        let name = HeaderName::from_bytes(h.name.as_bytes())
            .map_err(|_| ReadReqError::BadRequest("invalid header name".into()))?;
        let val = HeaderValue::from_bytes(h.value)
            .map_err(|_| ReadReqError::BadRequest("invalid header value".into()))?;
        let lower = name.as_str().to_ascii_lowercase();
        if lower == "content-length" {
            if let Ok(s) = val.to_str() {
                content_length = s.trim().parse::<usize>().ok();
            }
        } else if lower == "transfer-encoding" {
            if let Ok(s) = val.to_str() {
                if s.to_ascii_lowercase().contains("chunked") {
                    is_chunked = true;
                }
            }
        } else if lower == "expect" {
            if let Ok(s) = val.to_str() {
                if s.eq_ignore_ascii_case("100-continue") {
                    expect_continue = true;
                }
            }
        }
        headers.append(name, val);
    }

    if expect_continue {
        stream
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .await
            .map_err(|e| ReadReqError::BadRequest(format!("write 100-continue failed: {e}")))?;
    }

    let mut body_buf = buf[header_end..].to_vec();
    let body = if is_chunked {
        read_chunked_body(stream, &mut body_buf).await?
    } else if let Some(len) = content_length {
        if len > MAX_BODY_BYTES {
            return Err(ReadReqError::TooLarge(format!("request body exceeded {MAX_BODY_BYTES} bytes")));
        }
        while body_buf.len() < len {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| ReadReqError::BadRequest(format!("read body failed: {e}")))?;
            if n == 0 {
                return Err(ReadReqError::BadRequest("unexpected EOF reading body".into()));
            }
            body_buf.extend_from_slice(&tmp[..n]);
        }
        body_buf.truncate(len);
        Bytes::from(body_buf)
    } else {
        Bytes::new()
    };

    Ok(ParsedHttpRequest { method, uri, headers, body })
}

async fn read_chunked_body<S: AsyncRead + Unpin>(
    stream: &mut S,
    buf: &mut Vec<u8>,
) -> std::result::Result<Bytes, ReadReqError> {
    let mut out = Vec::new();
    let mut tmp = [0u8; 4096];
    let mut cursor = 0usize;

    loop {
        let line_end = loop {
            if let Some(pos) = find_crlf(&buf[cursor..]) {
                break cursor + pos;
            }
            if buf.len().saturating_sub(cursor) > MAX_CHUNK_LINE_BYTES {
                return Err(ReadReqError::TooLarge("chunk size line exceeded limit".into()));
            }
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| ReadReqError::BadRequest(format!("read chunk failed: {e}")))?;
            if n == 0 {
                return Err(ReadReqError::BadRequest("unexpected EOF in chunked body".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
            if find_crlf(&buf[cursor..]).is_none() && buf.len().saturating_sub(cursor) > MAX_CHUNK_LINE_BYTES {
                return Err(ReadReqError::TooLarge("chunk size line exceeded limit".into()));
            }
        };

        let size_line = std::str::from_utf8(&buf[cursor..line_end])
            .map_err(|_| ReadReqError::BadRequest("invalid chunk size".into()))?;
        let hex_part = size_line.split(';').next().unwrap_or("").trim();
        let chunk_size = usize::from_str_radix(hex_part, 16)
            .map_err(|_| ReadReqError::BadRequest("invalid chunk hex size".into()))?;
        cursor = line_end + 2;

        if chunk_size == 0 {
            break;
        }
        if out.len() + chunk_size > MAX_BODY_BYTES {
            return Err(ReadReqError::TooLarge(format!("chunked body exceeded {MAX_BODY_BYTES} bytes")));
        }

        let needed = cursor + chunk_size + 2;
        while buf.len() < needed {
            let n = stream
                .read(&mut tmp)
                .await
                .map_err(|e| ReadReqError::BadRequest(format!("read chunk data failed: {e}")))?;
            if n == 0 {
                return Err(ReadReqError::BadRequest("unexpected EOF in chunk data".into()));
            }
            buf.extend_from_slice(&tmp[..n]);
        }

        out.extend_from_slice(&buf[cursor..cursor + chunk_size]);
        cursor += chunk_size + 2;
    }

    Ok(Bytes::from(out))
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

async fn write_simple_error<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: StatusCode,
    code: &str,
    message: &str,
) -> io::Result<()> {
    let resp = json_error(status, code, message);
    write_buffered_response(stream, &resp).await
}

struct OutgoingResponse {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

async fn write_buffered_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    resp: &OutgoingResponse,
) -> io::Result<()> {
    let reason = resp.status.canonical_reason().unwrap_or("OK");
    let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status.as_u16(), reason);
    for (name, val) in resp.headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if HOP_BY_HOP_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(vs) = val.to_str() {
            head.push_str(&format!("{}: {}\r\n", name.as_str(), vs));
        }
    }
    head.push_str(&format!("Content-Length: {}\r\n", resp.body.len()));
    head.push_str("Connection: close\r\n\r\n");

    stream.write_all(head.as_bytes()).await?;
    if !resp.body.is_empty() {
        stream.write_all(&resp.body).await?;
    }
    stream.flush().await
}

async fn write_chunked_headers<S: AsyncWrite + Unpin>(
    stream: &mut S,
    status: StatusCode,
    headers: &HeaderMap,
) -> io::Result<()> {
    let reason = status.canonical_reason().unwrap_or("OK");
    let mut head = format!("HTTP/1.1 {} {}\r\n", status.as_u16(), reason);
    for (name, val) in headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if HOP_BY_HOP_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(vs) = val.to_str() {
            head.push_str(&format!("{}: {}\r\n", name.as_str(), vs));
        }
    }
    head.push_str("Transfer-Encoding: chunked\r\n");
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes()).await?;
    stream.flush().await
}

async fn write_http_chunk<S: AsyncWrite + Unpin>(stream: &mut S, data: &[u8]) -> io::Result<()> {
    if data.is_empty() {
        return Ok(());
    }
    let prefix = format!("{:x}\r\n", data.len());
    stream.write_all(prefix.as_bytes()).await?;
    stream.write_all(data).await?;
    stream.write_all(b"\r\n").await?;
    stream.flush().await
}

async fn handle_http_and_respond<S: AsyncWrite + Unpin>(
    stream: &mut S,
    req: ParsedHttpRequest,
    mode: TargetMode,
    broker: &AgentBroker,
    client: &reqwest::Client,
) -> io::Result<()> {
    let method = req.method;
    let uri = req.uri;
    let req_headers = req.headers;
    let body_bytes = req.body;

    let (slug_hint, rest_path) = match &mode {
        TargetMode::Reverse => match parse_proxy_path(uri.path()) {
            Some(pair) => pair,
            None => {
                return write_simple_error(stream, StatusCode::NOT_FOUND, "not-found", "expected path /p/<slug>/...").await;
            }
        },
        TargetMode::ForwardHttps { host, .. } => (host.clone(), uri.path().to_string()),
    };

    let audit_path = sanitize_path_for_audit(&format!(
        "{}{}",
        rest_path,
        uri.query().map(|q| format!("?{q}")).unwrap_or_default()
    ));

    let mut found_phantoms = Vec::new();
    for val in req_headers.values() {
        if let Ok(s) = val.to_str() {
            extract_phantom_tokens_into(s, &mut found_phantoms);
        }
    }
    if let Some(q) = uri.query() {
        for (_, v) in form_urlencoded::parse(q.as_bytes()) {
            extract_phantom_tokens_into(&v, &mut found_phantoms);
        }
        extract_phantom_tokens_into(q, &mut found_phantoms);
    }
    if let Ok(body_str) = std::str::from_utf8(&body_bytes) {
        extract_phantom_tokens_into(body_str, &mut found_phantoms);
    }

    let lease_hdr = req_headers
        .get("x-keepveil-lease")
        .and_then(|v| v.to_str().ok());

    let resolved = match &mode {
        TargetMode::Reverse => broker.resolve_request(&slug_hint, &found_phantoms, lease_hdr),
        TargetMode::ForwardHttps { host, .. } => {
            broker.resolve_forward_request(host, &found_phantoms, lease_hdr)
        }
    };

    let resolved = match resolved {
        Ok(r) => r,
        Err(ResolveError::Unauthorized(msg)) => {
            record_event(broker, None, "-", &slug_hint, &method, &audit_path, "", StatusCode::UNAUTHORIZED, AuditDecision::Blocked, Some(msg.clone()));
            return write_simple_error(stream, StatusCode::UNAUTHORIZED, "unauthorized", &msg).await;
        }
        Err(ResolveError::Forbidden(msg)) => {
            record_event(broker, None, "-", &slug_hint, &method, &audit_path, "", StatusCode::FORBIDDEN, AuditDecision::Blocked, Some(msg.clone()));
            return write_simple_error(stream, StatusCode::FORBIDDEN, "forbidden", &msg).await;
        }
    };

    let slug = resolved.grant.slug.clone();

    let mut upstream_url = match &mode {
        TargetMode::Reverse => match build_upstream_url(&resolved.grant.base_url, &rest_path) {
            Ok(u) => u,
            Err(msg) => {
                record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, "", StatusCode::BAD_GATEWAY, AuditDecision::Error, Some(msg.clone()));
                return write_simple_error(stream, StatusCode::BAD_GATEWAY, "bad-upstream", &msg).await;
            }
        },
        TargetMode::ForwardHttps { host, port } => {
            let authority = if *port == 443 {
                host.clone()
            } else {
                format!("{host}:{port}")
            };
            let raw = format!("https://{authority}{rest_path}");
            match Url::parse(&raw) {
                Ok(u) => u,
                Err(e) => {
                    let msg = format!("invalid forward url: {e}");
                    record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, host, StatusCode::BAD_REQUEST, AuditDecision::Error, Some(msg.clone()));
                    return write_simple_error(stream, StatusCode::BAD_REQUEST, "bad-url", &msg).await;
                }
            }
        }
    };

    let host = upstream_url.host_str().unwrap_or("").to_ascii_lowercase();
    if resolved.grant.allowed_hosts.is_empty()
        || !resolved
            .grant
            .allowed_hosts
            .iter()
            .any(|h| h.eq_ignore_ascii_case(&host))
    {
        let msg = format!("host '{host}' is not in allowedHosts");
        record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::FORBIDDEN, AuditDecision::Blocked, Some(msg.clone()));
        return write_simple_error(stream, StatusCode::FORBIDDEN, "host-not-allowed", &msg).await;
    }

    // Method allowlist check.
    if !resolved.grant.allowed_methods.is_empty()
        && !resolved
            .grant
            .allowed_methods
            .iter()
            .any(|m| m.eq_ignore_ascii_case(method.as_str()))
    {
        let msg = format!("method '{method}' is not in allowedMethods");
        record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::FORBIDDEN, AuditDecision::Blocked, Some(msg.clone()));
        return write_simple_error(stream, StatusCode::FORBIDDEN, "method-not-allowed", &msg).await;
    }

    // Write-operation policy check (before any secret substitution!).
    if is_write_method(method.as_str()) {
        match resolved.grant.write_policy {
            WritePolicy::Allow => {}
            WritePolicy::Deny => {
                let msg = format!("write method '{method}' is denied by credential policy");
                record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::FORBIDDEN, AuditDecision::Blocked, Some(msg.clone()));
                return write_simple_error(stream, StatusCode::FORBIDDEN, "write-denied", &msg).await;
            }
            WritePolicy::Ask => {
                let preview = if body_bytes.is_empty() {
                    String::new()
                } else {
                    String::from_utf8_lossy(&body_bytes)
                        .chars()
                        .take(512)
                        .collect()
                };
                let approved = broker
                    .request_action_approval(ActionApprovalRequest {
                        request_id: Uuid::new_v4().to_string(),
                        lease_id: resolved.lease_id,
                        agent_label: resolved.agent_label.clone(),
                        slug: slug.clone(),
                        method: method.to_string(),
                        path: audit_path.clone(),
                        upstream_host: host.clone(),
                        body_preview: preview,
                    })
                    .await;
                if !approved {
                    let msg = format!("write method '{method}' was denied by user");
                    record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::FORBIDDEN, AuditDecision::Blocked, Some(msg.clone()));
                    return write_simple_error(stream, StatusCode::FORBIDDEN, "write-approval-denied", &msg).await;
                }
            }
        }
    }

    let mut replaced_primary = false;

    let mut query_pairs: Vec<(String, String)> = Vec::new();
    if let Some(q) = uri.query() {
        for (k, v) in form_urlencoded::parse(q.as_bytes()) {
            let (new_v, hit_primary) =
                replace_phantoms(&v, &resolved.replacements, &resolved.grant.primary_phantom);
            if hit_primary {
                replaced_primary = true;
            }
            query_pairs.push((k.into_owned(), new_v));
        }
    }

    let mut out_headers = HeaderMap::new();
    for (name, value) in req_headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if HOP_BY_HOP_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(s) = value.to_str() {
            let (replaced, hit_primary) =
                replace_phantoms(s, &resolved.replacements, &resolved.grant.primary_phantom);
            if hit_primary {
                replaced_primary = true;
            }
            if let Ok(hv) = HeaderValue::from_str(&replaced) {
                out_headers.append(name.clone(), hv);
            }
        } else {
            out_headers.append(name.clone(), value.clone());
        }
    }

    let out_body: Bytes = if body_bytes.is_empty() {
        body_bytes
    } else if let Ok(body_str) = std::str::from_utf8(&body_bytes) {
        let (replaced, hit_primary) =
            replace_phantoms(body_str, &resolved.replacements, &resolved.grant.primary_phantom);
        if hit_primary {
            replaced_primary = true;
        }
        Bytes::from(replaced)
    } else {
        body_bytes
    };

    let mut scrub_secrets = resolved.all_lease_secrets.clone();

    match resolved.grant.auth_type {
        AuthType::TokenExchange => {
            match broker.token_cache().get_or_exchange(client, &resolved.grant).await {
                Ok(exchanged) => {
                    scrub_secrets.push(exchanged.clone());
                    if !resolved.grant.auth_param.is_empty()
                        && !resolved.grant.auth_param.eq_ignore_ascii_case("authorization")
                    {
                        if let (Ok(hn), Ok(hv)) = (
                            HeaderName::from_bytes(resolved.grant.auth_param.as_bytes()),
                            HeaderValue::from_str(&exchanged),
                        ) {
                            out_headers.insert(hn, hv);
                        }
                    } else if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {exchanged}")) {
                        out_headers.insert(http::header::AUTHORIZATION, hv);
                    }
                }
                Err(msg) => {
                    record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::BAD_GATEWAY, AuditDecision::Error, Some(msg.clone()));
                    return write_simple_error(stream, StatusCode::BAD_GATEWAY, "token-exchange-failed", &msg).await;
                }
            }
        }
        AuthType::Bearer if !replaced_primary && !resolved.grant.primary_secret.is_empty() => {
            if let Ok(hv) = HeaderValue::from_str(&format!("Bearer {}", resolved.grant.primary_secret)) {
                out_headers.insert(http::header::AUTHORIZATION, hv);
            }
        }
        AuthType::Header if !replaced_primary && !resolved.grant.primary_secret.is_empty() => {
            if !resolved.grant.auth_param.is_empty() {
                if let (Ok(hn), Ok(hv)) = (
                    HeaderName::from_bytes(resolved.grant.auth_param.as_bytes()),
                    HeaderValue::from_str(&resolved.grant.primary_secret),
                ) {
                    out_headers.insert(hn, hv);
                }
            }
        }
        AuthType::Query if !replaced_primary && !resolved.grant.primary_secret.is_empty() => {
            if !resolved.grant.auth_param.is_empty() {
                let param = &resolved.grant.auth_param;
                query_pairs.retain(|(k, _)| k != param);
                query_pairs.push((param.clone(), resolved.grant.primary_secret.clone()));
            }
        }
        AuthType::Basic if !replaced_primary && !resolved.grant.primary_secret.is_empty() => {
            let user = if !resolved.grant.auth_param.is_empty() {
                resolved.grant.auth_param.as_str()
            } else {
                resolved.grant.username.as_str()
            };
            let raw_pair = format!("{user}:{}", resolved.grant.primary_secret);
            let encoded = base64::engine::general_purpose::STANDARD.encode(raw_pair.as_bytes());
            scrub_secrets.push(encoded.clone());
            if let Ok(hv) = HeaderValue::from_str(&format!("Basic {encoded}")) {
                out_headers.insert(http::header::AUTHORIZATION, hv);
            }
        }
        _ => {}
    }

    if !query_pairs.is_empty() {
        let mut ser = form_urlencoded::Serializer::new(String::new());
        for (k, v) in &query_pairs {
            ser.append_pair(k, v);
        }
        upstream_url.set_query(Some(&ser.finish()));
    } else {
        upstream_url.set_query(None);
    }

    out_headers.insert(http::header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));

    let reqwest_method = reqwest::Method::from_bytes(method.as_str().as_bytes())
        .unwrap_or(reqwest::Method::GET);
    let mut builder = client.request(reqwest_method, upstream_url).headers(out_headers);
    if !out_body.is_empty() {
        builder = builder.body(out_body);
    }

    let mut resp = match builder.send().await {
        Ok(r) => r,
        Err(err) => {
            let msg = format!("upstream request failed: {err}");
            record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::BAD_GATEWAY, AuditDecision::Error, Some(msg.clone()));
            return write_simple_error(stream, StatusCode::BAD_GATEWAY, "upstream-error", &msg).await;
        }
    };

    let status = StatusCode::from_u16(resp.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let resp_headers = resp.headers().clone();
    let scrubber = Scrubber::new(scrub_secrets);

    let mut clean_headers = HeaderMap::new();
    for (name, value) in resp_headers.iter() {
        let lower = name.as_str().to_ascii_lowercase();
        if HOP_BY_HOP_HEADERS.contains(&lower.as_str()) {
            continue;
        }
        if let Ok(s) = value.to_str() {
            let scrubbed_hdr = scrubber.scrub_str(s);
            if let Ok(hv) = HeaderValue::from_str(&scrubbed_hdr) {
                clean_headers.append(name.clone(), hv);
            }
        } else {
            clean_headers.append(name.clone(), value.clone());
        }
    }

    let is_sse = resp_headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/event-stream"));

    if is_sse {
        write_chunked_headers(stream, status, &clean_headers).await?;
        let mut ss = StreamScrubber::new(scrubber);
        loop {
            match resp.chunk().await {
                Ok(Some(chunk)) => {
                    let scrubbed = ss.push(&chunk);
                    write_http_chunk(stream, &scrubbed).await?;
                }
                Ok(None) => break,
                Err(err) => {
                    tracing::debug!("upstream SSE stream interrupted: {err}");
                    break;
                }
            }
        }
        let tail = ss.finish();
        write_http_chunk(stream, &tail).await?;
        stream.write_all(b"0\r\n\r\n").await?;
        stream.flush().await?;
    } else {
        let resp_bytes = match resp.bytes().await {
            Ok(b) => b,
            Err(err) => {
                let msg = format!("reading upstream body failed: {err}");
                record_event(broker, Some(resolved.lease_id), &resolved.agent_label, &slug, &method, &audit_path, &host, StatusCode::BAD_GATEWAY, AuditDecision::Error, Some(msg.clone()));
                return write_simple_error(stream, StatusCode::BAD_GATEWAY, "upstream-read-error", &msg).await;
            }
        };
        let scrubbed_body = Bytes::from(scrubber.scrub_bytes(&resp_bytes));
        write_buffered_response(
            stream,
            &OutgoingResponse {
                status,
                headers: clean_headers,
                body: scrubbed_body,
            },
        )
        .await?;
    }

    record_event(
        broker,
        Some(resolved.lease_id),
        &resolved.agent_label,
        &slug,
        &method,
        &audit_path,
        &host,
        status,
        AuditDecision::Allowed,
        None,
    );
    Ok(())
}

fn parse_proxy_path(path: &str) -> Option<(String, String)> {
    let trimmed = path.strip_prefix("/p/")?;
    let (slug, rest) = match trimmed.split_once('/') {
        Some((s, r)) => (s, format!("/{r}")),
        None => (trimmed, String::new()),
    };
    if slug.is_empty() {
        return None;
    }
    Some((slug.to_string(), rest))
}

fn build_upstream_url(base_url: &str, rest_path: &str) -> std::result::Result<Url, String> {
    let base = base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err("API credential has empty baseUrl".into());
    }
    let combined = if rest_path.is_empty() {
        base.to_string()
    } else {
        format!("{base}{rest_path}")
    };
    let parsed = Url::parse(&combined).map_err(|e| format!("invalid upstream url: {e}"))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        other => Err(format!("unsupported upstream scheme '{other}'")),
    }
}

fn extract_phantom_tokens_into(input: &str, out: &mut Vec<String>) {
    let bytes = input.as_bytes();
    let prefix = PHANTOM_PREFIX.as_bytes();
    let mut i = 0;
    while i + prefix.len() <= bytes.len() {
        if &bytes[i..i + prefix.len()] == prefix {
            let start = i;
            let mut end = i + prefix.len();
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            if end - start >= prefix.len() + 8 {
                let tok = &input[start..end];
                if !out.iter().any(|existing| existing == tok) {
                    out.push(tok.to_string());
                }
            }
            i = end;
        } else {
            i += 1;
        }
    }
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

fn replace_phantoms(
    input: &str,
    replacements: &[(String, String)],
    primary_phantom: &str,
) -> (String, bool) {
    let mut hit_primary = false;
    let mut out = input.to_string();
    for (phantom, secret) in replacements {
        if !phantom.is_empty() && out.contains(phantom.as_str()) {
            if phantom == primary_phantom {
                hit_primary = true;
            }
            out = out.replace(phantom.as_str(), secret.as_str());
        }
    }
    (out, hit_primary)
}

#[allow(clippy::too_many_arguments)]
fn record_event(
    broker: &AgentBroker,
    lease_id: Option<Uuid>,
    agent_label: &str,
    slug: &str,
    method: &Method,
    path: &str,
    upstream_host: &str,
    status: StatusCode,
    decision: AuditDecision,
    reason: Option<String>,
) {
    broker.record_audit(AuditEvent {
        id: Uuid::new_v4(),
        timestamp: Utc::now(),
        lease_id,
        agent_label: agent_label.to_string(),
        slug: slug.to_string(),
        method: method.to_string(),
        path: path.to_string(),
        upstream_host: upstream_host.to_string(),
        status: status.as_u16(),
        decision,
        reason,
    });
}

fn json_error(status: StatusCode, code: &str, message: &str) -> OutgoingResponse {
    let body = serde_json::json!({ "code": code, "message": message }).to_string();
    let mut headers = HeaderMap::new();
    headers.insert(http::header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    OutgoingResponse {
        status,
        headers,
        body: Bytes::from(body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_proxy_paths_and_host_port() {
        assert_eq!(parse_proxy_path("/p/github/user"), Some(("github".into(), "/user".into())));
        assert_eq!(parse_proxy_path("/p/steam"), Some(("steam".into(), "".into())));
        assert_eq!(parse_proxy_path("/other/github"), None);
        assert_eq!(parse_proxy_path("/p/"), None);

        assert_eq!(parse_host_port("api.github.com:443", 443), ("api.github.com".into(), 443));
        assert_eq!(parse_host_port("[::1]:8443", 443), ("::1".into(), 8443));
    }

    #[test]
    fn extracts_phantom_tokens() {
        let mut found = Vec::new();
        extract_phantom_tokens_into("Bearer kvp_AbCdEfGh12345678 and kvp_AbCdEfGh12345678!", &mut found);
        assert_eq!(found, vec!["kvp_AbCdEfGh12345678"]);
    }
}
