//! Virtual printer delivery with optional append-only capture.

use crate::config::PrinterInfo;
use std::io::Write;

pub(super) fn accept_virtual_payload(printer: &PrinterInfo, data: &[u8]) -> Result<(), String> {
    let Some(path) = printer
        .capture_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
    else {
        return Ok(());
    };
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("Printer write failed; delivery status is unknown: {e}"))?;
    file.write_all(data)
        .and_then(|_| file.flush())
        .map_err(|e| format!("Printer write failed; delivery status is unknown: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Connection;
    use crate::print::{DeviceSessionPool, get_printer_status, send_raw_to_printer};

    fn virtual_printer(capture_path: Option<String>) -> PrinterInfo {
        PrinterInfo {
            name: Some("Preview".into()),
            model: String::new(),
            firmware: String::new(),
            serial_number: String::new(),
            address: "Preview".into(),
            port: 0,
            print_port: 0,
            config_port: 0,
            connection: Connection::Virtual,
            capture_path,
        }
    }

    #[test]
    fn virtual_printer_accepts_payload_without_a_device_and_appends_capture_file() {
        let dir =
            std::env::temp_dir().join(format!("rawlabelprint-virtual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let capture = dir.join("jobs.zpl");
        let printer = virtual_printer(Some(capture.display().to_string()));

        send_raw_to_printer(&printer, "^XA^FDHi^FS^XZ").unwrap();
        send_raw_to_printer(&printer, "MORE").unwrap();
        assert_eq!(std::fs::read(&capture).unwrap(), b"^XA^FDHi^FS^XZMORE");

        let mut missing_parent = printer.clone();
        missing_parent.capture_path = Some(dir.join("missing").join("x.zpl").display().to_string());
        assert!(send_raw_to_printer(&missing_parent, "^XA^XZ").is_err());

        let plain = virtual_printer(None);
        let before = std::fs::read(&capture).unwrap();
        send_raw_to_printer(&plain, "NO").unwrap();
        assert_eq!(std::fs::read(&capture).unwrap(), before);

        assert_eq!(get_printer_status(&printer).status, "online");

        let pool = DeviceSessionPool::new();
        pool.session("", &printer).unwrap().write(b"SESS").unwrap();
        assert!(std::fs::read(&capture).unwrap().ends_with(b"SESS"));
        assert!(
            pool.session("", &printer)
                .unwrap()
                .read()
                .unwrap()
                .is_empty()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
