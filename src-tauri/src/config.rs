//! Saved settings: data model, website permissions, saved printers,
//! validation, storage and import of printers and websites.

mod model;
mod origins;
mod printers;
mod storage;
mod transfer;
mod validation;

pub use model::{AppConfig, Connection, PrinterInfo, ThemePreference};
pub use storage::{load_config, save_config};
pub use transfer::import_printer_site;
pub use validation::{parse_ip_address, require_listen_port, sanitize_listen_address};

#[cfg(test)]
fn sample_printer(address: &str, serial: &str) -> PrinterInfo {
    PrinterInfo {
        name: None,
        model: "ZD421".into(),
        firmware: String::new(),
        serial_number: serial.into(),
        address: address.into(),
        port: 0,
        print_port: 9100,
        config_port: 80,
        connection: Connection::Network,
        capture_path: None,
    }
}
