//! Localhost HTTP bridge so headless `--mcp` processes can fetch WAF-protected
//! `cgtrader.com` pages through the running Fetch3D GUI window's WebView2 session.
//!
//! Only binds `127.0.0.1:0`, requires a per-session bearer token saved in
//! `%APPDATA%\Fetch3D\bridge.json`, respects `AppConfig::mcp_enabled`, and only
//! accepts `cgtrader.com` URLs.

use crate::browser::Page;
use crate::config::{self, AppConfig};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{mpsc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static STARTED: OnceLock<()> = OnceLock::new();
static LOG_QUEUE: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
static LOG_CTX: OnceLock<Mutex<Option<egui::Context>>> = OnceLock::new();
static LOG_TX: OnceLock<mpsc::Sender<String>> = OnceLock::new();
const MAX_QUEUED_LOGS: usize = 2000;

fn log_queue() -> &'static Mutex<VecDeque<String>> {
    LOG_QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

pub fn set_repaint_ctx(ctx: egui::Context) {
    if let Ok(mut slot) = LOG_CTX.get_or_init(|| Mutex::new(None)).lock() {
        *slot = Some(ctx);
    }
}

pub fn record_local_log(line: String) {
    if line.is_empty() {
        return;
    }
    if let Ok(mut q) = log_queue().lock() {
        if q.len() >= MAX_QUEUED_LOGS {
            q.pop_front();
        }
        q.push_back(line);
    }
    if let Some(ctx_mutex) = LOG_CTX.get() {
        if let Ok(slot) = ctx_mutex.lock() {
            if let Some(ctx) = slot.as_ref() {
                ctx.request_repaint();
            }
        }
    }
}

pub fn drain_logs() -> Vec<String> {
    match log_queue().lock() {
        Ok(mut q) => q.drain(..).collect(),
        Err(_) => Vec::new(),
    }
}

fn post_log_line(line: &str) {
    let Ok(raw) = std::fs::read_to_string(bridge_file()) else {
        return;
    };
    let Ok(info) = serde_json::from_str::<BridgeInfo>(&raw) else {
        return;
    };
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], info.port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(150)) else {
        return;
    };
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let _ = stream.set_read_timeout(Some(Duration::from_millis(250)));
    let payload = json!({ "line": line }).to_string();
    let req = format!(
        "POST /log HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        info.port,
        info.token,
        payload.len()
    );
    let _ = stream.write_all(req.as_bytes());
    let _ = stream.flush();
}

/// Best-effort non-blocking forward of an MCP log line to the open Fetch3D GUI Terminal.
pub fn push_log(line: &str) {
    if line.is_empty() {
        return;
    }
    let tx = LOG_TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<String>();
        std::thread::spawn(move || {
            for msg in rx {
                post_log_line(&msg);
            }
        });
        tx
    });
    let _ = tx.send(line.to_string());
}

#[derive(Serialize, Deserialize)]
struct BridgeInfo {
    port: u16,
    token: String,
}

fn bridge_file() -> PathBuf {
    config::app_data_dir().join("bridge.json")
}

#[cfg(windows)]
fn os_random_bytes(buf: &mut [u8]) -> bool {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(
            alg: *mut core::ffi::c_void,
            pb_buffer: *mut u8,
            cb_buffer: u32,
            dw_flags: u32,
        ) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    unsafe { BCryptGenRandom(core::ptr::null_mut(), buf.as_mut_ptr(), buf.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) == 0 }
}

fn make_token() -> String {
    let mut raw = [0u8; 16];
    #[cfg(windows)]
    let ok = os_random_bytes(&mut raw);
    #[cfg(not(windows))]
    let ok = false;
    if !ok {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        for chunk in raw.chunks_mut(8) {
            let mut h = RandomState::new().build_hasher();
            h.write_u32(std::process::id());
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            h.write_u128(nanos);
            chunk.copy_from_slice(&h.finish().to_le_bytes());
        }
    }
    raw.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn start() {
    STARTED.get_or_init(|| {
        let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
            return;
        };
        let Ok(addr) = listener.local_addr() else {
            return;
        };
        let token = make_token();
        let info = BridgeInfo {
            port: addr.port(),
            token: token.clone(),
        };
        let path = bridge_file();
        if let Ok(text) = serde_json::to_string(&info) {
            let _ = crate::net::write_atomic(&path, text.as_bytes());
        }
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let expected = token.clone();
                std::thread::spawn(move || handle_client(stream, &expected));
            }
        });
    });
}

fn send_json(stream: &mut TcpStream, status: &str, body: &serde_json::Value) {
    let payload = body.to_string();
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        payload.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(payload.as_bytes());
    let _ = stream.flush();
}

fn handle_client(mut stream: TcpStream, expected_token: &str) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
        return;
    }
    let mut content_len: usize = 0;
    let mut auth = String::new();
    const MAX_HEADER_LINES: usize = 64;
    const MAX_HEADER_BYTES: usize = 8192;
    let mut header_count = 0usize;
    loop {
        header_count += 1;
        if header_count > MAX_HEADER_LINES {
            send_json(&mut stream, "431 Request Header Fields Too Large", &json!({ "ok": false, "error": "too many headers" }));
            return;
        }
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        if line.len() > MAX_HEADER_BYTES {
            send_json(&mut stream, "431 Request Header Fields Too Large", &json!({ "ok": false, "error": "header too large" }));
            return;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("authorization") {
                auth = v.trim().to_string();
            }
        }
    }
    let is_fetch_page = request_line.starts_with("POST /fetch-page ");
    let is_log = request_line.starts_with("POST /log ");
    if !is_fetch_page && !is_log {
        send_json(&mut stream, "404 Not Found", &json!({ "ok": false, "error": "not found" }));
        return;
    }
    let expected_auth = format!("Bearer {expected_token}");
    if auth != expected_auth {
        send_json(&mut stream, "401 Unauthorized", &json!({ "ok": false, "error": "unauthorized" }));
        return;
    }
    if !AppConfig::load().mcp_enabled {
        send_json(
            &mut stream,
            "403 Forbidden",
            &json!({ "ok": false, "error": "MCP server is disabled in Fetch3D Settings." }),
        );
        return;
    }
    if content_len == 0 || content_len > 64 * 1024 {
        send_json(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "invalid body" }));
        return;
    }
    let mut body = vec![0u8; content_len];
    if reader.read_exact(&mut body).is_err() {
        return;
    }
    let Ok(req) = serde_json::from_slice::<serde_json::Value>(&body) else {
        send_json(&mut stream, "400 Bad Request", &json!({ "ok": false, "error": "invalid JSON" }));
        return;
    };
    if is_log {
        if let Some(line) = req.get("line").and_then(|v| v.as_str()) {
            record_local_log(line.to_string());
        } else if let Some(lines) = req.get("lines").and_then(|v| v.as_array()) {
            for item in lines {
                if let Some(line) = item.as_str() {
                    record_local_log(line.to_string());
                }
            }
        }
        send_json(&mut stream, "200 OK", &json!({ "ok": true }));
        return;
    }
    let url = req.get("url").and_then(|v| v.as_str()).unwrap_or("").trim();
    if !crate::cgtrader::is_cgtrader_url(url) {
        send_json(
            &mut stream,
            "400 Bad Request",
            &json!({ "ok": false, "error": "bridge only allows cgtrader.com URLs" }),
        );
        return;
    }
    record_local_log(format!("[MCP] Stealth browser fetch: {url}"));
    let agent = crate::net::agent();
    let mut log = |_m: String| {};
    match crate::browser::fetch_page(&agent, url, &mut log) {
        Ok(page) => send_json(
            &mut stream,
            "200 OK",
            &json!({
                "ok": true,
                "url": page.url,
                "status": page.status,
                "title": page.title,
                "html": page.html
            }),
        ),
        Err(e) => send_json(&mut stream, "502 Bad Gateway", &json!({ "ok": false, "error": e })),
    }
}

/// Forward a `cgtrader.com` page request from headless `--mcp` to an open Fetch3D GUI window.
pub fn fetch_page_via_bridge(url: &str) -> Result<Page, String> {
    let raw = std::fs::read_to_string(bridge_file())
        .map_err(|_| "stealth browser needs the Fetch3D window — open Fetch3D or pass a direct .mview URL/file".to_string())?;
    let info: BridgeInfo = serde_json::from_str(&raw)
        .map_err(|_| "invalid Fetch3D bridge state — reopen Fetch3D".to_string())?;
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], info.port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))
        .map_err(|_| "stealth browser needs the Fetch3D window — open Fetch3D or pass a direct .mview URL/file".to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(180)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
    let payload = json!({ "url": url }).to_string();
    let req = format!(
        "POST /fetch-page HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        info.port,
        info.token,
        payload.len()
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("bridge write failed: {e}"))?;
    let _ = stream.flush();
    let mut raw_resp = String::new();
    stream
        .read_to_string(&mut raw_resp)
        .map_err(|e| format!("bridge read failed: {e}"))?;
    let body = raw_resp
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or(&raw_resp);
    let parsed: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("invalid bridge response: {e}"))?;
    if parsed.get("ok").and_then(|v| v.as_bool()) == Some(true) {
        Ok(Page {
            url: parsed["url"].as_str().unwrap_or(url).to_string(),
            status: parsed["status"].as_u64().unwrap_or(0) as u16,
            title: parsed["title"].as_str().unwrap_or("").to_string(),
            html: parsed["html"].as_str().unwrap_or("").to_string(),
        })
    } else {
        Err(parsed["error"]
            .as_str()
            .unwrap_or("Fetch3D bridge error")
            .to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn make_token_produces_32_hex_chars() {
        let t = make_token();
        assert_eq!(t.len(), 32);
        assert!(t.bytes().all(|b| b.is_ascii_hexdigit()));
    }

    #[test]
    fn local_log_queue_records_and_drains_in_order() {
        let _ = drain_logs();
        record_local_log("[MCP] first".into());
        record_local_log("[MCP] second".into());
        assert_eq!(drain_logs(), vec!["[MCP] first", "[MCP] second"]);
        assert!(drain_logs().is_empty());
    }
}
