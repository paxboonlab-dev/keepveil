#!/usr/bin/env node
// Generate Tauri updater `latest.json` from downloaded release artifacts and `.sig` files.
import { mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

function walkFiles(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const full = join(dir, name);
    const st = statSync(full);
    if (st.isDirectory()) walkFiles(full, out);
    else if (st.isFile()) out.push(full);
  }
  return out;
}

function pairForArtifact(filesSet, path) {
  const sigPath = `${path}.sig`;
  if (!filesSet.has(sigPath)) return null;
  const sig = readFileSync(sigPath, 'utf8').trim();
  if (!sig) return null;
  return { path, filename: basename(path), sig };
}

function pickFirst(files, filesSet, predicate) {
  for (const f of files.slice().sort()) {
    if (!predicate(f)) continue;
    const matched = pairForArtifact(filesSet, f);
    if (matched) return matched;
  }
  return null;
}

function assetUrl(repo, tag, filename) {
  if (/\s/.test(filename)) {
    throw new Error(`Updater asset filename must not contain whitespace: ${filename}`);
  }
  return `https://github.com/${repo}/releases/download/${tag}/${filename}`;
}

export function buildManifest({ dir, tag, repo, notes = '', pubDate = new Date().toISOString() }) {
  const absDir = resolve(dir);
  const allFiles = walkFiles(absDir);
  const filesSet = new Set(allFiles);

  const platforms = {};

  // Windows x64: prefer NSIS setup executable, fall back to MSI installer.
  const win =
    pickFirst(allFiles, filesSet, (f) => /-setup\.exe$/i.test(f)) ||
    pickFirst(allFiles, filesSet, (f) => /\.msi$/i.test(f));
  if (win) {
    platforms['windows-x86_64'] = {
      signature: win.sig,
      url: assetUrl(repo, tag, win.filename),
    };
  }

  // macOS Apple Silicon (.app.tar.gz staged with aarch64 in name, or non-x64 .app.tar.gz).
  const macArm = pickFirst(
    allFiles,
    filesSet,
    (f) => /\.app\.tar\.gz$/i.test(f) && /(?:aarch64|arm64)/i.test(basename(f)),
  );
  if (macArm) {
    platforms['darwin-aarch64'] = {
      signature: macArm.sig,
      url: assetUrl(repo, tag, macArm.filename),
    };
  }

  // macOS Intel (.app.tar.gz staged with x64 / x86_64 in name).
  const macX64 = pickFirst(
    allFiles,
    filesSet,
    (f) => /\.app\.tar\.gz$/i.test(f) && /(?:x86_64|x64)/i.test(basename(f)),
  );
  if (macX64) {
    platforms['darwin-x86_64'] = {
      signature: macX64.sig,
      url: assetUrl(repo, tag, macX64.filename),
    };
  }

  // Linux x64: Tauri v2 signs the `.AppImage` directly (or `.AppImage.tar.gz`).
  const linux =
    pickFirst(allFiles, filesSet, (f) => /\.AppImage$/i.test(f)) ||
    pickFirst(allFiles, filesSet, (f) => /\.AppImage\.tar\.gz$/i.test(f));
  if (linux) {
    platforms['linux-x86_64'] = {
      signature: linux.sig,
      url: assetUrl(repo, tag, linux.filename),
    };
  }

  if (Object.keys(platforms).length === 0) return null;

  return {
    version: tag.replace(/^v/, ''),
    notes,
    pub_date: pubDate,
    platforms,
  };
}

function parseArgs(argv) {
  const out = {};
  for (let i = 0; i < argv.length; i += 1) {
    const key = argv[i];
    if (!key.startsWith('--')) continue;
    const eq = key.indexOf('=');
    if (eq !== -1) {
      out[key.slice(2, eq)] = key.slice(eq + 1);
    } else if (i + 1 < argv.length) {
      out[key.slice(2)] = argv[i + 1];
      i += 1;
    }
  }
  return out;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = parseArgs(process.argv.slice(2));
  const { dir, tag, repo, out, notes = '' } = args;
  if (!dir || !tag || !repo || !out) {
    console.error('Usage: generate-updater-manifest.mjs --dir <dir> --tag <tag> --repo <owner/repo> --out <file> [--notes <text>]');
    process.exit(1);
  }
  const manifest = buildManifest({ dir, tag, repo, notes });
  if (!manifest) {
    console.log('No signed updater artifacts found; skipping latest.json generation.');
    process.exit(0);
  }
  mkdirSync(dirname(resolve(out)), { recursive: true });
  writeFileSync(resolve(out), `${JSON.stringify(manifest, null, 2)}\n`);
  console.log(`Generated ${out} with platforms: ${Object.keys(manifest.platforms).join(', ')}`);
}
