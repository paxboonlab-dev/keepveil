//! Keepveil desktop backend.

pub mod agent;
pub mod agent_clients;
pub mod autolock;
pub mod biometric;
pub mod browser;
pub mod commands;
pub mod icons;
#[cfg(debug_assertions)]
mod debuglog;
pub mod secrets;
pub mod settings;
pub mod state;
pub mod store;
mod titlebar;
pub mod updater;

use std::path::PathBuf;
use std::time::Instant;

use tauri::{Manager, Runtime};
use tokio::sync::{broadcast, Mutex};

use crate::secrets::Secrets;
use crate::settings::Settings;
use crate::state::{AppState, Paths, SyncStatus};

/// Resolve config/data directories. `KEEPVEIL_CONFIG_DIR` / `KEEPVEIL_DATA_DIR` override the
/// platform defaults (used by tests and for running several profiles side by side).
fn resolve_paths<R: Runtime>(app: &tauri::App<R>) -> tauri::Result<Paths> {
    let config_dir = match std::env::var_os("KEEPVEIL_CONFIG_DIR") {
        Some(p) => PathBuf::from(p),
        None => app.path().app_config_dir()?,
    };
    let data_dir = match std::env::var_os("KEEPVEIL_DATA_DIR") {
        Some(p) => PathBuf::from(p),
        None => app.path().app_data_dir()?,
    };
    Ok(Paths { config_dir, data_dir })
}

/// Configure a Tauri builder with Keepveil's plugins, state, background tasks and commands.
pub fn configure<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    #[cfg(debug_assertions)]
    let builder = builder.on_page_load(|webview, payload| debuglog::on_page_load(&webview, payload));
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            // Register the updater plugin only when updater config is present so mock-runtime e2e tests stay lean.
            if app.config().plugins.0.contains_key("updater") {
                app.handle().plugin(tauri_plugin_updater::Builder::new().build())?;
            }
            let paths = resolve_paths(app)?;
            std::fs::create_dir_all(&paths.config_dir)?;
            std::fs::create_dir_all(&paths.data_dir)?;
            let settings = Settings::load(&paths.config_dir);
            let secrets = Secrets::new(&paths.config_dir);
            let app_secret = browser::ipc::load_or_create_secret(&secrets);
            let paired = AppState::load_paired(&paths.config_dir.join("paired.json"));
            let data_dir_for_icons = paths.data_dir.clone();
            let agent_ca = std::sync::Arc::new(
                vault_agent::LocalCa::load_or_create(&paths.data_dir)
                    .or_else(|_| vault_agent::LocalCa::generate())?,
            );
            let (push, _) = broadcast::channel(32);
            let (unlock_cancel, _) = broadcast::channel(8);
            let mode = settings.vault.mode;
            app.manage(AppState {
                paths,
                settings: Mutex::new(settings),
                vault: Mutex::new(None),
                sync: Mutex::new(SyncStatus::idle(mode)),
                webdav_sync: Mutex::new(()),
                paired: Mutex::new(paired),
                pairing: Mutex::new(Default::default()),
                cred_requests: Mutex::new(Default::default()),
                action_approvals: Mutex::new(Default::default()),
                unlock_prompt: Mutex::new(None),
                unlock_cancel,
                app_secret,
                last_activity: Mutex::new(Instant::now()),
                push,
                secrets,
                watcher: Mutex::new(None),
                icons: icons::IconService::new(&data_dir_for_icons),
                agent: std::sync::Arc::new(vault_agent::AgentBroker::new()),
                agent_proxy: Mutex::new(None),
                agent_ca,
                pending_update: Mutex::new(None),
            });
            let handle = app.handle().clone();
            #[cfg(debug_assertions)]
            if let Some(w) = app.get_webview_window("main") {
                let w2 = w.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
                    titlebar::log_traffic_lights(&w2);
                });
            }
            browser::ipc::spawn(handle.clone());
            agent::register_approval_handler(handle.clone());
            agent::spawn_change_forwarder(handle.clone());
            agent::spawn_ipc(handle.clone());
            let h_proxy = handle.clone();
            tauri::async_runtime::spawn(async move {
                agent::start_proxy_if_enabled(&h_proxy).await;
            });
            autolock::spawn(handle.clone());
            store::spawn_periodic(handle);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            #[cfg(debug_assertions)]
            debuglog::debug_log,
            commands::vault_status,
            commands::vault_create,
            commands::vault_unlock,
            commands::vault_unlock_biometric,
            commands::vault_lock,
            commands::vault_change_password,
            commands::biometric_status,
            commands::biometric_enable,
            commands::biometric_disable,
            commands::items_list,
            commands::item_get,
            commands::item_save,
            commands::item_delete,
            commands::item_restore,
            commands::item_purge,
            commands::item_touch,
            commands::totp_now,
            commands::password_generate,
            commands::folders_list,
            commands::folder_save,
            commands::folder_delete,
            commands::import_bitwarden_preview,
            commands::import_bitwarden,
            commands::settings_get,
            commands::settings_set,
            commands::cloud_folders_detect,
            commands::webdav_set_password,
            commands::webdav_test,
            commands::sync_now,
            commands::sync_status,
            commands::browser_integration_apply,
            commands::paired_browsers_list,
            commands::paired_browser_remove,
            commands::pairing_respond,
            commands::icon_get,
            commands::agent_status,
            commands::agent_leases_list,
            commands::agent_lease_revoke,
            commands::agent_leases_revoke_all,
            commands::agent_audit_list,
            commands::agent_audit_clear,
            commands::agent_credential_request_respond,
            commands::agent_clients_apply,
            commands::agent_cli_path,
            commands::agent_skill_content,
            commands::agent_skill_install,
            commands::agent_pending_unlock,
            commands::agent_unlock_wait_cancel,
            commands::agent_action_approval_respond,
            updater::app_version,
            updater::update_check,
            updater::update_install,
            updater::app_restart,
        ])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env().add_directive("keepveil=info".parse().unwrap()))
        .init();

    let mut builder = tauri::Builder::default();
    // A second copy would fail to claim the browser IPC socket and silently leave the extension
    // talking to the first one, so hand over to the running window instead. Separate profiles
    // (`KEEPVEIL_CONFIG_DIR`) may still run side by side.
    if std::env::var_os("KEEPVEIL_CONFIG_DIR").is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            commands::focus_main_window(app);
        }));
    }
    configure(builder)
        .run(tauri::generate_context!())
        .expect("error while running Keepveil");
}

#[cfg(test)]
mod e2e;
