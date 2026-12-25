#!/usr/bin/env node
// Release build of the desktop app (with the native messaging host sidecar) for distribution.
//
// Rust embeds absolute source paths in the binaries (panic locations), which would leak the
// builder's user name and checkout location, e.g. C:\Users\<name>\.cargo\registry\... .
// Remap them to neutral prefixes before building.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { homedir, tmpdir } from 'node:os';
import { dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = resolve(dirname(fileURLToPath(import.meta.url)), '..');
// C dependencies (aws-lc-sys) bake __FILE__ paths into the binary too, and the remap below does
// not reach the C compiler. Keep the crate sources out of the home directory instead.
const cargoHome = process.env.KEEPVEIL_CARGO_HOME ? resolve(process.env.KEEPVEIL_CARGO_HOME) : join(root, 'target', 'cargo-home');

// When several prefixes match, rustc applies the last one, so go from general to specific.
const remaps = [
  [homedir(), '~'],
  process.env.RUSTUP_HOME && [resolve(process.env.RUSTUP_HOME), '~/.rustup'],
  [root, 'keepveil'],
  [cargoHome, 'cargo'],
].filter(Boolean);
const flags = remaps.map(([from, to]) => `--remap-path-prefix=${from}=${to}`);
// The encoded form survives spaces in paths, unlike RUSTFLAGS.
const env = { ...process.env, CARGO_HOME: cargoHome, CARGO_ENCODED_RUSTFLAGS: flags.join('\x1f') };
delete env.RUSTFLAGS;

const rawArgs = process.argv.slice(2);
const argv = rawArgs[0] === '--' ? rawArgs.slice(1) : rawArgs;
let target = '';
const extraArgs = [];
for (let i = 0; i < argv.length; i += 1) {
  const arg = argv[i];
  if (arg === '--target' || arg === '-t') {
    const val = argv[i + 1];
    if (!val || val.startsWith('-')) {
      console.error(`Missing value for ${arg}`);
      process.exit(1);
    }
    target = val;
    i += 1;
  } else if (arg.startsWith('--target=')) {
    target = arg.slice('--target='.length);
    if (!target) {
      console.error('Missing value for --target=');
      process.exit(1);
    }
  } else if (arg.startsWith('-t=')) {
    target = arg.slice('-t='.length);
    if (!target) {
      console.error('Missing value for -t=');
      process.exit(1);
    }
  } else {
    extraArgs.push(arg);
  }
}

execFileSync(
  process.execPath,
  [join(root, 'scripts/prepare-host.mjs'), ...(target ? ['--target', target] : [])],
  { cwd: root, env, stdio: 'inherit' },
);
// pnpm is a .cmd shim on Windows, which needs a shell to launch.
const updaterConfig = process.env.TAURI_SIGNING_PRIVATE_KEY
  ? ['--config', 'src-tauri/tauri.updater.conf.json']
  : [];

const hasMacProfile = process.platform === 'darwin' && Boolean(process.env.APPLE_PROVISIONING_PROFILE_PATH);
let macProfileConfigPath = '';
const macProfileConfig = [];
let tauriExtraArgs = extraArgs;
let appOnly = false;
let buildEnv = env;

if (hasMacProfile) {
  const signingIdentity = process.env.APPLE_SIGNING_IDENTITY;
  if (!signingIdentity) {
    console.error('APPLE_SIGNING_IDENTITY is required when APPLE_PROVISIONING_PROFILE_PATH is set');
    process.exit(1);
  }
  const profilePath = resolve(process.env.APPLE_PROVISIONING_PROFILE_PATH);
  if (!existsSync(profilePath)) {
    console.error(`APPLE_PROVISIONING_PROFILE_PATH does not exist: ${profilePath}`);
    process.exit(1);
  }

  // Strip caller --bundles/-b args and build only Keepveil.app first so we can re-sign sidecars
  // without restricted entitlements before notarization, updater archiving, and DMG creation.
  const filtered = [];
  let requestedBundles = null;
  for (let i = 0; i < extraArgs.length; i += 1) {
    const arg = extraArgs[i];
    if (arg === '--bundles' || arg === '-b') {
      const val = extraArgs[i + 1];
      if (!val || val.startsWith('-')) {
        console.error(`Missing value for ${arg}`);
        process.exit(1);
      }
      requestedBundles = val;
      i += 1;
    } else if (arg.startsWith('--bundles=')) {
      requestedBundles = arg.slice('--bundles='.length);
    } else if (arg.startsWith('-b=')) {
      requestedBundles = arg.slice('-b='.length);
    } else {
      filtered.push(arg);
    }
  }
  appOnly = requestedBundles !== null && requestedBundles.split(',').map((s) => s.trim()).filter(Boolean).every((b) => b === 'app');
  tauriExtraArgs = [...filtered, '--bundles', 'app'];

  // Defer notarization until after sidecars have been re-signed without Entitlements.plist.
  buildEnv = { ...env };
  for (const key of ['APPLE_API_KEY', 'APPLE_API_KEY_PATH', 'APPLE_API_ISSUER', 'APPLE_ID', 'APPLE_PASSWORD', 'APPLE_TEAM_ID']) {
    delete buildEnv[key];
  }

  macProfileConfigPath = join(tmpdir(), `keepveil-macos-profile-${process.pid}.json`);
  writeFileSync(
    macProfileConfigPath,
    JSON.stringify({
      bundle: {
        macOS: {
          entitlements: 'Entitlements.plist',
          files: {
            'embedded.provisionprofile': profilePath,
          },
        },
      },
    }),
    'utf8',
  );
  macProfileConfig.push('--config', macProfileConfigPath);
}

try {
  execFileSync(
    'pnpm',
    [
      'tauri',
      'build',
      '--config',
      'src-tauri/tauri.bundle.conf.json',
      ...updaterConfig,
      ...macProfileConfig,
      ...(target ? ['--target', target] : []),
      ...tauriExtraArgs,
    ],
    {
      cwd: join(root, 'apps/desktop'),
      env: buildEnv,
      stdio: 'inherit',
      shell: process.platform === 'win32',
    },
  );

  if (hasMacProfile) {
    const signingIdentity = process.env.APPLE_SIGNING_IDENTITY;
    const entitlementsPath = join(root, 'apps/desktop/src-tauri/Entitlements.plist');
    const macosBundleDir = target
      ? join(root, 'target', target, 'release', 'bundle', 'macos')
      : join(root, 'target', 'release', 'bundle', 'macos');
    const appPath = join(macosBundleDir, 'Keepveil.app');
    if (!existsSync(appPath)) {
      throw new Error(`Expected macOS app bundle at ${appPath}`);
    }

    // Re-sign standalone sidecars WITHOUT Entitlements.plist: macOS AMFI SIGKILLs (137)
    // executables in Contents/MacOS/ that claim application-identifier / keychain-access-groups
    // because embedded.provisionprofile only covers the outer app bundle.
    for (const sidecar of ['keepveil-host', 'keepveil-cli']) {
      const sidecarPath = join(appPath, 'Contents', 'MacOS', sidecar);
      if (existsSync(sidecarPath)) {
        execFileSync(
          'codesign',
          ['--force', '--options', 'runtime', '--timestamp', '--sign', signingIdentity, sidecarPath],
          { stdio: 'inherit' },
        );
      }
    }

    // Re-sign the main executable and outer .app bundle WITH Entitlements.plist.
    execFileSync(
      'codesign',
      ['--force', '--options', 'runtime', '--timestamp', '--entitlements', entitlementsPath, '--sign', signingIdentity, join(appPath, 'Contents', 'MacOS', 'keepveil')],
      { stdio: 'inherit' },
    );
    execFileSync(
      'codesign',
      ['--force', '--options', 'runtime', '--timestamp', '--entitlements', entitlementsPath, '--sign', signingIdentity, appPath],
      { stdio: 'inherit' },
    );
    execFileSync('codesign', ['--verify', '--deep', '--strict', '--verbose=2', appPath], { stdio: 'inherit' });

    if (!appOnly) {
      if (process.env.APPLE_API_KEY && process.env.APPLE_API_ISSUER && process.env.APPLE_API_KEY_PATH) {
        const tmpZip = join(tmpdir(), `keepveil-notarize-${process.pid}.zip`);
        try {
          execFileSync('ditto', ['-c', '-k', '--keepParent', appPath, tmpZip], { stdio: 'inherit' });
          execFileSync(
            'xcrun',
            [
              'notarytool',
              'submit',
              tmpZip,
              '--key',
              process.env.APPLE_API_KEY_PATH,
              '--key-id',
              process.env.APPLE_API_KEY,
              '--issuer',
              process.env.APPLE_API_ISSUER,
              '--wait',
            ],
            { stdio: 'inherit' },
          );
          execFileSync('xcrun', ['stapler', 'staple', appPath], { stdio: 'inherit' });
        } finally {
          rmSync(tmpZip, { force: true });
        }
      }

      if (process.env.TAURI_SIGNING_PRIVATE_KEY) {
        const tarPath = join(macosBundleDir, 'Keepveil.app.tar.gz');
        execFileSync('tar', ['-czf', tarPath, '-C', macosBundleDir, 'Keepveil.app'], { stdio: 'inherit' });
        execFileSync('pnpm', ['tauri', 'signer', 'sign', tarPath], {
          cwd: join(root, 'apps/desktop'),
          env,
          stdio: 'inherit',
        });
      }

      const tauriConf = JSON.parse(readFileSync(join(root, 'apps/desktop/src-tauri/tauri.conf.json'), 'utf8'));
      const version = tauriConf.version;
      const archLabel = target.startsWith('x86_64')
        ? 'x64'
        : target.startsWith('aarch64')
          ? 'aarch64'
          : process.arch === 'arm64'
            ? 'aarch64'
            : 'x64';
      const dmgDir = target
        ? join(root, 'target', target, 'release', 'bundle', 'dmg')
        : join(root, 'target', 'release', 'bundle', 'dmg');
      mkdirSync(dmgDir, { recursive: true });
      const dmgPath = join(dmgDir, `Keepveil_${version}_${archLabel}.dmg`);
      const stage = mkdtempSync(join(tmpdir(), 'keepveil-dmg-'));
      try {
        execFileSync('ditto', [appPath, join(stage, 'Keepveil.app')], { stdio: 'inherit' });
        symlinkSync('/Applications', join(stage, 'Applications'));
        execFileSync(
          'hdiutil',
          ['create', '-volname', 'Keepveil', '-srcfolder', stage, '-ov', '-format', 'UDZO', dmgPath],
          { stdio: 'inherit' },
        );
      } finally {
        rmSync(stage, { recursive: true, force: true });
      }
    }
  }
} finally {
  if (macProfileConfigPath) {
    rmSync(macProfileConfigPath, { force: true });
  }
}
