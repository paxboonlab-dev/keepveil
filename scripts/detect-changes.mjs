#!/usr/bin/env node
// Classify git changes into CI / Release build targets so unchanged platforms can be skipped.
import { execFileSync } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..');
const ZERO_SHA = /^0+$/;

/** Returns true if a unified diff (`git diff -U0`) only changes `version = "..."` lines. */
export function isCargoVersionOnly(diffText) {
  const lines = String(diffText || '')
    .split(/\r?\n/)
    .filter((l) => (l.startsWith('+') || l.startsWith('-')) && !l.startsWith('+++') && !l.startsWith('---'));
  if (lines.length === 0) return false;
  return lines.every((l) => /^[+-]\s*version\s*=\s*"[^"]*"\s*$/.test(l));
}

function normalizePath(p) {
  return String(p || '').replace(/\\/g, '/').replace(/^\.\//, '');
}

/**
 * Classify a list of repo-relative changed file paths.
 *
 * `mode`: `'ci'` | `'release'`
 * `cargoVersionOnly`: when `true` in `release` mode, `Cargo.toml` / `Cargo.lock`
 * version-only bumps do not trigger Android/iOS native core rebuilds.
 */
export function classifyChanges(rawFiles, { mode = 'ci', cargoVersionOnly = false } = {}) {
  const files = rawFiles.map(normalizePath).filter(Boolean);

  let desktop_frontend = false;
  let desktop_rust = false;
  let extension = false;
  let android = false;
  let ios = false;
  let ciWorkflowTouched = false;
  let releaseWorkflowTouched = false;

  for (const f of files) {
    if (f === '.github/workflows/ci.yml' || f === 'scripts/detect-changes.mjs') {
      ciWorkflowTouched = true;
    }
    if (f === '.github/workflows/release.yml' || f === 'scripts/detect-changes.mjs') {
      releaseWorkflowTouched = true;
    }

    if (f.startsWith('apps/desktop/')) {
      if (f.startsWith('apps/desktop/src-tauri/')) {
        desktop_rust = true;
      } else {
        desktop_frontend = true;
      }
      continue;
    }

    if (f.startsWith('apps/extension/')) {
      extension = true;
      continue;
    }

    if (f.startsWith('apps/android/') || f === 'scripts/build-android-core.mjs') {
      android = true;
      continue;
    }

    if (f.startsWith('apps/ios/') || f === 'scripts/build-ios-core.mjs') {
      ios = true;
      continue;
    }

    if (f === 'scripts/build-release.mjs' || f === 'scripts/generate-updater-manifest.mjs') {
      desktop_rust = true;
      continue;
    }

    if (f.startsWith('crates/vault-core/') || f.startsWith('crates/vault-ffi/')) {
      desktop_rust = true;
      android = true;
      ios = true;
      continue;
    }

    if (f.startsWith('crates/')) {
      // vault-agent, vault-ipc, vault-cli, native-host are desktop/host crates.
      desktop_rust = true;
      continue;
    }

    if (f === 'Cargo.toml' || f === 'Cargo.lock') {
      desktop_rust = true;
      if (!(mode === 'release' && cargoVersionOnly)) {
        android = true;
        ios = true;
      }
    }
  }

  let desktop = desktop_frontend || desktop_rust;

  if (mode === 'ci' && ciWorkflowTouched) {
    desktop_frontend = true;
    desktop_rust = true;
    desktop = true;
    extension = true;
    android = true;
  }

  if (mode === 'release' && releaseWorkflowTouched) {
    desktop = true;
    extension = true;
    android = true;
    ios = true;
  }

  return { desktop_frontend, desktop_rust, desktop, extension, android, ios };
}

function git(args) {
  return execFileSync('git', args, { cwd: ROOT, encoding: 'utf8' }).trim();
}

function tryGit(args) {
  try {
    return git(args);
  } catch {
    return null;
  }
}

function commitExists(rev) {
  if (!rev || ZERO_SHA.test(rev)) return false;
  return tryGit(['cat-file', '-e', `${rev}^{commit}`]) !== null;
}

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (!arg.startsWith('--')) continue;
    const eq = arg.indexOf('=');
    if (eq !== -1) {
      out[arg.slice(2, eq)] = arg.slice(eq + 1);
    } else if (i + 1 < argv.length) {
      out[arg.slice(2)] = argv[i + 1];
      i += 1;
    }
  }
  return out;
}

export function detectGitChanges({ mode = 'ci', base, head = 'HEAD' } = {}) {
  let resolvedBase = base;
  if (mode === 'release' && (!resolvedBase || ZERO_SHA.test(resolvedBase))) {
    resolvedBase = tryGit(['describe', '--tags', '--abbrev=0', '--match', 'v*', `${head}^`]) ?? '';
  }

  if (!commitExists(resolvedBase) || !commitExists(head)) {
    return {
      base: resolvedBase || null,
      head,
      fallbackAll: true,
      files: [],
      targets: {
        desktop_frontend: true,
        desktop_rust: true,
        desktop: true,
        extension: true,
        android: true,
        ios: true,
      },
    };
  }

  const diffOut = git(['diff', '--name-only', resolvedBase, head]);
  const files = diffOut ? diffOut.split(/\r?\n/).filter(Boolean) : [];

  let cargoVersionOnly = false;
  if (mode === 'release') {
    const hasToml = files.includes('Cargo.toml');
    const hasLock = files.includes('Cargo.lock');
    if (hasToml || hasLock) {
      const tomlOk = !hasToml || isCargoVersionOnly(tryGit(['diff', '-U0', resolvedBase, head, '--', 'Cargo.toml']) ?? '');
      const lockOk = !hasLock || isCargoVersionOnly(tryGit(['diff', '-U0', resolvedBase, head, '--', 'Cargo.lock']) ?? '');
      cargoVersionOnly = tomlOk && lockOk;
    }
  }

  return {
    base: resolvedBase,
    head,
    fallbackAll: false,
    cargoVersionOnly,
    files,
    targets: classifyChanges(files, { mode, cargoVersionOnly }),
  };
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2));
  const mode = args.mode === 'release' ? 'release' : 'ci';
  const result = detectGitChanges({ mode, base: args.base, head: args.head || 'HEAD' });
  const outputPath = args['github-output'] || process.env.GITHUB_OUTPUT;
  if (outputPath) {
    const lines = Object.entries(result.targets).map(([k, v]) => `${k}=${v}`);
    appendFileSync(outputPath, `${lines.join('\n')}\n`);
  }
  console.log(JSON.stringify(result, null, 2));
}
