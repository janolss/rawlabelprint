use crate::update_check::{self, UpdateState, UpdateStatus};
use tauri::AppHandle;

#[tauri::command]
pub fn get_update_status(state: tauri::State<'_, UpdateState>) -> UpdateStatus {
    state.snapshot()
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<UpdateStatus, String> {
    Ok(update_check::check_now(&app).await)
}

#[tauri::command]
pub fn open_release_page(app: AppHandle) -> Result<(), String> {
    update_check::open_release_page(&app)
}

#[tauri::command]
pub fn install_update(app: AppHandle) -> Result<(), String> {
    update_check::install_update(&app)
}
