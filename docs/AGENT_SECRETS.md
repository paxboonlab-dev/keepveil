# Keepveil AI Agent Secrets & Blind Reverse Proxy (Phase 1)

Keepveil evolves from a local-first password manager into a local-first credential hub for both humans and AI agents. Real API keys, tokens, and secrets stay encrypted inside the KDBX 4 vault and in the unlocked desktop process's memory—AI agents and generated scripts never see raw secret values.

---

## 1. Motivation & Threat Model

Traditional secret managers (`1Password op run`, `.env` loaders) inject real credentials directly into child process environment variables or temporary files. When an AI coding agent runs inside or alongside that process:

1. **LLM Context Leakage**: Running `printenv`, `cat .env`, or verbose HTTP debugging (`curl -v`) pulls plaintext secrets straight into the model's context window and session transcripts.
2. **Prompt Injection Exfiltration**: Malicious content in fetched web pages, dependencies, or issues can instruct an agent to transmit environment secrets to an attacker-controlled webhook.
3. **Cross-Machine Drift**: Storing ad-hoc `.env` files across project folders breaks portability when switching computers.

### Core Principle: Blind Injection

- **Secrets remain in Keepveil**: Encrypted at rest in KDBX 4 (synced via iCloud/Dropbox/OneDrive/WebDAV) and held only in the unlocked Keepveil desktop app memory.
- **Phantom Tokens (`kvp_...`)**: Agents and scripts only receive revocable, lease-scoped placeholder tokens (`kvp_<random>`) plus a local reverse proxy endpoint (`http://127.0.0.1:17443/p/<slug>`).
- **Least-Privilege Opt-in**: Login passwords, cards, notes, and identities are never exposed to agents. Only `api` items with `agentExposed = true` can be listed or leased.
- **Response & Echo Scrubbing**: If an upstream service echoes a secret back (raw, URL-encoded, or Base64), the proxy scrubs it to `[REDACTED]` before returning the response.

---

## 2. Data Model & KDBX 4 Compatibility

Phase 1 introduces `ItemKind::Api` (`_keepveil_kind = api`), stored entirely using standard KDBX 4 custom fields so existing KeePassXC / Strongbox / KeePassium / Keepveil Mobile sync works unchanged:

| Field Name | Protected | Description |
|---|---|---|
| `slug` | `false` | Stable identifier across machines (e.g. `github`, `steam`) |
| `baseUrl` | `false` | Upstream API base URL (e.g. `https://api.github.com`) |
| `allowedHosts` | `false` | Comma-separated host allowlist (defaults to host of `baseUrl`) |
| `authType` | `false` | `bearer` \| `header` \| `query` \| `phantom` (default `bearer`) |
| `authParam` | `false` | Header name (for `header`) or query param name (for `query`, e.g. `key`) |
| `envVar` | `false` | Primary secret env var name (defaults to `<SLUG_UPPER>_API_KEY`) |
| `baseUrlEnvVar` | `false` | Proxy base URL env var name (defaults to `<SLUG_UPPER>_BASE_URL`) |
| `agentExposed` | `false` | `"true"` or `"false"` (defaults to `"false"`) |
| `secret` | `true` | Primary API key / token |

Any extra custom fields on the item are classified by their `protected` flag:
- `protected: false` (e.g. Steam's `STEAM_ID`) -> **Public metadata**, readable by AI via `keepveil-cli secret list` and injected as-is into `keepveil-cli run`.
- `protected: true` -> **Extra secret**, bound to a separate `kvp_...` phantom token and scrubbed from responses.

---

## 3. Architecture

```text
+-------------------------------------------------------------------+
|                        Keepveil Desktop App                       |
|                                                                   |
|  Unlocked KDBX4 Vault <---> AgentBroker (Leases + AuditLog)       |
|                                  ^                     ^          |
|                                  |                     |          |
|         Agent IPC (0600 socket) -+                     |          |
|         keepveil-agent.sock                            |          |
|         (metadata & leases only;                       |          |
|          never returns raw secrets)                    |          |
|                                                        v          |
|                              Stealth Reverse Proxy (127.0.0.1:17443)
+-------------------------------------------------------------------+
         ^                                               |
         | IPC (secret list / create_lease / revoke)     | HTTPS (real key injected)
         v                                               v
+------------------+                           +--------------------+
|   keepveil-cli   | --(kvp_... + proxy URL)-> |  Upstream API      |
|  (run / env-file)|                           |  api.github.com    |
+------------------+                           |  api.steampowered  |
                                               +--------------------+
```

### Stealth & Security Guarantees

- **Dedicated Agent IPC Socket**: `keepveil-agent.sock` (Unix, `0600` permissions) or `\\.\pipe\keepveil-agent-<domain>.<user>` (Windows). Never exposes raw secrets over IPC.
- **Stealth Reverse Proxy**:
  - Listens only on `127.0.0.1:<port>` (default `17443`), zero CA certificates required.
  - Does **not** add `Via`, `X-Forwarded-For`, or `Forwarded` headers.
  - Preserves caller `User-Agent` verbatim and inherits system upstream proxies via `reqwest`.
  - Disables automatic redirects (`redirect::Policy::none()`) so a `301`/`302` never leaks injected credentials to third-party hosts.
- **Auto-Lock Integration**: Locking the Keepveil desktop vault immediately revokes all active agent leases (`AgentBroker::revoke_all()`).

---

## 4. Dual Injection Semantics

Requests arrive at `http://127.0.0.1:17443/p/<slug>/<rest>?<query>`:

1. **Phantom Token Replacement**:
   - Any `kvp_...` token found in request headers, query parameters, or UTF-8 request body is validated against active leases.
   - Cross-slug exfiltration is blocked (`403 Forbidden` + `Blocked` audit event): a `github` phantom token sent to `/p/steam/...` is immediately rejected.
   - Valid phantom tokens are swapped to their bound secret values right before forwarding to `allowedHosts`.
2. **Declarative Auto-Injection (`X-Keepveil-Lease`)**:
   - When a caller authenticates with `X-Keepveil-Lease: <leaseId>` and omits a phantom token in the request, the proxy injects the primary secret according to `authType`:
     - `bearer`: `Authorization: Bearer <secret>`
     - `header`: `<authParam>: <secret>`
     - `query`: sets query parameter `<authParam>=<secret>`
     - `phantom`: no automatic injection (explicit phantom replacement only).

---

## 5. CLI Workflow (GitHub & Steam Examples)

1. **Discover available credentials (AI-safe, zero secrets)**:
   ```bash
   keepveil-cli secret list
   keepveil-cli secret list --json
   ```
2. **Run a GitHub script (Header / Bearer auth)**:
   - Keepveil item: `slug = github`, `baseUrl = https://api.github.com`, `authType = bearer`, `envVar = GITHUB_TOKEN`, `baseUrlEnvVar = GITHUB_API_URL`.
   ```bash
   keepveil-cli run --use github -- python3 check_github.py
   ```
   Inside `check_github.py`, `GITHUB_TOKEN` is `kvp_...` and `GITHUB_API_URL` is `http://127.0.0.1:17443/p/github`.
3. **Run a Steam script (Query auth + public `STEAM_ID`)**:
   - Keepveil item: `slug = steam`, `baseUrl = https://api.steampowered.com`, `authType = query`, `authParam = key`, `envVar = STEAM_API_KEY`, `baseUrlEnvVar = STEAM_API_URL`, plus public custom field `STEAM_ID = 76561198...`.
   ```bash
   keepveil-cli run --use steam -- python3 check_steam.py
   ```
   When the script requests `$STEAM_API_URL/IPlayerService/GetOwnedGames/v1/?key=$STEAM_API_KEY&steamid=$STEAM_ID`, Keepveil replaces `kvp_...` with the real Steam key upstream and masks query values (`?key=***&steamid=***`) in the audit log.
4. **Generate zero-plaintext config files (`.env` / `.json`)**:
   ```bash
   keepveil-cli env-file --use github,steam --out .env
   keepveil-cli env-file --use github --format json
   ```
5. **Project manifest (`.keepveil.toml`)**:
   ```toml
   use = ["github", "steam"]

   [env]
   GH_TOKEN = "keepveil://github/secret"
   GH_BASE = "keepveil://github:proxy"
   ```
   Then simply run `keepveil-cli run -- python3 script.py`.

---

## 6. Roadmap (Phase 2 & Phase 3)

- **Phase 2**:
  - Selective Forward HTTPS Proxy for hardcoded-host CLIs (`gh`, `curl`) without intercepting unrelated traffic.
  - `keepveil-cli mcp-run` for API-token / app-OAuth MCP servers + cross-machine OAuth 2.1 MCP directory sync across Claude Code, Cursor, Codex, and Antigravity.
  - Interactive desktop approval prompts for write methods (`POST`/`PUT`/`DELETE`) or high-sensitivity credentials.
- **Phase 3**:
  - Built-in Zero-Secret MCP Server (`list_credentials`, `http_request`).
  - Mobile biometric approval via Keepveil iOS/Android for high-risk desktop agent actions.
