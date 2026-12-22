use crate::config::AppConfig;
use crate::http_server::origin::{OriginPermissions, permissions_snapshot};
use crate::state::AppState;
use crate::tray_status;
use std::sync::Arc;
use tauri::AppHandle;

#[tauri::command]
pub async fn get_origin_permissions(
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<OriginPermissions, String> {
    Ok(permissions_snapshot(&state.http_shared()).await)
}

#[tauri::command]
pub async fn approve_origin(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    origin: String,
) -> Result<OriginPermissions, String> {
    let key = AppConfig::normalize_origin(&origin).ok_or("Invalid website origin")?;
    state
        .update_config(|cfg| {
            cfg.allow_origin(&key);
            Ok(())
        })
        .await?;
    tray_status::schedule_refresh(&app);
    Ok(permissions_snapshot(&state.http_shared()).await)
}

#[tauri::command]
pub async fn deny_origin(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    origin: String,
) -> Result<OriginPermissions, String> {
    let key = AppConfig::normalize_origin(&origin).ok_or("Invalid website origin")?;
    state
        .update_config(|cfg| {
            cfg.deny_origin(&key);
            Ok(())
        })
        .await?;
    tray_status::schedule_refresh(&app);
    Ok(permissions_snapshot(&state.http_shared()).await)
}

#[tauri::command]
pub async fn remove_denied_origin(
    state: tauri::State<'_, Arc<AppState>>,
    origin: String,
) -> Result<OriginPermissions, String> {
    state
        .update_config(|cfg| {
            cfg.remove_denied_origin(&origin);
            Ok(())
        })
        .await?;
    Ok(permissions_snapshot(&state.http_shared()).await)
}

#[tauri::command]
pub async fn revoke_origin(
    state: tauri::State<'_, Arc<AppState>>,
    origin: String,
) -> Result<OriginPermissions, String> {
    state
        .update_config(|cfg| {
            cfg.revoke_origin(&origin);
            Ok(())
        })
        .await?;
    Ok(permissions_snapshot(&state.http_shared()).await)
}
