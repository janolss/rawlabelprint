use super::origins::normalize_origins;
use super::{AppConfig, sanitize_listen_address};
use std::fs;
use std::io::{ErrorKind, Write};
use std::mem::DropGuard;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static CONFIG_TEMP_SEQUENCE: AtomicU64 = AtomicU64::new(0);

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

#[cfg(test)]
mod tests {
    use super::super::sample_printer;
    use super::*;
    use crate::config::{Connection, ThemePreference};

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
}
