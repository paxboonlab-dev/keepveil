//! Dynamic token exchange & caching (OAuth2 Client Credentials, Feishu, WeChat, etc.).

use std::collections::HashMap;
use std::sync::Mutex;

use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroize;

use crate::lease::SlugGrant;

#[derive(Debug, Clone)]
struct CachedToken {
    token: String,
    expires_at: DateTime<Utc>,
}

impl Drop for CachedToken {
    fn drop(&mut self) {
        self.token.zeroize();
    }
}

#[derive(Debug, Default)]
pub struct TokenCache {
    entries: Mutex<HashMap<Uuid, CachedToken>>,
}

impl TokenCache {
    pub fn clear(&self) {
        self.entries.lock().unwrap().clear();
    }

    pub fn cached_tokens(&self) -> Vec<String> {
        let now = Utc::now();
        self.entries
            .lock()
            .unwrap()
            .values()
            .filter(|v| v.expires_at > now)
            .map(|v| v.token.clone())
            .collect()
    }

    pub async fn get_or_exchange(
        &self,
        client: &reqwest::Client,
        grant: &SlugGrant,
    ) -> std::result::Result<String, String> {
        let now = Utc::now();
        if let Some(hit) = self.entries.lock().unwrap().get(&grant.item_id).cloned() {
            if hit.expires_at > now + Duration::seconds(60) {
                return Ok(hit.token.clone());
            }
        }

        let token_url = grant.token_url.trim();
        if token_url.is_empty() {
            return Err(format!("credential '{}' uses token_exchange but tokenUrl is empty", grant.slug));
        }

        let req = if !grant.token_body_template.trim().is_empty() {
            let rendered = render_template(&grant.token_body_template, grant);
            let content_type = if rendered.trim_start().starts_with('{') || rendered.trim_start().starts_with('[') {
                "application/json"
            } else {
                "application/x-www-form-urlencoded"
            };
            client
                .post(token_url)
                .header(http::header::CONTENT_TYPE, content_type)
                .body(rendered)
        } else {
            let client_id = if !grant.username.trim().is_empty() {
                grant.username.trim().to_string()
            } else {
                grant
                    .public_fields
                    .iter()
                    .find(|f| {
                        let l = f.name.to_ascii_lowercase();
                        l.contains("client_id") || l.contains("app_id") || l == "username"
                    })
                    .map(|f| f.value.clone())
                    .unwrap_or_default()
            };
            let mut form = form_urlencoded::Serializer::new(String::new());
            form.append_pair("grant_type", "client_credentials");
            if !client_id.is_empty() {
                form.append_pair("client_id", &client_id);
            }
            if !grant.primary_secret.is_empty() {
                form.append_pair("client_secret", &grant.primary_secret);
            }
            client
                .post(token_url)
                .header(http::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                .body(form.finish())
        };

        let resp = req
            .send()
            .await
            .map_err(|e| format!("token exchange request failed: {e}"))?;
        let status = resp.status();
        let body = resp
            .text()
            .await
            .map_err(|e| format!("reading token exchange response failed: {e}"))?;
        if !status.is_success() {
            return Err(format!("token endpoint returned HTTP {}", status.as_u16()));
        }

        let json: Value = serde_json::from_str(&body)
            .map_err(|e| format!("token endpoint did not return valid JSON: {e}"))?;
        let token_path = if grant.token_json_path.trim().is_empty() {
            "access_token"
        } else {
            grant.token_json_path.trim()
        };
        let token = extract_json_path(&json, token_path)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("token path '{token_path}' missing or empty in response"))?
            .to_string();

        let expiry_path = if grant.token_expiry_path.trim().is_empty() {
            "expires_in"
        } else {
            grant.token_expiry_path.trim()
        };
        let ttl_secs = extract_json_path(&json, expiry_path)
            .and_then(|v| v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok())))
            .unwrap_or(3600)
            .clamp(60, 86_400);

        let expires_at = Utc::now() + Duration::seconds(ttl_secs);
        self.entries
            .lock()
            .unwrap()
            .insert(grant.item_id, CachedToken { token: token.clone(), expires_at });

        Ok(token)
    }
}

fn render_template(template: &str, grant: &SlugGrant) -> String {
    let mut out = template.replace("{{secret}}", &grant.primary_secret);
    out = out.replace("{{username}}", &grant.username);
    for pf in &grant.public_fields {
        out = out.replace(&format!("{{{{{}}}}}", pf.name), &pf.value);
    }
    for eb in &grant.extra_bindings {
        out = out.replace(&format!("{{{{{}}}}}", eb.field_name), &eb.secret_value);
    }
    out
}

pub fn extract_json_path<'a>(val: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = val;
    for part in path.split('.').map(str::trim).filter(|s| !s.is_empty()) {
        cur = cur.get(part)?;
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_nested_json_path() {
        let v = serde_json::json!({ "code": 0, "data": { "tenant_access_token": "t-123", "expire": 7200 } });
        assert_eq!(extract_json_path(&v, "data.tenant_access_token").and_then(Value::as_str), Some("t-123"));
        assert_eq!(extract_json_path(&v, "data.expire").and_then(Value::as_i64), Some(7200));
        assert!(extract_json_path(&v, "missing").is_none());
    }
}
