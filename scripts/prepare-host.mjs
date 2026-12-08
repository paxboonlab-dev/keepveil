#!/usr/bin/env node
// Build the native messaging host and CLI in release mode and place them where Tauri expects
// sidecars (apps/desktop/src-tauri/binaries/<name>-<target triple>[.exe]).
// Plain Node so it runs the same from pnpm on macOS, Linux and Windows.
import { execFileSync } from 'node:child_process';
import { copyFileSync, mkdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');

let targetArg = '';
const argv = process.argv.slice(2);
for (let i = 0; i < argv.length; i += 1) {
  const arg = argv[i];
  if (arg === '--') continue;
  if (arg === '--target' || arg === '-t') {
    const val = argv[i + 1];
    if (!val || val.startsWith('-')) {
      console.error(`Missing value for ${arg}`);
      process.exit(1);
    }
    targetArg = val;
    i += 1;
  } else if (arg.startsWith('--target=')) {
    targetArg = arg.slice('--target='.length);
    if (!targetArg) {
      console.error('Missing value for --target=');
      process.exit(1);
    }
  } else if (arg.startsWith('-t=')) {
    targetArg = arg.slice('-t='.length);
    if (!targetArg) {
      console.error('Missing value for -t=');
      process.exit(1);
    }
  } else {
    console.error(`Unknown argument: ${arg}`);
    process.exit(1);
  }
}

const hostTriple = execFileSync('rustc', ['-vV'], { encoding: 'utf8' }).match(/^host: (\S+)/m)[1];
const triple = targetArg || hostTriple;
const cargoArgs = [
  'build',
  '--release',
  ...(targetArg ? ['--target', targetArg] : []),
  '-p',
  'keepveil-host',
  '-p',
  'vault-cli',
  '--manifest-path',
  join(root, 'Cargo.toml'),
];
execFileSync('cargo', cargoArgs, { stdio: 'inherit' });
const ext = triple.includes('windows') ? '.exe' : '';
const outDir = join(root, 'apps/desktop/src-tauri/binaries');
mkdirSync(outDir, { recursive: true });

for (const bin of ['keepveil-host', 'keepveil-cli']) {
  const src = targetArg
    ? join(root, 'target', targetArg, 'release', `${bin}${ext}`)
    : join(root, 'target/release', `${bin}${ext}`);
  copyFileSync(src, join(outDir, `${bin}-${triple}${ext}`));
  console.log(`sidecar ready: binaries/${bin}-${triple}${ext}`);
}
