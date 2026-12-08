//! One-click MCP configuration registration and Agent Skill installation for AI coding clients.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{json, Value};

use crate::settings::AgentClientIntegration;

const CODEX_START: &str = "# keepveil-mcp-start";
const CODEX_END: &str = "# keepveil-mcp-end";

pub const SKILL_CONTENT: &str = r#"---
name: keepveil
description: Discover API credentials, request new blind-proxied credentials from the user, and run scripts or HTTP calls without ever reading plaintext API keys.
---

# Keepveil Blind Credentials

When a task requires an API key, token, or platform credential:

1. **Never ask the user to paste an API key into chat** and never read `.env` files to extract secrets.
2. First call `keepveil_list_secrets` (or `keepveil-cli secret list --json`) to check which API credentials are already exposed.
3. If the needed credential is missing, call `keepveil_request_credential` with pre-filled `title`, `slug`, `baseUrl`, `allowedHosts`, `authType`, `authParam`, `envVar`, `baseUrlEnvVar`, and any non-secret `publicFields`. Keepveil will pop up a desktop window so the user can review `allowedHosts` and paste the secret directly into their encrypted vault.
4. To execute API calls directly without writing a script, call `keepveil_http_request`.
5. To run generated scripts or CLIs, invoke `keepveil-cli run --use <slug> -- <command>` (add `--proxy` when an SDK/CLI ignores custom base URLs).
"#;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentClientApplyResult {
    pub client: String,
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Locate the `keepveil-cli` binary next to the app executable, via `KEEPVEIL_CLI_PATH`, or on PATH fallback.
pub fn cli_binary() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("KEEPVEIL_CLI_PATH") {
        let p = PathBuf::from(p);
        if p.exists() {
            return Some(p);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = if cfg!(windows) { "keepveil-cli.exe" } else { "keepveil-cli" };
    let arch_name = if cfg!(windows) {
        format!("keepveil-cli-{}.exe", std::env::consts::ARCH)
    } else {
        format!("keepveil-cli-{}", std::env::consts::ARCH)
    };
    let candidates = [dir.join(name), dir.join(arch_name)];
    candidates.into_iter().find(|p| p.exists())
}

fn test_root() -> Option<PathBuf> {
    std::env::var_os("KEEPVEIL_AGENT_CLIENT_ROOT").map(PathBuf::from)
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

#[derive(Clone, Copy)]
enum ConfigFormat {
    JsonMcpServers,
    CodexToml,
}

struct ClientSpec {
    key: &'static str,
    format: ConfigFormat,
}

const CLIENTS: &[ClientSpec] = &[
    ClientSpec { key: "claudeCode", format: ConfigFormat::JsonMcpServers },
    ClientSpec { key: "claudeDesktop", format: ConfigFormat::JsonMcpServers },
    ClientSpec { key: "cursor", format: ConfigFormat::JsonMcpServers },
    ClientSpec { key: "windsurf", format: ConfigFormat::JsonMcpServers },
    ClientSpec { key: "codex", format: ConfigFormat::CodexToml },
    ClientSpec { key: "antigravity", format: ConfigFormat::JsonMcpServers },
];

fn is_enabled(cfg: &AgentClientIntegration, key: &str) -> bool {
    match key {
        "claudeCode" => cfg.claude_code,
        "claudeDesktop" => cfg.claude_desktop,
        "cursor" => cfg.cursor,
        "windsurf" => cfg.windsurf,
        "codex" => cfg.codex,
        "antigravity" => cfg.antigravity,
        _ => false,
    }
}

fn config_path(key: &str) -> Option<PathBuf> {
    if let Some(root) = test_root() {
        let file = match key {
            "codex" => "codex.toml",
            _ => "mcp.json",
        };
        return Some(root.join(key).join(file));
    }
    let h = home()?;
    match key {
        "claudeCode" => Some(h.join(".claude.json")),
        "claudeDesktop" => {
            #[cfg(target_os = "macos")]
            return Some(h.join("Library/Application Support/Claude/claude_desktop_config.json"));
            #[cfg(target_os = "windows")]
            {
                let appdata = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| h.clone());
                return Some(appdata.join("Claude/claude_desktop_config.json"));
            }
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            return Some(h.join(".config/Claude/claude_desktop_config.json"));
        }
        "cursor" => Some(h.join(".cursor/mcp.json")),
        "windsurf" => Some(h.join(".codeium/windsurf/mcp_config.json")),
        "codex" => Some(h.join(".codex/config.toml")),
        "antigravity" => Some(h.join(".gemini/config/mcp_config.json")),
        _ => None,
    }
}

pub fn apply(cfg: &AgentClientIntegration) -> Vec<AgentClientApplyResult> {
    let cli = cli_binary();
    CLIENTS
        .iter()
        .map(|c| {
            let want = is_enabled(cfg, c.key);
            let res = match config_path(c.key) {
                None => Err(std::io::Error::other("unsupported platform")),
                Some(path) => match (want, c.format) {
                    (true, ConfigFormat::JsonMcpServers) => match &cli {
                        Some(bin) => install_json_mcp(&path, bin),
                        None => Err(std::io::Error::other("keepveil-cli binary not found")),
                    },
                    (false, ConfigFormat::JsonMcpServers) => remove_json_mcp(&path),
                    (true, ConfigFormat::CodexToml) => match &cli {
                        Some(bin) => install_codex_toml(&path, bin),
                        None => Err(std::io::Error::other("keepveil-cli binary not found")),
                    },
                    (false, ConfigFormat::CodexToml) => remove_codex_toml(&path),
                },
            };
            match res {
                Ok(()) => AgentClientApplyResult {
                    client: c.key.into(),
                    ok: true,
                    message: Some(if want { "enabled".into() } else { "disabled".into() }),
                },
                Err(e) => AgentClientApplyResult {
                    client: c.key.into(),
                    ok: false,
                    message: Some(e.to_string()),
                },
            }
        })
        .collect()
}

fn install_json_mcp(path: &Path, cli: &Path) -> std::io::Result<()> {
    let mut root = if path.exists() {
        let raw = std::fs::read_to_string(path)?;
        if raw.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str::<Value>(&raw).map_err(std::io::Error::other)?
        }
    } else {
        json!({})
    };

    let obj = root
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other("MCP config root is not a JSON object"))?;
    let servers = obj
        .entry("mcpServers")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| std::io::Error::other("mcpServers is not a JSON object"))?;

    servers.insert(
        "keepveil".into(),
        json!({
            "command": cli.to_string_lossy(),
            "args": ["mcp"],
        }),
    );

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let formatted = serde_json::to_string_pretty(&root).map_err(std::io::Error::other)?;
    vault_core::sync::atomic_write(path, format!("{formatted}\n").as_bytes())
}

fn remove_json_mcp(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(path)?;
    if raw.trim().is_empty() || !raw.contains("keepveil") {
        return Ok(());
    }
    let mut root: Value = serde_json::from_str(&raw).map_err(std::io::Error::other)?;
    if let Some(servers) = root.get_mut("mcpServers").and_then(Value::as_object_mut) {
        if servers.remove("keepveil").is_some() {
            let formatted = serde_json::to_string_pretty(&root).map_err(std::io::Error::other)?;
            vault_core::sync::atomic_write(path, format!("{formatted}\n").as_bytes())?;
        }
    }
    Ok(())
}

fn install_codex_toml(path: &Path, cli: &Path) -> std::io::Result<()> {
    let existing = if path.exists() {
        std::fs::read_to_string(path)?
    } else {
        String::new()
    };
    let cleaned = strip_codex_block(&existing);
    let escaped = cli.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
    let block = format!(
        "{CODEX_START}\n[mcp_servers.keepveil]\ncommand = \"{escaped}\"\nargs = [\"mcp\"]\n{CODEX_END}\n"
    );

    let mut out = cleaned.trim_end().to_string();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&block);

    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    vault_core::sync::atomic_write(path, out.as_bytes())
}

fn remove_codex_toml(path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let existing = std::fs::read_to_string(path)?;
    if !existing.contains(CODEX_START) {
        return Ok(());
    }
    let cleaned = strip_codex_block(&existing);
    vault_core::sync::atomic_write(path, cleaned.as_bytes())
}

fn strip_codex_block(src: &str) -> String {
    let Some(start) = src.find(CODEX_START) else {
        return src.to_string();
    };
    let Some(rel_end) = src[start..].find(CODEX_END) else {
        return src.to_string();
    };
    let mut end = start + rel_end + CODEX_END.len();
    if src[end..].starts_with('\n') {
        end += 1;
    }
    let mut out = String::with_capacity(src.len());
    out.push_str(src[..start].trim_end_matches('\n'));
    let rest = src[end..].trim_start_matches('\n');
    if !out.is_empty() && !rest.is_empty() {
        out.push('\n');
    }
    out.push_str(rest);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out
}

pub fn skill_install_path() -> std::io::Result<PathBuf> {
    let base = test_root()
        .or_else(home)
        .ok_or_else(|| std::io::Error::other("cannot resolve home directory"))?;
    Ok(base.join(".agents/skills/keepveil/SKILL.md"))
}

pub fn install_skill() -> std::io::Result<PathBuf> {
    let path = skill_install_path()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    vault_core::sync::atomic_write(&path, SKILL_CONTENT.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_mcp_merge_and_remove_preserves_other_servers() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("mcp.json");
        std::fs::write(&cfg_path, r#"{"mcpServers":{"other":{"command":"echo"}}}"#).unwrap();

        install_json_mcp(&cfg_path, Path::new("/usr/local/bin/keepveil-cli")).unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(v["mcpServers"]["other"]["command"], "echo");
        assert_eq!(v["mcpServers"]["keepveil"]["command"], "/usr/local/bin/keepveil-cli");

        remove_json_mcp(&cfg_path).unwrap();
        let v2: Value = serde_json::from_str(&std::fs::read_to_string(&cfg_path).unwrap()).unwrap();
        assert_eq!(v2["mcpServers"]["other"]["command"], "echo");
        assert!(v2["mcpServers"].get("keepveil").is_none());
    }

    #[test]
    fn codex_toml_merge_and_remove_preserves_other_sections() {
        let tmp = tempfile::tempdir().unwrap();
        let cfg_path = tmp.path().join("config.toml");
        std::fs::write(&cfg_path, "model = \"gpt-5\"\n").unwrap();

        install_codex_toml(&cfg_path, Path::new("/opt/keepveil-cli")).unwrap();
        let txt = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(txt.contains("model = \"gpt-5\""));
        assert!(txt.contains("[mcp_servers.keepveil]"));

        remove_codex_toml(&cfg_path).unwrap();
        let txt2 = std::fs::read_to_string(&cfg_path).unwrap();
        assert!(txt2.contains("model = \"gpt-5\""));
        assert!(!txt2.contains("mcp_servers.keepveil"));
    }
}
