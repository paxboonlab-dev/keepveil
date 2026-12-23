# Keepveil AI Agent Secrets & Blind Proxy

Keepveil is a local-first password manager and credential hub for both humans and AI agents. Real API keys, tokens, and secrets stay encrypted inside the KDBX 4 vault and in the unlocked desktop process's memory (zeroized on drop)—AI agents and generated scripts never see raw secret values.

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
- **Host, Method & Write Policy Enforcement**: Every proxied request checks `allowedHosts`, `allowedMethods`, and `writePolicy` (`allow` / `ask` / `deny`) before any secret substitution occurs.
- **Response & Echo Scrubbing**: Upstream responses are requested with `Accept-Encoding: identity` so compressed bodies cannot bypass redaction. Raw, URL-encoded, and Base64-encoded secret echoes (including dynamically exchanged tokens) are replaced with `[REDACTED]` in both buffered and streaming SSE responses.
- **Local Trust Boundary**: The Agent IPC socket (`keepveil-agent.sock` on Unix with `0600` permissions, or a per-user Windows named pipe) trusts same-user local processes to list metadata and request leases for `agentExposed = true` credentials; write protection relies on `allowedMethods` and `writePolicy` (`ask` / `deny`).

---

## 2. Data Model & KDBX 4 Compatibility

API credentials use `ItemKind::Api` (`_keepveil_kind = api`), stored entirely using standard KDBX 4 custom fields so existing KeePassXC / Strongbox / KeePassium / Keepveil Mobile sync works unchanged:

| Field Name | Protected | Description |
|---|---|---|
| `slug` | `false` | Stable identifier across machines (e.g. `github`, `steam`) |
| `baseUrl` | `false` | Upstream API base URL (e.g. `https://api.github.com`) |
| `allowedHosts` | `false` | Comma-separated host allowlist (defaults to host of `baseUrl`) |
| `allowedMethods` | `false` | Optional comma-separated HTTP method allowlist (empty = all) |
| `writePolicy` | `false` | Write-method policy: `allow` \| `ask` \| `deny` |
| `authType` | `false` | `bearer` \| `header` \| `query` \| `basic` \| `token_exchange` \| `phantom` (default `bearer`) |
| `authParam` | `false` | Header name (`header`/`token_exchange`), query param name (`query`), or username (`basic`) |
| `envVar` | `false` | Primary secret env var name (defaults to `<SLUG_UPPER>_API_KEY`) |
| `baseUrlEnvVar` | `false` | Proxy base URL env var name (defaults to `<SLUG_UPPER>_BASE_URL`) |
| `agentExposed` | `false` | `"true"` or `"false"` (defaults to `"false"`) |
| `secret` | `true` | Primary API key / token / client secret |
| `tokenUrl` | `false` | Token exchange endpoint URL (when `authType = token_exchange`) |
| `tokenBodyTemplate` | `false` | Optional request body template supporting `{{secret}}`, `{{username}}`, and custom fields |
| `tokenJsonPath` | `false` | Dotted JSON path for extracting the access token (default `access_token`) |
| `tokenExpiryPath` | `false` | Dotted JSON path for extracting TTL in seconds (default `expires_in`) |

Any extra custom fields on the item are classified by their `protected` flag:
- `protected: false` (e.g. Steam's `STEAM_ID`) -> **Public metadata**, readable by AI via `keepveil-cli secret list` and injected as-is into `keepveil-cli run`.
- `protected: true` -> **Extra secret**, bound to a separate `kvp_...` phantom token and scrubbed from responses.

---

## 3. Architecture

```text
+-------------------------------------------------------------------+
|                        Keepveil Desktop App                       |
|                                                                   |
|  Unlocked KDBX4 Vault <---> AgentBroker (Leases + AuditLog        |
|                                  + TokenCache + TempApprovals)    |
|                                  ^                     ^          |
|                                  |                     |          |
|         Agent IPC (0600 socket) -+                     |          |
|         keepveil-agent.sock                            |          |
|         (metadata, leases,                             |          |
|          http_request, request_credential;             v          |
|          never returns raw secrets)       Dual-Mode Blind Proxy   |
|                                           (127.0.0.1:17443)       |
|  Interactive Modals:                      - Stealth Reverse /p/   |
|  - Write-action approval (10m scope)      - Selective CONNECT     |
|  - New credential request (paste secret)    (ECDSA P-256 local CA)|
|  - Unlock-on-demand prompt                                        |
+-------------------------------------------------------------------+
         ^                                               |
         | IPC (list / lease / http / request)           | HTTPS (real key injected)
         v                                               v
+------------------+                           +--------------------+
|   keepveil-cli   | --(kvp_... + proxy URL)-> |  Upstream API      |
| (run / env-file /|                           |  api.github.com    |
|  http / mcp)     |                           |  api.steampowered  |
+------------------+                           +--------------------+
```

### Stealth & Security Guarantees

- **Dedicated Agent IPC Socket**: `keepveil-agent.sock` (Unix, `0600` permissions) or `\\.\pipe\keepveil-agent-<domain>.<user>` (Windows). Never exposes raw secrets over IPC.
- **Stealth Reverse Proxy** (`http://127.0.0.1:<port>/p/<slug>/...`):
  - Listens only on `127.0.0.1:<port>` (default `17443`), zero CA certificates required.
  - Does **not** add `Via`, `X-Forwarded-For`, or `Forwarded` headers.
  - Preserves caller `User-Agent` verbatim and forces upstream `Accept-Encoding: identity` so responses are scrubbed reliably.
  - Disables automatic redirects (`redirect::Policy::none()`) so a `301`/`302` never leaks injected credentials to third-party hosts.
- **Selective Forward HTTPS Proxy** (`CONNECT host:port`):
  - Uses a local ECDSA P-256 Root CA (`agent-ca.pem` / `agent-ca-bundle.pem`, with Mozilla root CAs fallback when system PEM paths are unavailable such as on Windows).
  - Intercepts **only** hosts covered by active leases; all other HTTPS traffic passes through as raw TCP untouched.
- **Interactive Write Approval & Scoped Temporary Grants**:
  - When `writePolicy = ask`, write methods (`POST`, `PUT`, `PATCH`, `DELETE`) pause before secret injection and open a desktop approval dialog showing a redacted body preview.
  - Users can approve once or grant a 10-minute scoped temporary approval keyed by `(slug, upstream_host, method)`.
- **Unlock-on-Demand**: If the vault is locked when an agent requests secrets or leases, the desktop app focuses and prompts the user to unlock (up to a configurable timeout).
- **Auto-Lock Integration**: Locking the Keepveil desktop vault immediately revokes all active agent leases (`AgentBroker::revoke_all()`), clears cached exchanged tokens, and drops temporary approvals.

---

## 4. Dual Injection & Auth Semantics

Requests arrive via either `http://127.0.0.1:17443/p/<slug>/<rest>?<query>` (reverse mode) or HTTPS `CONNECT` (forward mode):

1. **Phantom Token Replacement**:
   - Any `kvp_...` token found in request headers, query parameters, or UTF-8 request body is validated against active leases.
   - Cross-slug exfiltration is blocked (`403 Forbidden` + `Blocked` audit event): a `github` phantom token sent to `/p/steam/...` is immediately rejected.
   - Valid phantom tokens are swapped to their bound secret values right before forwarding to `allowedHosts`.
2. **Declarative Auto-Injection (`X-Keepveil-Lease`)**:
   - When a caller authenticates with `X-Keepveil-Lease: <leaseId>` and omits a phantom token in the request, the proxy injects the primary secret according to `authType`:
     - `bearer`: `Authorization: Bearer <secret>`
     - `header`: `<authParam>: <secret>`
     - `query`: sets query parameter `<authParam>=<secret>`
     - `basic`: `Authorization: Basic base64(<user>:<secret>)` (`authParam` overrides `username`)
     - `token_exchange`: exchanges credentials in-memory at `tokenUrl` (OAuth2 Client Credentials or `tokenBodyTemplate`), caches the short-lived token in memory, injects it, and adds it to the response scrubber
     - `phantom`: no automatic injection (explicit phantom replacement only).

---

## 5. CLI, MCP Server & One-Click Client Setup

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
3. **Run CLIs/SDKs with hardcoded hosts via selective HTTPS proxy**:
   ```bash
   keepveil-cli run --use github --proxy -- gh pr list
   ```
4. **Run a Steam script (Query auth + public `STEAM_ID`)**:
   - Keepveil item: `slug = steam`, `baseUrl = https://api.steampowered.com`, `authType = query`, `authParam = key`, `envVar = STEAM_API_KEY`, `baseUrlEnvVar = STEAM_API_URL`, plus public custom field `STEAM_ID = 76561198...`.
   ```bash
   keepveil-cli run --use steam -- python3 check_steam.py
   ```
5. **Send a single blind-proxied request or generate zero-plaintext `.env` / `.json` files**:
   ```bash
   keepveil-cli http github /user
   keepveil-cli env-file --use github,steam --out .env
   keepveil-cli env-file --use github --format json
   ```
6. **Project manifest (`.keepveil.toml`)**:
   ```toml
   use = ["github", "steam"]

   [env]
   GH_TOKEN = "keepveil://github/secret"
   GH_BASE = "keepveil://github:proxy"
   ```
   Then simply run `keepveil-cli run -- python3 script.py`.
7. **Built-in stdio MCP Server**:
   - `keepveil-cli mcp` exposes `keepveil_list_secrets`, `keepveil_request_credential`, and `keepveil_http_request`.
   - In desktop **Settings → AI Agents**, one-click setup configures MCP and installs the Keepveil skill for **Claude Code, Claude Desktop, Cursor, Windsurf, Codex, and Antigravity**.

---

## 6. Future Directions

- `keepveil-cli mcp-run` for wrapping external API-token / OAuth 2.1 MCP servers with cross-machine sync.
- Mobile biometric approval via Keepveil iOS/Android for high-risk desktop agent actions.
- Independent third-party security audit of the vault core and blind proxy.
