//! TCP and serial connections and RAW writes.

use crate::config::{Connection, PrinterInfo};
use crate::usb_discovery::find_port_path_by_serial;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::time::Duration;

pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const IO_TIMEOUT: Duration = Duration::from_secs(5);
pub(super) const READ_TIMEOUT: Duration = Duration::from_millis(250);
const USB_BAUD: u32 = 115_200;

pub(super) enum PrinterStream {
    Tcp(TcpStream),
    Serial(Box<dyn serialport::SerialPort>),
}

impl Read for PrinterStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.read(buf),
            Self::Serial(s) => s.read(buf),
        }
    }
}

impl Write for PrinterStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Self::Tcp(s) => s.write(buf),
            Self::Serial(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Self::Tcp(s) => s.flush(),
            Self::Serial(s) => s.flush(),
        }
    }
}

impl PrinterStream {
    pub(super) fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        match self {
            Self::Tcp(s) => s.set_read_timeout(timeout).map_err(|e| e.to_string()),
            Self::Serial(s) => s
                .set_timeout(timeout.unwrap_or(Duration::from_millis(1)))
                .map_err(|e| e.to_string()),
        }
    }

    pub(super) fn set_write_timeout(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        match self {
            Self::Tcp(s) => s.set_write_timeout(timeout).map_err(|e| e.to_string()),
            Self::Serial(s) => s
                .set_timeout(timeout.unwrap_or(IO_TIMEOUT))
                .map_err(|e| e.to_string()),
        }
    }
}

fn open_serial_path(path: &str) -> Result<Box<dyn serialport::SerialPort>, String> {
    serialport::new(path, USB_BAUD)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .timeout(IO_TIMEOUT)
        .open()
        .map_err(|e| format_usb_open_error(path, &e))
}

fn format_usb_open_error(path: &str, err: &serialport::Error) -> String {
    let base = format!("Could not open USB printer {path}: {err}");
    #[cfg(target_os = "linux")]
    {
        if err.kind() == serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied) {
            return format!(
                "{base}. On Linux, install/reload the RawLabelPrint udev rule (Zebra VID 0a5f) or add your user to the dialout/lp group, then replug the printer"
            );
        }
    }
    if cfg!(target_os = "windows") {
        return format!(
            "{base}. On Windows the printer must use the Zebra CDC/COM driver, and the COM port must not be in use by another program"
        );
    }
    base
}

pub(super) fn connect_usb(printer: &PrinterInfo) -> Result<PrinterStream, String> {
    match open_serial_path(&printer.address) {
        Ok(port) => Ok(PrinterStream::Serial(port)),
        Err(first_err) => {
            if let Some(path) = find_port_path_by_serial(&printer.serial_number)
                && path != printer.address
            {
                return open_serial_path(&path).map(PrinterStream::Serial);
            }
            Err(first_err)
        }
    }
}

fn connect_tcp(printer: &PrinterInfo) -> Result<PrinterStream, String> {
    let addr = printer_socket_addr(&printer.address, printer.print_port)?;
    let stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT)
        .map_err(|e| format!("Could not connect to printer: {e}"))?;
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    Ok(PrinterStream::Tcp(stream))
}

pub(super) fn printer_socket_addr(address: &str, port: u16) -> Result<SocketAddr, String> {
    let ip = address
        .parse::<IpAddr>()
        .map_err(|e| format!("Invalid printer address: {e}"))?;
    Ok(SocketAddr::new(ip, port))
}

pub(super) fn connect_printer(printer: &PrinterInfo) -> Result<PrinterStream, String> {
    if printer.connection == Connection::Virtual {
        return Err("Virtual printers do not open a device connection".into());
    }
    if printer.is_usb() {
        connect_usb(printer)
    } else {
        connect_tcp(printer)
    }
}

pub(super) fn write_payload(stream: &mut impl Write, data: &[u8]) -> Result<(), String> {
    stream
        .write_all(data)
        .and_then(|_| stream.flush())
        .map_err(|e| format!("Printer write failed; delivery status is unknown: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printer_socket_address_supports_ipv4_and_ipv6() {
        assert_eq!(
            printer_socket_addr("192.0.2.10", 9100).unwrap(),
            "192.0.2.10:9100".parse().unwrap()
        );
        assert_eq!(
            printer_socket_addr("2001:db8::10", 9100).unwrap(),
            "[2001:db8::10]:9100".parse().unwrap()
        );
        assert!(printer_socket_addr("printer.local", 9100).is_err());
    }

    struct PartialFailWriter {
        written: Vec<u8>,
    }

    impl Write for PartialFailWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if !self.written.is_empty() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::BrokenPipe,
                    "simulated partial write",
                ));
            }
            let count = buf.len().min(2);
            self.written.extend_from_slice(&buf[..count]);
            Ok(count)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn partial_write_failure_reports_unknown_delivery_without_retry() {
        let mut writer = PartialFailWriter {
            written: Vec::new(),
        };
        let error = write_payload(&mut writer, b"label").unwrap_err();
        assert_eq!(writer.written, b"la");
        assert!(error.contains("delivery status is unknown"));
    }

    struct FlushFailWriter;

    impl Write for FlushFailWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "simulated flush failure",
            ))
        }
    }

    #[test]
    fn flush_failure_reports_unknown_delivery() {
        let error = write_payload(&mut FlushFailWriter, b"label").unwrap_err();
        assert!(error.contains("delivery status is unknown"));
    }
}
