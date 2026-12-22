//! RAW printing over TCP (LAN) or USB CDC/serial, plus HQES status.
//! Also keeps short-lived sessions for Browser Print write→read flows.

use crate::config::{AppConfig, Connection, PrinterInfo};
use crate::usb_discovery::find_port_path_by_serial;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const READ_TIMEOUT: Duration = Duration::from_millis(250);
/// Max wait for answers to status/info/config/SGD queries (Zebra client waits for ETX).
const REPLY_BUDGET: Duration = Duration::from_secs(2);
const DRAIN_BUDGET: Duration = Duration::from_millis(100);
const MAX_REPLY_BYTES: usize = 64 * 1024;
const ETX: u8 = 0x03;
const SESSION_IDLE: Duration = Duration::from_secs(30);
const MAX_DEVICE_SESSIONS: usize = 64;
const USB_BAUD: u32 = 115_200;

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

enum PrinterStream {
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
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        match self {
            Self::Tcp(s) => s.set_read_timeout(timeout).map_err(|e| e.to_string()),
            Self::Serial(s) => s
                .set_timeout(timeout.unwrap_or(Duration::from_millis(1)))
                .map_err(|e| e.to_string()),
        }
    }

    fn set_write_timeout(&mut self, timeout: Option<Duration>) -> Result<(), String> {
        match self {
            Self::Tcp(s) => s.set_write_timeout(timeout).map_err(|e| e.to_string()),
            Self::Serial(s) => s
                .set_timeout(timeout.unwrap_or(IO_TIMEOUT))
                .map_err(|e| e.to_string()),
        }
    }
}

struct DeviceSession {
    stream: PrinterStream,
    last_used: Instant,
    /// ETX-terminated frames the last write is expected to answer with (0 = unknown / idle read).
    expected_etx: usize,
    /// True when the last write was a query that expects a reply.
    awaiting_reply: bool,
}

/// Classifies a write as a Zebra query and returns the number of ETX-terminated frames
/// in the reply (`~HS` answers with 3 STX…ETX lines). `None` means plain print data.
fn query_reply_frames(data: &[u8]) -> Option<usize> {
    if data.len() > 1024 {
        return None;
    }
    let text = String::from_utf8_lossy(data).to_ascii_lowercase();
    let t = text.trim();
    if t.starts_with("~hs") {
        Some(3)
    } else if t.starts_with("~hi") || t == "^xa^hh^xz" {
        Some(1)
    } else if t.starts_with("! u1 getvar") || t.starts_with("~hq") {
        Some(0)
    } else {
        None
    }
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct SessionKey {
    origin: String,
    uid: String,
    connection: Connection,
    address: String,
    print_port: u16,
    capture_path: Option<String>,
}

impl SessionKey {
    fn new(origin: &str, printer: &PrinterInfo) -> Self {
        Self {
            origin: origin.to_owned(),
            uid: printer.browser_print_uid(),
            connection: printer.connection,
            address: printer.address.clone(),
            print_port: printer.print_port,
            capture_path: printer.capture_path.clone(),
        }
    }

    fn is_configured(&self, config: &AppConfig) -> bool {
        config
            .added_printers
            .iter()
            .chain(&config.default_printer)
            .any(|p| {
                self.connection == p.connection
                    && self.address == p.address
                    && self.print_port == p.print_port
                    && self.uid == p.browser_print_uid()
                    && self.capture_path == p.capture_path
            })
    }
}

// One lock per website and printer endpoint. Removing the entry detaches even
// an in-flight operation: it can finish but cannot put its socket back in the pool.
type SessionSlot = Arc<Mutex<Option<DeviceSession>>>;

#[derive(Default)]
pub struct DeviceSessionPool {
    inner: Mutex<HashMap<SessionKey, SessionSlot>>,
}

pub(crate) struct PrinterSession {
    printer: PrinterInfo,
    slot: SessionSlot,
}

impl DeviceSessionPool {
    pub fn new() -> Self {
        Self::default()
    }

    fn purge_idle(map: &mut HashMap<SessionKey, SessionSlot>) {
        map.retain(|_, slot| {
            Arc::strong_count(slot) > 1
                || slot.try_lock().is_ok_and(|session| {
                    session
                        .as_ref()
                        .is_some_and(|s| s.last_used.elapsed() < SESSION_IDLE)
                })
        });
    }

    pub fn purge_idle_sessions(&self) {
        if let Ok(mut map) = self.inner.lock() {
            Self::purge_idle(&mut map);
        }
    }

    /// Called while the config write lock still excludes new session lookups.
    pub fn retain_configured(&self, config: &AppConfig) {
        let mut map = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|key, _| key.is_configured(config));
    }

    pub(crate) fn configured_session(
        &self,
        config: &AppConfig,
        origin: &str,
        printer: &PrinterInfo,
    ) -> Result<Option<PrinterSession>, String> {
        let key = SessionKey::new(origin, printer);
        if !key.is_configured(config) {
            return Ok(None);
        }
        self.acquire(key, printer).map(Some)
    }

    fn acquire(&self, key: SessionKey, printer: &PrinterInfo) -> Result<PrinterSession, String> {
        if printer.is_virtual() {
            return Ok(PrinterSession {
                printer: printer.clone(),
                slot: Arc::default(),
            });
        }
        let mut map = self.inner.lock().map_err(|e| e.to_string())?;
        Self::purge_idle(&mut map);
        if !map.contains_key(&key) && map.len() >= MAX_DEVICE_SESSIONS {
            // Never wait on printer I/O or evict a slot held by an active request.
            let oldest = map
                .iter()
                .filter(|(_, slot)| Arc::strong_count(slot) == 1)
                .min_by_key(|(_, slot)| {
                    slot.try_lock()
                        .ok()
                        .and_then(|s| s.as_ref().map(|s| s.last_used))
                })
                .map(|(key, _)| key.clone())
                .ok_or("All printer sessions are busy")?;
            map.remove(&oldest);
        }
        Ok(PrinterSession {
            printer: printer.clone(),
            slot: map.entry(key).or_default().clone(),
        })
    }
}

impl PrinterSession {
    pub fn write(self, data: &[u8]) -> Result<(), String> {
        if self.printer.is_virtual() {
            return accept_virtual_payload(&self.printer, data);
        }
        let mut slot = self.slot.lock().map_err(|e| e.to_string())?;
        let query = query_reply_frames(data);
        let mut stream = if let Some(mut session) = slot.take() {
            if query.is_some() {
                drain_pending(&mut session.stream)?;
            }
            session.stream
        } else {
            connect_printer(&self.printer)?
        };
        // Serial ports share one timeout between reads and writes.
        if self.printer.is_usb() {
            stream.set_write_timeout(Some(IO_TIMEOUT))?;
        }
        write_payload(&mut stream, data)?;
        *slot = Some(DeviceSession {
            stream,
            last_used: Instant::now(),
            expected_etx: query.unwrap_or(0),
            awaiting_reply: query.is_some(),
        });
        Ok(())
    }

    pub fn read(self) -> Result<String, String> {
        if self.printer.is_virtual() {
            return Ok(String::new());
        }
        let mut slot = self.slot.lock().map_err(|e| e.to_string())?;
        let mut session = match slot.take() {
            Some(session) => session,
            None => DeviceSession {
                stream: connect_printer(&self.printer)?,
                last_used: Instant::now(),
                expected_etx: 0,
                awaiting_reply: false,
            },
        };
        let query = session.awaiting_reply.then_some(session.expected_etx);
        let buf = read_reply(&mut session.stream, query, REPLY_BUDGET);
        session.awaiting_reply = false;
        session.expected_etx = 0;
        session.last_used = Instant::now();
        *slot = Some(session);
        Ok(String::from_utf8_lossy_owned(buf))
    }
}

/// Refuse to send a new query if the previous output never goes quiet.
fn drain_pending(stream: &mut PrinterStream) -> Result<(), String> {
    let deadline = Instant::now() + DRAIN_BUDGET;
    let mut remaining = MAX_REPLY_BYTES;
    let mut chunk = [0u8; 1024];
    while remaining > 0 {
        let time_left = deadline.saturating_duration_since(Instant::now());
        if time_left.is_zero() {
            break;
        }
        stream.set_read_timeout(Some(time_left.min(Duration::from_millis(10))))?;
        let limit = remaining.min(chunk.len());
        match stream.read(&mut chunk[..limit]) {
            Ok(0) => return Ok(()),
            Ok(n) => remaining -= n,
            Err(e) if is_timeout(&e) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Printer output did not become idle before the next query".into())
}

fn is_timeout(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut
}

/// Plain reads stop on the first quiet interval. Queries wait for the first byte
/// and any required ETX frames, all within the same time and size limits.
fn read_reply(stream: &mut PrinterStream, query: Option<usize>, budget: Duration) -> Vec<u8> {
    let deadline = Instant::now() + budget;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut frames = 0;
    while buf.len() < MAX_REPLY_BYTES {
        let time_left = deadline.saturating_duration_since(Instant::now());
        if time_left.is_zero()
            || stream
                .set_read_timeout(Some(time_left.min(READ_TIMEOUT)))
                .is_err()
        {
            break;
        }
        let limit = (MAX_REPLY_BYTES - buf.len()).min(chunk.len());
        match stream.read(&mut chunk[..limit]) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(expected) = query.filter(|&count| count > 0) {
                    frames += chunk[..n].iter().filter(|&&b| b == ETX).count();
                    if frames >= expected {
                        break;
                    }
                }
            }
            Err(e) if is_timeout(&e) => {
                if query.is_none() || (query == Some(0) && !buf.is_empty()) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buf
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

fn connect_usb(printer: &PrinterInfo) -> Result<PrinterStream, String> {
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

fn printer_socket_addr(address: &str, port: u16) -> Result<SocketAddr, String> {
    let ip = address
        .parse::<IpAddr>()
        .map_err(|e| format!("Invalid printer address: {e}"))?;
    Ok(SocketAddr::new(ip, port))
}

fn connect_printer(printer: &PrinterInfo) -> Result<PrinterStream, String> {
    if printer.connection == Connection::Virtual {
        return Err("Virtual printers do not open a device connection".into());
    }
    if printer.is_usb() {
        connect_usb(printer)
    } else {
        connect_tcp(printer)
    }
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterInfoRow {
    pub key: String,
    pub label: String,
    pub value: String,
}

const SGD_INFO_KEYS: &[&str] = &[
    "device.product_name",
    "device.friendly_name",
    "device.unique_id",
    "device.company_name",
    "device.languages",
    "appl.name",
    "appl.version",
    "ezpl.print_method",
    "ezpl.print_width",
    "ezpl.print_mode",
    "ezpl.media_type",
    "media.printmode",
    "media.type",
    "media.sense_mode",
    "print.tone",
    "head.resolution.in_dpi",
    "ip.addr",
    "ip.netmask",
    "ip.gateway",
    "wlan.ip.addr",
    "odometer.total_print_length",
    "odometer.user_label_count",
    "zpl.label_length",
];

/// Humanize SGD keys: `device.product_name` → `Device product name`,
/// `ezpl.print_method` → `Print method` (drop opaque ezpl/zpl prefix).
pub fn sgd_label(key: &str) -> String {
    let parts: Vec<&str> = key.split('.').filter(|p| !p.is_empty()).collect();
    let start = match parts.first() {
        Some(&"ezpl" | &"zpl") if parts.len() > 1 => 1,
        _ => 0,
    };
    let text = parts[start..]
        .join(" ")
        .replace('_', " ")
        .to_ascii_lowercase();
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

fn clean_sgd_value(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let trimmed = text
        .trim_matches(|c: char| c == '\u{02}' || c == '\u{03}' || c.is_whitespace())
        .trim_matches('"')
        .trim();
    trimmed.to_string()
}

/// Query a fixed set of SGD keys over RAW TCP/USB for the settings Info panel.
pub fn get_printer_sgd_info(printer: &PrinterInfo) -> Result<Vec<PrinterInfoRow>, String> {
    if printer.connection == Connection::Virtual {
        return Err("Virtual printers have no SGD info".into());
    }
    let mut stream = connect_printer(printer)?;
    drain_pending(&mut stream)?;

    let mut rows = Vec::with_capacity(SGD_INFO_KEYS.len());
    for key in SGD_INFO_KEYS {
        let cmd = format!("! U1 getvar \"{key}\"\r\n");
        stream.set_write_timeout(Some(IO_TIMEOUT))?;
        write_payload(&mut stream, cmd.as_bytes())?;
        let raw = read_reply(&mut stream, Some(0), REPLY_BUDGET);
        let value = clean_sgd_value(&raw);
        if value.is_empty() || value == "?" {
            continue;
        }
        rows.push(PrinterInfoRow {
            key: (*key).to_string(),
            label: sgd_label(key),
            value,
        });
    }
    if rows.is_empty() {
        return Err("Printer returned no SGD values".into());
    }
    Ok(rows)
}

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

fn accept_virtual_payload(printer: &PrinterInfo, data: &[u8]) -> Result<(), String> {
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

fn write_payload(stream: &mut impl Write, data: &[u8]) -> Result<(), String> {
    stream
        .write_all(data)
        .and_then(|_| stream.flush())
        .map_err(|e| format!("Printer write failed; delivery status is unknown: {e}"))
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
    use super::*;
    use crate::config::Connection;
    use std::io::Read;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::{Duration, Instant};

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

    #[test]
    fn session_pool_write_reaches_mock_tcp() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let received_clone = received.clone();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = Vec::new();
            let _ = stream.read_to_end(&mut buf);
            *received_clone.lock().unwrap() = buf;
        });

        let printer = PrinterInfo {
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
        };
        let zpl = b"^XA^FDHi^FS^XZ";
        {
            let pool = DeviceSessionPool::new();
            pool.session("", &printer).unwrap().write(zpl).unwrap();
        } // drop closes TCP so mock read_to_end completes

        handle.join().unwrap();
        assert_eq!(received.lock().unwrap().as_slice(), zpl);
    }

    #[test]
    fn session_pool_purges_idle_sessions() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut byte = [0u8; 1];
            stream.read_exact(&mut byte).unwrap();
        });
        let printer = PrinterInfo {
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
        };
        let pool = DeviceSessionPool::new();
        pool.session("", &printer).unwrap().write(b"x").unwrap();
        handle.join().unwrap();
        pool.inner
            .lock()
            .unwrap()
            .get_mut(&SessionKey::new("", &printer))
            .unwrap()
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .last_used = Instant::now() - SESSION_IDLE - Duration::from_secs(1);

        pool.purge_idle_sessions();

        assert!(pool.inner.lock().unwrap().is_empty());
    }

    #[test]
    fn session_pool_evicts_least_recently_used_at_capacity() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            for _ in 0..=MAX_DEVICE_SESSIONS {
                let (mut stream, _) = listener.accept().unwrap();
                let mut byte = [0u8; 1];
                stream.read_exact(&mut byte).unwrap();
            }
        });
        let printer = PrinterInfo {
            name: None,
            model: "ZD421".into(),
            firmware: String::new(),
            serial_number: String::new(),
            address: "127.0.0.1".into(),
            port: 0,
            print_port: port,
            config_port: 80,
            connection: Connection::Network,
            capture_path: None,
        };
        let pool = DeviceSessionPool::new();
        for index in 0..MAX_DEVICE_SESSIONS {
            pool.session(&format!("https://{index}.test"), &printer)
                .unwrap()
                .write(b"x")
                .unwrap();
        }
        pool.inner
            .lock()
            .unwrap()
            .get_mut(&SessionKey::new("https://0.test", &printer))
            .unwrap()
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .last_used = Instant::now() - Duration::from_secs(5);
        pool.session("https://new.test", &printer)
            .unwrap()
            .write(b"x")
            .unwrap();
        handle.join().unwrap();

        let sessions = pool.inner.lock().unwrap();
        assert_eq!(sessions.len(), MAX_DEVICE_SESSIONS);
        assert!(!sessions.contains_key(&SessionKey::new("https://0.test", &printer)));
        assert!(sessions.contains_key(&SessionKey::new("https://new.test", &printer)));
    }

    #[test]
    fn query_reply_frames_classification() {
        assert_eq!(query_reply_frames(b"~hs\r\n"), Some(3));
        assert_eq!(query_reply_frames(b"~HI\r\n"), Some(1));
        assert_eq!(query_reply_frames(b"^XA^HH^XZ"), Some(1));
        assert_eq!(
            query_reply_frames(b"! U1 getvar \"device.host_status\"\r\n"),
            Some(0)
        );
        assert_eq!(query_reply_frames(b"^XA^FDHi^FS^XZ"), None);
        assert_eq!(query_reply_frames(b"^XA^FDgetvar^FS^XZ"), None);
    }

    impl DeviceSessionPool {
        fn session(&self, origin: &str, printer: &PrinterInfo) -> Result<PrinterSession, String> {
            self.acquire(SessionKey::new(origin, printer), printer)
        }
    }

    #[test]
    fn session_identity_tracks_the_connection_but_not_the_display_name() {
        let printer = mock_printer(9100);
        let key = SessionKey::new("https://a.test", &printer);
        let mut edited = printer.clone();
        edited.name = Some("New name".into());
        assert_eq!(key, SessionKey::new("https://a.test", &edited));
        assert_ne!(key, SessionKey::new("https://b.test", &printer));
        edited.address = "127.0.0.2".into();
        assert_ne!(key, SessionKey::new("https://a.test", &edited));
        edited = printer.clone();
        edited.connection = Connection::Usb;
        assert_ne!(key, SessionKey::new("https://a.test", &edited));
        edited = printer;
        edited.print_port += 1;
        assert_ne!(key, SessionKey::new("https://a.test", &edited));
    }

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

    /// Mock printer that waits `delay_ms` after receiving a command, then sends `frames` with gaps.
    fn spawn_replying_printer(
        delay_ms: u64,
        frames: Vec<Vec<u8>>,
        gap_ms: u64,
    ) -> (u16, thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut buf = [0u8; 256];
            let _ = stream.read(&mut buf).unwrap();
            thread::sleep(Duration::from_millis(delay_ms));
            for frame in frames {
                stream.write_all(&frame).unwrap();
                thread::sleep(Duration::from_millis(gap_ms));
            }
            thread::sleep(Duration::from_millis(300));
        });
        (port, handle)
    }

    fn connected_pair() -> (PrinterStream, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        (PrinterStream::Tcp(client), server)
    }

    #[test]
    fn idle_read_stops_even_when_bytes_keep_arriving() {
        let (mut client, mut server) = connected_pair();
        server.write_all(b"x").unwrap();
        let writer = thread::spawn(move || {
            for _ in 0..100 {
                if server.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let start = Instant::now();
        let data = read_reply(&mut client, None, Duration::from_millis(100));
        let elapsed = start.elapsed();
        drop(client);
        writer.join().unwrap();
        assert!(!data.is_empty());
        assert!(
            elapsed < Duration::from_millis(600),
            "read took {elapsed:?}"
        );
    }

    #[test]
    fn reply_and_drain_enforce_byte_limits() {
        let (mut client, mut server) = connected_pair();
        let writer = thread::spawn(move || {
            server
                .write_all(&vec![b'x'; MAX_REPLY_BYTES * 2 + 1])
                .unwrap();
        });
        assert_eq!(
            read_reply(&mut client, Some(1), REPLY_BUDGET).len(),
            MAX_REPLY_BYTES
        );
        assert!(drain_pending(&mut client).is_err());
        writer.join().unwrap();
    }

    #[test]
    fn read_after_hs_waits_for_all_three_etx_frames() {
        let frames = vec![
            b"\x02030,0,0,0,000,0,0,0,000,0,0,0\x03\r\n".to_vec(),
            b"\x02000,0,0,0,0,2,4,0,00000000,1,000\x03\r\n".to_vec(),
            b"\x021234,0\x03\r\n".to_vec(),
        ];
        // First byte after 600 ms and 400 ms gaps exceed the old 250 ms idle read.
        let (port, handle) = spawn_replying_printer(600, frames, 400);
        let pool = DeviceSessionPool::new();
        let printer = mock_printer(port);
        pool.session("", &printer)
            .unwrap()
            .write(b"~hs\r\n")
            .unwrap();
        let reply = pool.session("", &printer).unwrap().read().unwrap();
        assert_eq!(reply.matches('\u{3}').count(), 3, "reply: {reply:?}");
        handle.join().unwrap();
    }

    #[test]
    fn read_after_hi_returns_single_frame() {
        let (port, handle) = spawn_replying_printer(
            500,
            vec![b"\x02ZD421-203dpi,V84.20.18Z,8,8176KB\x03\r\n".to_vec()],
            0,
        );
        let pool = DeviceSessionPool::new();
        let printer = mock_printer(port);
        pool.session("", &printer)
            .unwrap()
            .write(b"~hi\r\n")
            .unwrap();
        let reply = pool.session("", &printer).unwrap().read().unwrap();
        assert!(
            reply.contains("ZD421") && reply.ends_with("\u{3}\r\n"),
            "reply: {reply:?}"
        );
        handle.join().unwrap();
    }

    #[test]
    fn sgd_label_humanizes_keys() {
        assert_eq!(sgd_label("device.product_name"), "Device product name");
        assert_eq!(sgd_label("ezpl.print_method"), "Print method");
        assert_eq!(
            sgd_label("head.resolution.in_dpi"),
            "Head resolution in dpi"
        );
        assert_eq!(sgd_label("media.type"), "Media type");
    }

    #[test]
    fn read_after_getvar_returns_value_without_etx() {
        let (port, handle) = spawn_replying_printer(400, vec![b"\"ready\"".to_vec()], 0);
        let pool = DeviceSessionPool::new();
        let printer = mock_printer(port);
        pool.session("", &printer)
            .unwrap()
            .write(b"! U1 getvar \"device.host_status\"\r\n")
            .unwrap();
        let reply = pool.session("", &printer).unwrap().read().unwrap();
        assert_eq!(reply, "\"ready\"");
        handle.join().unwrap();
    }

    #[test]
    fn read_after_plain_print_uses_idle_read() {
        let (port, handle) = spawn_replying_printer(0, vec![], 0);
        let pool = DeviceSessionPool::new();
        let printer = mock_printer(port);
        pool.session("", &printer)
            .unwrap()
            .write(b"^XA^FDHi^FS^XZ")
            .unwrap();
        let started = Instant::now();
        let reply = pool.session("", &printer).unwrap().read().unwrap();
        assert!(reply.is_empty());
        assert!(started.elapsed() < Duration::from_secs(1));
        handle.join().unwrap();
    }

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
