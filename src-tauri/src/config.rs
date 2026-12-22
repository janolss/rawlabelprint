use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{ErrorKind, Write};
use std::mem::DropGuard;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_DENIED_ORIGINS: usize = 128;
static CONFIG_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Connection {
    #[default]
    Network,
    Usb,
    Virtual,
}

impl Connection {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Network => "network",
            Self::Usb => "usb",
            Self::Virtual => "virtual",
        }
    }

    pub fn is_virtual(self) -> bool {
        self == Self::Virtual
    }
}

impl<'de> Deserialize<'de> for Connection {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Ok(match value.to_ascii_lowercase().as_str() {
            "usb" => Self::Usb,
            "virtual" => Self::Virtual,
            _ => Self::Network,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrinterInfo {
    /// Optional display override (manual adds / API Name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub model: String,
    #[serde(default)]
    pub firmware: String,
    #[serde(default)]
    pub serial_number: String,
    /// IP for network printers, or serial device path for USB (e.g. `/dev/ttyACM0`).
    pub address: String,
    /// UDP source port from discovery (informational).
    #[serde(default)]
    pub port: u16,
    #[serde(default = "default_print_port")]
    pub print_port: u16,
    #[serde(default = "default_config_port")]
    pub config_port: u16,
    /// `"network"` (TCP RAW), `"usb"` (CDC/serial), or `"virtual"` (no device).
    #[serde(default)]
    pub connection: Connection,
    /// Append-only file for virtual printers. Empty or missing means no file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_path: Option<String>,
}

fn default_print_port() -> u16 {
    9100
}

fn default_config_port() -> u16 {
    80
}

impl PrinterInfo {
    pub fn is_usb(&self) -> bool {
        self.connection == Connection::Usb
    }

    pub fn is_virtual(&self) -> bool {
        self.connection.is_virtual()
    }

    pub fn browser_print_connection(&self) -> &'static str {
        self.connection.as_str()
    }

    pub fn display_name(&self) -> String {
        if let Some(name) = &self.name
            && !name.trim().is_empty()
        {
            return name.clone();
        }
        let label = friendly_model_label(&self.model);
        if label.is_empty() {
            self.address.clone()
        } else {
            label
        }
    }

    #[cfg(test)]
    pub fn matches_name(&self, query: &str) -> bool {
        let q = query.trim();
        if q.is_empty() {
            return false;
        }
        if self.address.eq_ignore_ascii_case(q) {
            return true;
        }
        if self.display_name().eq_ignore_ascii_case(q) {
            return true;
        }
        if let Some(name) = &self.name
            && name.eq_ignore_ascii_case(q)
        {
            return true;
        }
        self.browser_print_uid().eq_ignore_ascii_case(q)
    }

    /// Stable uid used by Browser Print `/write` and `/read`.
    pub fn browser_print_uid(&self) -> String {
        if !self.serial_number.trim().is_empty() {
            return self.serial_number.clone();
        }
        if self.is_usb() {
            return format!("usb:{}", self.address);
        }
        if self.is_virtual() {
            return format!("virtual:{}", self.address);
        }
        format!("net:{}:{}", self.address, self.print_port)
    }

    pub fn to_browser_print_device(&self) -> serde_json::Value {
        serde_json::json!({
            "deviceType": "printer",
            "uid": self.browser_print_uid(),
            "name": self.display_name(),
            "connection": self.browser_print_connection(),
            "version": 2,
            "provider": "com.zebra.ds.webdriver.desktop.provider.DefaultDeviceProvider",
            "manufacturer": "Zebra Technologies"
        })
    }
}

/// Shorten discovery model strings for default display names.
/// e.g. "ZTC ZD421-203dpi ZPL112923" → "Zebra ZD421".
fn friendly_model_label(model: &str) -> String {
    let mut parts = Vec::new();
    for token in model.split_whitespace() {
        if token.len() >= 3 && token[..3].eq_ignore_ascii_case("ZPL") {
            continue;
        }
        let part = if token.eq_ignore_ascii_case("ZTC") {
            "Zebra".to_string()
        } else if let Some((base, _)) = token.split_once('-') {
            base.to_string()
        } else {
            token.to_string()
        };
        if !part.is_empty() {
            parts.push(part);
        }
    }
    parts.join(" ")
}

/// Settings window appearance preference (webview + native titlebar).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    #[serde(default = "default_listen_address")]
    pub listen_address: String,
    #[serde(default = "default_http_port")]
    pub port: u16,
    #[serde(default)]
    pub default_printer: Option<PrinterInfo>,
    #[serde(default)]
    pub added_printers: Vec<PrinterInfo>,
    #[serde(default = "default_launch_at_login")]
    pub launch_at_login: bool,
    /// When true, expose Zebra Browser Print HTTP routes (/available, /default, /write, /read, /config)
    /// so BrowserPrint.js clients work as a drop-in replacement.
    #[serde(default = "default_browser_print_compatible")]
    pub browser_print_compatible: bool,
    /// When true, capture recent print requests in an in-memory ring buffer for Settings.
    #[serde(default = "default_debug_logging")]
    pub debug_logging: bool,
    /// When true, HTTP clients without an Origin header and without browser Sec-Fetch-*
    /// metadata (curl/scripts) may use the API. When false, only approved browser Origins.
    #[serde(default = "default_allow_local_scripts")]
    pub allow_local_scripts: bool,
    /// Settings UI theme: follow OS, or force light/dark.
    #[serde(default = "default_theme")]
    pub theme: ThemePreference,
    /// Browser Origins allowed to print via the local HTTP API (soft allowlist).
    #[serde(default)]
    pub allowed_origins: Vec<String>,
    /// Browser Origins that must not print until removed in Settings.
    #[serde(default)]
    pub denied_origins: Vec<String>,
}

fn default_listen_address() -> String {
    "127.0.0.1".into()
}

/// HTTP bind address is always loopback. Non-loopback values in config/UI are ignored.
pub fn sanitize_listen_address(_requested: &str) -> String {
    default_listen_address()
}

fn default_http_port() -> u16 {
    9100
}

/// Release builds autostart by default; debug/dev leave it off (LaunchAgent must not
/// point at `target/debug`).
fn default_launch_at_login() -> bool {
    !cfg!(debug_assertions)
}

fn default_browser_print_compatible() -> bool {
    true
}

fn default_debug_logging() -> bool {
    false
}

fn default_allow_local_scripts() -> bool {
    false
}

fn default_theme() -> ThemePreference {
    ThemePreference::System
}

pub fn parse_ip_address(address: &str) -> Result<String, String> {
    let address = address.trim();
    if address.parse::<IpAddr>().is_err() {
        return Err("Address must be an IP address".into());
    }
    Ok(address.to_string())
}

pub fn require_listen_port(port: u16) -> Result<u16, String> {
    if port == 0 {
        Err("Port must be between 1 and 65535".into())
    } else {
        Ok(port)
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            listen_address: default_listen_address(),
            port: default_http_port(),
            default_printer: None,
            added_printers: Vec::new(),
            launch_at_login: default_launch_at_login(),
            browser_print_compatible: default_browser_print_compatible(),
            debug_logging: default_debug_logging(),
            allow_local_scripts: default_allow_local_scripts(),
            theme: default_theme(),
            allowed_origins: Vec::new(),
            denied_origins: Vec::new(),
        }
    }
}

impl AppConfig {
    /// Only accept a serialized web origin. Parsing a full URL and discarding
    /// its path or credentials would silently broaden a website permission.
    pub fn normalize_origin(raw: &str) -> Option<String> {
        let raw = raw.trim().to_ascii_lowercase();
        if raw.contains(['*', ',']) {
            return None;
        }
        let url = tauri::Url::parse(&raw).ok()?;
        let default_port = match url.scheme() {
            "http" => 80,
            "https" => 443,
            _ => return None,
        };
        let origin = url.origin().ascii_serialization();
        (raw == origin || raw == format!("{origin}:{default_port}")).then_some(origin)
    }

    pub fn is_origin_allowed(&self, origin: &str) -> bool {
        Self::normalize_origin(origin).is_some_and(|key| self.allowed_origins.contains(&key))
    }

    pub fn is_origin_denied(&self, origin: &str) -> bool {
        Self::normalize_origin(origin).is_some_and(|key| self.denied_origins.contains(&key))
    }

    /// Insert origin into the soft allowlist. Returns true if newly added.
    pub fn allow_origin(&mut self, origin: &str) -> bool {
        let Some(key) = Self::normalize_origin(origin) else {
            return false;
        };
        self.denied_origins.retain(|o| o != &key);
        if self.allowed_origins.contains(&key) {
            return false;
        }
        self.allowed_origins.push(key);
        true
    }

    /// Record a denial. Drops the oldest entry past the cap. Returns true if newly stored.
    pub fn deny_origin(&mut self, origin: &str) -> bool {
        let Some(key) = Self::normalize_origin(origin) else {
            return false;
        };
        self.allowed_origins.retain(|o| o != &key);
        if self.denied_origins.contains(&key) {
            return false;
        }
        if self.denied_origins.len() >= MAX_DENIED_ORIGINS {
            self.denied_origins.remove(0);
        }
        self.denied_origins.push(key);
        true
    }

    pub fn remove_denied_origin(&mut self, origin: &str) -> bool {
        let Some(key) = Self::normalize_origin(origin) else {
            return false;
        };
        let before = self.denied_origins.len();
        self.denied_origins.retain(|o| o != &key);
        self.denied_origins.len() != before
    }

    /// Remove origin from the soft allowlist. Returns true if it was present.
    pub fn revoke_origin(&mut self, origin: &str) -> bool {
        let Some(key) = Self::normalize_origin(origin) else {
            return false;
        };
        let before = self.allowed_origins.len();
        self.allowed_origins.retain(|o| o != &key);
        self.allowed_origins.len() != before
    }

    /// Ensure default printer is always present in the saved list.
    pub fn normalize_saved_printers(&mut self) {
        if let Some(default) = self.default_printer.clone() {
            self.upsert_printer(default, true);
        }
    }

    /// Insert or replace by address. Optionally mark as default.
    /// When there is no default yet, the printer becomes default regardless of `make_default`.
    pub fn upsert_printer(&mut self, printer: PrinterInfo, make_default: bool) {
        self.added_printers.retain(|p| p.address != printer.address);
        let refresh_default = make_default
            || self.default_printer.is_none()
            || self
                .default_printer
                .as_ref()
                .map(|d| d.address == printer.address)
                .unwrap_or(false);
        if refresh_default {
            self.default_printer = Some(printer.clone());
        }
        self.added_printers.push(printer);
    }

    pub fn remove_printer(&mut self, address: &str) {
        self.added_printers.retain(|p| p.address != address);
        if self
            .default_printer
            .as_ref()
            .map(|p| p.address == address)
            .unwrap_or(false)
        {
            self.default_printer = self.added_printers.first().cloned();
        }
    }

    /// Update a saved printer identified by its previous address.
    pub fn update_printer(
        &mut self,
        original_address: &str,
        name: Option<String>,
        address: String,
        print_port: u16,
        capture_path: Option<String>,
    ) -> Result<(), String> {
        let existing = self
            .added_printers
            .iter()
            .find(|p| p.address == original_address)
            .cloned()
            .ok_or_else(|| "Printer not found".to_string())?;
        let address = if existing.is_virtual() {
            original_address.to_string()
        } else {
            let address = address.trim().to_string();
            if address.is_empty() {
                return Err("Address is required".into());
            }
            if existing.is_usb() {
                address
            } else {
                parse_ip_address(&address)?
            }
        };
        if address != original_address && self.added_printers.iter().any(|p| p.address == address) {
            return Err(format!("A printer with address {address} already exists"));
        }

        let idx = self
            .added_printers
            .iter()
            .position(|p| p.address == original_address)
            .ok_or_else(|| "Printer not found".to_string())?;

        let mut printer = self.added_printers[idx].clone();
        printer.name = name.filter(|n| !n.trim().is_empty());
        printer.address = address.clone();
        if printer.is_usb() || printer.is_virtual() {
            // USB uses a device path in `address`. Virtual printers have no port.
            printer.print_port = 0;
            printer.config_port = 0;
        } else {
            printer.print_port = if print_port == 0 { 9100 } else { print_port };
        }
        if printer.is_virtual()
            && let Some(path) = capture_path
        {
            let trimmed = path.trim();
            printer.capture_path = if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            };
        }

        let was_default = self
            .default_printer
            .as_ref()
            .map(|d| d.address == original_address)
            .unwrap_or(false);

        self.added_printers.remove(idx);
        self.upsert_printer(printer, was_default);
        Ok(())
    }
}

pub fn config_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join("config.json")
}

pub fn load_config(app_data_dir: &Path) -> Result<AppConfig, String> {
    let path = config_path(app_data_dir);
    let contents = match fs::read_to_string(&path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(AppConfig::default()),
        Err(err) => {
            return Err(format!(
                "Failed to read configuration at {}: {err}",
                path.display()
            ));
        }
    };
    let mut config: AppConfig = match serde_json::from_str(&contents) {
        Ok(config) => config,
        Err(err) => {
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|e| format!("Failed to create configuration backup name: {e}"))?
                .as_nanos();
            let backup_path = app_data_dir.join(format!(
                "config.json.corrupt-{}-{timestamp}",
                std::process::id()
            ));
            fs::rename(&path, &backup_path).map_err(|backup_err| {
                format!(
                    "Invalid configuration at {}: {err}; failed to preserve it at {}: {backup_err}",
                    path.display(),
                    backup_path.display()
                )
            })?;
            tracing::warn!(
                "Invalid configuration at {}; preserved as {}: {err}",
                path.display(),
                backup_path.display()
            );
            AppConfig::default()
        }
    };
    config.listen_address = sanitize_listen_address(&config.listen_address);
    // Older versions accepted arbitrary strings. Keep usable permissions even
    // when some entries are invalid and preserve locally configured file paths.
    config.allowed_origins = normalize_origins(&config.allowed_origins, false)?;
    config.denied_origins = normalize_origins(&config.denied_origins, false)?;
    config
        .allowed_origins
        .retain(|key| !config.denied_origins.contains(key));
    config.normalize_saved_printers();
    Ok(config)
}

pub fn save_config(app_data_dir: &Path, config: &AppConfig) -> Result<(), String> {
    fs::create_dir_all(app_data_dir).map_err(|e| e.to_string())?;
    let path = config_path(app_data_dir);
    let mut to_save = config.clone();
    to_save.listen_address = sanitize_listen_address(&to_save.listen_address);
    let json = serde_json::to_string_pretty(&to_save).map_err(|e| e.to_string())?;
    let parent = path
        .parent()
        .ok_or_else(|| "Configuration path has no parent directory".to_string())?;
    let (temp_path, mut temp_file) = loop {
        let sequence = CONFIG_TEMP_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".config.json.{}.{}.tmp",
            std::process::id(),
            sequence
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => break (candidate, file),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "Failed to create temporary configuration file {}: {err}",
                    candidate.display()
                ));
            }
        }
    };

    // Remove the temp file on any early exit (error or panic) until rename succeeds.
    let temp_path = DropGuard::new(temp_path, |temp_path| {
        if let Err(cleanup_err) = fs::remove_file(&temp_path) {
            tracing::warn!(
                "Failed to remove temporary configuration file {}: {cleanup_err}",
                temp_path.display()
            );
        }
    });

    let write_result = temp_file
        .write_all(json.as_bytes())
        .and_then(|_| temp_file.sync_all());
    drop(temp_file);
    if let Err(err) = write_result {
        return Err(format!(
            "Failed to write temporary configuration file {}: {err}",
            temp_path.display()
        ));
    }

    if let Err(err) = fs::rename(&*temp_path, &path) {
        return Err(format!(
            "Failed to replace configuration file {}: {err}",
            path.display()
        ));
    }
    DropGuard::dismiss(temp_path);
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PrinterSiteFile {
    default_printer: Option<PrinterInfo>,
    added_printers: Vec<PrinterInfo>,
    allowed_origins: Vec<String>,
    denied_origins: Vec<String>,
}

fn normalize_origins(raw: &[String], strict: bool) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for origin in raw {
        let Some(key) = AppConfig::normalize_origin(origin) else {
            if strict {
                return Err(
                    "Invalid website origin. Use an HTTP or HTTPS origin without a path.".into(),
                );
            }
            continue;
        };
        if !out.contains(&key) {
            out.push(key);
        }
    }
    Ok(out)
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
    use super::*;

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

    #[test]
    fn only_serialized_web_origins_can_be_approved() {
        let mut cfg = AppConfig::default();
        for origin in [
            "null",
            "file://",
            "ftp://example.com",
            "https://*.example.com",
            "https://user@example.com",
            "https://example.com/path",
            "http://example.com/",
            "https://example.com?query",
            "https://example.com#fragment",
            "http://example.com:65536",
        ] {
            assert!(!cfg.allow_origin(origin), "{origin}");
        }
        assert!(cfg.allowed_origins.is_empty());
        assert!(cfg.allow_origin(" HTTP://Localhost:80 "));
        assert!(cfg.is_origin_allowed("http://localhost"));
        assert!(!cfg.is_origin_allowed("http://localhost:8080"));
        assert!(cfg.allow_origin("https://[::1]:8443"));
    }

    #[test]
    fn loading_legacy_permissions_keeps_valid_sites_and_denials() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = AppConfig {
            allowed_origins: vec![
                "null".into(),
                "HTTPS://App.Example:443".into(),
                "http://blocked.test".into(),
            ],
            denied_origins: vec!["file://".into(), "HTTP://blocked.test:80".into()],
            ..AppConfig::default()
        };
        save_config(dir.path(), &cfg).unwrap();
        let loaded = load_config(dir.path()).unwrap();
        assert_eq!(loaded.allowed_origins, ["https://app.example"]);
        assert_eq!(loaded.denied_origins, ["http://blocked.test"]);
    }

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
    fn allow_and_revoke_origin() {
        let mut cfg = AppConfig::default();
        assert!(cfg.allow_origin("https://Hotel.Example.com"));
        assert!(!cfg.allow_origin("https://hotel.example.com"));
        assert!(cfg.is_origin_allowed("HTTPS://HOTEL.EXAMPLE.COM"));
        assert!(cfg.revoke_origin("https://hotel.example.com"));
        assert!(!cfg.is_origin_allowed("https://hotel.example.com"));
        assert!(!cfg.revoke_origin("https://hotel.example.com"));
        assert!(!cfg.allow_origin("  "));
    }

    #[test]
    fn unknown_or_empty_connection_deserializes_as_network() {
        assert_eq!(
            serde_json::from_str::<Connection>("\"\"").unwrap(),
            Connection::Network
        );
        assert_eq!(
            serde_json::from_str::<Connection>("\"nope\"").unwrap(),
            Connection::Network
        );
        assert_eq!(
            serde_json::from_str::<Connection>("\"virtual\"").unwrap(),
            Connection::Virtual
        );
        assert_eq!(
            serde_json::to_string(&Connection::Virtual).unwrap(),
            "\"virtual\""
        );
    }

    #[test]
    fn display_name_prefers_explicit_name() {
        let p = PrinterInfo {
            name: Some("Shipping".into()),
            model: "ZD421".into(),
            firmware: String::new(),
            serial_number: String::new(),
            address: "10.0.0.5".into(),
            port: 0,
            print_port: 9100,
            config_port: 80,
            connection: Connection::Network,
            capture_path: None,
        };
        assert_eq!(p.display_name(), "Shipping");
        assert!(p.matches_name("shipping"));
        assert!(p.matches_name("10.0.0.5"));
        assert!(!p.matches_name("ZD421"));
    }

    #[test]
    fn display_name_falls_back_to_friendly_model_or_address() {
        let with_model = sample_printer("10.0.0.5", "");
        assert_eq!(with_model.display_name(), "ZD421");

        let address_only = PrinterInfo {
            model: String::new(),
            ..sample_printer("10.0.0.5", "")
        };
        assert_eq!(address_only.display_name(), "10.0.0.5");
    }

    #[test]
    fn friendly_model_label_shortens_discovery_string() {
        assert_eq!(
            friendly_model_label("ZTC ZD421-203dpi ZPL112923"),
            "Zebra ZD421"
        );
        assert_eq!(friendly_model_label("ZD421"), "ZD421");
        assert_eq!(friendly_model_label("Manual"), "Manual");
        assert_eq!(friendly_model_label(""), "");
    }

    #[test]
    fn display_name_uses_friendly_model_label() {
        let p = PrinterInfo {
            model: "ZTC ZD421-203dpi ZPL112923".into(),
            name: None,
            ..sample_printer("192.168.2.120", "D6J231909982")
        };
        assert_eq!(p.display_name(), "Zebra ZD421");
    }

    #[test]
    fn matches_name_covers_uid_and_rejects_empty() {
        let p = sample_printer("10.0.0.5", "ABC123");
        assert!(p.matches_name("ABC123"));
        assert!(p.matches_name("ZD421"));
        assert!(!p.matches_name(""));
        assert!(!p.matches_name("   "));
        assert!(!p.matches_name("unknown"));
    }

    #[test]
    fn browser_print_uid_prefers_serial() {
        let with_serial = sample_printer("10.0.0.5", "ABC123");
        assert_eq!(with_serial.browser_print_uid(), "ABC123");

        let without = sample_printer("10.0.0.5", "");
        assert_eq!(without.browser_print_uid(), "net:10.0.0.5:9100");

        let usb = PrinterInfo {
            connection: Connection::Usb,
            capture_path: None,
            print_port: 0,
            config_port: 0,
            address: "/dev/ttyACM0".into(),
            ..sample_printer("/dev/ttyACM0", "")
        };
        assert_eq!(usb.browser_print_uid(), "usb:/dev/ttyACM0");
        assert_eq!(usb.browser_print_connection(), "usb");
    }

    #[test]
    fn to_browser_print_device_shape() {
        let p = sample_printer("10.0.0.5", "SN1");
        let device = p.to_browser_print_device();
        assert_eq!(device["deviceType"], "printer");
        assert_eq!(device["uid"], "SN1");
        assert_eq!(device["name"], "ZD421");
        assert_eq!(device["connection"], "network");
        assert_eq!(device["version"], 2);
        assert_eq!(device["manufacturer"], "Zebra Technologies");
    }

    #[test]
    fn upsert_and_update_saved_printers() {
        let mut cfg = AppConfig::default();
        let a = PrinterInfo {
            name: Some("A".into()),
            ..sample_printer("10.0.0.1", "")
        };
        cfg.upsert_printer(a, true);
        assert_eq!(cfg.added_printers.len(), 1);
        assert_eq!(cfg.default_printer.as_ref().unwrap().address, "10.0.0.1");

        cfg.update_printer(
            "10.0.0.1",
            Some("Renamed".into()),
            "10.0.0.2".into(),
            9100,
            None,
        )
        .unwrap();
        assert_eq!(cfg.added_printers.len(), 1);
        assert_eq!(cfg.added_printers[0].address, "10.0.0.2");
        assert_eq!(cfg.added_printers[0].name.as_deref(), Some("Renamed"));
        assert_eq!(cfg.default_printer.as_ref().unwrap().address, "10.0.0.2");

        cfg.remove_printer("10.0.0.2");
        assert!(cfg.added_printers.is_empty());
        assert!(cfg.default_printer.is_none());
    }

    #[test]
    fn remove_printer_falls_back_to_first_remaining() {
        let mut cfg = AppConfig::default();
        cfg.upsert_printer(sample_printer("10.0.0.1", ""), true);
        cfg.upsert_printer(sample_printer("10.0.0.2", ""), false);
        cfg.remove_printer("10.0.0.1");
        assert_eq!(cfg.added_printers.len(), 1);
        assert_eq!(cfg.default_printer.as_ref().unwrap().address, "10.0.0.2");
    }

    #[test]
    fn upsert_without_make_default_becomes_default_when_none() {
        let mut cfg = AppConfig::default();
        cfg.upsert_printer(sample_printer("10.0.0.1", ""), false);
        assert_eq!(cfg.default_printer.as_ref().unwrap().address, "10.0.0.1");
        cfg.upsert_printer(sample_printer("10.0.0.2", ""), false);
        assert_eq!(cfg.default_printer.as_ref().unwrap().address, "10.0.0.1");
        assert_eq!(cfg.added_printers.len(), 2);
    }

    #[test]
    fn update_printer_rejects_unknown_and_duplicate() {
        let mut cfg = AppConfig::default();
        cfg.upsert_printer(sample_printer("10.0.0.1", ""), true);
        cfg.upsert_printer(sample_printer("10.0.0.2", ""), false);

        assert!(
            cfg.update_printer("9.9.9.9", None, "10.0.0.3".into(), 9100, None)
                .is_err()
        );
        assert!(
            cfg.update_printer("10.0.0.1", None, "10.0.0.2".into(), 9100, None)
                .is_err()
        );
        assert!(
            cfg.update_printer("10.0.0.1", None, "".into(), 9100, None)
                .is_err()
        );
    }

    #[test]
    fn update_printer_zero_port_defaults_to_9100() {
        let mut cfg = AppConfig::default();
        cfg.upsert_printer(sample_printer("10.0.0.1", ""), true);
        cfg.update_printer("10.0.0.1", None, "10.0.0.1".into(), 0, None)
            .unwrap();
        assert_eq!(cfg.added_printers[0].print_port, 9100);
    }

    #[test]
    fn normalize_saved_printers_ensures_default_in_list() {
        let mut cfg = AppConfig {
            default_printer: Some(sample_printer("10.0.0.9", "SN9")),
            ..Default::default()
        };
        cfg.normalize_saved_printers();
        assert_eq!(cfg.added_printers.len(), 1);
        assert_eq!(cfg.added_printers[0].address, "10.0.0.9");
    }

    #[test]
    fn config_serde_roundtrip() {
        let mut cfg = AppConfig {
            browser_print_compatible: false,
            launch_at_login: true,
            ..Default::default()
        };
        cfg.upsert_printer(sample_printer("10.0.0.1", "S1"), true);
        let json = serde_json::to_string(&cfg).unwrap();
        let back: AppConfig = serde_json::from_str(&json).unwrap();
        assert!(!back.browser_print_compatible);
        assert!(back.launch_at_login);
        assert_eq!(back.added_printers.len(), 1);
        assert_eq!(back.default_printer.as_ref().unwrap().serial_number, "S1");
    }

    #[test]
    fn load_save_config_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let mut cfg = AppConfig {
            browser_print_compatible: false,
            ..Default::default()
        };
        cfg.upsert_printer(sample_printer("10.0.0.1", "S1"), true);
        save_config(&path, &cfg).unwrap();
        assert_eq!(
            fs::read_dir(&path)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect::<Vec<_>>(),
            vec!["config.json"]
        );

        let loaded = load_config(&path).unwrap();
        assert!(!loaded.browser_print_compatible);
        assert_eq!(loaded.added_printers.len(), 1);
        assert_eq!(loaded.default_printer.as_ref().unwrap().address, "10.0.0.1");
    }

    #[test]
    fn load_config_missing_file_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let loaded = load_config(dir.path()).unwrap();
        assert_eq!(loaded.port, 9100);
        assert!(loaded.browser_print_compatible);
        assert!(!loaded.allow_local_scripts);
        assert_eq!(loaded.theme, ThemePreference::System);
        assert!(loaded.added_printers.is_empty());
        assert!(loaded.default_printer.is_none());
    }

    #[test]
    fn load_config_reports_non_file_read_errors() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(config_path(dir.path())).unwrap();
        assert!(
            load_config(dir.path())
                .unwrap_err()
                .contains("Failed to read configuration")
        );
    }

    #[test]
    fn load_config_corrupt_json_preserves_file_and_returns_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        fs::write(config_path(&path), "{not json").unwrap();
        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded.port, 9100);
        assert!(loaded.browser_print_compatible);
        assert!(!config_path(&path).exists());
        let backup = fs::read_dir(&path).unwrap().next().unwrap().unwrap().path();
        assert_eq!(fs::read_to_string(backup).unwrap(), "{not json");
    }

    #[test]
    fn load_config_normalizes_orphan_default() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let json = r#"{
            "listenAddress": "127.0.0.1",
            "port": 9100,
            "defaultPrinter": {
                "model": "ZD421",
                "address": "10.0.0.7",
                "printPort": 9100,
                "configPort": 80
            },
            "addedPrinters": [],
            "browserPrintCompatible": true
        }"#;
        fs::write(config_path(&path), json).unwrap();
        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded.added_printers.len(), 1);
        assert_eq!(loaded.added_printers[0].address, "10.0.0.7");
    }

    #[test]
    fn sanitize_listen_address_always_loopback() {
        assert_eq!(sanitize_listen_address("0.0.0.0"), "127.0.0.1");
        assert_eq!(sanitize_listen_address("192.168.1.1"), "127.0.0.1");
        assert_eq!(sanitize_listen_address("127.0.0.1"), "127.0.0.1");
        assert_eq!(sanitize_listen_address(""), "127.0.0.1");
    }

    #[test]
    fn load_config_forces_loopback_even_if_file_says_otherwise() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let json = r#"{
            "listenAddress": "0.0.0.0",
            "port": 9100,
            "addedPrinters": [],
            "browserPrintCompatible": true
        }"#;
        fs::write(config_path(&path), json).unwrap();
        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded.listen_address, "127.0.0.1");
    }

    #[test]
    fn save_config_writes_loopback_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let cfg = AppConfig {
            listen_address: "0.0.0.0".into(),
            ..Default::default()
        };
        save_config(&path, &cfg).unwrap();
        let raw = fs::read_to_string(config_path(&path)).unwrap();
        assert!(raw.contains("127.0.0.1"));
        assert!(!raw.contains("0.0.0.0"));
    }

    #[test]
    fn deny_origin_removes_allow_and_is_cleared_on_allow() {
        let mut cfg = AppConfig::default();
        assert!(cfg.allow_origin("https://app.example"));
        assert!(cfg.deny_origin("https://app.example"));
        assert!(cfg.is_origin_denied("https://app.example"));
        assert!(!cfg.is_origin_allowed("https://app.example"));
        assert!(cfg.allow_origin("https://app.example"));
        assert!(!cfg.is_origin_denied("https://app.example"));
        assert!(cfg.is_origin_allowed("https://app.example"));
    }

    #[test]
    fn parse_ip_address_rejects_hostnames() {
        assert!(parse_ip_address("192.168.1.50").is_ok());
        assert!(parse_ip_address("printer.local").is_err());
        assert!(require_listen_port(0).is_err());
        assert_eq!(require_listen_port(9100).unwrap(), 9100);
    }

    #[test]
    fn load_config_unknown_connection_is_network() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        let json = r#"{"addedPrinters":[{"model":"ZD421","address":"10.0.0.1","connection":"bluetooth"}]}"#;
        fs::write(config_path(&path), json).unwrap();
        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded.added_printers.len(), 1);
        assert_eq!(loaded.added_printers[0].connection, Connection::Network);
        assert_eq!(loaded.added_printers[0].address, "10.0.0.1");
        assert!(config_path(&path).is_file());
    }

    #[test]
    fn load_config_missing_theme_defaults_to_system() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_path_buf();
        fs::write(config_path(&path), r#"{"port":9100}"#).unwrap();
        let loaded = load_config(&path).unwrap();
        assert_eq!(loaded.theme, ThemePreference::System);
    }

    #[test]
    fn schema_examples_match_serialized_settings() {
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../../docs/config.schema.json")).unwrap();
        let examples = &schema["examples"];
        // The example shows a development build.
        let empty = AppConfig {
            launch_at_login: false,
            ..AppConfig::default()
        };
        assert_eq!(serde_json::to_value(empty).unwrap(), examples[0]);

        let config: AppConfig = serde_json::from_value(examples[1].clone()).unwrap();
        assert!(config.default_printer.is_some());
        assert_eq!(serde_json::to_value(&config).unwrap(), examples[1]);
        assert_eq!(config.port, 9100);
        assert!(!config.allow_local_scripts);
        assert!(
            config
                .added_printers
                .iter()
                .any(|printer| printer.is_virtual())
        );
        assert_eq!(
            config.allowed_origins,
            vec!["http://127.0.0.1:8080".to_string()]
        );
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
