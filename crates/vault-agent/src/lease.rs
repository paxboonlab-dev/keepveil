//! Lease management, phantom token issuance, approval hooks, and metadata projection for AI agents.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use base64::Engine;
use chrono::{DateTime, Duration, Utc};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use uuid::Uuid;
use vault_core::api_cred::{ApiCredentialSpec, PublicField};
use vault_core::{AuthType, WritePolicy};
use zeroize::Zeroize;

use crate::audit::{AuditEvent, AuditLog};
use crate::token_cache::TokenCache;

pub const PHANTOM_PREFIX: &str = "kvp_";

/// Interactive approval payload emitted when an API credential's `writePolicy` is `ask`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionApprovalRequest {
    pub request_id: String,
    pub lease_id: Uuid,
    pub agent_label: String,
    pub slug: String,
    pub method: String,
    pub path: String,
    pub upstream_host: String,
    pub body_preview: String,
}

pub type ApprovalHandler = Arc<
    dyn Fn(ActionApprovalRequest) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync,
>;

/// Isolation key for temporary write-method approvals (`slug + upstream_host + method`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ApprovalScope {
    pub slug: String,
    pub upstream_host: String,
    pub method: String,
}

impl ApprovalScope {
    pub fn new(slug: &str, upstream_host: &str, method: &str) -> Self {
        Self {
            slug: slug.trim().to_ascii_lowercase(),
            upstream_host: upstream_host.trim().to_ascii_lowercase(),
            method: method.trim().to_ascii_uppercase(),
        }
    }
}

/// Non-secret metadata view returned to AI agents via `keepveil-cli secret list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretMetadata {
    pub item_id: Uuid,
    pub slug: String,
    pub title: String,
    pub base_url: String,
    pub allowed_hosts: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub write_policy: WritePolicy,
    pub auth_type: AuthType,
    pub auth_param: String,
    pub env_var: String,
    pub base_url_env_var: String,
    pub proxy_url: String,
    pub notes: String,
    pub public_fields: Vec<PublicField>,
    pub secret_field_names: Vec<String>,
}

impl SecretMetadata {
    pub fn from_spec(spec: &ApiCredentialSpec, proxy_base_url: &str) -> Self {
        let mut secret_field_names = Vec::new();
        if !spec.secret.is_empty() {
            secret_field_names.push("secret".to_string());
        }
        for s in &spec.extra_secrets {
            secret_field_names.push(s.name.clone());
        }
        let base = proxy_base_url.trim_end_matches('/');
        SecretMetadata {
            item_id: spec.item_id,
            slug: spec.slug.clone(),
            title: spec.title.clone(),
            base_url: spec.base_url.clone(),
            allowed_hosts: spec.allowed_hosts.clone(),
            allowed_methods: spec.allowed_methods.clone(),
            write_policy: spec.write_policy,
            auth_type: spec.auth_type,
            auth_param: spec.auth_param.clone(),
            env_var: spec.env_var.clone(),
            base_url_env_var: spec.base_url_env_var.clone(),
            proxy_url: format!("{base}/p/{}", spec.slug),
            notes: spec.notes.clone(),
            public_fields: spec.public_fields.clone(),
            secret_field_names,
        }
    }
}

pub type SlugGrantInput = ApiCredentialSpec;

#[derive(Debug, Clone)]
pub struct SecretBinding {
    pub field_name: String,
    pub secret_value: String,
    pub phantom_token: String,
}

impl Drop for SecretBinding {
    fn drop(&mut self) {
        self.secret_value.zeroize();
    }
}

#[derive(Debug, Clone)]
pub struct SlugGrant {
    pub item_id: Uuid,
    pub slug: String,
    pub username: String,
    pub base_url: String,
    pub allowed_hosts: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub write_policy: WritePolicy,
    pub auth_type: AuthType,
    pub auth_param: String,
    pub env_var: String,
    pub base_url_env_var: String,
    pub primary_secret: String,
    pub primary_phantom: String,
    pub token_url: String,
    pub token_body_template: String,
    pub token_json_path: String,
    pub token_expiry_path: String,
    pub extra_bindings: Vec<SecretBinding>,
    pub public_fields: Vec<PublicField>,
}

impl Drop for SlugGrant {
    fn drop(&mut self) {
        self.primary_secret.zeroize();
    }
}

#[derive(Debug, Clone)]
pub struct Lease {
    pub id: Uuid,
    pub label: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub grants: HashMap<String, SlugGrant>,
}

/// Public summary of an active lease for the desktop UI (contains no secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseInfo {
    pub id: Uuid,
    pub label: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub slugs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeasedEnvVar {
    pub key: String,
    pub value: String,
    pub is_phantom: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LeaseGrantResponse {
    pub lease_id: Uuid,
    pub expires_at: DateTime<Utc>,
    pub proxy_base_url: String,
    pub env: Vec<LeasedEnvVar>,
    pub slug_proxy_urls: HashMap<String, String>,
    /// Map of `<slug>/<fieldName>` -> phantom token or public field value, for `.keepveil.toml` mapping.
    pub field_values: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct ResolvedGrant {
    pub lease_id: Uuid,
    pub agent_label: String,
    pub grant: SlugGrant,
    pub all_lease_secrets: Vec<String>,
    pub replacements: Vec<(String, String)>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ResolveError {
    #[error("missing lease or phantom token")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
}

#[derive(Default)]
struct BrokerState {
    leases: HashMap<Uuid, Lease>,
    /// `phantom_token -> (lease_id, slug)`
    phantom_index: HashMap<String, (Uuid, String)>,
    /// Temporary write-method approvals keyed by `(slug, upstream_host, method)`.
    temp_approvals: HashMap<ApprovalScope, DateTime<Utc>>,
}

pub struct AgentBroker {
    state: Mutex<BrokerState>,
    audit: Mutex<AuditLog>,
    changes: broadcast::Sender<()>,
    token_cache: TokenCache,
    approval_handler: Mutex<Option<ApprovalHandler>>,
}

impl Default for AgentBroker {
    fn default() -> Self {
        Self::new()
    }
}

impl AgentBroker {
    pub fn new() -> Self {
        let (changes, _) = broadcast::channel(64);
        Self {
            state: Mutex::new(BrokerState::default()),
            audit: Mutex::new(AuditLog::default()),
            changes,
            token_cache: TokenCache::default(),
            approval_handler: Mutex::new(None),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    fn notify(&self) {
        let _ = self.changes.send(());
    }

    pub fn set_approval_handler(&self, handler: ApprovalHandler) {
        *self.approval_handler.lock().unwrap() = Some(handler);
    }

    pub fn grant_temp_approval(
        &self,
        slug: &str,
        upstream_host: &str,
        method: &str,
        ttl_seconds: u64,
    ) {
        let now = Utc::now();
        let ttl = ttl_seconds.clamp(10, 3_600) as i64;
        let scope = ApprovalScope::new(slug, upstream_host, method);
        let mut st = self.state.lock().unwrap();
        prune_expired_locked(&mut st, now);
        st.temp_approvals.insert(scope, now + Duration::seconds(ttl));
    }

    pub fn is_temp_approved(&self, slug: &str, upstream_host: &str, method: &str) -> bool {
        let now = Utc::now();
        let scope = ApprovalScope::new(slug, upstream_host, method);
        let mut st = self.state.lock().unwrap();
        prune_expired_locked(&mut st, now);
        st.temp_approvals.get(&scope).is_some_and(|exp| *exp > now)
    }

    pub async fn request_action_approval(&self, req: ActionApprovalRequest) -> bool {
        if self.is_temp_approved(&req.slug, &req.upstream_host, &req.method) {
            return true;
        }
        let handler = self.approval_handler.lock().unwrap().clone();
        match handler {
            Some(h) => h(req).await,
            None => false,
        }
    }

    pub fn token_cache(&self) -> &TokenCache {
        &self.token_cache
    }

    /// Issue a new lease with fresh phantom tokens for the requested API credential specs.
    pub fn create_lease(
        &self,
        label: impl Into<String>,
        specs: &[ApiCredentialSpec],
        ttl_seconds: u64,
        proxy_base_url: &str,
    ) -> LeaseGrantResponse {
        let now = Utc::now();
        let ttl = ttl_seconds.clamp(10, 86_400) as i64;
        let expires_at = now + Duration::seconds(ttl);
        let lease_id = Uuid::new_v4();
        let label = {
            let l = label.into();
            if l.trim().is_empty() { "agent".to_string() } else { l.trim().to_string() }
        };

        let base = proxy_base_url.trim_end_matches('/');
        let mut grants = HashMap::new();
        let mut new_index_entries = Vec::new();
        let mut env = Vec::new();
        let mut slug_proxy_urls = HashMap::new();
        let mut field_values = HashMap::new();

        for spec in specs {
            let primary_phantom = new_phantom_token();
            if !spec.secret.is_empty() {
                new_index_entries.push((primary_phantom.clone(), (lease_id, spec.slug.clone())));
                field_values.insert(format!("{}/secret", spec.slug), primary_phantom.clone());
            }

            let mut extra_bindings = Vec::new();
            for extra in &spec.extra_secrets {
                let ph = new_phantom_token();
                new_index_entries.push((ph.clone(), (lease_id, spec.slug.clone())));
                field_values.insert(format!("{}/{}", spec.slug, extra.name), ph.clone());
                extra_bindings.push(SecretBinding {
                    field_name: extra.name.clone(),
                    secret_value: extra.value.clone(),
                    phantom_token: ph.clone(),
                });
                env.push(LeasedEnvVar {
                    key: extra.name.clone(),
                    value: ph,
                    is_phantom: true,
                });
            }

            for pub_f in &spec.public_fields {
                field_values.insert(format!("{}/{}", spec.slug, pub_f.name), pub_f.value.clone());
                env.push(LeasedEnvVar {
                    key: pub_f.name.clone(),
                    value: pub_f.value.clone(),
                    is_phantom: false,
                });
            }

            let proxy_url = format!("{base}/p/{}", spec.slug);
            slug_proxy_urls.insert(spec.slug.clone(), proxy_url.clone());

            env.push(LeasedEnvVar {
                key: spec.base_url_env_var.clone(),
                value: proxy_url,
                is_phantom: false,
            });
            if !spec.secret.is_empty() {
                env.push(LeasedEnvVar {
                    key: spec.env_var.clone(),
                    value: primary_phantom.clone(),
                    is_phantom: true,
                });
            }

            grants.insert(
                spec.slug.clone(),
                SlugGrant {
                    item_id: spec.item_id,
                    slug: spec.slug.clone(),
                    username: spec.username.clone(),
                    base_url: spec.base_url.clone(),
                    allowed_hosts: spec.allowed_hosts.clone(),
                    allowed_methods: spec.allowed_methods.clone(),
                    write_policy: spec.write_policy,
                    auth_type: spec.auth_type,
                    auth_param: spec.auth_param.clone(),
                    env_var: spec.env_var.clone(),
                    base_url_env_var: spec.base_url_env_var.clone(),
                    primary_secret: spec.secret.clone(),
                    primary_phantom,
                    token_url: spec.token_url.clone(),
                    token_body_template: spec.token_body_template.clone(),
                    token_json_path: spec.token_json_path.clone(),
                    token_expiry_path: spec.token_expiry_path.clone(),
                    extra_bindings,
                    public_fields: spec.public_fields.clone(),
                },
            );
        }

        {
            let mut st = self.state.lock().unwrap();
            prune_expired_locked(&mut st, now);
            for (k, v) in new_index_entries {
                st.phantom_index.insert(k, v);
            }
            st.leases.insert(lease_id, Lease { id: lease_id, label, created_at: now, expires_at, grants });
        }
        self.notify();

        LeaseGrantResponse {
            lease_id,
            expires_at,
            proxy_base_url: base.to_string(),
            env,
            slug_proxy_urls,
            field_values,
        }
    }

    pub fn revoke_lease(&self, id: Uuid) -> bool {
        let removed = {
            let mut st = self.state.lock().unwrap();
            let existed = st.leases.remove(&id).is_some();
            if existed {
                st.phantom_index.retain(|_, (lid, _)| *lid != id);
            }
            existed
        };
        if removed {
            self.notify();
        }
        removed
    }

    pub fn revoke_all(&self) {
        {
            let mut st = self.state.lock().unwrap();
            st.leases.clear();
            st.phantom_index.clear();
            st.temp_approvals.clear();
        }
        self.token_cache.clear();
        self.notify();
    }

    pub fn list_leases(&self) -> Vec<LeaseInfo> {
        let now = Utc::now();
        let mut st = self.state.lock().unwrap();
        prune_expired_locked(&mut st, now);
        let mut out: Vec<LeaseInfo> = st
            .leases
            .values()
            .map(|l| {
                let mut slugs: Vec<String> = l.grants.keys().cloned().collect();
                slugs.sort();
                LeaseInfo {
                    id: l.id,
                    label: l.label.clone(),
                    created_at: l.created_at,
                    expires_at: l.expires_at,
                    slugs,
                }
            })
            .collect();
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        out
    }

    pub fn record_audit(&self, event: AuditEvent) {
        self.audit.lock().unwrap().push(event);
        self.notify();
    }

    pub fn list_audit(&self) -> Vec<AuditEvent> {
        self.audit.lock().unwrap().list()
    }

    pub fn clear_audit(&self) {
        self.audit.lock().unwrap().clear();
        self.notify();
    }

    /// True if any active lease covers `host` in its `allowed_hosts` (used to decide MITM vs passthrough).
    pub fn is_host_in_active_leases(&self, host: &str) -> bool {
        let now = Utc::now();
        let mut st = self.state.lock().unwrap();
        prune_expired_locked(&mut st, now);
        st.leases.values().any(|l| {
            l.grants
                .values()
                .any(|g| g.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)))
        })
    }

    /// Resolve a reverse-proxy request for `/p/<slug>`.
    pub fn resolve_request(
        &self,
        slug: &str,
        found_phantoms: &[String],
        lease_header: Option<&str>,
    ) -> std::result::Result<ResolvedGrant, ResolveError> {
        let now = Utc::now();
        let mut st = self.state.lock().unwrap();
        prune_expired_locked(&mut st, now);

        let lease_id = if !found_phantoms.is_empty() {
            let mut resolved_lease_id: Option<Uuid> = None;
            for ph in found_phantoms {
                let Some((lid, bound_slug)) = st.phantom_index.get(ph).cloned() else {
                    return Err(ResolveError::Unauthorized(
                        "unknown or expired phantom token".into(),
                    ));
                };
                if bound_slug != slug {
                    return Err(ResolveError::Forbidden(format!(
                        "phantom token for '{bound_slug}' cannot be used on '/p/{slug}'"
                    )));
                }
                match resolved_lease_id {
                    Some(prev) if prev != lid => {
                        return Err(ResolveError::Forbidden(
                            "phantom tokens from different leases cannot be mixed".into(),
                        ));
                    }
                    None => resolved_lease_id = Some(lid),
                    _ => {}
                }
            }
            resolved_lease_id.expect("non-empty phantoms")
        } else {
            let raw_id = lease_header.map(str::trim).filter(|s| !s.is_empty()).ok_or_else(|| {
                ResolveError::Unauthorized(
                    "missing phantom token (kvp_...) or X-Keepveil-Lease header".into(),
                )
            })?;
            Uuid::parse_str(raw_id)
                .map_err(|_| ResolveError::Unauthorized("invalid X-Keepveil-Lease id".into()))?
        };

        let lease = st
            .leases
            .get(&lease_id)
            .ok_or_else(|| ResolveError::Unauthorized("lease expired or revoked".into()))?;
        let grant = lease
            .grants
            .get(slug)
            .cloned()
            .ok_or_else(|| ResolveError::Forbidden(format!("lease does not cover '{slug}'")))?;

        Ok(build_resolved_grant(lease, grant, &self.token_cache))
    }

    /// Resolve a selective Forward HTTPS Proxy request targeting `host`.
    pub fn resolve_forward_request(
        &self,
        host: &str,
        found_phantoms: &[String],
        lease_header: Option<&str>,
    ) -> std::result::Result<ResolvedGrant, ResolveError> {
        let now = Utc::now();
        let mut st = self.state.lock().unwrap();
        prune_expired_locked(&mut st, now);

        if !found_phantoms.is_empty() {
            let mut resolved_lease_id: Option<Uuid> = None;
            let mut resolved_slug: Option<String> = None;
            for ph in found_phantoms {
                let Some((lid, bound_slug)) = st.phantom_index.get(ph).cloned() else {
                    return Err(ResolveError::Unauthorized(
                        "unknown or expired phantom token".into(),
                    ));
                };
                match resolved_lease_id {
                    Some(prev) if prev != lid => {
                        return Err(ResolveError::Forbidden(
                            "phantom tokens from different leases cannot be mixed".into(),
                        ));
                    }
                    None => resolved_lease_id = Some(lid),
                    _ => {}
                }
                match resolved_slug.as_deref() {
                    Some(prev) if prev != bound_slug => {
                        return Err(ResolveError::Forbidden(
                            "cannot mix phantom tokens from different credentials".into(),
                        ));
                    }
                    None => resolved_slug = Some(bound_slug),
                    _ => {}
                }
            }
            let lid = resolved_lease_id.expect("non-empty phantoms");
            let slug = resolved_slug.expect("non-empty slug");
            let lease = st
                .leases
                .get(&lid)
                .ok_or_else(|| ResolveError::Unauthorized("lease expired or revoked".into()))?;
            let grant = lease
                .grants
                .get(&slug)
                .cloned()
                .ok_or_else(|| ResolveError::Forbidden(format!("lease does not cover '{slug}'")))?;
            if !grant.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
                return Err(ResolveError::Forbidden(format!(
                    "phantom token for '{slug}' cannot be sent to host '{host}'"
                )));
            }
            return Ok(build_resolved_grant(lease, grant, &self.token_cache));
        }

        if let Some(raw_id) = lease_header.map(str::trim).filter(|s| !s.is_empty()) {
            let lid = Uuid::parse_str(raw_id)
                .map_err(|_| ResolveError::Unauthorized("invalid X-Keepveil-Lease id".into()))?;
            let lease = st
                .leases
                .get(&lid)
                .ok_or_else(|| ResolveError::Unauthorized("lease expired or revoked".into()))?;
            let grant = lease
                .grants
                .values()
                .find(|g| g.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)))
                .cloned()
                .ok_or_else(|| ResolveError::Forbidden(format!("lease does not authorize host '{host}'")))?;
            return Ok(build_resolved_grant(lease, grant, &self.token_cache));
        }

        Err(ResolveError::Unauthorized(
            "missing phantom token (kvp_...) or X-Keepveil-Lease header".into(),
        ))
    }
}

fn build_resolved_grant(lease: &Lease, grant: SlugGrant, token_cache: &TokenCache) -> ResolvedGrant {
    let mut all_lease_secrets = token_cache.cached_tokens();
    for g in lease.grants.values() {
        if !g.primary_secret.is_empty() {
            all_lease_secrets.push(g.primary_secret.clone());
        }
        for eb in &g.extra_bindings {
            if !eb.secret_value.is_empty() {
                all_lease_secrets.push(eb.secret_value.clone());
            }
        }
    }

    let mut replacements = Vec::new();
    if !grant.primary_secret.is_empty() {
        replacements.push((grant.primary_phantom.clone(), grant.primary_secret.clone()));
    }
    for eb in &grant.extra_bindings {
        if !eb.secret_value.is_empty() {
            replacements.push((eb.phantom_token.clone(), eb.secret_value.clone()));
        }
    }

    ResolvedGrant {
        lease_id: lease.id,
        agent_label: lease.label.clone(),
        grant,
        all_lease_secrets,
        replacements,
    }
}

fn prune_expired_locked(st: &mut BrokerState, now: DateTime<Utc>) {
    st.temp_approvals.retain(|_, exp| *exp > now);
    let expired: Vec<Uuid> = st
        .leases
        .iter()
        .filter(|(_, l)| l.expires_at <= now)
        .map(|(id, _)| *id)
        .collect();
    if expired.is_empty() {
        return;
    }
    for id in &expired {
        st.leases.remove(id);
    }
    st.phantom_index.retain(|_, (lid, _)| !expired.contains(lid));
}

pub fn new_phantom_token() -> String {
    let mut bytes = [0u8; 18];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    format!("{PHANTOM_PREFIX}{encoded}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use vault_core::api_cred::SecretFieldSpec;

    fn github_spec() -> ApiCredentialSpec {
        ApiCredentialSpec {
            item_id: Uuid::new_v4(),
            title: "GitHub".into(),
            slug: "github".into(),
            username: String::new(),
            base_url: "https://api.github.com".into(),
            allowed_hosts: vec!["api.github.com".into()],
            allowed_methods: vec![],
            write_policy: WritePolicy::Allow,
            auth_type: AuthType::Bearer,
            auth_param: String::new(),
            env_var: "GITHUB_TOKEN".into(),
            base_url_env_var: "GITHUB_API_URL".into(),
            agent_exposed: true,
            secret: "ghp_real_secret_token".into(),
            token_url: String::new(),
            token_body_template: String::new(),
            token_json_path: "access_token".into(),
            token_expiry_path: "expires_in".into(),
            notes: String::new(),
            public_fields: vec![],
            extra_secrets: vec![],
        }
    }

    fn steam_spec() -> ApiCredentialSpec {
        ApiCredentialSpec {
            item_id: Uuid::new_v4(),
            title: "Steam".into(),
            slug: "steam".into(),
            username: String::new(),
            base_url: "https://api.steampowered.com".into(),
            allowed_hosts: vec!["api.steampowered.com".into()],
            allowed_methods: vec![],
            write_policy: WritePolicy::Allow,
            auth_type: AuthType::Query,
            auth_param: "key".into(),
            env_var: "STEAM_API_KEY".into(),
            base_url_env_var: "STEAM_API_URL".into(),
            agent_exposed: true,
            secret: "STEAM_REAL_KEY_XYZ".into(),
            token_url: String::new(),
            token_body_template: String::new(),
            token_json_path: "access_token".into(),
            token_expiry_path: "expires_in".into(),
            notes: String::new(),
            public_fields: vec![PublicField { name: "STEAM_ID".into(), value: "76561198".into() }],
            extra_secrets: vec![SecretFieldSpec { name: "EXTRA".into(), value: "ext_val".into() }],
        }
    }

    #[test]
    fn creates_lease_blocks_cross_slug_and_revokes() {
        let broker = AgentBroker::new();
        let resp = broker.create_lease(
            "claude-code",
            &[github_spec(), steam_spec()],
            300,
            "http://127.0.0.1:17443",
        );

        let gh_ph = resp
            .env
            .iter()
            .find(|e| e.key == "GITHUB_TOKEN")
            .unwrap()
            .value
            .clone();
        assert!(gh_ph.starts_with(PHANTOM_PREFIX));
        assert_ne!(gh_ph, "ghp_real_secret_token");

        let steam_id = resp.env.iter().find(|e| e.key == "STEAM_ID").unwrap();
        assert_eq!(steam_id.value, "76561198");
        assert!(!steam_id.is_phantom);

        let ok = broker.resolve_request("github", std::slice::from_ref(&gh_ph), None).unwrap();
        assert_eq!(ok.grant.primary_secret, "ghp_real_secret_token");

        let err = broker.resolve_request("steam", std::slice::from_ref(&gh_ph), None).unwrap_err();
        assert!(matches!(err, ResolveError::Forbidden(_)));

        assert!(broker.is_host_in_active_leases("api.github.com"));
        assert!(!broker.is_host_in_active_leases("evil.example"));

        let err_fwd = broker
            .resolve_forward_request("api.steampowered.com", std::slice::from_ref(&gh_ph), None)
            .unwrap_err();
        assert!(matches!(err_fwd, ResolveError::Forbidden(_)));

        assert!(broker.revoke_lease(resp.lease_id));
        let err2 = broker.resolve_request("github", &[gh_ph], None).unwrap_err();
        assert!(matches!(err2, ResolveError::Unauthorized(_)));
    }

    #[tokio::test]
    async fn temp_approval_scopes_to_slug_host_method_and_clears_on_revoke_all() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let broker = AgentBroker::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = Arc::clone(&calls);
        broker.set_approval_handler(Arc::new(move |_req| {
            let c = Arc::clone(&calls_ref);
            Box::pin(async move {
                c.fetch_add(1, Ordering::SeqCst);
                false
            })
        }));

        let make_req = |slug: &str, host: &str, method: &str| ActionApprovalRequest {
            request_id: Uuid::new_v4().to_string(),
            lease_id: Uuid::new_v4(),
            agent_label: "claude".into(),
            slug: slug.into(),
            method: method.into(),
            path: "/repos/test".into(),
            upstream_host: host.into(),
            body_preview: String::new(),
        };

        broker.grant_temp_approval("GitHub", "API.GitHub.com", "post", 600);

        // Same scope (case-insensitive) bypasses handler.
        assert!(broker.request_action_approval(make_req("github", "api.github.com", "POST")).await);
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Different method, host, or slug still prompts handler.
        assert!(!broker.request_action_approval(make_req("github", "api.github.com", "DELETE")).await);
        assert!(!broker.request_action_approval(make_req("github", "uploads.github.com", "POST")).await);
        assert!(!broker.request_action_approval(make_req("gitlab", "api.github.com", "POST")).await);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // Locking / revoking all clears temporary approvals.
        broker.revoke_all();
        assert!(!broker.is_temp_approved("github", "api.github.com", "POST"));
        assert!(!broker.request_action_approval(make_req("github", "api.github.com", "POST")).await);
        assert_eq!(calls.load(Ordering::SeqCst), 4);
    }
}
