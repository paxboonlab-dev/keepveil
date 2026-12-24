// Build and package store-ready ZIP archives for Chrome Web Store, Edge Add-ons,
// and Firefox Add-ons (AMO), plus a reproducible source archive for AMO review.
import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import assert from 'node:assert/strict';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const dist = resolve(root, 'dist');

function parseOutDir(argv) {
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--out' && argv[i + 1]) return resolve(root, argv[i + 1]);
    if (argv[i].startsWith('--out=')) return resolve(root, argv[i].slice('--out='.length));
  }
  return resolve(dist, 'store');
}

function zipDir(cwd, outFile) {
  execFileSync('zip', ['-qr', '-X', outFile, '.', '-x', '*.DS_Store', '*/.DS_Store', '__MACOSX/*'], {
    cwd,
    stdio: 'inherit',
  });
}

function formatBytes(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function buildReviewMarkdown(version) {
  return `# Keepveil Browser Extension (${version}) — Reviewer Build Instructions

This source archive contains the complete source code for the Keepveil Firefox Add-on (MV3).

## Environment

- **Node.js**: 22 or newer
- **pnpm**: 9.15.4 (\`corepack enable\` or \`npm install -g pnpm@9.15.4\`)

## Build Commands

From the root of this extracted source archive:

\`\`\`sh
pnpm install --frozen-lockfile
pnpm build
\`\`\`

The built Firefox extension is written to \`dist/firefox/\` (compiled with Vite 6, React 19, and Tailwind CSS v4).

## Optional Checks

\`\`\`sh
pnpm typecheck
pnpm test
\`\`\`

## Architecture & Review Notes

- **Zero remote code & zero network requests**: Every script in the bundle (including \`passkey-page.js\`, built from \`src/passkey/page.ts\`) is compiled locally from this repository. The extension makes no HTTP/HTTPS/WebSocket requests.
- **Local Native Messaging**: All communication goes solely to the user's local Keepveil desktop app over Native Messaging (\`com.keepveil.host\`) using end-to-end NaCl box encryption (\`X25519 + XSalsa20-Poly1305\`).
- **Passkey bridge (\`world: "MAIN"\`)**: \`passkey-page.js\` wraps \`navigator.credentials.get()\` and \`navigator.credentials.create()\` solely to bridge WebAuthn requests to the local Keepveil desktop vault through the isolated-world \`passkey-bridge.js\`.
- **No private keys included**: \`keys/public.der\` and \`keys/public.pem\` are public keys used only for local Chromium unpacked development; Firefox uses \`browser_specific_settings.gecko.id = "keepveil@keepveil.app"\`.
`;
}

function copyFiltered(src, dest) {
  cpSync(src, dest, {
    recursive: true,
    filter: (p) => {
      const base = p.split(/[/\\]/).pop() ?? '';
      return base !== '.DS_Store' && base !== 'node_modules' && base !== 'dist' && base !== 'key.pem';
    },
  });
}

const outDir = parseOutDir(process.argv.slice(2));
const { version } = JSON.parse(readFileSync(resolve(root, 'package.json'), 'utf8'));

console.log(`Building Keepveil extension v${version}...`);
execFileSync(process.execPath, [resolve(root, 'scripts/build.mjs')], {
  cwd: root,
  stdio: 'inherit',
  env: { ...process.env, NODE_ENV: 'production' },
});

const chromeStoreDir = resolve(dist, 'chrome-store');
const firefoxDir = resolve(dist, 'firefox');

const chromeManifest = JSON.parse(readFileSync(resolve(chromeStoreDir, 'manifest.json'), 'utf8'));
assert.equal('key' in chromeManifest, false, 'chrome-store manifest.json must not contain a "key" field');
assert.deepEqual(
  chromeManifest.host_permissions,
  ['http://*/*', 'https://*/*'],
  'chrome-store host_permissions must be restricted to http/https',
);

const firefoxManifest = JSON.parse(readFileSync(resolve(firefoxDir, 'manifest.json'), 'utf8'));
assert.equal(
  firefoxManifest.browser_specific_settings?.gecko?.id,
  'keepveil@keepveil.app',
  'firefox gecko.id must be keepveil@keepveil.app',
);
assert.deepEqual(
  firefoxManifest.browser_specific_settings?.gecko?.data_collection_permissions?.required,
  ['none'],
  'firefox data_collection_permissions.required must be ["none"]',
);
assert.deepEqual(
  firefoxManifest.host_permissions,
  ['http://*/*', 'https://*/*'],
  'firefox host_permissions must be restricted to http/https',
);

mkdirSync(outDir, { recursive: true });
for (const entry of readdirSync(outDir)) {
  if (entry.startsWith('keepveil-extension-') && entry.endsWith(`-${version}.zip`)) {
    rmSync(resolve(outDir, entry), { force: true });
  }
}

const chromeZip = resolve(outDir, `keepveil-extension-chrome-store-${version}.zip`);
const firefoxZip = resolve(outDir, `keepveil-extension-firefox-${version}.zip`);
const firefoxSourceZip = resolve(outDir, `keepveil-extension-firefox-source-${version}.zip`);

zipDir(chromeStoreDir, chromeZip);
zipDir(firefoxDir, firefoxZip);

const srcStage = mkdtempSync(join(tmpdir(), 'keepveil-ext-src-'));
try {
  const files = ['package.json', 'pnpm-lock.yaml', 'tsconfig.json', 'vitest.config.ts', 'EXTENSION_ID', 'README.md'];
  const dirs = ['icons', 'scripts', 'src'];
  for (const f of files) {
    const src = resolve(root, f);
    if (existsSync(src)) copyFiltered(src, resolve(srcStage, f));
  }
  for (const d of dirs) {
    copyFiltered(resolve(root, d), resolve(srcStage, d));
  }
  mkdirSync(resolve(srcStage, 'keys'), { recursive: true });
  for (const pub of ['public.der', 'public.pem']) {
    const src = resolve(root, 'keys', pub);
    if (existsSync(src)) copyFiltered(src, resolve(srcStage, 'keys', pub));
  }
  writeFileSync(resolve(srcStage, 'BUILD_REVIEW.md'), buildReviewMarkdown(version));
  zipDir(srcStage, firefoxSourceZip);
} finally {
  rmSync(srcStage, { recursive: true, force: true });
}

console.log('\nPackaged store archives:');
for (const p of [chromeZip, firefoxZip, firefoxSourceZip]) {
  console.log(`  - ${p} (${formatBytes(statSync(p).size)})`);
}
