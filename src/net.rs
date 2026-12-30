use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use ureq::Agent;

pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36";

pub fn agent() -> Agent {
    Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(USER_AGENT)
        // Never cap total download duration: large .mview archives (300-800 MB) legitimately
        // take >3 min on typical connections; stall protection comes from per-socket timeouts.
        .timeout_global(None)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_recv_body(Some(Duration::from_secs(90)))
        .build()
        .into()
}

/// Shared keep-alive HTTP agent for fast Store searches and thumbnail bursts (reuses TLS pools).
pub fn shared_agent() -> &'static Agent {
    static AGENT: std::sync::OnceLock<Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(USER_AGENT)
            .timeout_global(Some(Duration::from_secs(18)))
            .timeout_connect(Some(Duration::from_secs(8)))
            .timeout_recv_response(Some(Duration::from_secs(12)))
            .timeout_recv_body(Some(Duration::from_secs(15)))
            .build()
            .into()
    })
}

pub struct Reply {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

const MAX_RETRIES: u32 = 3;

fn is_retryable_status(status: u16) -> bool {
    status == 429 || (500..=504).contains(&status)
}

pub fn get(agent: &Agent, url: &str, headers: &[(&str, &str)]) -> Result<Reply, String> {
    let mut last_err = String::new();
    for attempt in 0..MAX_RETRIES {
        if attempt > 0 {
            let delay_ms = match attempt {
                1 => 400,
                _ => 1000,
            };
            std::thread::sleep(Duration::from_millis(delay_ms));
        }
        let mut request = agent.get(url);
        for (key, value) in headers {
            request = request.header(*key, *value);
        }
        let mut response = match request.call() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("request failed ({url}): {e}");
                continue;
            }
        };
        let status = response.status().as_u16();
        let body = match response
            .body_mut()
            .with_config()
            .limit(u64::MAX)
            .read_to_vec()
        {
            Ok(b) => b,
            Err(e) => {
                last_err = format!("body read failed ({url}): {e}");
                continue;
            }
        };
        if is_retryable_status(status) && attempt + 1 < MAX_RETRIES {
            last_err = format!("HTTP {status} for {url}");
            continue;
        }
        return Ok(Reply { status, body });
    }
    Err(last_err)
}

fn temp_part_path(dest: &Path) -> std::path::PathBuf {
    static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let mut part = dest.as_os_str().to_os_string();
    part.push(format!(".{}.{seq}.part", std::process::id()));
    std::path::PathBuf::from(part)
}

/// Stream a remote binary directly into `dest` via a per-PID `.part` temp file using
/// 256 KiB chunks, with Cancel checks, live byte progress, and Range resume on retry.
pub fn download_stream(
    agent: &Agent,
    url: &str,
    dest: &Path,
    headers: &[(&str, &str)],
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<u64, String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let part = temp_part_path(dest);

    let mut last_err = String::new();
    let mut written: u64 = 0;
    let mut total: Option<u64> = None;
    let mut buf = vec![0u8; 256 * 1024];

    for attempt in 0..MAX_RETRIES {
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::remove_file(&part);
            return Err("cancelled by user".into());
        }
        if attempt > 0 {
            let delay_ms = match attempt {
                1 => 400,
                _ => 1000,
            };
            std::thread::sleep(Duration::from_millis(delay_ms));
        }

        let mut request = agent.get(url).header("Accept-Encoding", "identity");
        for (key, value) in headers {
            request = request.header(*key, *value);
        }
        let range_header;
        if written > 0 {
            range_header = format!("bytes={written}-");
            request = request.header("Range", &range_header);
        }

        let mut response = match request.call() {
            Ok(r) => r,
            Err(e) => {
                last_err = format!("request failed ({url}): {e}");
                continue;
            }
        };
        let status = response.status().as_u16();
        if is_retryable_status(status) && attempt + 1 < MAX_RETRIES {
            last_err = format!("HTTP {status} for {url}");
            continue;
        }
        if status == 416 && written > 0 && attempt + 1 < MAX_RETRIES {
            let _ = std::fs::remove_file(&part);
            written = 0;
            total = None;
            continue;
        }
        if !(status == 200 || (status == 206 && written > 0)) {
            let _ = std::fs::remove_file(&part);
            if status == 403 && url.contains("s3.amazonaws.com") {
                return Err(format!(
                    "HTTP 403 for {url} (S3 AccessDenied — server restricted this archive)"
                ));
            }
            return Err(format!("HTTP {status} for {url}"));
        }

        let content_len = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        let mut file = if status == 206 {
            let valid_range = response
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|cr| cr.starts_with(&format!("bytes {written}-")));
            if !valid_range {
                let _ = std::fs::remove_file(&part);
                written = 0;
                total = None;
                last_err = format!("unexpected Content-Range for {url}");
                continue;
            }
            if let Some(cl) = content_len {
                total = Some(written + cl);
            }
            match std::fs::OpenOptions::new().append(true).open(&part) {
                Ok(f) => f,
                Err(e) => {
                    last_err = format!("cannot resume {}: {e}", part.display());
                    written = 0;
                    continue;
                }
            }
        } else {
            written = 0;
            total = content_len;
            match std::fs::File::create(&part) {
                Ok(f) => f,
                Err(e) => return Err(format!("cannot create {}: {e}", part.display())),
            }
        };

        let mut reader = response.body_mut().as_reader();
        let mut failed = false;
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err("cancelled by user".into());
            }
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if let Err(e) = file.write_all(&buf[..n]) {
                        drop(file);
                        let _ = std::fs::remove_file(&part);
                        return Err(format!("cannot write {}: {e}", part.display()));
                    }
                    written += n as u64;
                    on_progress(written, total);
                }
                Err(e) => {
                    last_err = format!("stream read failed ({url}): {e}");
                    failed = true;
                    break;
                }
            }
        }
        if failed {
            continue;
        }
        if let Err(e) = file.flush() {
            let _ = std::fs::remove_file(&part);
            return Err(format!("cannot flush {}: {e}", part.display()));
        }
        drop(file);
        if written == 0 {
            let _ = std::fs::remove_file(&part);
            return Err(format!("empty download from {url}"));
        }
        std::fs::rename(&part, dest).map_err(|e| {
            let _ = std::fs::remove_file(&part);
            format!("cannot finalize {}: {e}", dest.display())
        })?;
        return Ok(written);
    }

    let _ = std::fs::remove_file(&part);
    Err(last_err)
}

pub fn write_atomic(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let part = temp_part_path(dest);
    if let Err(e) = std::fs::write(&part, bytes) {
        let _ = std::fs::remove_file(&part);
        return Err(format!("cannot write {}: {e}", part.display()));
    }
    std::fs::rename(&part, dest).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("cannot finalize {}: {e}", dest.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retryable_status_matches_transient_errors() {
        assert!(is_retryable_status(429));
        assert!(is_retryable_status(500));
        assert!(is_retryable_status(503));
        assert!(!is_retryable_status(200));
        assert!(!is_retryable_status(404));
        assert!(!is_retryable_status(403));
    }
}
