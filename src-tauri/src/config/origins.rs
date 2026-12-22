use super::AppConfig;

pub(super) const MAX_DENIED_ORIGINS: usize = 128;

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
}

pub(super) fn normalize_origins(raw: &[String], strict: bool) -> Result<Vec<String>, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
