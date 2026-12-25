//! Application settings (`<app_config_dir>/settings.json`), architecture doc section 3.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SyncMode {
    #[default]
    Folder,
    Webdav,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct WebDavSettings {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub username: String,
    #[serde(default = "default_remote_path")]
    pub remote_path: String,
}

fn default_remote_path() -> String {
    "Keepveil/Keepveil.kdbx".into()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct VaultSettings {
    #[serde(default)]
    pub mode: SyncMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webdav: Option<WebDavSettings>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecuritySettings {
    #[serde(default = "d_auto_lock")]
    pub auto_lock_minutes: u32,
    #[serde(default = "d_clipboard")]
    pub clear_clipboard_seconds: u32,
    #[serde(default = "d_true")]
    pub lock_on_sleep: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub biometric_vault_key: Option<String>,
}

fn d_auto_lock() -> u32 {
    15
}
fn d_clipboard() -> u32 {
    30
}
fn d_true() -> bool {
    true
}

impl Default for SecuritySettings {
    fn default() -> Self {
        SecuritySettings {
            auto_lock_minutes: 15,
            clear_clipboard_seconds: 30,
            lock_on_sleep: true,
            biometric_vault_key: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct BrowserIntegration {
    #[serde(default)]
    pub chrome: bool,
    #[serde(default)]
    pub edge: bool,
    #[serde(default)]
    pub brave: bool,
    #[serde(default)]
    pub firefox: bool,
    #[serde(default)]
    pub chromium: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiSettings {
    #[serde(default = "d_theme")]
    pub theme: String,
    #[serde(default = "d_language")]
    pub language: String,
    /// Show website icons, fetched from each site itself and cached locally.
    #[serde(default = "d_true")]
    pub site_icons: bool,
    /// Check GitHub Releases for signed desktop app updates on startup.
    #[serde(default = "d_true")]
    pub auto_check_updates: bool,
}

fn d_theme() -> String {
    "system".into()
}

fn language_from_locale(raw: &str) -> String {
    let base = raw
        .trim()
        .split(['.', '@'])
        .next()
        .unwrap_or("")
        .replace('_', "-")
        .to_ascii_lowercase();
    let mut parts = base.split('-').filter(|p| !p.is_empty());
    let primary = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    match primary {
        "zh" => {
            if rest.iter().any(|s| matches!(*s, "tw" | "hk" | "mo" | "hant")) {
                "zh-TW".into()
            } else {
                "zh-CN".into()
            }
        }
        "ja" => "ja".into(),
        "ko" => "ko".into(),
        "de" => "de".into(),
        "es" => "es".into(),
        "fr" => "fr".into(),
        _ => "en".into(),
    }
}

fn d_language() -> String {
    let lang = std::env::var("LC_ALL")
        .or_else(|_| std::env::var("LC_MESSAGES"))
        .or_else(|_| std::env::var("LANG"))
        .unwrap_or_default();
    language_from_locale(&lang)
}

impl Default for UiSettings {
    fn default() -> Self {
        UiSettings {
            theme: d_theme(),
            language: d_language(),
            site_icons: true,
            auto_check_updates: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AgentClientIntegration {
    #[serde(default)]
    pub claude_code: bool,
    #[serde(default)]
    pub claude_desktop: bool,
    #[serde(default)]
    pub cursor: bool,
    #[serde(default)]
    pub windsurf: bool,
    #[serde(default)]
    pub codex: bool,
    #[serde(default)]
    pub antigravity: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettings {
    #[serde(default = "d_true")]
    pub enabled: bool,
    #[serde(default = "d_agent_port")]
    pub proxy_port: u16,
    #[serde(default)]
    pub clients: AgentClientIntegration,
}

fn d_agent_port() -> u16 {
    vault_agent::DEFAULT_PROXY_PORT
}

impl Default for AgentSettings {
    fn default() -> Self {
        AgentSettings {
            enabled: true,
            proxy_port: d_agent_port(),
            clients: AgentClientIntegration::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    #[serde(default)]
    pub vault: VaultSettings,
    #[serde(default)]
    pub security: SecuritySettings,
    #[serde(default)]
    pub browser_integration: BrowserIntegration,
    #[serde(default)]
    pub agent: AgentSettings,
    #[serde(default)]
    pub ui: UiSettings,
}

impl Settings {
    pub fn load(dir: &Path) -> Settings {
        let p = dir.join("settings.json");
        match std::fs::read_to_string(&p) {
            Ok(s) => serde_json::from_str(&s).unwrap_or_else(|e| {
                tracing::warn!("settings.json unreadable ({e}); using defaults");
                Settings::default()
            }),
            Err(_) => Settings::default(),
        }
    }

    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(dir)?;
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        vault_core::sync::atomic_write(&dir.join("settings.json"), json.as_bytes())
    }

    /// Where the vault file lives on disk for the current mode.
    pub fn vault_file(&self, data_dir: &Path) -> Option<PathBuf> {
        match self.vault.mode {
            SyncMode::Folder => self.vault.path.as_ref().filter(|p| !p.is_empty()).map(PathBuf::from),
            SyncMode::Webdav => Some(data_dir.join("vault.kdbx")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::language_from_locale;

    #[test]
    fn language_from_locale_maps_supported_locales() {
        assert_eq!(language_from_locale("zh_CN.UTF-8"), "zh-CN");
        assert_eq!(language_from_locale("zh-Hans-CN"), "zh-CN");
        assert_eq!(language_from_locale("zh_TW.UTF-8"), "zh-TW");
        assert_eq!(language_from_locale("zh_HK"), "zh-TW");
        assert_eq!(language_from_locale("zh_MO.UTF-8"), "zh-TW");
        assert_eq!(language_from_locale("zh-Hant"), "zh-TW");
        assert_eq!(language_from_locale("ja_JP.UTF-8"), "ja");
        assert_eq!(language_from_locale("ko_KR.UTF-8"), "ko");
        assert_eq!(language_from_locale("de_DE.UTF-8@euro"), "de");
        assert_eq!(language_from_locale("es_ES.UTF-8"), "es");
        assert_eq!(language_from_locale("fr_FR.UTF-8"), "fr");
        assert_eq!(language_from_locale("en_US.UTF-8"), "en");
        assert_eq!(language_from_locale("C"), "en");
        assert_eq!(language_from_locale(""), "en");
    }
}
