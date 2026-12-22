mod browser_print;
mod fetch;
mod multipart;
pub(crate) mod origin;
mod resolve;
mod response;
mod simple;

#[cfg(test)]
pub(crate) mod test_util;

use crate::config::{AppConfig, Connection, PrinterInfo};
use crate::print::DeviceSessionPool;
use crate::print_log::PrintLog;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware;
use axum::routing::{any, get, post};
use browser_print::{
    handle_available, handle_bp_config, handle_convert, handle_convert_scan, handle_default,
    handle_read, handle_write,
};
use origin::origin_cors_middleware;
use simple::handle_root;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::TcpListener;
use tokio::sync::{RwLock, Semaphore, broadcast, oneshot};

/// Max HTTP request body size (simple API, /write, /convert, …).
pub const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
pub const MAX_CONCURRENT_DEVICE_IO: usize = 4;
pub type PendingOrigins = BTreeMap<String, Instant>;

#[derive(Clone)]
pub struct HttpSharedState {
    pub config: Arc<RwLock<AppConfig>>,
    pub sessions: Arc<DeviceSessionPool>,
    pub print_log: Arc<PrintLog>,
    pub pending_origins: Arc<RwLock<PendingOrigins>>,
    /// Notifies UI when a new origin needs approval (may have no subscribers in tests).
    pub pending_tx: broadcast::Sender<String>,
    pub device_io: Arc<Semaphore>,
}

impl HttpSharedState {
    pub(crate) async fn record_print(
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
}

pub struct HttpServerHandle {
    // Replacing or dropping the handle closes the channel and starts graceful shutdown.
    _shutdown: oneshot::Sender<()>,
    pub bind_addr: SocketAddr,
}

pub(crate) fn build_app_router(state: HttpSharedState) -> Router {
    let state_for_mw = state.clone();
    Router::new()
        // RawLabelPrint simple API (always on)
        .route("/", any(handle_root))
        // Zebra Browser Print compatible API (gated by config flag)
        .route("/available", any(handle_available))
        .route("/default", any(handle_default))
        .route("/config", get(handle_bp_config))
        .route("/write", post(handle_write))
        .route("/read", post(handle_read))
        // BrowserPrint.js convert / convertAndSendFile / scanImage
        .route("/convert", post(handle_convert))
        .route("/convert/scan", post(handle_convert_scan))
        .with_state(state)
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .layer(middleware::from_fn_with_state(
            state_for_mw,
            origin_cors_middleware,
        ))
}

pub struct BoundHttpListener {
    listener: TcpListener,
    bind_addr: SocketAddr,
}

pub async fn bind_http_listener(
    listen_address: &str,
    port: u16,
) -> Result<BoundHttpListener, String> {
    let listen_address = crate::config::sanitize_listen_address(listen_address);
    let addr: SocketAddr = format!("{listen_address}:{port}")
        .parse()
        .map_err(|e| format!("Invalid listen address: {e}"))?;

    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("Failed to bind HTTP {addr}: {e}"))?;
    let bind_addr = listener.local_addr().map_err(|e| e.to_string())?;
    Ok(BoundHttpListener {
        listener,
        bind_addr,
    })
}

pub fn start_http_server(bound: BoundHttpListener, state: HttpSharedState) -> HttpServerHandle {
    let BoundHttpListener {
        listener,
        bind_addr,
    } = bound;

    let app = build_app_router(state);

    let (tx, rx) = oneshot::channel::<()>();

    tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = rx.await;
            })
            .await
        {
            tracing::error!("HTTP server stopped: {err}");
        }
    });

    HttpServerHandle {
        _shutdown: tx,
        bind_addr,
    }
}
