//! Printer reachability, HQES status and connection diagnostics.

use super::transport::{
    CONNECT_TIMEOUT, IO_TIMEOUT, PrinterStream, READ_TIMEOUT, connect_usb, printer_socket_addr,
};
use crate::config::{Connection, PrinterInfo};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterStatus {
    pub print_port: u16,
    pub config_port: u16,
    pub status: String,
    pub error_messages: Vec<String>,
    pub warning_messages: Vec<String>,
    /// Human-readable connect / probe detail (e.g. os error 65).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Probe printer online status via TCP print port + ~HQES, fallback to HTTP config port.
fn raw_port_hint(print_port: u16) -> String {
    #[cfg(target_os = "macos")]
    {
        format!(
            "check Local Network permission for RawLabelPrint, or that RAW port {print_port} is open"
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        format!("check firewall/routing, or that RAW port {print_port} is open")
    }
}

fn network_access_hint() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        "Enable Local Network for RawLabelPrint in System Settings"
    }
    #[cfg(not(target_os = "macos"))]
    {
        "Check that the printer is on the same LAN and not blocked by a firewall"
    }
}

fn read_hqes_response(stream: &mut PrinterStream) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > 8192 || buf.windows(2).any(|w| w == b"\n\n" || w == b"\r\n") {
                    break;
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                break;
            }
            Err(_) => break,
        }
    }
    buf
}

fn status_from_hqes(printer: &PrinterInfo, buf: &[u8]) -> PrinterStatus {
    let mut status = PrinterStatus {
        print_port: printer.print_port,
        config_port: printer.config_port,
        status: "unknown".into(),
        error_messages: Vec::new(),
        warning_messages: Vec::new(),
        detail: None,
    };
    let response = String::from_utf8_lossy(buf);
    let (errors, warnings) = decode_hqes(&response);
    status.error_messages = errors;
    status.warning_messages = warnings;
    if !has_valid_hqes_response(&response) {
        status
            .error_messages
            .push("No valid ~HQES status response".into());
        status.status = "offline".into();
    } else if !status.error_messages.is_empty() {
        status.status = "offline".into();
    } else {
        status.status = "online".into();
    }
    if buf.is_empty() {
        status.detail = Some(format!(
            "Connected to {} (no ~HQES response)",
            printer.address
        ));
    }
    status
}

fn has_valid_hqes_response(response: &str) -> bool {
    ["ERRORS:", "WARNINGS:"].iter().all(|marker| {
        response
            .lines()
            .any(|line| extract_hqes_flags(line, marker).is_some())
    })
}

/// One `~HQES` status line.
///
/// Zebra sends `<count> <8 hex digits> <8 hex digits>`. A single hex word is also accepted.
struct HqesLine {
    count: Option<u32>,
    flags: u32,
}

fn extract_hqes_flags(line: &str, marker: &str) -> Option<HqesLine> {
    let upper = line.to_ascii_uppercase();
    let value = upper.split_once(marker)?.1.trim();
    let tokens: Vec<&str> = value.split_whitespace().collect();
    let first = *tokens.first()?;
    let parse_hex = |token: &str| -> Option<u32> {
        let bare = token.strip_prefix("0X").unwrap_or(token);
        if bare.is_empty() || !bare.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        u32::from_str_radix(bare, 16).ok()
    };
    let flag_word = |token: &str| {
        let bare = token.strip_prefix("0X").unwrap_or(token);
        bare.len() == 8 && bare.chars().all(|c| c.is_ascii_hexdigit())
    };

    if tokens.len() > 1 && !flag_word(first) {
        let count = first.parse::<u32>().ok()?;
        let mut flags = 0u32;
        for token in &tokens[1..] {
            flags |= parse_hex(token)?;
        }
        return Some(HqesLine {
            count: Some(count),
            flags,
        });
    }

    let mut flags = 0u32;
    for token in &tokens {
        flags |= parse_hex(token)?;
    }
    Some(HqesLine { count: None, flags })
}

fn get_usb_printer_status(printer: &PrinterInfo) -> PrinterStatus {
    match connect_usb(printer) {
        Ok(mut stream) => {
            let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            if let Err(e) = stream.write_all(b"~HQES\r\n") {
                return PrinterStatus {
                    print_port: printer.print_port,
                    config_port: printer.config_port,
                    status: "offline".into(),
                    error_messages: vec![format!("USB write failed: {e}")],
                    warning_messages: Vec::new(),
                    detail: Some(format!("Connected to {} but write failed", printer.address)),
                };
            }
            let _ = stream.flush();
            let buf = read_hqes_response(&mut stream);
            status_from_hqes(printer, &buf)
        }
        Err(e) => PrinterStatus {
            print_port: printer.print_port,
            config_port: printer.config_port,
            status: "offline".into(),
            error_messages: vec![e.clone()],
            warning_messages: Vec::new(),
            detail: Some(e),
        },
    }
}

pub fn get_printer_status(printer: &PrinterInfo) -> PrinterStatus {
    if printer.connection == Connection::Virtual {
        return PrinterStatus {
            print_port: printer.print_port,
            config_port: printer.config_port,
            status: "online".into(),
            error_messages: Vec::new(),
            warning_messages: Vec::new(),
            detail: None,
        };
    }
    if printer.is_usb() {
        return get_usb_printer_status(printer);
    }

    let config_port = if printer.config_port == 0 {
        80
    } else {
        printer.config_port
    };
    let mut status = PrinterStatus {
        print_port: printer.print_port,
        config_port,
        status: "unknown".into(),
        error_messages: Vec::new(),
        warning_messages: Vec::new(),
        detail: None,
    };

    let print_addr = printer_socket_addr(&printer.address, printer.print_port);
    let Ok(print_addr) = print_addr else {
        status.status = "offline".into();
        status.detail = Some(format!("Invalid address: {}", printer.address));
        return status;
    };

    match TcpStream::connect_timeout(&print_addr, CONNECT_TIMEOUT) {
        Ok(tcp) => {
            let mut stream = PrinterStream::Tcp(tcp);
            let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
            let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
            if let Err(e) = stream.write_all(b"~HQES\r\n") {
                status.status = "offline".into();
                status.detail = Some(format!("Connected but write failed: {e}"));
                return status;
            }
            let _ = stream.flush();
            let buf = read_hqes_response(&mut stream);
            let mut probed = status_from_hqes(printer, &buf);
            probed.config_port = config_port;
            if buf.is_empty() {
                probed.detail = Some(format!(
                    "Connected to {}:{} (no ~HQES response)",
                    printer.address, printer.print_port
                ));
            }
            probed
        }
        Err(e) => {
            let print_err = format!("TCP {}:{} — {e}", printer.address, printer.print_port);
            // Web UI is usually on config_port (80). Reachable HTTP helps diagnose permission vs RAW port.
            let config_addr = printer_socket_addr(&printer.address, config_port);
            if let Ok(config_addr) = config_addr {
                match TcpStream::connect_timeout(&config_addr, CONNECT_TIMEOUT) {
                    Ok(_) => {
                        status.status = "offline".into();
                        status.detail = Some(format!(
                            "{print_err}. HTTP :{config_port} is reachable — {hint}",
                            hint = raw_port_hint(printer.print_port)
                        ));
                        status.error_messages.push(print_err);
                        return status;
                    }
                    Err(e2) => {
                        status.status = "offline".into();
                        let timed_out = |err: &std::io::Error| {
                            err.kind() == std::io::ErrorKind::TimedOut
                                || err.to_string().to_ascii_lowercase().contains("timed out")
                        };
                        let reason = if timed_out(&e) && timed_out(&e2) {
                            format!(
                                "Connection timeout on both port {} and {}",
                                printer.print_port, config_port
                            )
                        } else {
                            format!(
                                "Connection failed on both port {} and {}",
                                printer.print_port, config_port
                            )
                        };
                        status.detail = Some(format!(
                            "{}. {}. {hint}",
                            printer.address,
                            reason,
                            hint = network_access_hint()
                        ));
                        status.error_messages.push(print_err);
                        return status;
                    }
                }
            }
            status.status = "offline".into();
            status.detail = Some(print_err.clone());
            status.error_messages.push(print_err);
            status
        }
    }
}

fn decode_hqes(response: &str) -> (Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let push_message = |out: &mut Vec<String>, kind: &str, parsed: &HqesLine| {
        if parsed.flags != 0 {
            out.push(format!(
                "Printer reported {kind} flags: 0x{flags:08X}",
                flags = parsed.flags
            ));
        } else if let Some(count) = parsed.count.filter(|count| *count > 0) {
            if count == 1 {
                out.push(format!("Printer reported 1 {kind}"));
            } else {
                out.push(format!("Printer reported {count} {kind}s"));
            }
        }
    };

    for line in response.lines() {
        let upper = line.to_uppercase();
        if upper.contains("ERRORS:")
            && let Some(parsed) = extract_hqes_flags(line, "ERRORS:")
        {
            push_message(&mut errors, "error", &parsed);
        } else if upper.contains("WARNINGS:")
            && let Some(parsed) = extract_hqes_flags(line, "WARNINGS:")
        {
            push_message(&mut warnings, "warning", &parsed);
        }
    }

    (errors, warnings)
}

#[cfg(test)]
mod tests {
    use super::super::mock_printer;
    use super::*;

    #[test]
    fn decode_hqes_nonzero_error_flag() {
        let (errors, warnings) =
            decode_hqes("ERRORS:         00000001\nWARNINGS:       00000000\n");
        assert_eq!(errors.len(), 1);
        assert!(warnings.is_empty());
    }

    #[test]
    fn decode_hqes_clean() {
        let (errors, warnings) =
            decode_hqes("ERRORS:         00000000\nWARNINGS:       00000000\n");
        assert!(errors.is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn decode_hqes_mixed_error_and_warning() {
        let (errors, warnings) =
            decode_hqes("ERRORS: 00000002\nWARNINGS: 00000004\nOTHER: ignore\n");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].contains("0x00000002"));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("0x00000004"));
    }

    #[test]
    fn decode_hqes_malformed_lines_are_ignored() {
        let (errors, warnings) = decode_hqes("ERRORS:\nWARNINGS: not-hex\n");
        assert!(errors.is_empty());
        assert!(warnings.is_empty());
    }

    #[test]
    fn extract_hqes_flags_supports_0x_prefix() {
        let parsed = extract_hqes_flags("ERRORS: 0x0000000A", "ERRORS:").unwrap();
        assert_eq!(parsed.flags, 0xA);
        assert_eq!(parsed.count, None);
        assert!(extract_hqes_flags("no flags here", "ERRORS:").is_none());
        assert!(extract_hqes_flags("ERRORS: invalid 00000000", "ERRORS:").is_none());
    }

    #[test]
    fn hqes_count_is_not_reported_as_flags() {
        let parsed = extract_hqes_flags("ERRORS: 1 00000000 00010000", "ERRORS:").unwrap();
        assert_eq!(parsed.count, Some(1));
        assert_eq!(parsed.flags, 0x0001_0000);
        let (errors, _) =
            decode_hqes("ERRORS: 1 00000000 00010000\nWARNINGS: 0 00000000 00000000\n");
        assert_eq!(
            errors,
            vec!["Printer reported error flags: 0x00010000".to_string()]
        );

        let (counted, _) = decode_hqes("ERRORS: 2 00000000 00000000\n");
        assert_eq!(counted, vec!["Printer reported 2 errors".to_string()]);
    }

    #[test]
    fn status_requires_a_complete_valid_hqes_reply() {
        let printer = mock_printer(9100);
        let clean = status_from_hqes(&printer, b"ERRORS: 00000000\r\nWARNINGS: 00000000\r\n");
        assert_eq!(clean.status, "online");
        let zebra = status_from_hqes(
            &printer,
            b"ERRORS: 0 00000000 00000000\r\nWARNINGS: 0 00000000 00000000\r\n",
        );
        assert_eq!(zebra.status, "online");
        assert!(zebra.error_messages.is_empty());

        for reply in [
            b"".as_slice(),
            b"garbage",
            b"ERRORS: invalid\r\nWARNINGS: 0\r\n",
            b"ERRORS: invalid 00000000\r\nWARNINGS: 0\r\n",
        ] {
            let status = status_from_hqes(&printer, reply);
            assert_eq!(status.status, "offline");
            assert!(!status.error_messages.is_empty());
        }
    }
}
