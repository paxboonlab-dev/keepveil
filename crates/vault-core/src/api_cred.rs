//! Structured API credential specification stored inside an [`Item`] with [`ItemKind::Api`].
//!
//! All fields live in standard KDBX 4 custom fields so existing sync, merge, and KeePass
//! compatibility continue to work with zero schema changes.

use serde::{Deserialize, Serialize};
use url::Url;
use uuid::Uuid;

use crate::model::{Item, ItemKind};

pub const FIELD_SLUG: &str = "slug";
pub const FIELD_BASE_URL: &str = "baseUrl";
pub const FIELD_ALLOWED_HOSTS: &str = "allowedHosts";
pub const FIELD_AUTH_TYPE: &str = "authType";
pub const FIELD_AUTH_PARAM: &str = "authParam";
pub const FIELD_ENV_VAR: &str = "envVar";
pub const FIELD_BASE_URL_ENV_VAR: &str = "baseUrlEnvVar";
pub const FIELD_AGENT_EXPOSED: &str = "agentExposed";
pub const FIELD_SECRET: &str = "secret";
pub const FIELD_ALLOWED_METHODS: &str = "allowedMethods";
pub const FIELD_WRITE_POLICY: &str = "writePolicy";
pub const FIELD_TOKEN_URL: &str = "tokenUrl";
pub const FIELD_TOKEN_BODY_TEMPLATE: &str = "tokenBodyTemplate";
pub const FIELD_TOKEN_JSON_PATH: &str = "tokenJsonPath";
pub const FIELD_TOKEN_EXPIRY_PATH: &str = "tokenExpiryPath";

pub const STRUCTURED_FIELDS: &[&str] = &[
    FIELD_SLUG,
    FIELD_BASE_URL,
    FIELD_ALLOWED_HOSTS,
    FIELD_AUTH_TYPE,
    FIELD_AUTH_PARAM,
    FIELD_ENV_VAR,
    FIELD_BASE_URL_ENV_VAR,
    FIELD_AGENT_EXPOSED,
    FIELD_SECRET,
    FIELD_ALLOWED_METHODS,
    FIELD_WRITE_POLICY,
    FIELD_TOKEN_URL,
    FIELD_TOKEN_BODY_TEMPLATE,
    FIELD_TOKEN_JSON_PATH,
    FIELD_TOKEN_EXPIRY_PATH,
];

/// How the proxy injects the primary secret when a request authenticates via
/// `X-Keepveil-Lease` (or phantom token swap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    #[default]
    Bearer,
    Header,
    Query,
    Phantom,
    Basic,
    TokenExchange,
}

impl AuthType {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthType::Bearer => "bearer",
            AuthType::Header => "header",
            AuthType::Query => "query",
            AuthType::Phantom => "phantom",
            AuthType::Basic => "basic",
            AuthType::TokenExchange => "token_exchange",
        }
    }

    pub fn parse(s: &str) -> AuthType {
        match s.trim().to_ascii_lowercase().as_str() {
            "header" => AuthType::Header,
            "query" => AuthType::Query,
            "phantom" => AuthType::Phantom,
            "basic" => AuthType::Basic,
            "token_exchange" | "token-exchange" | "tokenexchange" => AuthType::TokenExchange,
            _ => AuthType::Bearer,
        }
    }
}

/// Policy for HTTP write methods (`POST`, `PUT`, `PATCH`, `DELETE`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WritePolicy {
    #[default]
    Allow,
    Ask,
    Deny,
}

impl WritePolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            WritePolicy::Allow => "allow",
            WritePolicy::Ask => "ask",
            WritePolicy::Deny => "deny",
        }
    }

    pub fn parse(s: &str) -> WritePolicy {
        match s.trim().to_ascii_lowercase().as_str() {
            "ask" => WritePolicy::Ask,
            "deny" => WritePolicy::Deny,
            _ => WritePolicy::Allow,
        }
    }
}

/// Returns `true` if `method` is a mutating/write HTTP method (everything except `GET`, `HEAD`, `OPTIONS`).
pub fn is_write_method(method: &str) -> bool {
    !matches!(
        method.trim().to_ascii_uppercase().as_str(),
        "GET" | "HEAD" | "OPTIONS"
    )
}

/// Non-secret metadata field attached to an API credential (readable by AI agents).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublicField {
    pub name: String,
    pub value: String,
}

/// Additional protected secret field on an API credential (never exposed to AI agents).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretFieldSpec {
    pub name: String,
    pub value: String,
}

/// Parsed view of an [`ItemKind::Api`] vault item.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiCredentialSpec {
    pub item_id: Uuid,
    pub title: String,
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
    pub agent_exposed: bool,
    pub secret: String,
    pub token_url: String,
    pub token_body_template: String,
    pub token_json_path: String,
    pub token_expiry_path: String,
    pub notes: String,
    pub public_fields: Vec<PublicField>,
    pub extra_secrets: Vec<SecretFieldSpec>,
}

/// Normalize a slug or title into lowercase ASCII `[a-z0-9-]`.
pub fn normalize_slug(raw: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        "api".to_string()
    } else {
        out
    }
}

/// Convert a slug into an uppercase `SNAKE_CASE` prefix for environment variable names.
fn slug_env_prefix(slug: &str) -> String {
    let mut out = String::new();
    for ch in slug.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "API".to_string()
    } else {
        out
    }
}

/// Default primary secret env var name for a slug (e.g. `github` -> `GITHUB_API_KEY`).
pub fn default_env_var(slug: &str) -> String {
    format!("{}_API_KEY", slug_env_prefix(slug))
}

/// Default proxy base URL env var name for a slug (e.g. `github` -> `GITHUB_BASE_URL`).
pub fn default_base_url_env_var(slug: &str) -> String {
    format!("{}_BASE_URL", slug_env_prefix(slug))
}

fn parse_bool(s: &str) -> bool {
    matches!(s.trim().to_ascii_lowercase().as_str(), "true" | "1" | "yes" | "on")
}

fn host_from_url(raw: &str) -> Option<String> {
    Url::parse(raw.trim())
        .ok()
        .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()))
}

impl ApiCredentialSpec {
    /// Parse an [`Item`] into an [`ApiCredentialSpec`]. Returns `None` if `item.kind != ItemKind::Api` or `item.deleted`.
    pub fn from_item(item: &Item) -> Option<Self> {
        if item.kind != ItemKind::Api || item.deleted {
            return None;
        }

        let field_val = |name: &str| -> String {
            item.field(name)
                .map(|f| f.value.trim().to_string())
                .unwrap_or_default()
        };

        let raw_slug = field_val(FIELD_SLUG);
        let slug = if raw_slug.is_empty() {
            normalize_slug(&item.title)
        } else {
            normalize_slug(&raw_slug)
        };

        let base_url = {
            let v = field_val(FIELD_BASE_URL);
            if !v.is_empty() {
                v
            } else {
                item.urls.first().cloned().unwrap_or_default()
            }
        };

        let raw_hosts = field_val(FIELD_ALLOWED_HOSTS);
        let mut allowed_hosts: Vec<String> = raw_hosts
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty())
            .collect();
        if allowed_hosts.is_empty() {
            if let Some(h) = host_from_url(&base_url) {
                allowed_hosts.push(h);
            }
        }

        let auth_type = AuthType::parse(&field_val(FIELD_AUTH_TYPE));
        let auth_param = field_val(FIELD_AUTH_PARAM);

        let env_var = {
            let v = field_val(FIELD_ENV_VAR);
            if v.is_empty() { default_env_var(&slug) } else { v }
        };
        let base_url_env_var = {
            let v = field_val(FIELD_BASE_URL_ENV_VAR);
            if v.is_empty() { default_base_url_env_var(&slug) } else { v }
        };

        let agent_exposed = parse_bool(&field_val(FIELD_AGENT_EXPOSED));

        let allowed_methods: Vec<String> = field_val(FIELD_ALLOWED_METHODS)
            .split(',')
            .map(|m| m.trim().to_ascii_uppercase())
            .filter(|m| !m.is_empty())
            .collect();
        let write_policy = WritePolicy::parse(&field_val(FIELD_WRITE_POLICY));
        let token_url = field_val(FIELD_TOKEN_URL);
        let token_body_template = item
            .field(FIELD_TOKEN_BODY_TEMPLATE)
            .map(|f| f.value.clone())
            .unwrap_or_default();
        let token_json_path = {
            let v = field_val(FIELD_TOKEN_JSON_PATH);
            if v.is_empty() { "access_token".to_string() } else { v }
        };
        let token_expiry_path = {
            let v = field_val(FIELD_TOKEN_EXPIRY_PATH);
            if v.is_empty() { "expires_in".to_string() } else { v }
        };

        // Primary secret comes from structured `secret` field, falling back to `item.password`.
        let secret = item
            .field(FIELD_SECRET)
            .map(|f| f.value.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| item.password.clone());

        let mut public_fields = Vec::new();
        let mut extra_secrets = Vec::new();
        for f in &item.fields {
            if STRUCTURED_FIELDS.contains(&f.name.as_str()) {
                continue;
            }
            if f.name.trim().is_empty() {
                continue;
            }
            if f.protected {
                extra_secrets.push(SecretFieldSpec {
                    name: f.name.clone(),
                    value: f.value.clone(),
                });
            } else {
                public_fields.push(PublicField {
                    name: f.name.clone(),
                    value: f.value.clone(),
                });
            }
        }

        Some(ApiCredentialSpec {
            item_id: item.id,
            title: item.title.clone(),
            slug,
            username: item.username.clone(),
            base_url,
            allowed_hosts,
            allowed_methods,
            write_policy,
            auth_type,
            auth_param,
            env_var,
            base_url_env_var,
            agent_exposed,
            secret,
            token_url,
            token_body_template,
            token_json_path,
            token_expiry_path,
            notes: item.notes.clone(),
            public_fields,
            extra_secrets,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Field;

    #[test]
    fn parses_steam_api_credential_with_public_and_extra_fields() {
        let mut item = Item::new(ItemKind::Api, "Steam Web API");
        item.notes = "Personal Steam developer key".into();
        item.fields = vec![
            Field::new(FIELD_SLUG, "Steam Prod"),
            Field::new(FIELD_BASE_URL, "https://api.steampowered.com"),
            Field::new(FIELD_AUTH_TYPE, "query"),
            Field::new(FIELD_AUTH_PARAM, "key"),
            Field::new(FIELD_ENV_VAR, "STEAM_API_KEY"),
            Field::new(FIELD_BASE_URL_ENV_VAR, "STEAM_API_URL"),
            Field::new(FIELD_AGENT_EXPOSED, "true"),
            Field::protected(FIELD_SECRET, "STEAM_SECRET_12345"),
            Field::new("STEAM_ID", "76561198000000000"),
            Field::protected("SECONDARY_SECRET", "sec_extra"),
        ];

        let spec = ApiCredentialSpec::from_item(&item).expect("should parse");
        assert_eq!(spec.slug, "steam-prod");
        assert_eq!(spec.base_url, "https://api.steampowered.com");
        assert_eq!(spec.allowed_hosts, vec!["api.steampowered.com"]);
        assert_eq!(spec.auth_type, AuthType::Query);
        assert_eq!(spec.auth_param, "key");
        assert_eq!(spec.env_var, "STEAM_API_KEY");
        assert_eq!(spec.base_url_env_var, "STEAM_API_URL");
        assert!(spec.agent_exposed);
        assert_eq!(spec.secret, "STEAM_SECRET_12345");
        assert_eq!(
            spec.public_fields,
            vec![PublicField { name: "STEAM_ID".into(), value: "76561198000000000".into() }]
        );
        assert_eq!(
            spec.extra_secrets,
            vec![SecretFieldSpec { name: "SECONDARY_SECRET".into(), value: "sec_extra".into() }]
        );
    }

    #[test]
    fn defaults_and_skips_non_api_or_deleted() {
        let login = Item::new(ItemKind::Login, "GitHub");
        assert!(ApiCredentialSpec::from_item(&login).is_none());

        let mut deleted = Item::new(ItemKind::Api, "GitHub API");
        deleted.deleted = true;
        assert!(ApiCredentialSpec::from_item(&deleted).is_none());

        let mut minimal = Item::new(ItemKind::Api, "My GitHub Token!");
        minimal.urls = vec!["https://api.github.com".into()];
        minimal.password = "ghp_fallback".into();
        let spec = ApiCredentialSpec::from_item(&minimal).unwrap();
        assert_eq!(spec.slug, "my-github-token");
        assert_eq!(spec.allowed_hosts, vec!["api.github.com"]);
        assert_eq!(spec.auth_type, AuthType::Bearer);
        assert_eq!(spec.env_var, "MY_GITHUB_TOKEN_API_KEY");
        assert_eq!(spec.base_url_env_var, "MY_GITHUB_TOKEN_BASE_URL");
        assert!(!spec.agent_exposed);
        assert_eq!(spec.secret, "ghp_fallback");
        assert_eq!(spec.write_policy, WritePolicy::Allow);
        assert!(spec.allowed_methods.is_empty());
    }

    #[test]
    fn parses_policy_basic_and_token_exchange_fields() {
        let mut item = Item::new(ItemKind::Api, "Feishu Bot");
        item.username = "cli_app_id".into();
        item.fields = vec![
            Field::new(FIELD_SLUG, "feishu"),
            Field::new(FIELD_BASE_URL, "https://open.feishu.cn/open-apis"),
            Field::new(FIELD_AUTH_TYPE, "token_exchange"),
            Field::new(FIELD_ALLOWED_METHODS, "get, post"),
            Field::new(FIELD_WRITE_POLICY, "ask"),
            Field::new(FIELD_TOKEN_URL, "https://open.feishu.cn/open-apis/auth/v3/tenant_access_token/internal"),
            Field::new(FIELD_TOKEN_BODY_TEMPLATE, r#"{"app_id":"{{APP_ID}}","app_secret":"{{secret}}"}"#),
            Field::new(FIELD_TOKEN_JSON_PATH, "tenant_access_token"),
            Field::new(FIELD_TOKEN_EXPIRY_PATH, "expire"),
            Field::protected(FIELD_SECRET, "sec_feishu"),
            Field::new("APP_ID", "cli_app_id"),
        ];

        let spec = ApiCredentialSpec::from_item(&item).unwrap();
        assert_eq!(spec.auth_type, AuthType::TokenExchange);
        assert_eq!(spec.allowed_methods, vec!["GET", "POST"]);
        assert_eq!(spec.write_policy, WritePolicy::Ask);
        assert_eq!(spec.token_json_path, "tenant_access_token");
        assert_eq!(spec.token_expiry_path, "expire");
        assert_eq!(spec.public_fields.len(), 1);
        assert!(is_write_method("POST"));
        assert!(is_write_method("delete"));
        assert!(!is_write_method("GET"));
        assert!(!is_write_method("head"));
        assert_eq!(AuthType::parse("basic"), AuthType::Basic);
    }
}
