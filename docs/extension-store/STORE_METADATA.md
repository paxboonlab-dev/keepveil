# Keepveil Browser Extension — Store Submission Metadata

Copy-paste metadata for submitting Keepveil (`v0.1.4`) to the **Chrome Web Store**, **Firefox Add-ons (AMO)**, and **Microsoft Edge Add-ons**.

---

## 1. Store Listing Metadata

- **Name**: `Keepveil`
- **Short Description** (118 chars, Chrome limit ≤ 132):
  ```text
  Autofill logins, TOTP codes, and passkeys from the local-first Keepveil desktop app. Zero cloud, end-to-end encrypted.
  ```
- **Detailed Description**:
  ```text
  Keepveil is a local-first, open-source KDBX 4 password manager companion for your browser. It connects directly to the Keepveil desktop app on your computer over encrypted Native Messaging—no cloud account, no servers, and no tracking.

  Key Features
  • Inline autofill menu: Focus a username or password field (or press Ctrl+Shift+L / Cmd+Shift+L) to fill matching logins without leaving the page.
  • Two-factor authentication (TOTP): View live countdown codes in the popup and automatically copy the current verification code when you fill a login.
  • Local WebAuthn passkeys: Sign in and save passkeys directly in your local KDBX 4 vault with explicit confirmation dialogs.
  • Save & update prompts: Detects submitted login forms and offers to save new logins or update changed passwords right in the desktop vault.
  • Compact vault popup: Search your vault, browse autofill suggestions and favorites, reveal passwords on demand, and copy fields with automatic clipboard clearing.
  • End-to-end encrypted Native Messaging: Every message between the extension and desktop app is encrypted with NaCl box (X25519 + XSalsa20-Poly1305).
  • Zero network requests & zero stored passwords: The extension never makes network calls, never stores vault passwords on disk, and uses no analytics or telemetry.
  • Multi-language UI: Automatically follows your browser language (English, Simplified & Traditional Chinese, Japanese, Korean, German, Spanish, and French).

  Desktop App Required
  This extension is a companion to the free, open-source Keepveil desktop app (macOS, Windows, Linux). Download it at https://keepveil.paxboon.com and enable Browser Integration in Settings to pair your browser.

  Source Code: https://github.com/paxboonlab-dev/keepveil (GPL-3.0)
  ```
- **Category**:
  - Chrome Web Store: `Productivity` (subcategory: `Workflow & Planning` or `Tools`)
  - Microsoft Edge Add-ons: `Productivity`
  - Firefox Add-ons (AMO): `Privacy & Security`
- **Homepage URL**: `https://keepveil.paxboon.com`
- **Support URL**: `https://keepveil.paxboon.com/support`
- **Privacy Policy URL**: `https://keepveil.paxboon.com/privacy`
- **Source Code URL**: `https://github.com/paxboonlab-dev/keepveil`
- **Support Email**: `support@paxboon.com`
- **Languages**: Default `English` (UI auto-localizes to 8 languages)
- **Pricing**: Free
- **EU Digital Services Act (DSA) Trader Status**: `Non-trader`

---

## 2. Chrome Web Store — Privacy Practices

### Single Purpose Statement
```text
Keepveil autofills logins, TOTP verification codes, and WebAuthn passkeys from the user's local Keepveil desktop vault into web pages over encrypted local Native Messaging.
```

### Permission Justifications

- **`nativeMessaging`**:
  ```text
  Required to communicate exclusively with the user's locally installed Keepveil desktop app (com.keepveil.host) using end-to-end encrypted NaCl box messages (X25519 + XSalsa20-Poly1305). The extension makes zero network requests and relies on the desktop app as its sole credential source.
  ```
- **`storage`**:
  ```text
  Stores non-password extension state in chrome.storage.local (pairing client ID, extension pairing key pair, desktop app public key, user's "never save" site list, and a bounded ≤ 2 MB cache of site icons supplied by the desktop app) and holds pending submitted credentials strictly in memory (chrome.storage.session) for up to 60 seconds during save prompts.
  ```
- **`activeTab`**:
  ```text
  Reads the active tab's URL when the user opens the popup or triggers the fill shortcut so Keepveil can list and autofill logins matching the current site.
  ```
- **`tabs`**:
  ```text
  Reads tab URLs and navigation state to update the toolbar badge count of matching logins, clear per-tab caches on navigation, and deliver post-navigation save/update prompts to the correct tab.
  ```
- **`scripting`**:
  ```text
  Injects content.js on demand into tabs that were already open before installation or reload so user-triggered autofill works without requiring a manual page refresh.
  ```
- **`clipboardWrite`**:
  ```text
  Copies usernames, passwords, or TOTP verification codes to the clipboard when the user clicks Copy or fills a login that includes a TOTP code. Passwords copied from the popup are cleared after 30 seconds on a best-effort basis.
  ```
- **`contextMenus`**:
  ```text
  Adds a "Keepveil: fill login" item to the right-click context menu on editable form fields so users can trigger autofill directly from an input field.
  ```
- **`host_permissions` (`http://*/*`, `https://*/*`)**:
  ```text
  Allows the user to use Keepveil's inline autofill menu, form submission save/update prompts, and local WebAuthn passkey bridge on any website they visit, because users maintain logins and passkeys across arbitrary HTTP/HTTPS domains. The extension never collects, logs, or transmits page contents or browsing history.
  ```

### Remote Code
- Selection: **`No, I am not using Remote code`**
- Note for reviewers:
  ```text
  All JavaScript is bundled inside the extension package, including passkey-page.js (world: "MAIN", run_at: "document_start" on HTTPS and localhost origins). That script is statically compiled from src/passkey/page.ts and only wraps navigator.credentials.get()/create() to relay WebAuthn requests through the isolated-world passkey-bridge.js to the local Keepveil desktop app. It fetches or executes zero remote code.
  ```

### Data Usage Disclosures
- Leave **all 9 data collection checkboxes unchecked** (no personal, health, financial, authentication, communications, location, web history, user activity, or website content data is collected or transmitted to us or any third party).
- Check **all 3 certifications**:
  - I do not sell or transfer user data to third parties, outside of the approved use cases.
  - I do not use or transfer user data for purposes that are unrelated to my item's single purpose.
  - I do not use or transfer user data to determine creditworthiness or for lending purposes.

---

## 3. Reviewer Test Notes (Chrome / Edge / Firefox)

No account or login credentials are required. Reviewers can test full functionality in about 2 minutes with a local vault:

```text
1. Download and install the free Keepveil desktop app from https://github.com/paxboonlab-dev/keepveil/releases (signed & notarized macOS Apple Silicon/Intel DMGs, plus Windows x64 and Linux x64 installers).
2. Open Keepveil and create a new local KDBX vault (no cloud account required). Add a test login entry (e.g., URL: https://example.com, username: demo@example.com, password: test-password).
3. In the Keepveil desktop app, open Settings -> Browser Integration and enable your browser (this installs the com.keepveil.host native messaging manifest).
4. Click the Keepveil browser extension icon -> "Connect to Keepveil" -> approve the pairing prompt inside the desktop app.
5. Open any login page (or https://example.com):
   - Toolbar popup shows matching Autofill suggestions, search, Favorites, and item details (with copy & fill actions).
   - Pressing Ctrl+Shift+L (Cmd+Shift+L on macOS) or right-clicking an editable field -> "Keepveil: fill login" triggers autofill.
   - Submitting a login form shows an optional in-page Save/Update card in the top-right corner.
   - On HTTPS/localhost sites using WebAuthn, passkey requests open a local confirmation window.

Note: Chrome/Edge store-assigned Extension IDs must be included in the desktop app's native messaging allowed_origins list to connect. Firefox's fixed ID (keepveil@keepveil.app) is already allowed in v0.1.4.
```

---

## 4. Firefox Add-ons (AMO) — Source Code Submission Notes

Upload `keepveil-extension-firefox-<version>.zip` as the add-on package and `keepveil-extension-firefox-source-<version>.zip` as the source code archive, then paste the following reviewer note:

```text
This extension is built from TypeScript/React/Tailwind source code using Vite 6.

Build environment:
- Node.js 22+
- pnpm 9.15.4 (corepack enable, or npm install -g pnpm@9.15.4)

Build commands (from the root of the extracted source zip):
  pnpm install --frozen-lockfile
  pnpm build

Output directory matching the submitted XPI:
  dist/firefox/

See BUILD_REVIEW.md inside the source zip for additional architecture notes. The extension makes zero network requests and contains zero remote code; all IPC is local Native Messaging (com.keepveil.host) encrypted with NaCl box.
```

---

## 5. Internal Release Checklist (Do Not Paste Into Store Forms)

- [ ] **Firefox AMO**: Can be submitted immediately (`keepveil@keepveil.app` is already listed in `apps/desktop/src-tauri/src/browser/manifests.rs`).
- [ ] **Chrome Web Store**: Upload `keepveil-extension-chrome-store-<version>.zip` as a **Draft** first (cost: \$5 one-time registration) and record the assigned permanent **Chrome Store Extension ID**.
- [ ] **Microsoft Edge Add-ons**: Upload `keepveil-extension-chrome-store-<version>.zip` as a **Draft** first (free) and record the assigned permanent **Edge Store Extension ID**.
- [ ] **Desktop sync (`v0.1.5`)**: Add both store Extension IDs (keeping the dev ID `nlmianfjplijohlfiejchffjambfbeil`) to `allowed_origins` in `apps/desktop/src-tauri/src/browser/manifests.rs`, bump version, push tag `v0.1.5` (also verifying macOS signing CI), and confirm the new release is published before clicking final Submit on Chrome & Edge.
- [ ] **Edge promo asset**: Upload `promo/extension-store/edge-logo-300x300.png` (300×300) alongside the 1280×800 screenshots.
- [ ] **Chrome promo assets**: Upload `promo/extension-store/icon-128.png` (128×128), `promo-small-440x280.png` (440×280), and the 4 `screenshot-*-1280x800.png` images.
