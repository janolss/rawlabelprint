use crate::config::{AppConfig, Connection, PrinterInfo, parse_ip_address};
use crate::print::{PrinterInfoRow, PrinterStatus, get_printer_sgd_info};
use crate::state::AppState;
use crate::tray_status;
use crate::usb_discovery::search_all_printers;
use std::sync::Arc;
use tauri::AppHandle;

#[tauri::command]
pub async fn discover_printers() -> Result<Vec<PrinterInfo>, String> {
    let printers = tauri::async_runtime::spawn_blocking(search_all_printers)
        .await
        .map_err(|e| e.to_string())??;
    Ok(printers)
}

#[tauri::command]
pub async fn set_default_printer(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    printer: PrinterInfo,
) -> Result<AppConfig, String> {
    let updated = state
        .update_config(|cfg| {
            cfg.upsert_printer(printer, true);
            Ok(())
        })
        .await?;
    tray_status::schedule_default_printer_check(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn save_printer(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    printer: PrinterInfo,
    make_default: bool,
) -> Result<AppConfig, String> {
    let updated = state
        .update_config(|cfg| {
            cfg.upsert_printer(printer, make_default);
            Ok(())
        })
        .await?;
    tray_status::schedule_default_printer_check(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn add_manual_printer(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    name: String,
    address: String,
    print_port: u16,
    make_default: bool,
) -> Result<AppConfig, String> {
    let address = parse_ip_address(&address)?;
    let printer = PrinterInfo {
        name: Some(if name.trim().is_empty() {
            address.clone()
        } else {
            name
        }),
        model: "Manual".into(),
        firmware: String::new(),
        serial_number: String::new(),
        address,
        port: 0,
        print_port: if print_port == 0 { 9100 } else { print_port },
        config_port: 80,
        connection: Connection::Network,
        capture_path: None,
    };
    let updated = state
        .update_config(|cfg| {
            cfg.upsert_printer(printer, make_default);
            Ok(())
        })
        .await?;
    tray_status::schedule_default_printer_check(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn add_virtual_printer(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    name: String,
    capture_path: Option<String>,
    make_default: bool,
) -> Result<AppConfig, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Name is required".into());
    }
    let capture_path = capture_path.and_then(|path| {
        let trimmed = path.trim().to_string();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    });
    let printer = PrinterInfo {
        name: Some(name.to_string()),
        model: String::new(),
        firmware: String::new(),
        serial_number: String::new(),
        address: name.to_string(),
        port: 0,
        print_port: 0,
        config_port: 0,
        connection: Connection::Virtual,
        capture_path,
    };
    let updated = state
        .update_config(|cfg| {
            cfg.upsert_printer(printer, make_default);
            Ok(())
        })
        .await?;
    tray_status::schedule_default_printer_check(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn update_printer(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    original_address: String,
    name: String,
    address: String,
    print_port: u16,
    capture_path: Option<String>,
) -> Result<AppConfig, String> {
    let updated = state
        .update_config(|cfg| {
            cfg.update_printer(
                &original_address,
                if name.trim().is_empty() {
                    None
                } else {
                    Some(name)
                },
                address,
                print_port,
                capture_path,
            )
        })
        .await?;
    tray_status::schedule_default_printer_check(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn remove_added_printer(
    app: AppHandle,
    state: tauri::State<'_, Arc<AppState>>,
    address: String,
) -> Result<AppConfig, String> {
    let updated = state
        .update_config(|cfg| {
            cfg.remove_printer(&address);
            Ok(())
        })
        .await?;
    tray_status::schedule_default_printer_check(&app);
    Ok(updated)
}

#[tauri::command]
pub async fn check_printer_status(
    state: tauri::State<'_, Arc<AppState>>,
    printer: PrinterInfo,
) -> Result<PrinterStatus, String> {
    state.probe_status(printer).await
}

#[tauri::command]
pub async fn get_printer_info(
    state: tauri::State<'_, Arc<AppState>>,
    printer: PrinterInfo,
) -> Result<Vec<PrinterInfoRow>, String> {
    let permit = state
        .try_probe()
        .ok_or("Printer info request limit reached. Retry shortly.")?;
    tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        get_printer_sgd_info(&printer)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn test_print(
    state: tauri::State<'_, Arc<AppState>>,
    printer: Option<PrinterInfo>,
) -> Result<(), String> {
    let target = match printer {
        Some(p) => p,
        None => state
            .config
            .read()
            .await
            .default_printer
            .clone()
            .ok_or_else(|| "No default printer selected".to_string())?,
    };
    // Minimal ZPL test label
    let zpl = "^XA^FO50,50^A0N,40,40^FDRawLabelPrint OK^FS^XZ";
    let logged = target.clone();
    let zpl_for_send = zpl.to_string();
    let result = tauri::async_runtime::spawn_blocking(move || {
        crate::print::send_raw_to_printer(&target, &zpl_for_send)
    })
    .await
    .map_err(|e| e.to_string())?;
    state
        .record_print_log("test_print", &logged, zpl.as_bytes(), result.clone())
        .await;
    result
}
