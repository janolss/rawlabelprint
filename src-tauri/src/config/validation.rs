use super::model::default_listen_address;
use std::net::IpAddr;

/// HTTP bind address is always loopback. Non-loopback values in config/UI are ignored.
pub fn sanitize_listen_address(_requested: &str) -> String {
    default_listen_address()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_listen_address_always_loopback() {
        assert_eq!(sanitize_listen_address("0.0.0.0"), "127.0.0.1");
        assert_eq!(sanitize_listen_address("192.168.1.1"), "127.0.0.1");
        assert_eq!(sanitize_listen_address("127.0.0.1"), "127.0.0.1");
        assert_eq!(sanitize_listen_address(""), "127.0.0.1");
    }

    #[test]
    fn parse_ip_address_rejects_hostnames() {
        assert!(parse_ip_address("192.168.1.50").is_ok());
        assert!(parse_ip_address("printer.local").is_err());
        assert!(require_listen_port(0).is_err());
        assert_eq!(require_listen_port(9100).unwrap(), 9100);
    }
}
