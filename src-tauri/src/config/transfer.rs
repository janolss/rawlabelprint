use super::model::{default_config_port, default_print_port};
use super::origins::{MAX_DENIED_ORIGINS, normalize_origins};
use super::{AppConfig, Connection, PrinterInfo, parse_ip_address};
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrinterSiteFile {
    default_printer: Option<PrinterInfo>,
    added_printers: Vec<PrinterInfo>,
    allowed_origins: Vec<String>,
    denied_origins: Vec<String>,
}

fn prepare_imported_printer(mut printer: PrinterInfo) -> Result<PrinterInfo, String> {
    // Capture destinations must be selected on the machine that writes the file.
    printer.capture_path = None;
    printer.name = printer
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(str::to_string);
    match printer.connection {
        Connection::Network => {
            printer.address = parse_ip_address(&printer.address)?;
            if printer.print_port == 0 {
                printer.print_port = default_print_port();
            }
            if printer.config_port == 0 {
                printer.config_port = default_config_port();
            }
        }
        Connection::Usb => {
            let address = printer.address.trim().to_string();
            if address.is_empty() {
                return Err("Device path is required".into());
            }
            printer.address = address;
            printer.print_port = 0;
            printer.config_port = 0;
        }
        Connection::Virtual => {
            let address = printer.address.trim().to_string();
            if address.is_empty() {
                let name = printer.name.as_deref().unwrap_or("").trim();
                if name.is_empty() {
                    return Err("Name is required".into());
                }
                printer.address = name.to_string();
            } else {
                printer.address = address;
            }
            printer.print_port = 0;
            printer.config_port = 0;
        }
    }
    Ok(printer)
}

/// Replace saved printers and website lists. Leaves listen address, port, startup, and mode flags alone.
pub fn import_printer_site(config: &mut AppConfig, json: &str) -> Result<(), String> {
    let parsed: PrinterSiteFile =
        serde_json::from_str(json).map_err(|e| format!("Invalid JSON: {e}"))?;
    let default_printer = parsed
        .default_printer
        .map(prepare_imported_printer)
        .transpose()?;
    let added_printers = parsed
        .added_printers
        .into_iter()
        .map(prepare_imported_printer)
        .collect::<Result<Vec<_>, _>>()?;
    let mut allowed_origins = normalize_origins(&parsed.allowed_origins, true)?;
    let denied_origins = normalize_origins(&parsed.denied_origins, true)?;
    if denied_origins.len() > MAX_DENIED_ORIGINS {
        return Err(format!("At most {MAX_DENIED_ORIGINS} denied websites"));
    }
    allowed_origins.retain(|origin| !denied_origins.iter().any(|denied| denied == origin));

    config.default_printer = default_printer;
    config.added_printers = added_printers;
    config.allowed_origins = allowed_origins;
    config.denied_origins = denied_origins;
    config.normalize_saved_printers();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::storage::config_path;
    use super::*;
    use crate::config::{load_config, save_config};
    use std::fs;

    #[test]
    fn invalid_imported_websites_leave_existing_permissions_unchanged() {
        let mut cfg = AppConfig::default();
        cfg.allow_origin("https://app.example");
        for key in ["allowedOrigins", "deniedOrigins"] {
            let mut payload =
                serde_json::json!({"addedPrinters": [], "allowedOrigins": [], "deniedOrigins": []});
            payload[key] = serde_json::json!(["null"]);
            let err = import_printer_site(&mut cfg, &payload.to_string()).unwrap_err();
            assert!(err.contains("Invalid website origin"));
            assert_eq!(cfg.allowed_origins, ["https://app.example"]);
        }
    }

    #[test]
    fn imported_virtual_printers_only_capture_after_local_setup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("jobs.zpl");
        let printer = |address: &str| {
            serde_json::json!({
                "address": address, "model": "", "connection": "virtual", "capturePath": path,
            })
        };
        let payload = serde_json::json!({
            "defaultPrinter": printer("Preview"), "addedPrinters": [printer("Other")],
            "allowedOrigins": [], "deniedOrigins": [],
        });
        let mut cfg = AppConfig::default();
        import_printer_site(&mut cfg, &payload.to_string()).unwrap();
        assert!(cfg.default_printer.as_ref().unwrap().capture_path.is_none());
        assert_eq!(cfg.added_printers.len(), 2);
        for printer in &cfg.added_printers {
            assert!(printer.capture_path.is_none());
            crate::print::send_raw_bytes_to_printer(printer, b"ignored").unwrap();
        }
        assert!(!path.exists());
        cfg.update_printer(
            "Preview",
            None,
            "Preview".into(),
            0,
            Some(path.display().to_string()),
        )
        .unwrap();
        save_config(dir.path(), &cfg).unwrap();
        let loaded = load_config(dir.path()).unwrap();
        crate::print::send_raw_bytes_to_printer(loaded.default_printer.as_ref().unwrap(), b"local")
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), b"local");
    }

    #[test]
    fn import_replaces_printers_and_origins_and_leaves_port_and_mode() {
        let mut config = AppConfig {
            port: 9101,
            browser_print_compatible: false,
            launch_at_login: true,
            debug_logging: true,
            allow_local_scripts: true,
            ..AppConfig::default()
        };
        let json = r#"{
            "defaultPrinter": {
                "name": "Preview",
                "model": "",
                "address": "Preview",
                "connection": "virtual",
                "capturePath": "/tmp/labels.zpl",
                "printPort": 0,
                "configPort": 0
            },
            "addedPrinters": [
                {
                    "name": "LAN",
                    "model": "ZD421",
                    "address": "10.0.0.5",
                    "connection": "network"
                }
            ],
            "allowedOrigins": [" HTTP://127.0.0.1:8080 "],
            "deniedOrigins": ["https://Blocked.Example"]
        }"#;
        import_printer_site(&mut config, json).unwrap();
        assert_eq!(config.port, 9101);
        assert!(!config.browser_print_compatible);
        assert!(config.launch_at_login);
        assert!(config.debug_logging);
        assert!(config.allow_local_scripts);
        assert_eq!(config.listen_address, "127.0.0.1");
        assert_eq!(config.allowed_origins, vec!["http://127.0.0.1:8080"]);
        assert_eq!(config.denied_origins, vec!["https://blocked.example"]);
        assert_eq!(config.default_printer.as_ref().unwrap().address, "Preview");
        assert!(config.default_printer.as_ref().unwrap().is_virtual());
        assert!(
            config
                .added_printers
                .iter()
                .any(|printer| printer.address == "10.0.0.5" && printer.print_port == 9100)
        );
        assert!(
            config
                .added_printers
                .iter()
                .any(|printer| printer.address == "Preview")
        );
    }

    #[test]
    fn import_invalid_printer_leaves_config_and_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let mut config = AppConfig {
            port: 9101,
            browser_print_compatible: false,
            ..AppConfig::default()
        };
        save_config(&path, &config).unwrap();
        let before = fs::read(config_path(&path)).unwrap();
        let err = import_printer_site(
            &mut config,
            r#"{"defaultPrinter":null,"addedPrinters":[{"model":"ZD421","address":"not-an-ip","connection":"network"}],"allowedOrigins":[],"deniedOrigins":[]}"#,
        )
        .unwrap_err();
        assert!(err.contains("IP address"));
        assert_eq!(config.port, 9101);
        assert!(!config.browser_print_compatible);
        assert!(config.added_printers.is_empty());
        assert_eq!(fs::read(config_path(&path)).unwrap(), before);
    }

    #[test]
    fn import_rejects_unknown_fields() {
        let mut config = AppConfig::default();
        let err = import_printer_site(
            &mut config,
            r#"{"defaultPrinter":null,"addedPrinters":[],"allowedOrigins":[],"deniedOrigins":[],"port":1}"#,
        )
        .unwrap_err();
        assert!(err.contains("Invalid JSON"));
        assert!(config.added_printers.is_empty());
    }
}
