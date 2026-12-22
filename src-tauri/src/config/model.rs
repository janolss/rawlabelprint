use serde::de::Deserializer;
use serde::{Deserialize, Serialize};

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

pub(super) fn default_print_port() -> u16 {
    9100
}

pub(super) fn default_config_port() -> u16 {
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

pub(super) fn default_listen_address() -> String {
    "127.0.0.1".into()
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

#[cfg(test)]
mod tests {
    use super::super::sample_printer;
    use super::*;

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
    fn schema_examples_match_serialized_settings() {
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../../../docs/config.schema.json")).unwrap();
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
}
