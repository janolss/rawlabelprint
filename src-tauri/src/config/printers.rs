use super::{AppConfig, PrinterInfo, parse_ip_address};
use std::collections::BTreeMap;

impl AppConfig {
    /// Saved printers and the default printer, one per address and sorted by
    /// address. The default printer's entry wins over a saved copy.
    pub fn known_printers(&self) -> Vec<PrinterInfo> {
        let mut by_address: BTreeMap<&str, &PrinterInfo> = BTreeMap::new();
        for printer in self.added_printers.iter().chain(&self.default_printer) {
            by_address.insert(&printer.address, printer);
        }
        by_address.into_values().cloned().collect()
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

#[cfg(test)]
mod tests {
    use super::super::sample_printer;
    use super::*;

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
    fn known_printers_are_unique_sorted_and_prefer_the_default_entry() {
        let mut cfg = AppConfig::default();
        cfg.upsert_printer(sample_printer("10.0.0.2", "B"), false);
        cfg.upsert_printer(sample_printer("10.0.0.1", "A"), false);
        // A default that is newer than its saved copy, as in older config files.
        cfg.default_printer = Some(PrinterInfo {
            name: Some("Current".into()),
            ..sample_printer("10.0.0.2", "B")
        });

        let known = cfg.known_printers();
        let addresses: Vec<_> = known.iter().map(|p| p.address.as_str()).collect();
        assert_eq!(addresses, ["10.0.0.1", "10.0.0.2"]);
        assert_eq!(known[1].name.as_deref(), Some("Current"));
    }
}
