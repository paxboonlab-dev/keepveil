//! `keepveil-cli`: open, inspect and modify a Keepveil/KeePass vault from the terminal.

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use clap::{Parser, Subcommand};
use interprocess::local_socket::tokio::{prelude::*, Stream};
use serde_json::{json, Value};
use vault_core::import::{self, BitwardenSource};
use vault_core::sync::folder::atomic_write;
use vault_core::{Credentials, Item, ItemKind, Vault};

#[derive(Parser)]
#[command(name = "keepveil-cli", version, about = "Keepveil command-line tool")]
struct Cli {
    /// Master password (or set KEEPVEIL_PASSWORD); prompted when omitted.
    #[arg(long, env = "KEEPVEIL_PASSWORD", global = true, hide_env_values = true)]
    password: Option<String>,
    /// Key file to use in addition to (or instead of) the password.
    #[arg(long, global = true)]
    keyfile: Option<PathBuf>,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Create a new empty vault file.
    Create {
        file: PathBuf,
        #[arg(long, default_value = "Keepveil")]
        name: String,
    },
    /// List items (title, username, first URL).
    Ls {
        file: PathBuf,
        #[arg(long)]
        trash: bool,
    },
    /// Show one item by id or title.
    Show { file: PathBuf, query: String },
    /// Add a login item.
    Add {
        file: PathBuf,
        #[arg(long)]
        title: String,
        #[arg(long, default_value = "")]
        username: String,
        #[arg(long, default_value = "")]
        item_password: String,
        #[arg(long)]
        url: Vec<String>,
        #[arg(long)]
        totp: Option<String>,
        #[arg(long)]
        folder: Option<String>,
    },
    /// Import a Bitwarden export (.json, .csv or password-protected .json).
    ImportBitwarden {
        file: PathBuf,
        export: PathBuf,
        /// Password of a password-protected export.
        #[arg(long)]
        import_password: Option<String>,
        /// Parse and report only; do not write.
        #[arg(long)]
        dry_run: bool,
    },
    /// Print the current TOTP code of an item.
    Totp { file: PathBuf, query: String },
    /// Merge another vault file into this one (same credentials unless --other-password).
    Merge {
        file: PathBuf,
        other: PathBuf,
        #[arg(long)]
        other_password: Option<String>,
    },
    /// Detect iCloud Drive / Dropbox / OneDrive folders on this machine.
    CloudFolders,
    /// Check a WebDAV server (e.g. 坚果云) accepts the credentials.
    WebdavTest {
        #[arg(long)]
        url: String,
        #[arg(long)]
        user: String,
        #[arg(long)]
        pass: String,
    },
    /// Inspect AI-exposed API credentials in the unlocked Keepveil desktop app (never prints secrets).
    Secret {
        #[command(subcommand)]
        cmd: SecretCmd,
    },
    /// Run a command with phantom tokens and local blind-proxy environment variables injected.
    Run {
        /// Comma-separated API credential slugs to lease (defaults to `.keepveil.toml`).
        #[arg(long = "use", value_delimiter = ',')]
        use_slugs: Vec<String>,
        /// Human/agent label shown in Keepveil leases & audit log.
        #[arg(long)]
        label: Option<String>,
        /// Path to manifest file (defaults to `./.keepveil.toml` if present).
        #[arg(long)]
        config: Option<PathBuf>,
        /// Lease TTL in seconds.
        #[arg(long, default_value_t = 3600)]
        ttl: u64,
        /// Route HTTPS traffic through Keepveil's selective Forward HTTPS Proxy (`HTTPS_PROXY` + combined CA bundle) so CLIs/SDKs with hardcoded hosts work seamlessly.
        #[arg(long)]
        proxy: bool,
        /// Command and arguments to execute after `--`.
        #[arg(last = true, required = true)]
        command: Vec<String>,
    },
    /// Generate a zero-plaintext `.env` or `.json` file containing phantom tokens and proxy URLs.
    EnvFile {
        #[arg(long = "use", value_delimiter = ',', required = true)]
        use_slugs: Vec<String>,
        /// Output format: `dotenv` or `json`.
        #[arg(long, default_value = "dotenv")]
        format: String,
        /// Write output to file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Lease TTL in seconds.
        #[arg(long, default_value_t = 3600)]
        ttl: u64,
        #[arg(long)]
        label: Option<String>,
    },
    /// Manage active AI agent leases.
    Lease {
        #[command(subcommand)]
        cmd: LeaseCmd,
    },
    /// Request Keepveil desktop to prompt the user to create & expose a new API credential (no secret passes through CLI).
    RequestCredential {
        #[arg(long)]
        title: String,
        #[arg(long)]
        slug: String,
        #[arg(long)]
        base_url: String,
        #[arg(long, value_delimiter = ',')]
        allowed_hosts: Vec<String>,
        #[arg(long, default_value = "bearer")]
        auth_type: String,
        #[arg(long, default_value = "")]
        auth_param: String,
        #[arg(long)]
        env_var: Option<String>,
        #[arg(long)]
        base_url_env_var: Option<String>,
        /// Optional public metadata field `NAME` or `NAME=VALUE` (repeatable).
        #[arg(long = "public-field")]
        public_fields: Vec<String>,
        #[arg(long, default_value = "")]
        notes: String,
        #[arg(long, default_value = "")]
        reason: String,
        #[arg(long, default_value = "cli")]
        client_name: String,
        #[arg(long)]
        json: bool,
    },
    /// Send a single blind-proxied HTTP request using an exposed API credential.
    Http {
        slug: String,
        #[arg(default_value = "/")]
        path: String,
        #[arg(long, default_value = "GET")]
        method: String,
        /// Query parameter `KEY=VALUE` (repeatable).
        #[arg(long = "query")]
        queries: Vec<String>,
        /// Extra header `KEY:VALUE` (repeatable).
        #[arg(long = "header")]
        headers: Vec<String>,
        #[arg(long)]
        body: Option<String>,
    },
    /// Run a stdio MCP server exposing Keepveil agent tools (`keepveil_list_secrets`, `keepveil_request_credential`, `keepveil_http_request`).
    Mcp,
}

#[derive(Subcommand)]
enum SecretCmd {
    /// List API credentials exposed to AI agents (metadata only, zero secrets).
    List {
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum LeaseCmd {
    /// Revoke an active lease by ID.
    Revoke { lease_id: String },
}

fn creds(cli: &Cli, confirm: bool) -> Result<Credentials> {
    let keyfile = match &cli.keyfile {
        Some(p) => Some(std::fs::read(p).with_context(|| format!("reading key file {}", p.display()))?),
        None => None,
    };
    let password = match &cli.password {
        Some(p) => Some(p.clone()),
        None if keyfile.is_some() && !confirm => None,
        None => {
            let p = rpassword::prompt_password("Master password: ")?;
            if confirm {
                let again = rpassword::prompt_password("Confirm master password: ")?;
                if p != again {
                    bail!("passwords do not match");
                }
            }
            Some(p)
        }
    };
    Ok(Credentials { password, keyfile })
}

fn open(path: &Path, c: &Credentials) -> Result<Vault> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Vault::open(&bytes, c).map_err(|e| anyhow!("{e}"))
}

fn save(path: &Path, v: &mut Vault, c: &Credentials) -> Result<()> {
    let bytes = v.save(c).map_err(|e| anyhow!("{e}"))?;
    atomic_write(path, &bytes).with_context(|| format!("writing {}", path.display()))
}

fn find(v: &Vault, query: &str) -> Result<Item> {
    if let Ok(id) = uuid::Uuid::parse_str(query) {
        if let Some(i) = v.item(id) {
            return Ok(i);
        }
    }
    let q = query.to_lowercase();
    let mut hits: Vec<Item> = v.items().into_iter().filter(|i| !i.deleted && i.title.to_lowercase() == q).collect();
    if hits.is_empty() {
        hits = v.items().into_iter().filter(|i| !i.deleted && i.title.to_lowercase().contains(&q)).collect();
    }
    match hits.len() {
        0 => bail!("no item matches '{query}'"),
        1 => Ok(hits.remove(0)),
        n => bail!("{n} items match '{query}'; use the id: {}", hits.iter().map(|i| format!("{} ({})", i.title, i.id)).collect::<Vec<_>>().join(", ")),
    }
}

fn kind_label(k: ItemKind) -> &'static str {
    match k {
        ItemKind::Login => "login",
        ItemKind::Note => "note",
        ItemKind::Card => "card",
        ItemKind::Identity => "identity",
        ItemKind::Api => "api",
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match &cli.cmd {
        Cmd::Create { file, name } => {
            if file.exists() {
                bail!("{} already exists", file.display());
            }
            let c = creds(&cli, true)?;
            let mut v = Vault::create(name);
            save(file, &mut v, &c)?;
            println!("created {}", file.display());
        }
        Cmd::Ls { file, trash } => {
            let c = creds(&cli, false)?;
            let v = open(file, &c)?;
            let folders = v.folders();
            for i in v.items().iter().filter(|i| i.deleted == *trash) {
                let folder = i
                    .folder
                    .and_then(|f| folders.iter().find(|x| x.id == f))
                    .map(|f| format!(" [{}]", f.name))
                    .unwrap_or_default();
                println!(
                    "{}  {:<8} {:<30} {:<28} {}{}{}",
                    i.id,
                    kind_label(i.kind),
                    truncate(&i.title, 30),
                    truncate(&i.username, 28),
                    i.urls.first().map(String::as_str).unwrap_or(""),
                    folder,
                    if i.has_totp() { "  (totp)" } else { "" }
                );
            }
        }
        Cmd::Show { file, query } => {
            let c = creds(&cli, false)?;
            let v = open(file, &c)?;
            let i = find(&v, query)?;
            println!("id:        {}", i.id);
            println!("kind:      {}", kind_label(i.kind));
            println!("title:     {}", i.title);
            if !i.username.is_empty() {
                println!("username:  {}", i.username);
            }
            if !i.password.is_empty() {
                println!("password:  {}", i.password);
            }
            for u in &i.urls {
                println!("url:       {u}");
            }
            if i.has_totp() {
                match vault_core::totp::generate(i.totp.as_deref().unwrap(), std::time::SystemTime::now()) {
                    Ok(code) => println!("totp:      {} ({}s left)", code.code, code.remaining),
                    Err(e) => println!("totp:      <error: {e}>"),
                }
            }
            for f in &i.fields {
                println!("{:<10} {}", format!("{}:", f.name), if f.protected { format!("{} (protected)", f.value) } else { f.value.clone() });
            }
            if !i.notes.is_empty() {
                println!("notes:\n{}", i.notes);
            }
            println!("created:   {}", i.created);
            println!("modified:  {}", i.modified);
            if i.deleted {
                println!("(in recycle bin)");
            }
        }
        Cmd::Add { file, title, username, item_password, url, totp, folder } => {
            let c = creds(&cli, false)?;
            let mut v = open(file, &c)?;
            let mut item = Item::new(ItemKind::Login, title);
            item.username = username.clone();
            item.password = item_password.clone();
            item.urls = url.clone();
            if let Some(t) = totp {
                item.totp = Some(vault_core::totp::normalize_to_uri(t, title).map_err(|e| anyhow!("{e}"))?);
            }
            if let Some(name) = folder {
                let existing = v.folders().into_iter().find(|f| f.name == *name && f.parent.is_none());
                let f = match existing {
                    Some(f) => f,
                    None => v.upsert_folder(vault_core::Folder::new(name)).map_err(|e| anyhow!("{e}"))?,
                };
                item.folder = Some(f.id);
            }
            let saved = v.upsert_item(item).map_err(|e| anyhow!("{e}"))?;
            save(file, &mut v, &c)?;
            println!("added {} ({})", saved.title, saved.id);
        }
        Cmd::ImportBitwarden { file, export, import_password, dry_run } => {
            let text = std::fs::read_to_string(export).with_context(|| format!("reading {}", export.display()))?;
            let is_csv = export.extension().is_some_and(|e| e.eq_ignore_ascii_case("csv")) || text.trim_start().starts_with("folder,");
            let src = if is_csv {
                BitwardenSource::Csv(text)
            } else if import::is_encrypted_json(&text) {
                let pw = match import_password {
                    Some(p) => p.clone(),
                    None => rpassword::prompt_password("Export file password: ")?,
                };
                BitwardenSource::EncryptedJson { json: text, password: pw }
            } else {
                BitwardenSource::Json(text)
            };
            let r = import::bitwarden(src).map_err(|e| anyhow!("{e}"))?;
            println!("parsed {} items, {} folders", r.items.len(), r.folders.len());
            for s in &r.skipped {
                println!("  note: {s}");
            }
            if *dry_run {
                return Ok(());
            }
            let c = creds(&cli, !file.exists())?;
            let mut v = if file.exists() { open(file, &c)? } else { Vault::create("Keepveil") };
            let n = import::apply(&mut v, &r).map_err(|e| anyhow!("{e}"))?;
            save(file, &mut v, &c)?;
            println!("imported {n} items into {}", file.display());
        }
        Cmd::Totp { file, query } => {
            let c = creds(&cli, false)?;
            let v = open(file, &c)?;
            let i = find(&v, query)?;
            let t = i.totp.as_deref().ok_or_else(|| anyhow!("'{}' has no TOTP", i.title))?;
            let code = vault_core::totp::generate(t, std::time::SystemTime::now()).map_err(|e| anyhow!("{e}"))?;
            println!("{} ({}s left)", code.code, code.remaining);
        }
        Cmd::Merge { file, other, other_password } => {
            let c = creds(&cli, false)?;
            let mut v = open(file, &c)?;
            let oc = match other_password {
                Some(p) => Credentials { password: Some(p.clone()), keyfile: c.keyfile.clone() },
                None => c.clone(),
            };
            let o = open(other, &oc)?;
            let r = v.merge_from(&o);
            println!("added {}, updated {}, deleted {}, conflicts resolved {}", r.added, r.updated, r.deleted, r.conflicts_resolved);
            if !r.is_empty() {
                save(file, &mut v, &c)?;
            }
        }
        Cmd::CloudFolders => {
            for f in vault_core::sync::detect_cloud_folders() {
                println!("{:?}\t{}", f.provider, f.path.display());
            }
        }
        Cmd::WebdavTest { url, user, pass } => {
            let rt = tokio::runtime::Runtime::new()?;
            rt.block_on(async {
                let client = vault_core::sync::WebDavClient::new(url, user, pass).map_err(|e| anyhow!("{e}"))?;
                client.test_connection().await.map_err(|e| anyhow!("{e}"))?;
                println!("ok: {url} accepted the credentials");
                Ok::<(), anyhow::Error>(())
            })?;
        }
        Cmd::Secret { cmd } => match cmd {
            SecretCmd::List { json: as_json } => {
                let resp = agent_rpc(json!({ "op": "list_secrets", "clientName": "keepveil-cli" }))?;
                if *as_json {
                    println!("{}", serde_json::to_string_pretty(&resp["secrets"])?);
                } else {
                    let list = resp["secrets"].as_array().cloned().unwrap_or_default();
                    if list.is_empty() {
                        println!("No AI-exposed API credentials found. Mark an API item as agentExposed in Keepveil.");
                    } else {
                        for item in list {
                            let slug = item["slug"].as_str().unwrap_or("");
                            let title = item["title"].as_str().unwrap_or("");
                            let auth = item["authType"].as_str().unwrap_or("bearer");
                            let env_var = item["envVar"].as_str().unwrap_or("");
                            let base_env = item["baseUrlEnvVar"].as_str().unwrap_or("");
                            let proxy_url = item["proxyUrl"].as_str().unwrap_or("");
                            println!("{slug:<16} {title:<24} auth={auth:<7} env={env_var} base={base_env} proxy={proxy_url}");
                            if let Some(pubs) = item["publicFields"].as_array() {
                                for pf in pubs {
                                    println!(
                                        "  public: {}={}",
                                        pf["name"].as_str().unwrap_or(""),
                                        pf["value"].as_str().unwrap_or("")
                                    );
                                }
                            }
                            if let Some(secs) = item["secretFieldNames"].as_array() {
                                let names: Vec<&str> = secs.iter().filter_map(Value::as_str).collect();
                                if !names.is_empty() {
                                    println!("  protected fields (blind): {}", names.join(", "));
                                }
                            }
                        }
                    }
                }
            }
        },
        Cmd::Run { use_slugs, label, config, ttl, proxy, command } => {
            let manifest = load_manifest(config.as_deref())?;
            let slugs = if !use_slugs.is_empty() {
                use_slugs.clone()
            } else if let Some(ref m) = manifest {
                m.use_slugs.clone()
            } else {
                bail!("no `--use` slugs provided and no `.keepveil.toml` found");
            };
            if slugs.is_empty() {
                bail!("at least one API credential slug is required");
            }
            let effective_label = label.clone().unwrap_or_else(|| {
                command.first().and_then(|s| Path::new(s).file_name()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "cli".into())
            });
            let resp = agent_rpc(json!({
                "op": "create_lease",
                "label": effective_label,
                "slugs": slugs,
                "ttlSeconds": ttl,
            }))?;
            let lease = &resp["lease"];
            let lease_id = lease["leaseId"].as_str().unwrap_or("").to_string();
            let mut env_map = build_lease_env_map(lease, manifest.as_ref())?;

            if *proxy {
                if let Some(proxy_url) = lease["proxyBaseUrl"].as_str() {
                    env_map.insert("HTTP_PROXY".into(), proxy_url.to_string());
                    env_map.insert("HTTPS_PROXY".into(), proxy_url.to_string());
                    env_map.insert("http_proxy".into(), proxy_url.to_string());
                    env_map.insert("https_proxy".into(), proxy_url.to_string());
                }
                if let Some(bundle) = resp["caBundlePath"].as_str() {
                    env_map.insert("SSL_CERT_FILE".into(), bundle.to_string());
                    env_map.insert("REQUESTS_CA_BUNDLE".into(), bundle.to_string());
                    env_map.insert("CURL_CA_BUNDLE".into(), bundle.to_string());
                }
                if let Some(ca_cert) = resp["caCertPath"].as_str() {
                    env_map.insert("NODE_EXTRA_CA_CERTS".into(), ca_cert.to_string());
                }
            }

            let status = std::process::Command::new(&command[0])
                .args(&command[1..])
                .envs(&env_map)
                .status()
                .with_context(|| format!("spawning {}", command[0]))?;

            let _ = agent_rpc(json!({ "op": "revoke_lease", "leaseId": lease_id }));

            if !status.success() {
                std::process::exit(status.code().unwrap_or(1));
            }
        }
        Cmd::EnvFile { use_slugs, format, out, ttl, label } => {
            let effective_label = label.clone().unwrap_or_else(|| "env-file".to_string());
            let resp = agent_rpc(json!({
                "op": "create_lease",
                "label": effective_label,
                "slugs": use_slugs,
                "ttlSeconds": ttl,
            }))?;
            let lease = &resp["lease"];
            let rendered = format_env_output(lease, format)?;
            match out {
                Some(path) => {
                    std::fs::write(path, rendered.as_bytes())
                        .with_context(|| format!("writing {}", path.display()))?;
                    eprintln!("wrote zero-plaintext env file to {}", path.display());
                }
                None => print!("{rendered}"),
            }
        }
        Cmd::Lease { cmd } => match cmd {
            LeaseCmd::Revoke { lease_id } => {
                let resp = agent_rpc(json!({ "op": "revoke_lease", "leaseId": lease_id }))?;
                let revoked = resp["revoked"].as_bool().unwrap_or(false);
                println!("{}", if revoked { "revoked" } else { "lease not found" });
            }
        },
        Cmd::RequestCredential {
            title,
            slug,
            base_url,
            allowed_hosts,
            auth_type,
            auth_param,
            env_var,
            base_url_env_var,
            public_fields,
            notes,
            reason,
            client_name,
            json: as_json,
        } => {
            let pf_json: Vec<Value> = public_fields
                .iter()
                .filter_map(|raw| {
                    let (name, val) = match raw.split_once('=') {
                        Some((n, v)) => (n.trim(), v.trim()),
                        None => (raw.trim(), ""),
                    };
                    if name.is_empty() {
                        None
                    } else {
                        Some(json!({ "name": name, "value": val, "placeholder": "" }))
                    }
                })
                .collect();
            let mut req = json!({
                "op": "request_credential",
                "clientName": client_name,
                "reason": reason,
                "title": title,
                "slug": slug,
                "baseUrl": base_url,
                "authType": auth_type,
                "authParam": auth_param,
                "publicFields": pf_json,
                "notes": notes,
            });
            if !allowed_hosts.is_empty() {
                req["allowedHosts"] = json!(allowed_hosts);
            }
            if let Some(ev) = env_var {
                req["envVar"] = json!(ev);
            }
            if let Some(bev) = base_url_env_var {
                req["baseUrlEnvVar"] = json!(bev);
            }
            let resp = agent_rpc(req)?;
            if *as_json {
                println!("{}", serde_json::to_string_pretty(&resp)?);
            } else {
                let s = &resp["secret"];
                println!(
                    "{} ({}) proxy={} env={} base={}",
                    s["slug"].as_str().unwrap_or(""),
                    if resp["alreadyExists"].as_bool() == Some(true) { "existing" } else { "created" },
                    s["proxyUrl"].as_str().unwrap_or(""),
                    s["envVar"].as_str().unwrap_or(""),
                    s["baseUrlEnvVar"].as_str().unwrap_or(""),
                );
            }
        }
        Cmd::Http { slug, path, method, queries, headers, body } => {
            let mut q_map = serde_json::Map::new();
            for q in queries {
                if let Some((k, v)) = q.split_once('=') {
                    q_map.insert(k.to_string(), Value::String(v.to_string()));
                }
            }
            let mut h_map = serde_json::Map::new();
            for h in headers {
                if let Some((k, v)) = h.split_once(':') {
                    h_map.insert(k.trim().to_string(), Value::String(v.trim().to_string()));
                }
            }
            let resp = agent_rpc(json!({
                "op": "http_request",
                "slug": slug,
                "method": method,
                "path": path,
                "query": q_map,
                "headers": h_map,
                "body": body,
                "label": "cli-http",
            }))?;
            eprintln!("HTTP {}", resp["status"].as_u64().unwrap_or(0));
            println!("{}", resp["body"].as_str().unwrap_or(""));
        }
        Cmd::Mcp => {
            run_mcp_server()?;
        }
    }
    Ok(())
}

fn run_mcp_server() -> Result<()> {
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle_mcp_message(&line, &agent_rpc) {
            writeln!(out, "{}", serde_json::to_string(&resp)?)?;
            out.flush()?;
        }
    }
    Ok(())
}

fn mcp_tools_schema() -> Value {
    json!([
        {
            "name": "keepveil_list_secrets",
            "description": "List AI-exposed API credentials in the unlocked Keepveil vault (non-secret metadata, env var names, public fields, and local blind proxy URLs). Never returns secret values.",
            "inputSchema": {
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }
        },
        {
            "name": "keepveil_request_credential",
            "description": "Ask the user via a Keepveil desktop dialog to save and expose a new API credential. Pre-fills slug, baseUrl, allowedHosts, authType, authParam, envVar, and optional publicFields; the user inspects allowedHosts and enters the secret directly in Keepveil without the secret ever entering the LLM context.",
            "inputSchema": {
                "type": "object",
                "required": ["title", "slug", "baseUrl"],
                "properties": {
                    "title": { "type": "string", "description": "Human-readable title, e.g. 'Example API'" },
                    "slug": { "type": "string", "description": "Short lowercase identifier, e.g. 'example'" },
                    "baseUrl": { "type": "string", "description": "Upstream API base URL, e.g. 'https://api.example.com'" },
                    "allowedHosts": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Explicit host allowlist; defaults to baseUrl host"
                    },
                    "allowedMethods": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional HTTP method allowlist (e.g. ['GET', 'POST'])"
                    },
                    "writePolicy": {
                        "type": "string",
                        "enum": ["allow", "ask", "deny"],
                        "description": "Policy for mutating HTTP methods (POST/PUT/PATCH/DELETE)"
                    },
                    "authType": {
                        "type": "string",
                        "enum": ["bearer", "header", "query", "phantom", "basic", "token_exchange"],
                        "description": "How Keepveil injects the secret upstream"
                    },
                    "authParam": { "type": "string", "description": "Header name (header), query parameter (query), or username (basic)" },
                    "tokenUrl": { "type": "string", "description": "Token endpoint URL when authType is 'token_exchange'" },
                    "tokenBodyTemplate": { "type": "string", "description": "Optional request body template with {{secret}} / {{FIELD}} placeholders" },
                    "tokenJsonPath": { "type": "string", "description": "JSON dotted path to the token (default 'access_token')" },
                    "tokenExpiryPath": { "type": "string", "description": "JSON dotted path to expiry seconds (default 'expires_in')" },
                    "envVar": { "type": "string", "description": "Env var name for the phantom token" },
                    "baseUrlEnvVar": { "type": "string", "description": "Env var name for the local proxy base URL" },
                    "publicFields": {
                        "type": "array",
                        "description": "Optional non-secret metadata fields for the user to fill",
                        "items": {
                            "type": "object",
                            "required": ["name"],
                            "properties": {
                                "name": { "type": "string" },
                                "value": { "type": "string" },
                                "placeholder": { "type": "string" }
                            }
                        }
                    },
                    "notes": { "type": "string" },
                    "reason": { "type": "string", "description": "Why the agent is requesting this credential" }
                },
                "additionalProperties": false
            }
        },
        {
            "name": "keepveil_http_request",
            "description": "Execute an HTTP request through Keepveil's local blind reverse proxy for an exposed API credential slug. Secrets are injected upstream and scrubbed from the response.",
            "inputSchema": {
                "type": "object",
                "required": ["slug"],
                "properties": {
                    "slug": { "type": "string", "description": "Credential slug, e.g. 'github' or 'steam'" },
                    "method": { "type": "string", "description": "HTTP method (default GET)" },
                    "path": { "type": "string", "description": "Request path relative to baseUrl, e.g. '/user'" },
                    "query": {
                        "type": "object",
                        "additionalProperties": { "type": "string" },
                        "description": "Query parameters (do NOT pass secrets; Keepveil injects credentials)"
                    },
                    "headers": {
                        "type": "object",
                        "additionalProperties": { "type": "string" }
                    },
                    "body": { "type": "string" }
                },
                "additionalProperties": false
            }
        }
    ])
}

fn handle_mcp_message(raw: &str, rpc: &dyn Fn(Value) -> Result<Value>) -> Option<Value> {
    let msg: Value = match serde_json::from_str(raw) {
        Ok(v) => v,
        Err(e) => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": { "code": -32700, "message": format!("parse error: {e}") }
            }));
        }
    };

    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications without `id` expect no response.
    let id = match id {
        Some(id) if !id.is_null() => id,
        _ => return None,
    };

    let res = match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": { "name": "keepveil", "version": env!("CARGO_PKG_VERSION") }
            }
        }),
        "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": mcp_tools_schema() }
        }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let tool_out = dispatch_mcp_tool(name, args, rpc);
            match tool_out {
                Ok(val) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&val).unwrap_or_default() }],
                        "isError": false
                    }
                }),
                Err(e) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": e.to_string() }],
                        "isError": true
                    }
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("method not found: {other}") }
        }),
    };
    Some(res)
}

fn dispatch_mcp_tool(name: &str, mut args: Value, rpc: &dyn Fn(Value) -> Result<Value>) -> Result<Value> {
    match name {
        "keepveil_list_secrets" => rpc(json!({ "op": "list_secrets" })),
        "keepveil_request_credential" => {
            if !args.is_object() {
                bail!("arguments must be an object");
            }
            args["op"] = json!("request_credential");
            if args.get("clientName").is_none() {
                args["clientName"] = json!("MCP Agent");
            }
            rpc(args)
        }
        "keepveil_http_request" => {
            if !args.is_object() {
                bail!("arguments must be an object");
            }
            args["op"] = json!("http_request");
            if args.get("label").is_none() {
                args["label"] = json!("mcp-http");
            }
            rpc(args)
        }
        _ => bail!("unknown tool '{name}'"),
    }
}

fn agent_rpc(req: Value) -> Result<Value> {
    let rt = tokio::runtime::Runtime::new()?;
    rt.block_on(async move {
        let name = vault_ipc::agent_socket_name().context("resolving Keepveil agent socket")?;
        let conn = Stream::connect(name).await.context(
            "cannot connect to Keepveil desktop app (is Keepveil running and unlocked?)",
        )?;
        let (mut rx, mut tx) = conn.split();
        vault_ipc::write_frame(&mut tx, req.to_string().as_bytes()).await?;
        let Some(frame) = vault_ipc::read_frame(&mut rx).await? else {
            bail!("Keepveil closed the IPC connection without a response");
        };
        let resp: Value = serde_json::from_slice(&frame)?;
        if resp.get("ok").and_then(Value::as_bool) != Some(true) {
            let code = resp.get("code").and_then(Value::as_str).unwrap_or("error");
            let msg = resp.get("message").and_then(Value::as_str).unwrap_or("request failed");
            bail!("{code}: {msg}");
        }
        Ok(resp)
    })
}

#[derive(Debug, Default, PartialEq, Eq)]
struct KeepveilManifest {
    use_slugs: Vec<String>,
    env: BTreeMap<String, String>,
}

fn load_manifest(explicit: Option<&Path>) -> Result<Option<KeepveilManifest>> {
    let path = match explicit {
        Some(p) => {
            if !p.exists() {
                bail!("manifest not found: {}", p.display());
            }
            p.to_path_buf()
        }
        None => {
            let p = PathBuf::from(".keepveil.toml");
            if !p.exists() {
                return Ok(None);
            }
            p
        }
    };
    let text = std::fs::read_to_string(&path)
        .with_context(|| format!("reading {}", path.display()))?;
    Ok(Some(parse_manifest(&text)?))
}

fn parse_manifest(text: &str) -> Result<KeepveilManifest> {
    let mut out = KeepveilManifest::default();
    let mut in_env = false;

    for raw_line in text.lines() {
        let line = raw_line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            let section = line[1..line.len() - 1].trim();
            in_env = section == "env";
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if !in_env && key == "use" {
            let inner = val.trim_start_matches('[').trim_end_matches(']');
            for part in inner.split(',') {
                let s = unquote(part.trim());
                if !s.is_empty() {
                    out.use_slugs.push(s);
                }
            }
        } else if in_env && !key.is_empty() {
            out.env.insert(key.to_string(), unquote(val));
        }
    }
    Ok(out)
}

fn unquote(s: &str) -> String {
    let t = s.trim();
    if t.len() >= 2
        && ((t.starts_with('"') && t.ends_with('"')) || (t.starts_with('\'') && t.ends_with('\'')))
    {
        t[1..t.len() - 1].to_string()
    } else {
        t.to_string()
    }
}

fn build_lease_env_map(lease: &Value, manifest: Option<&KeepveilManifest>) -> Result<BTreeMap<String, String>> {
    let mut map = BTreeMap::new();
    if let Some(arr) = lease["env"].as_array() {
        for item in arr {
            if let (Some(k), Some(v)) = (item["key"].as_str(), item["value"].as_str()) {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    if let Some(id) = lease["leaseId"].as_str() {
        map.insert("KEEPVEIL_LEASE_ID".into(), id.to_string());
    }
    if let Some(url) = lease["proxyBaseUrl"].as_str() {
        map.insert("KEEPVEIL_PROXY_URL".into(), url.to_string());
    }

    if let Some(m) = manifest {
        for (env_key, spec) in &m.env {
            let resolved = if let Some(rest) = spec.strip_prefix("keepveil://") {
                if let Some(slug) = rest.strip_suffix(":proxy") {
                    lease["slugProxyUrls"][slug]
                        .as_str()
                        .ok_or_else(|| anyhow!("manifest references unknown proxy slug '{slug}'"))?
                        .to_string()
                } else {
                    lease["fieldValues"][rest]
                        .as_str()
                        .ok_or_else(|| anyhow!("manifest references unknown credential field '{rest}'"))?
                        .to_string()
                }
            } else {
                spec.clone()
            };
            map.insert(env_key.clone(), resolved);
        }
    }
    Ok(map)
}

fn format_env_output(lease: &Value, format: &str) -> Result<String> {
    let map = build_lease_env_map(lease, None)?;
    match format.trim().to_ascii_lowercase().as_str() {
        "dotenv" | "env" => {
            let mut out = String::new();
            for (k, v) in map {
                if v.chars().any(|c| c.is_whitespace() || c == '#' || c == '"' || c == '\'') {
                    let escaped = v.replace('\\', "\\\\").replace('"', "\\\"");
                    out.push_str(&format!("{k}=\"{escaped}\"\n"));
                } else {
                    out.push_str(&format!("{k}={v}\n"));
                }
            }
            Ok(out)
        }
        "json" => {
            let payload = json!({
                "leaseId": lease["leaseId"],
                "expiresAt": lease["expiresAt"],
                "proxyBaseUrl": lease["proxyBaseUrl"],
                "env": map,
            });
            Ok(format!("{}\n", serde_json::to_string_pretty(&payload)?))
        }
        other => bail!("unsupported format '{other}' (expected dotenv or json)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keepveil_toml_manifest() {
        let raw = r#"
use = ["github", "steam"] # comment

[env]
GH_TOKEN = "keepveil://github/secret"
GH_BASE = "keepveil://github:proxy"
STEAM_ID = "keepveil://steam/STEAM_ID"
"#;
        let m = parse_manifest(raw).unwrap();
        assert_eq!(m.use_slugs, vec!["github", "steam"]);
        assert_eq!(m.env.get("GH_TOKEN").unwrap(), "keepveil://github/secret");
        assert_eq!(m.env.get("GH_BASE").unwrap(), "keepveil://github:proxy");
        assert_eq!(m.env.get("STEAM_ID").unwrap(), "keepveil://steam/STEAM_ID");
    }

    #[test]
    fn formats_dotenv_and_json_without_plaintext() {
        let lease = json!({
            "leaseId": "00000000-0000-0000-0000-000000000001",
            "expiresAt": "2026-12-04T12:00:00Z",
            "proxyBaseUrl": "http://127.0.0.1:17443",
            "env": [
                { "key": "GITHUB_TOKEN", "value": "kvp_fake_token_1234", "isPhantom": true },
                { "key": "GITHUB_API_URL", "value": "http://127.0.0.1:17443/p/github", "isPhantom": false }
            ],
            "slugProxyUrls": { "github": "http://127.0.0.1:17443/p/github" },
            "fieldValues": { "github/secret": "kvp_fake_token_1234" }
        });

        let dotenv = format_env_output(&lease, "dotenv").unwrap();
        assert!(dotenv.contains("GITHUB_TOKEN=kvp_fake_token_1234\n"));
        assert!(dotenv.contains("GITHUB_API_URL=http://127.0.0.1:17443/p/github\n"));

        let as_json = format_env_output(&lease, "json").unwrap();
        let parsed: Value = serde_json::from_str(&as_json).unwrap();
        assert_eq!(parsed["env"]["GITHUB_TOKEN"], "kvp_fake_token_1234");
    }

    #[test]
    fn mcp_initialize_and_tools_list_have_no_secret_input() {
        let noop = |_req: Value| -> Result<Value> { Ok(json!({ "ok": true })) };

        let init = handle_mcp_message(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
            &noop,
        )
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "keepveil");

        assert!(handle_mcp_message(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            &noop,
        )
        .is_none());

        let list = handle_mcp_message(
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            &noop,
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 3);
        let req_tool = tools
            .iter()
            .find(|t| t["name"] == "keepveil_request_credential")
            .unwrap();
        assert!(req_tool["inputSchema"]["properties"].get("secret").is_none());
    }

    #[test]
    fn mcp_tool_call_forwards_to_rpc() {
        let mock_rpc = |req: Value| -> Result<Value> {
            assert_eq!(req["op"], "request_credential");
            assert_eq!(req["slug"], "steam");
            Ok(json!({ "ok": true, "secret": { "slug": "steam" } }))
        };
        let resp = handle_mcp_message(
            r#"{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"keepveil_request_credential","arguments":{"title":"Steam","slug":"steam","baseUrl":"https://api.steampowered.com"}}}"#,
            &mock_rpc,
        )
        .unwrap();
        assert_eq!(resp["result"]["isError"], false);
        assert!(resp["result"]["content"][0]["text"].as_str().unwrap().contains("steam"));
    }
}

fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        s.chars().take(n - 1).collect::<String>() + "…"
    }
}
