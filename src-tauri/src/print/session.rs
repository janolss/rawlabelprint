//! BrowserPrint connections shared across writes and reads for one origin and printer.

use super::reply::{REPLY_BUDGET, drain_pending, query_reply_frames, read_reply};
use super::transport::{IO_TIMEOUT, PrinterStream, connect_printer, write_payload};
use super::virtual_printer::accept_virtual_payload;
use crate::config::{AppConfig, Connection, PrinterInfo};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const SESSION_IDLE: Duration = Duration::from_secs(30);
const MAX_DEVICE_SESSIONS: usize = 64;

struct DeviceSession {
    stream: PrinterStream,
    last_used: Instant,
    /// ETX-terminated frames the last write is expected to answer with (0 = unknown / idle read).
    expected_etx: usize,
    /// True when the last write was a query that expects a reply.
    awaiting_reply: bool,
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

#[cfg(test)]
impl DeviceSessionPool {
    pub(super) fn session(
        &self,
        origin: &str,
        printer: &PrinterInfo,
    ) -> Result<PrinterSession, String> {
        self.acquire(SessionKey::new(origin, printer), printer)
    }
}

#[cfg(test)]
mod tests {
    use super::super::mock_printer;
    use super::*;
    use std::io::{Read, Write};
    use std::thread;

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
}
