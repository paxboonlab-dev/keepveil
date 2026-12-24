//! Signed desktop application update commands powered by `tauri-plugin-updater`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Runtime, State};
use tauri_plugin_updater::UpdaterExt;
use vault_core::{Error, Result};

use crate::autolock;
use crate::state::AppState;

/// Metadata returned to the frontend when a signed update is available.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// Progress event emitted on `"update:progress"` while downloading an update.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateProgress {
    pub event: &'static str,
    pub downloaded: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// Return the running desktop application version.
#[tauri::command]
pub fn app_version<R: Runtime>(app: AppHandle<R>) -> String {
    app.package_info().version.to_string()
}

/// Check the configured endpoints for a newer signed desktop release.
#[tauri::command]
pub async fn update_check<R: Runtime>(app: AppHandle<R>, state: State<'_, AppState>) -> Result<Option<UpdateInfo>> {
    let updater = app
        .updater()
        .map_err(|e| Error::Other(format!("updater unavailable: {e}")))?;
    let update = updater
        .check()
        .await
        .map_err(|e| Error::Other(format!("update check failed: {e}")))?;

    let mut pending = state.pending_update.lock().await;
    let Some(update) = update else {
        *pending = None;
        return Ok(None);
    };

    let info = UpdateInfo {
        version: update.version.clone(),
        current_version: update.current_version.clone(),
        date: update.date.map(|d| d.to_string()),
        body: update.body.clone(),
    };
    *pending = Some(update);
    Ok(Some(info))
}

#[cfg(target_os = "windows")]
fn stop_windows_sidecars() {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    for image in ["keepveil-cli.exe", "keepveil-host.exe"] {
        let _ = Command::new("taskkill")
            .args(["/IM", image, "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
}

/// Download, signature-verify, and install the previously checked update.
#[tauri::command]
pub async fn update_install<R: Runtime>(app: AppHandle<R>, state: State<'_, AppState>) -> Result<()> {
    let update = state
        .pending_update
        .lock()
        .await
        .take()
        .ok_or_else(|| Error::InvalidArgument("no pending update; check for updates first".into()))?;

    let downloaded = Arc::new(AtomicU64::new(0));
    let last_total = Arc::new(AtomicU64::new(0));
    let _ = app.emit(
        "update:progress",
        UpdateProgress { event: "started", downloaded: 0, total: None },
    );

    let app_chunk = app.clone();
    let dl_counter = Arc::clone(&downloaded);
    let total_tracker = Arc::clone(&last_total);
    let bytes = match update
        .download(
            move |chunk_len, content_len| {
                let total_dl = dl_counter.fetch_add(chunk_len as u64, Ordering::Relaxed) + chunk_len as u64;
                if let Some(t) = content_len {
                    total_tracker.store(t, Ordering::Relaxed);
                }
                let _ = app_chunk.emit(
                    "update:progress",
                    UpdateProgress {
                        event: "progress",
                        downloaded: total_dl,
                        total: content_len,
                    },
                );
            },
            || {},
        )
        .await
    {
        Ok(bytes) => bytes,
        Err(e) => {
            *state.pending_update.lock().await = Some(update);
            return Err(Error::Other(format!("update download failed: {e}")));
        }
    };

    // Lock the vault and revoke active agent leases only after signature verification succeeds,
    // right before the installer swaps or restarts the executable.
    autolock::lock(&app).await;

    // On Windows, running sidecars (MCP `keepveil-cli.exe`, browser native-messaging host
    // `keepveil-host.exe`) hold file locks that make the NSIS updater abort with "Can't write".
    #[cfg(target_os = "windows")]
    stop_windows_sidecars();

    if let Err(e) = update.install(bytes) {
        *state.pending_update.lock().await = Some(update);
        return Err(Error::Other(format!("update install failed: {e}")));
    }

    let final_dl = downloaded.load(Ordering::Relaxed);
    let total_val = last_total.load(Ordering::Relaxed);
    let _ = app.emit(
        "update:progress",
        UpdateProgress {
            event: "finished",
            downloaded: final_dl,
            total: (total_val > 0).then_some(total_val),
        },
    );
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
fn macos_app_bundle_root(exe: &std::path::Path) -> Option<std::path::PathBuf> {
    let macos_dir = exe.parent()?;
    if macos_dir.file_name() != Some(std::ffi::OsStr::new("MacOS")) {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name() != Some(std::ffi::OsStr::new("Contents")) {
        return None;
    }
    let bundle_root = contents_dir.parent()?;
    if bundle_root.extension() != Some(std::ffi::OsStr::new("app")) {
        return None;
    }
    Some(bundle_root.to_path_buf())
}

#[cfg(target_os = "macos")]
fn relaunch_macos_after_exit(app: &AppHandle<impl Runtime>) -> bool {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};

    let Some(bundle_root) = std::env::current_exe()
        .ok()
        .and_then(|p| macos_app_bundle_root(&p))
    else {
        return false;
    };

    // Tauri's default `app.restart()` runs `/usr/bin/open -n <bundle>` before exiting,
    // which causes macOS LaunchServices to create a second unpinned Dock tile while the
    // old process is still alive. Wait for this PID to exit first, then open normally.
    const SCRIPT: &str = r#"pid="$1"
bundle="$2"
i=0
while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 100 ]; do
  sleep 0.05
  i=$((i + 1))
done
sleep 0.15
exec /usr/bin/open "$bundle""#;

    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(SCRIPT)
        .arg("keepveil-relaunch")
        .arg(std::process::id().to_string())
        .arg(&bundle_root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);

    match cmd.spawn() {
        Ok(_) => {
            app.exit(0);
            true
        }
        Err(e) => {
            tracing::warn!("failed to spawn macOS post-exit relauncher: {e}");
            false
        }
    }
}

/// Restart the desktop application to launch the newly installed version.
#[tauri::command]
pub fn app_restart<R: Runtime>(app: AppHandle<R>) {
    #[cfg(target_os = "macos")]
    if relaunch_macos_after_exit(&app) {
        return;
    }
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::UiSettings;

    #[test]
    fn update_dtos_serialize_camel_case() {
        let info = UpdateInfo {
            version: "0.4.0".into(),
            current_version: "0.3.1".into(),
            date: Some("2026-12-09T00:00:00Z".into()),
            body: Some("Release notes".into()),
        };
        let v = serde_json::to_value(&info).unwrap();
        assert_eq!(v["version"], "0.4.0");
        assert_eq!(v["currentVersion"], "0.3.1");
        assert_eq!(v["date"], "2026-12-09T00:00:00Z");
        assert_eq!(v["body"], "Release notes");

        let progress = UpdateProgress { event: "progress", downloaded: 1024, total: Some(2048) };
        let p = serde_json::to_value(&progress).unwrap();
        assert_eq!(p["event"], "progress");
        assert_eq!(p["downloaded"], 1024);
        assert_eq!(p["total"], 2048);
    }

    #[test]
    fn ui_settings_defaults_and_backwards_compat() {
        let defaults = UiSettings::default();
        assert!(defaults.auto_check_updates);

        let legacy: UiSettings =
            serde_json::from_str(r#"{"theme":"dark","language":"en","siteIcons":true}"#).unwrap();
        assert!(legacy.auto_check_updates);

        let disabled: UiSettings =
            serde_json::from_str(r#"{"theme":"dark","language":"en","autoCheckUpdates":false}"#)
                .unwrap();
        assert!(!disabled.auto_check_updates);
    }

    #[test]
    fn macos_app_bundle_root_parses_bundle_paths() {
        use std::path::{Path, PathBuf};

        assert_eq!(
            macos_app_bundle_root(Path::new("/Applications/Keepveil.app/Contents/MacOS/keepveil")),
            Some(PathBuf::from("/Applications/Keepveil.app"))
        );
        assert_eq!(
            macos_app_bundle_root(Path::new(
                "/Users/alice/My Apps/Keepveil.app/Contents/MacOS/keepveil"
            )),
            Some(PathBuf::from("/Users/alice/My Apps/Keepveil.app"))
        );
        assert_eq!(macos_app_bundle_root(Path::new("/usr/local/bin/keepveil")), None);
        assert_eq!(
            macos_app_bundle_root(Path::new("/Applications/Keepveil.app/Contents/Resources/keepveil")),
            None
        );
        assert_eq!(
            macos_app_bundle_root(Path::new("/tmp/Keepveil/Contents/MacOS/keepveil")),
            None
        );
    }
}
