use crate::print_log::PrintLogSummary;
use crate::state::AppState;
use std::sync::Arc;

#[tauri::command]
pub async fn get_print_log(
    state: tauri::State<'_, Arc<AppState>>,
) -> Result<Vec<PrintLogSummary>, String> {
    Ok(state.print_log.list_summaries())
}

#[tauri::command]
pub async fn clear_print_log(state: tauri::State<'_, Arc<AppState>>) -> Result<(), String> {
    state.print_log.clear();
    Ok(())
}

#[tauri::command]
pub async fn resend_print_log(
    state: tauri::State<'_, Arc<AppState>>,
    id: u64,
) -> Result<(), String> {
    state.resend_print_log(id).await
}
