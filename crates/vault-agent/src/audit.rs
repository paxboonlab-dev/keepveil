//! Sanitized in-memory audit log for AI agent proxy requests.

use std::collections::VecDeque;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const MAX_AUDIT_ENTRIES: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditDecision {
    Allowed,
    Blocked,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditEvent {
    pub id: Uuid,
    pub timestamp: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease_id: Option<Uuid>,
    pub agent_label: String,
    pub slug: String,
    pub method: String,
    pub path: String,
    pub upstream_host: String,
    pub status: u16,
    pub decision: AuditDecision,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Default)]
pub struct AuditLog {
    entries: VecDeque<AuditEvent>,
}

impl AuditLog {
    pub fn push(&mut self, event: AuditEvent) {
        if self.entries.len() >= MAX_AUDIT_ENTRIES {
            self.entries.pop_back();
        }
        self.entries.push_front(event);
    }

    pub fn list(&self) -> Vec<AuditEvent> {
        self.entries.iter().cloned().collect()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

/// Mask all query parameter values in a request path so secrets (such as Steam's `?key=...`)
/// never enter audit logs.
pub fn sanitize_path_for_audit(path_and_query: &str) -> String {
    match path_and_query.split_once('?') {
        None => path_and_query.to_string(),
        Some((path, query)) => {
            if query.is_empty() {
                return path.to_string();
            }
            let masked: Vec<String> = query
                .split('&')
                .filter(|pair| !pair.is_empty())
                .map(|pair| match pair.split_once('=') {
                    Some((k, _)) => format!("{k}=***"),
                    None => format!("{pair}=***"),
                })
                .collect();
            if masked.is_empty() {
                path.to_string()
            } else {
                format!("{path}?{}", masked.join("&"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_query_values_for_audit() {
        assert_eq!(sanitize_path_for_audit("/user"), "/user");
        assert_eq!(
            sanitize_path_for_audit("/IPlayerService/GetOwnedGames/v1/?key=REAL_SECRET&steamid=76561198&format=json"),
            "/IPlayerService/GetOwnedGames/v1/?key=***&steamid=***&format=***"
        );
    }

    #[test]
    fn caps_audit_log_entries() {
        let mut log = AuditLog::default();
        for i in 0..(MAX_AUDIT_ENTRIES + 15) {
            log.push(AuditEvent {
                id: Uuid::new_v4(),
                timestamp: Utc::now(),
                lease_id: None,
                agent_label: format!("agent-{i}"),
                slug: "github".into(),
                method: "GET".into(),
                path: "/user".into(),
                upstream_host: "api.github.com".into(),
                status: 200,
                decision: AuditDecision::Allowed,
                reason: None,
            });
        }
        let items = log.list();
        assert_eq!(items.len(), MAX_AUDIT_ENTRIES);
        assert_eq!(items[0].agent_label, format!("agent-{}", MAX_AUDIT_ENTRIES + 14));
    }
}
