# Keepveil iOS 1.0.0 — App Store Connect Metadata

Copy-paste-ready metadata for the initial **one-time purchase** App Store release (`com.paxboon.keepveil`, version `1.0.0`, build `1`).

---

## Basic App Information

- **App Name** (≤ 30 chars): `Keepveil`
  - Fallback if taken: `Keepveil - Password Vault`
- **Subtitle** (≤ 30 chars): `Local KDBX 4 Password Manager` (29 chars)
- **Bundle ID**: `com.paxboon.keepveil`
- **SKU**: `keepveil-ios`
- **Primary Language**: `English (U.S.)`
- **Primary Category**: `Utilities`
- **Secondary Category**: `Productivity`
- **Age Rating**: `4+` (No objectionable content)
- **Supported Devices**: iPhone & iPad (`TARGETED_DEVICE_FAMILY = 1,2`)
- **Copyright**: `© 2026 Paxboon`

---

## URLs

- **Privacy Policy URL** *(Required)*: `https://keepveil.paxboon.com/privacy`
- **Support URL** *(Required)*: `https://keepveil.paxboon.com/support`
- **Marketing URL** *(Optional)*: `https://keepveil.paxboon.com`

*(Static pages ready to deploy are in `docs/site/privacy.html` and `docs/site/support.html`.)*

---

## Pricing & Availability

- **Price Schedule**: One-time paid download (recommended launch tier: **$4.99** or **$6.99**, no subscriptions, no ads, no in-app purchases).
- **Countries / Regions**: Select all countries **except China Mainland** initially (no ICP filing required for overseas App Store distribution).
- **Apple Silicon Macs**: Uncheck **"Make this app available on Mac"** (macOS uses the native desktop edition instead of the iPad wrapper).

---

## Promotional Text (≤ 170 chars)

```text
Own your passwords with standard KDBX 4 vaults, offline-first encryption, Face ID & Touch ID unlock, Safari & app AutoFill, TOTP codes, and zero cloud lock-in.
```
*(158 characters)*

---

## Description

```text
Keepveil is a fast, local-first password manager built on the open KDBX 4 standard. Your vault is encrypted with Argon2id and AES-256 and never touches a proprietary cloud server.

ONE-TIME PURCHASE. NO SUBSCRIPTIONS.
Pay once and own Keepveil on iPhone and iPad. No monthly fees, no accounts to create, no telemetry, and no ads.

STANDARD KDBX 4 COMPATIBILITY
Your data stays in a standard .kdbx file compatible with KeePassXC, Strongbox, KeePassium, KeePassDX, and Keepveil Desktop. Switch anytime with zero vendor lock-in.

YOUR CHOICE OF SYNC
- Create a brand-new encrypted vault right on your device.
- Open any .kdbx file in iCloud Drive or the Files app. Changes merge back cleanly per entry by timestamp.
- Connect any WebDAV server (such as Nextcloud, OwnCloud, or private NAS storage).
- Cached locally in an encrypted container so unlocking works completely offline.

NATIVE iOS & iPadOS EXPERIENCE
- Safari & App Password AutoFill with QuickType suggestions and Face ID / Touch ID unlock.
- Built-in TOTP (2FA) authenticator codes with live countdown ring and one-tap copy.
- Strong, customizable password generator.
- Full support for custom fields (with protected reveal toggles), notes, favorites, and URL matching.
- Native SwiftUI layout with side-by-side split view on iPad and automatic Light & Dark mode.
- Automatic lock timer and app-switcher privacy screen to keep secrets out of snapshots.
- Available in 8 languages: English, Simplified Chinese, Traditional Chinese, Japanese, Korean, German, Spanish, and French.

PRIVATE & OPEN SOURCE
Keepveil decrypts data strictly on your device. We cannot see your passwords, and we collect zero analytics or personal data. Powered by a shared open-source Rust core (GPL-3.0).

Questions or feedback? Visit https://keepveil.paxboon.com/support or email support@paxboon.com.
```

---

## Keywords (≤ 100 chars, comma-separated, no spaces after commas)

```text
keepass,kdbx,password,vault,totp,2fa,autofill,offline,webdav,icloud,encrypted,local,passkey,secure
```
*(97 characters — no competitor trademarks)*

---

## App Privacy Questionnaire

- **Do you or your third-party partners collect data from this app?**
  - Answer: **`No, we do not collect data from this app.`**
- **Privacy Manifest (`PrivacyInfo.xcprivacy`)** already bundled in both `Keepveil.app` and `KeepveilAutoFill.appex`:
  - `NSPrivacyTracking`: `false`
  - `NSPrivacyAccessedAPICategoryUserDefaults` (`CA92.1`, `1C8F.1`)
  - `NSPrivacyAccessedAPICategoryFileTimestamp` (`C617.1`)

---

## Export Compliance

`Info.plist` already declares `ITSAppUsesNonExemptEncryption = false`.
When App Store Connect asks about encryption, answer **No** (the app uses standard open-source/OS cryptography solely for local personal password vault protection and HTTPS/TLS sync, qualifying for standard exemption).

---

## App Review Information (Notes for Reviewer)

- **Sign-In Required**: `No` (no developer account, backend server, or login is needed)
- **Contact**: Your legal name, phone number (`+86 ...`), and `support@paxboon.com`
- **Review Notes**:

```text
Keepveil is an offline-first KDBX 4 password manager. No account, server, or existing file is required to test the app.

How to test all features:
1. Launch Keepveil and tap "Create new vault".
2. Enter any vault name and master password (twice), then tap Create.
3. Tap "+" in the top-right corner to add a login (you can generate a password, add a TOTP secret such as JBSWY3DPEHPK3PXP, add website URLs, mark as Favorite, and save).
4. Tap the saved item to view details, toggle password visibility, copy credentials, and watch the live TOTP countdown code.
5. Tap the lock icon (top-left) to lock the vault, then unlock with your master password or Face ID / Touch ID.
6. Optional AutoFill test: Enable Settings > General > AutoFill & Passwords > Keepveil, then open a login page in Safari (e.g. https://github.com/login) to trigger credential suggestions.

All encryption, storage, and search happen entirely on-device. Users may optionally connect their own iCloud Drive .kdbx file via the Files app or their own WebDAV server.
```
