use crate::config::{
    AppConfig, ThemePreference, import_printer_site, require_listen_port, sanitize_listen_address,
};
use crate::state::AppState;
use crate::{apply_settings_window_theme, autostart_registration_allowed, tray_status};
use std::sync::Arc;
use tauri::AppHandle;

#[tauri::command]
pub async fn get_config(state: tauri::State<'_, Arc<AppState>>) -> Result<AppConfig, String> {
    Ok(state.config.read().await.clone())
}

#[tauri::command]
pub async fn get_http_status(state: tauri::State<'_, Arc<AppState>>) -> Result<String, String> {
    Ok(state.http_status().await)
}

#[tauri::command]
#[allow(clippy::too_many_arguments)] // Tauri injects State/AppHandle; settings stay flat for invoke()
pub async fn save_settings(
    state: tauri::State<'_, Arc<AppState>>,
    listen_address: String,
    port: u16,
    launch_at_login: bool,
    browser_print_compatible: bool,
    debug_logging: bool,
    allow_local_scripts: bool,
    theme: ThemePreference,
    app: AppHandle,
) -> Result<AppConfig, String> {
    let port = require_listen_port(port)?;
    let listen_address = sanitize_listen_address(&listen_address);
    use tauri_plugin_autostart::ManagerExt;
    let autostart = app.autolaunch();
    let mut theme_changed = false;
    let updated = state
        .update_config_with_autostart(
            |cfg| {
                theme_changed = theme != cfg.theme;
                cfg.listen_address = listen_address;
                cfg.port = port;
                cfg.launch_at_login = launch_at_login;
                cfg.browser_print_compatible = browser_print_compatible;
                cfg.debug_logging = debug_logging;
                cfg.allow_local_scripts = allow_local_scripts;
                cfg.theme = theme;
                Ok(())
            },
            |enabled| {
                if !autostart_registration_allowed() {
                    return Ok(enabled);
                }
                let previous = autostart.is_enabled().map_err(|e| e.to_string())?;
                if previous != enabled {
                    if enabled {
                        autostart.enable()
                    } else {
                        autostart.disable()
                    }
                    .map_err(|e| e.to_string())?;
                }
                Ok(previous)
            },
        )
        .await?;
    if theme_changed {
        apply_settings_window_theme(&app, theme);
    }
    Ok(updated)
}

#[tauri::command]
pub async fn import_printers_and_websites(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    payload: String,
) -> Result<AppConfig, String> {
    let updated = state
        .update_config(|cfg| import_printer_site(cfg, &payload))
        .await?;
    tray_status::schedule_default_printer_check(&app);
    tray_status::schedule_refresh(&app);
    Ok(updated)
}
