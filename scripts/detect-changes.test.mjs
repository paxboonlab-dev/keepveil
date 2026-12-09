import assert from 'node:assert/strict';
import test from 'node:test';
import { classifyChanges, isCargoVersionOnly } from './detect-changes.mjs';

test('desktop frontend only enables desktop_frontend without rust, extension, android, or ios', () => {
  const r = classifyChanges(['apps/desktop/src/screens/AuthShell.tsx'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: true,
    desktop_rust: false,
    desktop: true,
    extension: false,
    android: false,
    ios: false,
  });
});

test('desktop rust only enables desktop_rust and keeps android/extension/ios disabled', () => {
  const r = classifyChanges(['apps/desktop/src-tauri/src/updater.rs'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: true,
    desktop: true,
    extension: false,
    android: false,
    ios: false,
  });
});

test('vault-agent / vault-ipc changes stay on desktop_rust only', () => {
  const r = classifyChanges(['crates/vault-agent/src/proxy.rs', 'crates/vault-ipc/src/lib.rs'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: true,
    desktop: true,
    extension: false,
    android: false,
    ios: false,
  });
});

test('vault-core changes trigger desktop, android, and ios', () => {
  const r = classifyChanges(['crates/vault-core/src/webdav.rs'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: true,
    desktop: true,
    extension: false,
    android: true,
    ios: true,
  });
});

test('vault-ffi changes trigger desktop, android, and ios', () => {
  const r = classifyChanges(['crates/vault-ffi/src/lib.rs'], { mode: 'release' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: true,
    desktop: true,
    extension: false,
    android: true,
    ios: true,
  });
});

test('extension changes trigger extension only', () => {
  const r = classifyChanges(['apps/extension/src/popup/App.tsx'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: false,
    desktop: false,
    extension: true,
    android: false,
    ios: false,
  });
});

test('android changes trigger android only', () => {
  const r = classifyChanges(['apps/android/app/src/main/java/com/keepveil/MainActivity.kt'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: false,
    desktop: false,
    extension: false,
    android: true,
    ios: false,
  });
});

test('ios changes trigger ios only', () => {
  const r = classifyChanges(['apps/ios/Sources/KeepveilApp.swift'], { mode: 'release' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: false,
    desktop: false,
    extension: false,
    android: false,
    ios: true,
  });
});

test('docs and landing page changes skip all app builds', () => {
  const r = classifyChanges(['README.md', 'SECURITY.md', 'site/index.html'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: false,
    desktop: false,
    extension: false,
    android: false,
    ios: false,
  });
});

test('release mode ignores version-only Cargo.toml and Cargo.lock bumps for android/ios', () => {
  const sampleDiff = `@@ -14 +14 @@
-version = "0.1.1"
+version = "0.1.2"`;
  assert.equal(isCargoVersionOnly(sampleDiff), true);

  const r = classifyChanges(
    ['Cargo.toml', 'Cargo.lock', 'apps/desktop/package.json', 'apps/desktop/src-tauri/tauri.conf.json'],
    { mode: 'release', cargoVersionOnly: true },
  );
  assert.deepEqual(r, {
    desktop_frontend: true,
    desktop_rust: true,
    desktop: true,
    extension: false,
    android: false,
    ios: false,
  });
});

test('Cargo.toml dependency changes still trigger android and ios in release mode', () => {
  const depDiff = `@@ -22 +22 @@
-serde = { version = "1", features = ["derive"] }
+serde = { version = "1.0.210", features = ["derive"] }`;
  assert.equal(isCargoVersionOnly(depDiff), false);

  const r = classifyChanges(['Cargo.toml'], { mode: 'release', cargoVersionOnly: false });
  assert.deepEqual(r, {
    desktop_frontend: false,
    desktop_rust: true,
    desktop: true,
    extension: false,
    android: true,
    ios: true,
  });
});

test('ci workflow self-edit triggers all CI checks', () => {
  const r = classifyChanges(['.github/workflows/ci.yml'], { mode: 'ci' });
  assert.deepEqual(r, {
    desktop_frontend: true,
    desktop_rust: true,
    desktop: true,
    extension: true,
    android: true,
    ios: false,
  });
});
