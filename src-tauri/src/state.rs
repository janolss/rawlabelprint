use crate::config::{AppConfig, Connection, PrinterInfo, save_config};
use crate::http_server::{
    HttpServerHandle, HttpSharedState, MAX_CONCURRENT_DEVICE_IO, PendingOrigins,
    bind_http_listener, start_http_server,
};
use crate::print::{DeviceSessionPool, PrinterStatus, get_printer_status};
use crate::print_log::PrintLog;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{Mutex, OwnedSemaphorePermit, RwLock, Semaphore, broadcast};

// Probes share the overall device limit but must leave room for print requests.
const MAX_CONCURRENT_PROBES: usize = 2;

pub struct AppState {
    pub app_data_dir: PathBuf,
    pub config: Arc<RwLock<AppConfig>>,
    pub sessions: Arc<DeviceSessionPool>,
    pub print_log: Arc<PrintLog>,
    pub pending_origins: Arc<RwLock<PendingOrigins>>,
    pub pending_tx: broadcast::Sender<String>,
    pub device_io: Arc<Semaphore>,
    probes: Arc<Semaphore>,
    http: Mutex<Result<HttpServerHandle, String>>,
}

impl AppState {
    pub fn new(app_data_dir: PathBuf, config: AppConfig) -> Self {
        let (pending_tx, _) = broadcast::channel(32);
        Self {
            app_data_dir,
            config: Arc::new(RwLock::new(config)),
            sessions: Arc::new(DeviceSessionPool::new()),
            print_log: Arc::new(PrintLog::new()),
            pending_origins: Arc::new(RwLock::new(PendingOrigins::new())),
            pending_tx,
            device_io: Arc::new(Semaphore::new(MAX_CONCURRENT_DEVICE_IO)),
            probes: Arc::new(Semaphore::new(MAX_CONCURRENT_PROBES)),
            http: Mutex::new(Err("stopped".into())),
        }
    }

    pub fn try_probe(&self) -> Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let probe = self.probes.clone().try_acquire_owned().ok()?;
        let device = self.device_io.clone().try_acquire_owned().ok()?;
        Some((probe, device))
    }

    pub async fn probe_status(&self, printer: PrinterInfo) -> Result<PrinterStatus, String> {
        let Some(permit) = self.try_probe() else {
            return Ok(PrinterStatus {
                print_port: printer.print_port,
                config_port: printer.config_port,
                status: "busy".into(),
                error_messages: vec![],
                warning_messages: vec![],
                detail: Some("Status checks are busy. Click to retry.".into()),
            });
        };
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            get_printer_status(&printer)
        })
        .await
        .map_err(|e| e.to_string())
    }

    pub fn http_shared(&self) -> HttpSharedState {
        HttpSharedState {
            config: self.config.clone(),
            sessions: self.sessions.clone(),
            print_log: self.print_log.clone(),
            pending_origins: self.pending_origins.clone(),
            pending_tx: self.pending_tx.clone(),
            device_io: self.device_io.clone(),
        }
    }

    pub fn subscribe_pending_origins(&self) -> broadcast::Receiver<String> {
        self.pending_tx.subscribe()
    }

    /// Serialize edits from the initial snapshot through atomic file replacement.
    /// No change becomes visible to readers until the save succeeds.
    pub async fn update_config(
        &self,
        edit: impl FnOnce(&mut AppConfig) -> Result<(), String>,
    ) -> Result<AppConfig, String> {
        self.update_config_with_autostart(edit, |_| {
            Err("Autostart requires system integration".into())
        })
        .await
    }

    /// Reserve the new port before changing OS preferences or the config file.
    /// Dropping an uncommitted listener releases it without serving requests.
    /// The autostart callback returns the previous OS setting for rollback.
    pub async fn update_config_with_autostart(
        &self,
        edit: impl FnOnce(&mut AppConfig) -> Result<(), String>,
        mut set_autostart: impl FnMut(bool) -> Result<bool, String>,
    ) -> Result<AppConfig, String> {
        let mut current = self.config.write().await;
        let mut next = current.clone();
        edit(&mut next)?;
        let mut http = self.http.lock().await;
        let listener = if current.listen_address != next.listen_address || current.port != next.port
        {
            Some(bind_http_listener(&next.listen_address, next.port).await?)
        } else {
            None
        };

        let mut pending = if current.allowed_origins != next.allowed_origins
            || current.denied_origins != next.denied_origins
        {
            Some(self.pending_origins.write().await)
        } else {
            None
        };

        // No suspension points between applying external changes and committing.
        let previous_autostart = if current.launch_at_login != next.launch_at_login {
            Some(
                set_autostart(next.launch_at_login)
                    .map_err(|e| format!("Failed to update autostart setting: {e}"))?,
            )
        } else {
            None
        };
        if let Err(err) = save_config(&self.app_data_dir, &next) {
            if let Some(previous) = previous_autostart
                && previous != next.launch_at_login
                && let Err(rollback) = set_autostart(previous)
            {
                return Err(format!(
                    "{err}; failed to restore autostart setting: {rollback}"
                ));
            }
            return Err(err);
        }
        if let Some(ref mut queue) = pending {
            queue.retain(|origin, _| {
                !next.allowed_origins.contains(origin) && !next.denied_origins.contains(origin)
            });
        }
        self.sessions.retain_configured(&next);
        *current = next.clone();
        if let Some(listener) = listener {
            *http = Ok(start_http_server(listener, self.http_shared()));
        }
        Ok(next)
    }

    pub async fn record_print_log(
        &self,
        route: &str,
        printer: &PrinterInfo,
        data: &[u8],
        result: Result<(), String>,
    ) {
        let debug_logging = self.config.read().await.debug_logging;
        if printer.connection != Connection::Virtual && !debug_logging {
            return;
        }
        self.print_log.record(route, printer, data, result);
    }

    pub async fn resolve_printer_for_resend(
        &self,
        entry: &crate::print_log::PrintLogEntry,
    ) -> PrinterInfo {
        let config = self.config.read().await;

        if let Some(p) = &config.default_printer
            && p.address == entry.printer_address
        {
            return p.clone();
        }
        if let Some(p) = config
            .added_printers
            .iter()
            .find(|p| p.address == entry.printer_address)
        {
            return p.clone();
        }

        let network = entry.connection == Connection::Network;
        PrinterInfo {
            name: Some(entry.printer_name.clone()),
            model: "Resend".into(),
            firmware: String::new(),
            serial_number: String::new(),
            address: entry.printer_address.clone(),
            port: 0,
            print_port: if network && entry.print_port == 0 {
                9100
            } else {
                entry.print_port
            },
            config_port: if network { 80 } else { 0 },
            connection: entry.connection,
            capture_path: None,
        }
    }

    pub async fn resend_print_log(&self, id: u64) -> Result<(), String> {
        let entry = self
            .print_log
            .get(id)
            .ok_or_else(|| format!("Print log entry {id} not found"))?;
        if entry.data.is_empty() {
            return Err("Print log entry has no data to resend".into());
        }

        let printer = self.resolve_printer_for_resend(&entry).await;
        let logged = printer.clone();
        let data = entry.data;
        let (result, data) = tokio::task::spawn_blocking(move || {
            (
                crate::print::send_raw_bytes_to_printer(&printer, &data),
                data,
            )
        })
        .await
        .map_err(|e| e.to_string())?;

        self.record_print_log("resend", &logged, &data, result.clone())
            .await;
        result
    }

    pub async fn http_status(&self) -> String {
        match &*self.http.lock().await {
            Ok(server) => format!("listening on {}", server.bind_addr),
            Err(status) => status.clone(),
        }
    }

    pub async fn start_http(&self) -> Result<(), String> {
        let cfg = self.config.read().await;
        let mut http = self.http.lock().await;
        if http.is_ok() {
            return Ok(());
        }
        match bind_http_listener(&cfg.listen_address, cfg.port).await {
            Ok(listener) => {
                *http = Ok(start_http_server(listener, self.http_shared()));
                Ok(())
            }
            Err(err) => {
                *http = Err(format!("error: {err}"));
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http_server::test_util::accept_one_payload;

    fn sample_printer(address: &str, print_port: u16) -> PrinterInfo {
        PrinterInfo {
            name: Some("TestPrinter".into()),
            model: "ZD421".into(),
            firmware: String::new(),
            serial_number: "TESTUID".into(),
            address: address.into(),
            port: 0,
            print_port,
            config_port: 80,
            connection: Connection::Network,
            capture_path: None,
        }
    }

    #[tokio::test]
    async fn slow_probes_leave_capacity_for_http_printing() {
        use crate::http_server::test_util::build_test_router;
        use axum::{
            body::Body,
            http::{Request, StatusCode},
        };
        use tower::ServiceExt;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let printer = sample_printer("127.0.0.1", listener.local_addr().unwrap().port());
        let mut cfg = AppConfig {
            allow_local_scripts: true,
            ..Default::default()
        };
        cfg.upsert_printer(printer.clone(), true);
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().into(), cfg);
        // Keep two checks in progress until after printing, without depending on network timing.
        let slow = [state.try_probe().unwrap(), state.try_probe().unwrap()];
        for _ in 0..2 {
            let status = state.probe_status(printer.clone()).await.unwrap();
            assert_eq!(status.status, "busy");
            assert!(status.error_messages.is_empty());
        }
        assert_eq!(state.device_io.available_permits(), 2);
        let accept = tokio::spawn(accept_one_payload(listener));
        let response = build_test_router(state.http_shared())
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/")
                    .body(Body::from(r#"{"data":"^XA^XZ"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(accept.await.unwrap(), b"^XA^XZ");
        drop(slow);
        assert_eq!(
            state.device_io.available_permits(),
            MAX_CONCURRENT_DEVICE_IO
        );
        assert!(state.try_probe().is_some());
    }

    #[tokio::test]
    async fn saturated_device_io_does_not_leak_probe_permits() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().into(), AppConfig::default());
        let held = state
            .device_io
            .try_acquire_many(MAX_CONCURRENT_DEVICE_IO as u32)
            .unwrap();
        assert!(state.try_probe().is_none());
        drop(held);
        assert_eq!(state.probes.available_permits(), MAX_CONCURRENT_PROBES);
    }

    #[tokio::test]
    async fn resend_print_log_sends_payload_and_records_entry() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let accept = tokio::spawn(accept_one_payload(listener));

        let mut cfg = AppConfig {
            debug_logging: true,
            default_printer: Some(sample_printer("127.0.0.1", addr.port())),
            ..Default::default()
        };
        cfg.normalize_saved_printers();

        let printer = cfg.default_printer.clone().expect("default");
        let state = AppState::new(std::env::temp_dir().join("rawlabelprint-resend-test"), cfg);
        let zpl = b"^XA^FDResendMe^FS^XZ";
        state.record_print_log("/", &printer, zpl, Ok(())).await;

        let id = state.print_log.list()[0].id;
        state.resend_print_log(id).await.expect("resend ok");

        let received = accept.await.expect("join");
        assert_eq!(received, zpl);

        let entries = state.print_log.list();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].route, "resend");
        assert!(entries[0].ok);
        assert_eq!(entries[0].data, zpl);
    }

    #[tokio::test]
    async fn resend_print_log_missing_id_errors() {
        let state = AppState::new(
            std::env::temp_dir().join("rawlabelprint-resend-missing"),
            AppConfig::default(),
        );
        let err = state.resend_print_log(999).await.unwrap_err();
        assert!(err.contains("not found"));
    }

    #[tokio::test]
    async fn record_print_log_respects_debug_flag() {
        let cfg = AppConfig {
            debug_logging: false,
            ..Default::default()
        };
        let state = AppState::new(std::env::temp_dir().join("rawlabelprint-debug-off"), cfg);
        let printer = sample_printer("10.0.0.1", 9100);
        state
            .record_print_log("/", &printer, b"^XA^XZ", Ok(()))
            .await;
        assert!(state.print_log.list().is_empty());
    }

    #[tokio::test]
    async fn resolve_printer_for_resend_prefers_saved_printer() {
        let mut cfg = AppConfig {
            debug_logging: true,
            ..Default::default()
        };
        let printer = sample_printer("10.0.0.5", 9100);
        cfg.upsert_printer(printer.clone(), true);
        let state = AppState::new(std::env::temp_dir().join("rawlabelprint-resolve"), cfg);

        state
            .record_print_log("/", &printer, b"^XA^XZ", Ok(()))
            .await;
        let entry = state.print_log.list()[0].clone();
        let resolved = state.resolve_printer_for_resend(&entry).await;
        assert_eq!(resolved.serial_number, "TESTUID");
        assert_eq!(resolved.display_name(), printer.display_name());
    }

    #[tokio::test]
    async fn resolve_printer_for_resend_keeps_usb_connection() {
        let state = AppState::new(
            std::env::temp_dir().join("rawlabelprint-usb-resend"),
            AppConfig {
                debug_logging: true,
                ..Default::default()
            },
        );
        let printer = PrinterInfo {
            name: Some("UsbPrinter".into()),
            model: "ZD421".into(),
            firmware: String::new(),
            serial_number: String::new(),
            address: "/dev/ttyACM0".into(),
            port: 0,
            print_port: 0,
            config_port: 0,
            connection: Connection::Usb,
            capture_path: None,
        };
        state
            .record_print_log("/", &printer, b"^XA^XZ", Ok(()))
            .await;
        let entry = state.print_log.list()[0].clone();
        assert_eq!(entry.print_port, 0);
        assert_eq!(entry.connection, Connection::Usb);
        let resolved = state.resolve_printer_for_resend(&entry).await;
        assert!(resolved.is_usb());
        assert_eq!(resolved.address, "/dev/ttyACM0");
        assert_eq!(resolved.print_port, 0);
    }

    use crate::config::{ThemePreference, load_config};
    use tokio::net::{TcpListener, TcpStream};

    async fn unused_port() -> u16 {
        TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap()
            .port()
    }

    async fn assert_active_port(state: &AppState, port: u16) {
        assert_eq!(state.config.read().await.port, port);
        assert_eq!(load_config(&state.app_data_dir).unwrap().port, port);
        assert_eq!(
            state.http_status().await,
            format!("listening on 127.0.0.1:{port}")
        );
        TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    }

    #[tokio::test]
    async fn busy_port_keeps_saved_settings_and_allows_retry() {
        let dir = tempfile::tempdir().unwrap();
        let held = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let requested = held.local_addr().unwrap().port();
        let original = unused_port().await;
        let cfg = AppConfig {
            port: original,
            launch_at_login: false,
            ..Default::default()
        };
        save_config(dir.path(), &cfg).unwrap();
        let state = AppState::new(dir.path().into(), cfg);
        state.start_http().await.unwrap();

        let change = |cfg: &mut AppConfig| {
            cfg.port = requested;
            cfg.launch_at_login = true;
            cfg.theme = ThemePreference::Dark;
            Ok(())
        };
        let err = state
            .update_config_with_autostart(change, |_| panic!("unexpected autostart change"))
            .await
            .unwrap_err();
        assert!(err.contains("Failed to bind HTTP"));
        assert_active_port(&state, original).await;
        let saved = load_config(dir.path()).unwrap();
        assert!(!saved.launch_at_login);
        assert_eq!(saved.theme, ThemePreference::System);

        drop(held);
        state
            .update_config_with_autostart(change, |_| Ok(false))
            .await
            .unwrap();
        assert_active_port(&state, requested).await;
        let saved = load_config(dir.path()).unwrap();
        assert!(saved.launch_at_login);
        assert_eq!(saved.theme, ThemePreference::Dark);
        drop(state);
        // Wait for the previous server task to release its socket.
        let restarted = AppState::new(dir.path().into(), saved);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while restarted.start_http().await.is_err() {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_active_port(&restarted, requested).await;
    }

    #[tokio::test]
    async fn failed_save_preserves_permissions_pending_requests_and_printers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings");
        std::fs::write(&path, "block directory creation").unwrap();
        let state = AppState::new(path.clone(), AppConfig::default());
        let origin = "https://app.example";
        state
            .pending_origins
            .write()
            .await
            .insert(origin.into(), std::time::Instant::now());
        let edit = |cfg: &mut AppConfig| {
            cfg.allow_origin(origin);
            cfg.upsert_printer(sample_printer("10.0.0.1", 9100), true);
            Ok(())
        };
        assert!(state.update_config(edit).await.is_err());
        assert!(state.config.read().await.allowed_origins.is_empty());
        assert!(state.config.read().await.added_printers.is_empty());
        assert!(state.pending_origins.read().await.contains_key(origin));

        std::fs::remove_file(&path).unwrap();
        state.update_config(edit).await.unwrap();
        assert!(state.pending_origins.read().await.is_empty());
        assert!(load_config(&path).unwrap().is_origin_allowed(origin));
    }

    #[tokio::test]
    async fn failed_save_releases_new_port_and_restores_autostart() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = tempfile::NamedTempFile::new_in(dir.path()).unwrap();
        let original = unused_port().await;
        let cfg = AppConfig {
            port: original,
            launch_at_login: false,
            ..Default::default()
        };
        let state = AppState::new(blocker.path().into(), cfg);
        state.start_http().await.unwrap();
        let requested = unused_port().await;
        let change = |cfg: &mut AppConfig| {
            cfg.port = requested;
            cfg.launch_at_login = true;
            Ok(())
        };
        let mut calls = vec![];
        assert!(
            state
                .update_config_with_autostart(change, |value| {
                    calls.push(value);
                    Ok(!value)
                })
                .await
                .is_err()
        );
        assert_eq!(calls, [true, false]);
        assert!(!state.config.read().await.launch_at_login);
        assert_eq!(state.config.read().await.port, original);
        TcpStream::connect(("127.0.0.1", original)).await.unwrap();
        TcpListener::bind(("127.0.0.1", requested)).await.unwrap();

        // The user may already have enabled startup outside the application.
        let mut unchanged = vec![];
        assert!(
            state
                .update_config_with_autostart(change, |value| {
                    unchanged.push(value);
                    Ok(true)
                })
                .await
                .is_err()
        );
        assert_eq!(unchanged, [true]);

        let err = state
            .update_config_with_autostart(change, |enable| {
                if enable {
                    Ok(false)
                } else {
                    Err("OS error".into())
                }
            })
            .await
            .unwrap_err();
        assert!(err.contains("failed to restore autostart setting: OS error"));
    }

    #[tokio::test]
    async fn concurrent_edits_keep_both_changes_on_disk_and_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(dir.path().into(), AppConfig::default());
        let guard = state.config.write().await;
        let (first, second, ()) = tokio::join!(
            state.update_config(|cfg| {
                cfg.allow_origin("https://example.com");
                Ok(())
            }),
            state.update_config(|cfg| {
                cfg.debug_logging = true;
                Ok(())
            }),
            async {
                drop(guard);
            }
        );
        first.unwrap();
        second.unwrap();
        let saved = load_config(dir.path()).unwrap();
        assert!(saved.debug_logging);
        assert!(saved.is_origin_allowed("https://example.com"));
        assert_eq!(
            serde_json::to_value(saved).unwrap(),
            serde_json::to_value(&*state.config.read().await).unwrap()
        );
    }
}
