//! Zebra query classification, reply framing and stale input draining.

use super::transport::{PrinterStream, READ_TIMEOUT};
use std::io::Read;
use std::time::{Duration, Instant};

/// Max wait for answers to status/info/config/SGD queries (Zebra client waits for ETX).
pub(super) const REPLY_BUDGET: Duration = Duration::from_secs(2);
const DRAIN_BUDGET: Duration = Duration::from_millis(100);
const MAX_REPLY_BYTES: usize = 64 * 1024;
const ETX: u8 = 0x03;

/// Classifies a write as a Zebra query and returns the number of ETX-terminated frames
/// in the reply (`~HS` answers with 3 STX…ETX lines). `None` means plain print data.
pub(super) fn query_reply_frames(data: &[u8]) -> Option<usize> {
    if data.len() > 1024 {
        return None;
    }
    let text = String::from_utf8_lossy(data).to_ascii_lowercase();
    let t = text.trim();
    if t.starts_with("~hs") {
        Some(3)
    } else if t.starts_with("~hi") || t == "^xa^hh^xz" {
        Some(1)
    } else if t.starts_with("! u1 getvar") || t.starts_with("~hq") {
        Some(0)
    } else {
        None
    }
}

/// Refuse to send a new query if the previous output never goes quiet.
pub(super) fn drain_pending(stream: &mut PrinterStream) -> Result<(), String> {
    let deadline = Instant::now() + DRAIN_BUDGET;
    let mut remaining = MAX_REPLY_BYTES;
    let mut chunk = [0u8; 1024];
    while remaining > 0 {
        let time_left = deadline.saturating_duration_since(Instant::now());
        if time_left.is_zero() {
            break;
        }
        stream.set_read_timeout(Some(time_left.min(Duration::from_millis(10))))?;
        let limit = remaining.min(chunk.len());
        match stream.read(&mut chunk[..limit]) {
            Ok(0) => return Ok(()),
            Ok(n) => remaining -= n,
            Err(e) if is_timeout(&e) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        }
    }
    Err("Printer output did not become idle before the next query".into())
}

fn is_timeout(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::WouldBlock || e.kind() == std::io::ErrorKind::TimedOut
}

/// Plain reads stop on the first quiet interval. Queries wait for the first byte
/// and any required ETX frames, all within the same time and size limits.
pub(super) fn read_reply(
    stream: &mut PrinterStream,
    query: Option<usize>,
    budget: Duration,
) -> Vec<u8> {
    let deadline = Instant::now() + budget;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut frames = 0;
    while buf.len() < MAX_REPLY_BYTES {
        let time_left = deadline.saturating_duration_since(Instant::now());
        if time_left.is_zero()
            || stream
                .set_read_timeout(Some(time_left.min(READ_TIMEOUT)))
                .is_err()
        {
            break;
        }
        let limit = (MAX_REPLY_BYTES - buf.len()).min(chunk.len());
        match stream.read(&mut chunk[..limit]) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if let Some(expected) = query.filter(|&count| count > 0) {
                    frames += chunk[..n].iter().filter(|&&b| b == ETX).count();
                    if frames >= expected {
                        break;
                    }
                }
            }
            Err(e) if is_timeout(&e) => {
                if query.is_none() || (query == Some(0) && !buf.is_empty()) {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpStream;
    use std::thread;

    #[test]
    fn query_reply_frames_classification() {
        assert_eq!(query_reply_frames(b"~hs\r\n"), Some(3));
        assert_eq!(query_reply_frames(b"~HI\r\n"), Some(1));
        assert_eq!(query_reply_frames(b"^XA^HH^XZ"), Some(1));
        assert_eq!(
            query_reply_frames(b"! U1 getvar \"device.host_status\"\r\n"),
            Some(0)
        );
        assert_eq!(query_reply_frames(b"^XA^FDHi^FS^XZ"), None);
        assert_eq!(query_reply_frames(b"^XA^FDgetvar^FS^XZ"), None);
    }

    fn connected_pair() -> (PrinterStream, TcpStream) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        (PrinterStream::Tcp(client), server)
    }

    #[test]
    fn idle_read_stops_even_when_bytes_keep_arriving() {
        let (mut client, mut server) = connected_pair();
        server.write_all(b"x").unwrap();
        let writer = thread::spawn(move || {
            for _ in 0..100 {
                if server.write_all(b"x").is_err() {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        let start = Instant::now();
        let data = read_reply(&mut client, None, Duration::from_millis(100));
        let elapsed = start.elapsed();
        drop(client);
        writer.join().unwrap();
        assert!(!data.is_empty());
        assert!(
            elapsed < Duration::from_millis(600),
            "read took {elapsed:?}"
        );
    }

    #[test]
    fn reply_and_drain_enforce_byte_limits() {
        let (mut client, mut server) = connected_pair();
        let writer = thread::spawn(move || {
            server
                .write_all(&vec![b'x'; MAX_REPLY_BYTES * 2 + 1])
                .unwrap();
        });
        assert_eq!(
            read_reply(&mut client, Some(1), REPLY_BUDGET).len(),
            MAX_REPLY_BYTES
        );
        assert!(drain_pending(&mut client).is_err());
        writer.join().unwrap();
    }
}
