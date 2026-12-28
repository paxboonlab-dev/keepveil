# Keepveil

English | [简体中文](README.zh-CN.md)

**A local-first KDBX 4 password manager and AI Agent Credential Hub — keep your passwords off cloud servers and your API keys out of LLM context.**

[Download Releases](https://github.com/paxboonlab-dev/keepveil/releases) · [App Store (iOS & iPadOS)](https://apps.apple.com/app/id6850547500) · [AI Agent Secrets Guide](docs/AGENT_SECRETS.md) · [Architecture](docs/ARCHITECTURE.md) · [Security](SECURITY.md)

> **Status:** Personal open-source project that has not undergone an independent security audit. Use at your own risk and keep backups of your `.kdbx` vault file. Please report vulnerabilities privately; see [SECURITY.md](SECURITY.md).

| Light | Dark |
|---|---|
| ![](docs/screenshots/main-light-en.jpg) | ![](docs/screenshots/main-dark-en.jpg) |

---

## Why Keepveil?

1. **AI coding agents shouldn't see your raw `.env` keys.** Even with runtime wrappers (`op run`, `.env` loaders), real tokens sit in child-process environment variables — one `printenv`, `curl -v`, or prompt-injected page read can dump them straight into LLM context or an attacker webhook. Keepveil hands agents **revocable phantom tokens (`kvp_...`)** and injects the real key only inside a local blind proxy after checking `allowedHosts`, `allowedMethods`, and interactive desktop write approvals.
2. **Passwords shouldn't require a subscription or vendor lock-in.** Keepveil stores everything in a standard **KDBX 4** file (`Argon2id + AES-256`) interoperable with KeePassXC, Strongbox, KeePassium, and KeePassDX, synced through your own iCloud Drive, Dropbox, OneDrive, or WebDAV.

---

## AI Agent Credential Hub (Blind Proxy + MCP + Approvals)

```text
+----------------------------------+     kvp_... / MCP     +------------------------------------------+
| AI Agent / Generated Script      | --------------------> | Keepveil Desktop (Unlocked KDBX 4 Vault) |
| (Claude Code, Cursor, Codex,     |                       |                                          |
|  Windsurf, Antigravity, CLI...)  | <-------------------- |  Lease Broker + Host/Method Policy       |
+----------------------------------+  [REDACTED] scrubbed  |  + Interactive Write Approval Modal      |
                                       SSE / HTTP response +------------------------------------------+
                                                                               |
                                                                Real API key injected at edge
                                                                               v
                                                           +------------------------------------------+
                                                           | Upstream API (api.github.com, etc.)      |
                                                           +------------------------------------------+
```

- **Zero plaintext in LLM context**: Agents only receive metadata (`slug`, `baseUrl`, non-secret fields) and short-lived phantom tokens (`kvp_...`). Locking the desktop vault immediately revokes every active lease.
- **Dual proxy modes**:
  - **Stealth reverse proxy** (`http://127.0.0.1:17443/p/<slug>`): zero CA setup required, strips proxy-identifying headers (`Via`, `X-Forwarded-For`, `Forwarded`), disables redirects so `301`/`302` never leaks credentials.
  - **Selective HTTPS `CONNECT` forward proxy** (`keepveil-cli run --proxy -- ...`): uses a local ECDSA P-256 CA so CLIs and SDKs with hardcoded hosts (`gh`, `curl`, official SDKs) work without modifying their code, while leaving unrelated traffic untouched.
- **Fine-grained guardrails & human-in-the-loop approvals**:
  - Per-credential `allowedHosts`, `allowedMethods`, and `writePolicy` (`allow` / `ask` / `deny`) with interactive desktop confirmation modals for write actions.
  - Supports `bearer`, `header`, `query`, `basic`, `token_exchange` (in-memory cache), and `phantom` auth modes.
  - Cross-slug token exfiltration is rejected with `403 Forbidden` and logged.
- **Sliding-window response & SSE scrubbing**: If an upstream service echoes a secret back (raw, URL-encoded, or Base64) in HTTP bodies or streaming SSE responses, the proxy redacts it to `[REDACTED]` before it reaches the agent.
- **Built-in MCP server & 1-click setup**: `keepveil-cli mcp` exposes `keepveil_list_secrets`, `keepveil_request_credential`, and `keepveil_http_request`. Under **Settings → AI Agents**, register the MCP server and Keepveil Skill in one click for **Claude Code, Claude Desktop, Cursor, Windsurf, Codex, and Antigravity**.

> Non-API items (logins, cards, notes, identities) are never exposed to AI agents; only API items explicitly marked `agentExposed = true` can be listed or leased. See [docs/AGENT_SECRETS.md](docs/AGENT_SECRETS.md) for the full threat model and design.

---

## Local-First Password Manager (Standard KDBX 4)

- **Standard KDBX 4 format**: `Argon2id + AES-256`, compatible with KeePassXC / Strongbox / KeePassium / KeePassDX — zero proprietary lock-in.
- **Serverless multi-device sync**: Store your vault in **iCloud Drive / Dropbox / OneDrive**, or connect any **WebDAV** server (e.g., Nutstore / 坚果云). Conflicts merge automatically per entry by timestamp.
- **Cross-platform native clients sharing one Rust core**:
  - **Desktop**: Tauri 2 + React for macOS, Windows, and Linux.
  - **Browser extension**: Chrome / Edge / Brave / Firefox talking to the desktop app over Native Messaging (keys never leave the desktop process); supports TOTP and Passkeys.
  - **Android**: Kotlin + Jetpack Compose (`vault-ffi` Rust core); system Autofill in apps and browsers, biometric unlock, Files picker & WebDAV sync, tablet/foldable split-view (700 dp+).
  - **iOS**: SwiftUI (`vault-ffi` Rust core) for iPhone and iPad; Safari & app Password AutoFill, Face ID / Touch ID unlock, iCloud Drive (Files app) & WebDAV sync.
- **Easy migration**: Imports Bitwarden exports (`.json`, `.csv`, and password-protected `.json`) with TOTP support.

---

## Comparison

| Capability | Keepveil | 1Password | Bitwarden | KeePassXC |
|---|---|---|---|---|
| **Storage format & lock-in** | Standard **KDBX 4** (open) | Proprietary cloud | Proprietary DB / JSON | Standard **KDBX 4** (open) |
| **Sync model** | Serverless (iCloud / WebDAV / Cloud Drive) | Paid cloud only | Cloud / Self-hosted server | Manual / Cloud Drive file |
| **AI Agent Blind Proxy** (no raw key in env/context) | **Yes** (`kvp_...` + proxy + scrubbing) | Partial (`op run` exposes raw env var) | No (runtime env injection) | No |
| **Built-in MCP + Write Approvals** | **Yes** (`keepveil-cli mcp` + desktop UI) | MCP / Touch ID | MCP / Secrets Manager | No |
| **Desktop + Browser + Native iOS & Android** | **Yes** (single Rust core) | Yes | Yes | Desktop only (3rd-party mobile) |
| **License** | **GPL-3.0** (free & open source) | Proprietary paid | AGPL / GPL + paid tiers | GPL-3.0 |

---

## Quick Start

### 1. Install Keepveil

- **macOS (Apple Silicon & Intel, signed & notarized), Windows (x64) & Linux (x64):** Download prebuilt installers from [GitHub Releases](https://github.com/paxboonlab-dev/keepveil/releases).
- **iOS (iPhone & iPad):** Available on the [Apple App Store](https://apps.apple.com/app/id6850547500) (source remains open under GPL-3.0 to build yourself).
- **Browser Extension:** Available on [Firefox Add-ons](https://addons.mozilla.org/en-US/firefox/addon/keepveil/) (Chrome Web Store & Edge Add-ons coming soon; or load unpacked from source below).
- **Android:** Coming soon to Google Play; you can also build from source below.

On first launch, pick where your vault lives (a local folder, detected iCloud Drive / Dropbox / OneDrive folder, or WebDAV) and set a master password. You can import an existing Bitwarden export under **Settings → Import**.

### 2. Connect AI Agents (1 minute)

1. In Keepveil Desktop, open **Settings → AI Agents**, toggle your installed clients (**Claude Code, Claude Desktop, Cursor, Windsurf, Codex, Antigravity**), and click **Apply** (installs the MCP server and Skill automatically).
2. Or use `keepveil-cli` directly in scripts and terminal workflows:

```bash
# Discover agent-exposed API credentials (metadata only, zero secrets)
keepveil-cli secret list --json

# Run a script with phantom token (kvp_...) & stealth reverse proxy URL
keepveil-cli run --use github -- python3 check_github.py

# Route hardcoded-host CLIs/SDKs through the selective HTTPS forward proxy
keepveil-cli run --use github --proxy -- gh pr list

# Generate a zero-plaintext .env file (contains phantom tokens only)
keepveil-cli env-file --use github --out .env
```

Or define per-project defaults in `.keepveil.toml`:

```toml
use = ["github", "steam"]

[env]
GH_TOKEN = "keepveil://github/secret"
GH_BASE = "keepveil://github:proxy"
```

Then run `keepveil-cli run -- python3 script.py`.

### 3. Connect Browser Extension

1. In Desktop, open **Settings → Browser integration**, tick your browsers, and click **Apply** (installs native messaging manifests).
2. Build or load the extension (`apps/extension/dist/chrome` for Chrome / Edge / Brave, `apps/extension/dist/firefox/manifest.json` for Firefox).
3. Click the extension icon → **Connect to Keepveil** and approve the pairing in Desktop.

---

## Repository Layout

| Path | Contents |
|---|---|
| `crates/vault-core` | Core library: KDBX 4 read/write, data model, API credentials, Bitwarden import, TOTP, URL matching, merge, WebDAV |
| `crates/vault-agent` | AI agent lease broker, phantom token substitution, selective HTTPS forward & reverse proxy, ECDSA P-256 CA, SSE/body scrubber, audit log |
| `crates/vault-cli` | CLI & stdio MCP server (`secret`, `run`, `env-file`, `lease`, `http`, `mcp`, plus vault commands) |
| `crates/vault-ipc` | Socket/named-pipe naming and frame format shared by desktop, native host, and agent CLI |
| `crates/native-host` | Browser native messaging host (pure proxy) |
| `crates/vault-ffi` | `vault-core` UniFFI bindings for Android & iOS |
| `apps/desktop` | Tauri 2 desktop app (`src/` React frontend, `src-tauri/` Rust backend) |
| `apps/extension` | Browser extension (Chrome / Edge / Brave / Firefox) |
| `apps/android` | Android app (Kotlin, Jetpack Compose, Autofill service) |
| `apps/ios` | iOS app (Swift, SwiftUI, Password AutoFill extension) |
| `docs/ARCHITECTURE.md` | Architecture and interface contracts |
| `docs/AGENT_SECRETS.md` | AI Agent Credential Hub threat model, protocol, and roadmap |

---

## Building from Source & Development

<details>
<summary><strong>Desktop app (macOS / Windows / Linux)</strong></summary>

```bash
cd apps/desktop && pnpm install && pnpm tauri:dev
```

To build installable packages: `pnpm tauri:build` (output in `target/release/bundle/`; on Windows this produces an `.msi` and an NSIS `-setup.exe`). Build paths and the builder's user name are stripped from the release binaries.

To cross-compile the Intel macOS package on Apple Silicon:

```bash
rustup target add x86_64-apple-darwin
pnpm tauri:build -- --target x86_64-apple-darwin   # output in target/x86_64-apple-darwin/release/bundle/
```

Building on Windows requires Rust (MSVC toolchain) and Visual Studio / Build Tools with the "Desktop development with C++" workload. The WebView2 runtime ships with Windows 11.

</details>

<details>
<summary><strong>Browser extension</strong></summary>

```bash
cd apps/extension && pnpm install && pnpm build   # output in dist/chrome and dist/firefox
```

</details>

<details>
<summary><strong>Android (Kotlin + Jetpack Compose + Rust Core)</strong></summary>

```bash
rustup target add aarch64-linux-android x86_64-linux-android
cargo install cargo-ndk
node scripts/build-android-core.mjs        # Rust core -> app/src/main/jniLibs + Kotlin bindings
cd apps/android && ./gradlew assembleDebug # app/build/outputs/apk/debug/app-debug.apk
```

Requires Android SDK (`compileSdk 37`), NDK (`ANDROID_HOME` or `ANDROID_NDK_HOME`), and JDK 17+. On first launch, pick a `.kdbx` via the system file picker (Google Drive, 坚果云, OneDrive, or any document provider; changes merge back into the same file) or configure a WebDAV server. Encrypted vaults are cached locally for offline unlock with background sync. Enable autofill under **Settings → Passwords & accounts → Autofill service**. Web domains are only trusted from known browsers; native apps match by package name (`androidapp://<package>`). On tablets, foldables, and split-screen (`700 dp+`), list and item appear side by side.

</details>

<details>
<summary><strong>iOS (SwiftUI + AutoFill Extension + Rust Core)</strong></summary>

```bash
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
brew install xcodegen                      # optional: regenerates apps/ios/Keepveil.xcodeproj from project.yml
node scripts/build-ios-core.mjs            # Rust core -> apps/ios/Frameworks/VaultFFI.xcframework + Swift bindings
open apps/ios/Keepveil.xcodeproj           # then run the Keepveil scheme on an iPhone or iPad
```

Requires Xcode 16 or newer (iOS 17+). Set your development team under **Signing & Capabilities** for both `Keepveil` and `KeepveilAutoFill` targets (`group.com.paxboon.keepveil` app group and AutoFill capability require a team). Pick your iCloud Drive `.kdbx` via the Files app or configure WebDAV, then enable **Settings → General → AutoFill & Passwords → Keepveil** for Safari/app AutoFill with Face ID / Touch ID. On iPad, list and item sit side by side.

</details>

<details>
<summary><strong>CLI & Test Data Sanitization</strong></summary>

```bash
cargo run -p vault-cli -- import-bitwarden ~/Keepveil.kdbx ~/Downloads/bitwarden_export.json
cargo run -p vault-cli -- ls ~/Keepveil.kdbx
cargo run -p vault-cli -- totp ~/Keepveil.kdbx GitHub
```

The master password comes from `--password`, the `KEEPVEIL_PASSWORD` environment variable, or an interactive prompt.

Turning real Bitwarden exports into anonymized test data (standard library only, offline):

```bash
python3 -I scripts/sanitize-bitwarden.py <export directory> <output directory>
```

</details>

<details>
<summary><strong>Running Tests & CI</strong></summary>

```bash
# Core library and CLI
cargo test -p vault-core
cargo test -p vault-agent
cargo run -p vault-cli -- --help

# Desktop backend end-to-end tests (Tauri mock runtime, no window)
cargo test -p keepveil

# Desktop app & Browser extension
cd apps/desktop && pnpm install && pnpm tauri dev
cd apps/extension && pnpm install && pnpm build
```

CI runs tests on macOS, Windows, and Linux on every push and pull request. Pushing a tag such as `v0.1.5` builds Windows (x64) and Linux (x64) desktop installers and attaches them to a draft GitHub release. Browser extension ZIPs can be built manually via `workflow_dispatch`.

</details>

---

## Security

Please do not report vulnerabilities in public issues. See [SECURITY.md](SECURITY.md) for how to report them privately and for an overview of the security design.

## License

[GNU General Public License v3.0 (GPL-3.0-only)](LICENSE).

The Keepveil name, app icons, and branding assets are not covered by the GPLv3 license and remain All Rights Reserved; forks must use a different name and icons. Official store builds (such as Apple App Store distributions) are published by the copyright holder under separate commercial terms.
