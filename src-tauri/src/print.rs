//! RAW printing over TCP (LAN) or USB CDC/serial, plus HQES status.
//! Also keeps short-lived sessions for Browser Print write→read flows.

mod reply;
mod session;
mod sgd;
mod status;
mod transport;
mod virtual_printer;

pub use session::DeviceSessionPool;
pub(crate) use session::PrinterSession;
pub use sgd::{PrinterInfoRow, get_printer_sgd_info};
pub use status::{PrinterStatus, get_printer_status};

use crate::config::{Connection, PrinterInfo};
use transport::{IO_TIMEOUT, connect_printer, write_payload};
use virtual_printer::accept_virtual_payload;

pub fn send_raw_to_printer(printer: &PrinterInfo, data: &str) -> Result<(), String> {
    send_raw_bytes_to_printer(printer, data.as_bytes())
}

pub fn send_raw_bytes_to_printer(printer: &PrinterInfo, data: &[u8]) -> Result<(), String> {
    if printer.connection == Connection::Virtual {
        return accept_virtual_payload(printer, data);
    }
    let mut stream = connect_printer(printer)?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    write_payload(&mut stream, data)
}

#[cfg(test)]
fn mock_printer(port: u16) -> PrinterInfo {
    PrinterInfo {
        name: None,
        model: "ZD421".into(),
        firmware: String::new(),
        serial_number: "MOCK1".into(),
        address: "127.0.0.1".into(),
        port: 0,
        print_port: port,
        config_port: 80,
        connection: Connection::Network,
        capture_path: None,
    }
}
