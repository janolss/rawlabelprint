//! Update check against the GitHub Releases API. Every platform gets a notification;
//! Windows (NSIS), macOS (Apple Silicon) and Linux (AppImage) download the signed update via
//! `tauri-plugin-updater` and install it when the user chooses to restart.

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::menu::{Menu, MenuItem};
use tauri::{AppHandle, Emitter, Manager, Wry};
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::{Update, UpdaterExt};

// The macOS updater replaces the whole bundle. Never target a loose Cargo binary.
#[cfg(any(test, all(target_os = "macos", target_arch = "aarch64")))]
fn is_mac_app(exe: &std::path::Path) -> bool {
    exe.parent().is_some_and(|dir| {
        dir.ends_with("Contents/MacOS")
            && dir.ancestors().nth(2).and_then(|app| app.extension()) == Some("app".as_ref())
    })
}

/// Only download for formats and architectures published in latest.json.
fn auto_download() -> bool {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        std::env::current_exe().is_ok_and(|exe| is_mac_app(&exe))
    }
    #[cfg(target_os = "windows")]
    {
        true
    }
    #[cfg(target_os = "linux")]
    {
        matches!(
            tauri::utils::platform::bundle_type(),
            Some(tauri::utils::config::BundleType::AppImage)
        )
    }
    #[cfg(not(any(
        target_os = "windows",
        target_os = "linux",
        all(target_os = "macos", target_arch = "aarch64")
    )))]
    {
        false
    }
}

const LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/janolss/rawlabelprint/releases/latest";
/// Only URLs under this prefix are opened, so a tampered API response cannot redirect elsewhere.
const RELEASES_PAGE_PREFIX: &str = "https://github.com/janolss/rawlabelprint/releases/";
const RELEASES_LATEST_PAGE: &str = "https://github.com/janolss/rawlabelprint/releases/latest";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// Well below the unauthenticated limit of 60 requests/hour per IP.
pub const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
pub const INITIAL_DELAY: Duration = Duration::from_secs(30);
pub const TRAY_ITEM_ID: &str = "update";
pub const TRAY_ID: &str = "main";

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub url: Option<String>,
    pub available: bool,
    pub checked_at_ms: Option<u64>,
    pub error: Option<String>,
    /// Installer is downloaded and signature-verified; installing restarts the app.
    pub ready_to_install: bool,
    pub install_error: Option<String>,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    html_url: String,
}

struct ReadyUpdate {
    update: Update,
    bytes: Vec<u8>,
}

// Keep the verified package and the release it belongs to under one lock.
struct UpdateCache<T> {
    status: UpdateStatus,
    ready: Option<T>,
    installing: Option<String>,
    downloading: bool,
}

impl<T> UpdateCache<T> {
    fn new() -> Self {
        Self {
            status: UpdateStatus {
                current: env!("CARGO_PKG_VERSION").to_string(),
                ..Default::default()
            },
            ready: None,
            installing: None,
            downloading: false,
        }
    }

    fn snapshot(&self) -> UpdateStatus {
        UpdateStatus {
            ready_to_install: self.ready.is_some(),
            ..self.status.clone()
        }
    }

    fn set_release(&mut self, release: GithubRelease) {
        let latest = release.tag_name.trim_start_matches('v').to_string();
        self.status.available = is_newer(&latest, &self.status.current);
        if self.status.latest.as_ref() != Some(&latest) || !self.status.available {
            self.ready = None;
            self.status.install_error = None;
        }
        self.status.latest = Some(latest);
        self.status.url = release
            .html_url
            .starts_with(RELEASES_PAGE_PREFIX)
            .then_some(release.html_url);
        self.status.error = None;
    }

    fn store_verified(&mut self, version: &str, package: T) -> bool {
        if !self.status.available || self.status.latest.as_deref() != Some(version) {
            return false;
        }
        self.ready = Some(package);
        self.status.install_error = None;
        true
    }
}

fn install_verified<T>(
    cache: &Mutex<UpdateCache<T>>,
    install: impl FnOnce(&T) -> Result<(), String>,
) -> Result<(), String> {
    let package = {
        let mut cache = cache.lock().expect("update cache poisoned");
        if cache.installing.is_some() {
            return Err("Update installation already in progress".into());
        }
        let package = cache
            .ready
            .take()
            .ok_or("No downloaded update is available")?;
        cache.installing = cache.status.latest.clone();
        cache.status.install_error = None;
        package
    };

    // The platform installer can block while another release check completes.
    let result = install(&package);
    let mut cache = cache.lock().expect("update cache poisoned");
    let version = cache.installing.take();
    if let (Err(err), Some(version)) = (&result, version)
        && cache.store_verified(&version, package)
    {
        cache.status.install_error = Some(err.clone());
    }
    result
}

pub struct UpdateState {
    cache: Mutex<UpdateCache<ReadyUpdate>>,
    menu: Menu<Wry>,
    tray_item: Mutex<Option<MenuItem<Wry>>>,
}

impl UpdateState {
    pub fn new(menu: Menu<Wry>) -> Self {
        Self {
            cache: Mutex::new(UpdateCache::new()),
            menu,
            tray_item: Mutex::new(None),
        }
    }

    pub fn snapshot(&self) -> UpdateStatus {
        self.cache.lock().expect("update cache poisoned").snapshot()
    }
}

fn fetch_latest() -> Result<GithubRelease, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(REQUEST_TIMEOUT))
        .build()
        .into();
    // Bind the response so its temporary (and the `agent` it borrows through)
    // is dropped at the statement boundary, matching Rust 2024 drop order.
    #[allow(clippy::let_and_return)]
    {
        let result = agent
            .get(LATEST_RELEASE_API)
            .header(
                "User-Agent",
                concat!("RawLabelPrint/", env!("CARGO_PKG_VERSION")),
            )
            .header("Accept", "application/vnd.github+json")
            .call()
            .map_err(|err| format!("Update check failed: {err}"))?
            .body_mut()
            .read_json::<GithubRelease>()
            .map_err(|err| format!("Invalid release response: {err}"));
        result
    }
}

/// `major.minor.patch` with optional leading `v`; pre-release/build suffixes are ignored
/// because `releases/latest` never returns drafts or pre-releases.
fn parse_version(raw: &str) -> Option<(u64, u64, u64)> {
    let core = raw.trim().trim_start_matches('v');
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

fn is_newer(latest: &str, current: &str) -> bool {
    match (parse_version(latest), parse_version(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Runs a blocking check, stores the result, and syncs tray + UI.
pub async fn check_now(app: &AppHandle) -> UpdateStatus {
    let result = tauri::async_runtime::spawn_blocking(fetch_latest)
        .await
        .map_err(|err| format!("Update check task failed: {err}"))
        .and_then(|r| r);

    let state = app.state::<UpdateState>();
    let status = {
        let mut cache = state.cache.lock().expect("update cache poisoned");
        cache.status.checked_at_ms = Some(now_ms());
        match result {
            Ok(release) => cache.set_release(release),
            Err(err) => {
                tracing::warn!("{err}");
                cache.status.error = Some(err);
            }
        }
        cache.snapshot()
    };

    notify(app);
    if status.available && !status.ready_to_install && auto_download() {
        spawn_download(app.clone());
    }
    status
}

fn notify(app: &AppHandle) {
    // Publish the current snapshot in menu-event order, even after a slow check.
    let handle = app.clone();
    if let Err(err) = app.run_on_main_thread(move || {
        let state = handle.state::<UpdateState>();
        let status = state.snapshot();
        if let Err(err) = sync_tray(&handle, &state, &status) {
            tracing::error!("Failed to update tray for new version: {err}");
        }
        let _ = handle.emit("update-available", &status);
        crate::tray_status::schedule_refresh(&handle);
    }) {
        tracing::error!("Failed to publish update status: {err}");
    }
}

/// Fetches `latest.json` through the updater plugin, downloads and verifies the installer,
/// and keeps the bytes in memory until the user picks "Restart to update".
fn spawn_download(app: AppHandle) {
    {
        let state = app.state::<UpdateState>();
        let mut cache = state.cache.lock().expect("update cache poisoned");
        if cache.downloading
            || cache.ready.is_some()
            || !cache.status.available
            || cache.installing == cache.status.latest
        {
            return;
        }
        cache.downloading = true;
    }
    tauri::async_runtime::spawn(async move {
        let result = download_update(&app).await;
        let state = app.state::<UpdateState>();
        let mut cache = state.cache.lock().expect("update cache poisoned");
        cache.downloading = false;
        match result {
            Ok(Some(ready)) => {
                let version = ready.update.version.clone();
                if cache.store_verified(&version, ready) {
                    drop(cache);
                    tracing::info!("Update {version} downloaded and ready to install");
                    notify(&app);
                }
            }
            Ok(None) => tracing::info!("Updater manifest reports no newer version"),
            Err(err) => tracing::warn!("Update download failed: {err}"),
        }
    });
}

async fn download_update(app: &AppHandle) -> Result<Option<ReadyUpdate>, String> {
    let updater = app.updater().map_err(|err| err.to_string())?;
    let Some(update) = updater.check().await.map_err(|err| err.to_string())? else {
        return Ok(None);
    };
    let bytes = update
        .download(|_, _| {}, || {})
        .await
        .map_err(|err| err.to_string())?;
    Ok(Some(ReadyUpdate { update, bytes }))
}

/// Installs the downloaded update through the platform updater, then restarts.
pub fn install_update(app: &AppHandle) -> Result<(), String> {
    let state = app.state::<UpdateState>();
    if let Err(err) = install_verified(&state.cache, |ready| {
        ready
            .update
            .install(&ready.bytes)
            .map_err(|err| format!("Update install failed: {err}"))
    }) {
        notify(app);
        return Err(err);
    }
    app.restart()
}

/// Tray entry: install when an installer is ready, otherwise open the release page.
pub fn activate_tray_item(app: &AppHandle) {
    let ready = app.state::<UpdateState>().snapshot().ready_to_install;
    let result = if ready {
        install_update(app)
    } else {
        open_release_page(app)
    };
    if let Err(err) = result {
        tracing::error!("{err}");
    }
}

fn tray_label(status: &UpdateStatus) -> Option<String> {
    let latest = status.latest.as_deref().filter(|_| status.available)?;
    Some(
        if status.ready_to_install && status.install_error.is_some() {
            format!("Retry update to v{latest} and restart")
        } else if status.ready_to_install {
            format!("Restart to update to v{latest}")
        } else {
            format!("Update available: v{latest}…")
        },
    )
}

fn sync_tray(app: &AppHandle, state: &UpdateState, status: &UpdateStatus) -> tauri::Result<()> {
    let mut item = state.tray_item.lock().expect("tray item poisoned");
    let Some(label) = tray_label(status) else {
        if let Some(existing) = item.as_ref() {
            state.menu.remove(existing)?;
            *item = None;
        }
        return Ok(());
    };
    match item.as_ref() {
        Some(existing) => existing.set_text(&label)?,
        None => {
            let created = MenuItem::with_id(app, TRAY_ITEM_ID, &label, true, None::<&str>)?;
            // Directly below the app name so it is the first actionable entry.
            state.menu.insert(&created, 1)?;
            *item = Some(created);
        }
    }
    Ok(())
}

pub fn open_release_page(app: &AppHandle) -> Result<(), String> {
    let url = app
        .state::<UpdateState>()
        .snapshot()
        .url
        .unwrap_or_else(|| RELEASES_LATEST_PAGE.to_string());
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|err| format!("Could not open release page: {err}"))
}

pub fn spawn_periodic_check(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(INITIAL_DELAY).await;
        let mut interval = tokio::time::interval(CHECK_INTERVAL);
        loop {
            interval.tick().await;
            check_now(&app).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> GithubRelease {
        GithubRelease {
            tag_name: format!("v{version}"),
            html_url: RELEASES_LATEST_PAGE.into(),
        }
    }

    fn verified_cache() -> Mutex<UpdateCache<Vec<u8>>> {
        let mut cache = UpdateCache::new();
        cache.status.current = "1.0.0".into();
        cache.set_release(release("1.1.0"));
        assert!(cache.store_verified("1.1.0", vec![1, 2, 3]));
        Mutex::new(cache)
    }

    #[test]
    fn failed_install_can_retry_the_verified_package_without_downloading() {
        let cache = verified_cache();
        let err = install_verified(&cache, |bytes| {
            assert_eq!(bytes, &[1, 2, 3]);
            assert!(install_verified(&cache, |_| panic!("duplicate install")).is_err());
            Err("permission denied".into())
        });
        assert_eq!(err.unwrap_err(), "permission denied");
        {
            let mut cache = cache.lock().unwrap();
            cache.set_release(release("1.1.0"));
            let status = cache.snapshot();
            assert!(status.ready_to_install);
            assert_eq!(status.install_error.as_deref(), Some("permission denied"));
            assert_eq!(
                tray_label(&status).unwrap(),
                "Retry update to v1.1.0 and restart"
            );
        }
        install_verified(&cache, |bytes| {
            assert_eq!(bytes, &[1, 2, 3]);
            Ok(())
        })
        .unwrap();
        let status = cache.lock().unwrap().snapshot();
        assert!(!status.ready_to_install);
        assert!(status.install_error.is_none());
    }

    #[test]
    fn failed_install_does_not_restore_a_superseded_package() {
        let cache = verified_cache();
        let result = install_verified(&cache, |_| {
            cache.lock().unwrap().set_release(release("1.2.0"));
            Err("installation failed".into())
        });
        assert!(result.is_err());
        assert!(install_verified(&cache, |_| panic!("stale installer")).is_err());
        let mut cache = cache.lock().unwrap();
        let status = cache.snapshot();
        assert!(!status.ready_to_install);
        assert!(status.install_error.is_none());
        assert_eq!(tray_label(&status).unwrap(), "Update available: v1.2.0…");
        assert!(cache.store_verified("1.2.0", vec![4]));
        assert_eq!(
            tray_label(&cache.snapshot()).unwrap(),
            "Restart to update to v1.2.0"
        );
    }

    #[test]
    fn release_change_invalidates_cached_and_late_downloads() {
        let cache = verified_cache();
        let mut cache = cache.lock().unwrap();
        cache.set_release(release("1.2.0"));
        assert!(!cache.store_verified("1.1.0", vec![1]));
        assert!(!cache.snapshot().ready_to_install);
        cache.set_release(release("1.0.0"));
        assert!(!cache.store_verified("1.0.0", vec![2]));
        assert_eq!(tray_label(&cache.snapshot()), None);
    }

    #[test]
    fn parses_tags_with_and_without_prefix() {
        assert_eq!(parse_version("v0.4.0"), Some((0, 4, 0)));
        assert_eq!(parse_version("1.12.3"), Some((1, 12, 3)));
        assert_eq!(parse_version("v1.2.3-rc.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("v1.2"), None);
        assert_eq!(parse_version("v1.2.3.4"), None);
        assert_eq!(parse_version("latest"), None);
    }

    #[test]
    fn newer_compares_numerically() {
        assert!(is_newer("0.10.0", "0.9.9"));
        assert!(is_newer("v1.0.0", "0.4.0"));
        assert!(!is_newer("0.4.0", "0.4.0"));
        assert!(!is_newer("0.3.9", "0.4.0"));
        assert!(!is_newer("garbage", "0.4.0"));
    }

    #[test]
    fn mac_updates_require_an_app_bundle() {
        assert!(is_mac_app(
            "/Applications/RawLabelPrint.app/Contents/MacOS/rawlabelprint".as_ref()
        ));
        assert!(!is_mac_app("target/release/rawlabelprint".as_ref()));
        assert!(!is_mac_app(
            "/tmp/build/Contents/MacOS/rawlabelprint".as_ref()
        ));
    }

    #[test]
    fn auto_download_matches_supported_bundles() {
        #[cfg(target_os = "windows")]
        assert!(auto_download());
        // Dev/test and `.deb` binaries are not AppImage-patched, so Linux stays off here.
        #[cfg(target_os = "linux")]
        assert!(!auto_download());
        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        assert!(!auto_download());
    }
}
