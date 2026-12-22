mod commands;
mod config;
mod discovery;
mod http_server;
#[cfg(target_os = "linux")]
mod linux_tray;
#[cfg(target_os = "linux")]
mod linux_xdg;
#[cfg(target_os = "macos")]
mod local_network;
mod print;
mod print_log;
mod state;
mod tray_icon;
mod tray_status;
mod update_check;
mod usb_discovery;

use config::{ThemePreference, load_config};
use state::AppState;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::path::BaseDirectory;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Theme, WindowEvent};
use tauri_plugin_autostart::MacosLauncher;
use tauri_plugin_opener::OpenerExt;
use tray_icon::{PlatformStyle, TrayKind};
use tray_status::TrayStatusState;
use update_check::UpdateState;

/// Rendered HTML (from `docs/getting-started.md` via `npm run docs:getting-started`).
const GETTING_STARTED_REL: &str = "docs/getting-started.html";

/// LaunchAgent must not point at `target/debug` (breaks Local Network / identity).
fn autostart_registration_allowed() -> bool {
    !cfg!(debug_assertions)
}

fn show_settings(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Sync native titlebar/chrome with the Settings theme preference.
fn apply_settings_window_theme(app: &AppHandle, preference: ThemePreference) {
    let Some(window) = app.get_webview_window("settings") else {
        return;
    };
    let theme = match preference {
        ThemePreference::System => None,
        ThemePreference::Light => Some(Theme::Light),
        ThemePreference::Dark => Some(Theme::Dark),
    };
    let result = window.set_theme(theme);
    if let Err(err) = result {
        tracing::warn!("Failed to set settings window theme: {err}");
    }
}

/// Bundled resource in release; repo file next to `src-tauri` in `tauri dev`.
fn getting_started_path(app: &AppHandle) -> Result<PathBuf, String> {
    if let Ok(bundled) = app
        .path()
        .resolve(GETTING_STARTED_REL, BaseDirectory::Resource)
        && bundled.is_file()
    {
        return Ok(bundled);
    }

    let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join(GETTING_STARTED_REL);
    let dev = dev
        .canonicalize()
        .map_err(|err| format!("Getting Started guide not found: {err}"))?;
    if dev.is_file() {
        return Ok(dev);
    }
    Err(format!(
        "Getting Started guide not found at {}",
        dev.display()
    ))
}

fn open_getting_started(app: &AppHandle) {
    match getting_started_path(app) {
        Ok(path) => {
            if let Err(err) = app.opener().open_path(path.to_string_lossy(), None::<&str>) {
                tracing::error!("Failed to open Getting Started guide: {err}");
            }
        }
        Err(err) => tracing::error!("{err}"),
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();

    // Single-instance must be registered first so a second launch never boots HTTP/tray.
    let mut builder = tauri::Builder::default();
    #[cfg(any(target_os = "macos", windows, target_os = "linux"))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_settings(app);
        }));
    }

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![]),
        ))
        .setup(|app| {
            // Hide from dock on macOS (menu bar / tray agent).
            // Briefly use Regular first so the Local Network permission dialog can appear.
            #[cfg(target_os = "macos")]
            {
                app.set_activation_policy(tauri::ActivationPolicy::Regular);
                std::thread::spawn(|| {
                    local_network::trigger_local_network_permission_prompt();
                });
                let handle = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    let _ = handle.set_activation_policy(tauri::ActivationPolicy::Accessory);
                });
            }

            // COSMIC/Wayland resolve dock icons via user XDG dirs, not the AppImage mount.
            #[cfg(target_os = "linux")]
            if let Err(err) = linux_xdg::ensure_desktop_integration() {
                tracing::warn!("Failed to install desktop/icon integration: {err}");
            }

            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("RawLabelPrint"));
            std::fs::create_dir_all(&app_data_dir).map_err(|err| {
                format!(
                    "Could not create config directory {}: {err}",
                    app_data_dir.display()
                )
            })?;

            let config = load_config(&app_data_dir)
                .map_err(|err| format!("Failed to load application configuration: {err}"))?;
            let state = Arc::new(AppState::new(app_data_dir, config.clone()));

            let weak_state = Arc::downgrade(&state);
            tauri::async_runtime::spawn(async move {
                let mut cleanup = tokio::time::interval(std::time::Duration::from_secs(15));
                loop {
                    cleanup.tick().await;
                    let Some(state) = weak_state.upgrade() else {
                        break;
                    };
                    state.sessions.purge_idle_sessions();
                }
            });

            // Open Settings when a new website needs print approval.
            let mut pending_rx = state.subscribe_pending_origins();
            let app_for_pending = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match pending_rx.recv().await {
                        Ok(origin) => {
                            tracing::info!("Print approval needed for origin {origin}");
                            let _ = app_for_pending.emit("origin-pending", &origin);
                            show_settings(&app_for_pending);
                            tray_status::schedule_refresh(&app_for_pending);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // Start HTTP server
            let state_for_http = state.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = state_for_http.start_http().await {
                    tracing::error!("HTTP server failed to start: {e}");
                }
            });

            // Sync autostart with saved preference (release builds only).
            if config.launch_at_login && autostart_registration_allowed() {
                use tauri_plugin_autostart::ManagerExt;
                if let Err(err) = app.autolaunch().enable() {
                    tracing::error!("Failed to enable autostart: {err}");
                }
            } else if config.launch_at_login {
                tracing::info!("Skipping autostart sync in debug/dev build");
            }

            app.manage(state);

            // Keep enabled so the label uses normal menu text color (disabled items are
            // nearly invisible on macOS dark menu bar menus).
            let app_name_i =
                MenuItem::with_id(app, "app_name", "RawLabelPrint", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let show_i = MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let help_i = MenuItem::with_id(
                app,
                "getting_started",
                "Getting Started…",
                true,
                None::<&str>,
            )?;
            let quit_i = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&app_name_i, &sep, &show_i, &help_i, &quit_i])?;

            let tray_tooltip = format!("RawLabelPrint {}", env!("CARGO_PKG_VERSION"));
            let tray_status = TrayStatusState::new(menu.clone());
            #[cfg(target_os = "linux")]
            {
                let on_dark = linux_tray::prefers_dark_ui();
                tray_status.set_on_dark(on_dark);
            }
            let initial_style = {
                #[cfg(target_os = "macos")]
                {
                    PlatformStyle::MacTemplate
                }
                #[cfg(target_os = "linux")]
                {
                    PlatformStyle::Linux {
                        on_dark: tray_status.on_dark(),
                    }
                }
                #[cfg(target_os = "windows")]
                {
                    PlatformStyle::WindowsColor
                }
                #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
                {
                    PlatformStyle::Linux { on_dark: false }
                }
            };
            let tray_icon_image = tray_icon::build(TrayKind::Idle, initial_style)?;
            app.manage(UpdateState::new(menu.clone()));
            app.manage(tray_status);
            let tray = TrayIconBuilder::with_id(update_check::TRAY_ID)
                .menu(&menu)
                .tooltip(&tray_tooltip)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "app_name" | "settings" => show_settings(app),
                    "getting_started" => open_getting_started(app),
                    update_check::TRAY_ITEM_ID => update_check::activate_tray_item(app),
                    tray_status::PENDING_ITEM_ID | tray_status::OFFLINE_ITEM_ID => {
                        show_settings(app)
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_settings(tray.app_handle());
                    }
                });
            // Template icons are a macOS menu-bar convention; on Linux they often render blank/grey.
            #[cfg(target_os = "macos")]
            let tray = tray.icon_templated(tray_icon_image);
            #[cfg(not(target_os = "macos"))]
            let tray = tray.icon(tray_icon_image);
            let _built = tray.build(app)?;
            #[cfg(target_os = "linux")]
            linux_tray::follow_color_scheme(app.handle().clone());

            tray_status::spawn_default_printer_poll(app.handle().clone());

            // Dev builds report an arbitrary version; manual "Check for updates" still works.
            if !cfg!(debug_assertions) {
                update_check::spawn_periodic_check(app.handle().clone());
            }

            // Close settings to tray instead of quitting
            if let Some(window) = app.get_webview_window("settings") {
                let win = window.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = win.hide();
                    }
                });
            }

            apply_settings_window_theme(app.handle(), config.theme);

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::settings::get_config,
            commands::settings::get_http_status,
            commands::settings::save_settings,
            commands::printers::discover_printers,
            commands::printers::set_default_printer,
            commands::printers::save_printer,
            commands::printers::add_manual_printer,
            commands::printers::add_virtual_printer,
            commands::settings::import_printers_and_websites,
            commands::printers::update_printer,
            commands::printers::remove_added_printer,
            commands::printers::check_printer_status,
            commands::printers::get_printer_info,
            commands::printers::test_print,
            commands::print_log::get_print_log,
            commands::print_log::clear_print_log,
            commands::print_log::resend_print_log,
            commands::websites::get_origin_permissions,
            commands::websites::approve_origin,
            commands::websites::deny_origin,
            commands::websites::remove_denied_origin,
            commands::websites::revoke_origin,
            commands::updates::get_update_status,
            commands::updates::check_for_updates,
            commands::updates::open_release_page,
            commands::updates::install_update
        ])
        .run(tauri::generate_context!())
        .expect("error while running RawLabelPrint");
}

#[cfg(test)]
mod getting_started_tests {
    use super::GETTING_STARTED_REL;
    use std::path::Path;

    #[test]
    fn guide_exists_in_repo() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join(GETTING_STARTED_REL);
        assert!(
            path.is_file(),
            "expected {} (run npm run docs:getting-started)",
            path.display()
        );
        let md = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("docs/getting-started.md");
        assert!(md.is_file(), "markdown source missing: {}", md.display());
    }
}
