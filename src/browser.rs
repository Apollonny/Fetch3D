//! Stealth page fetcher — Rust port of `cgtrader-viewer-downloader/src/browser.js`.
//!
//! Same strategy as the JS build: a real Chromium engine (WebView2, which shares
//! the Chrome engine Playwright drives) loads the WAF-protected page once with a
//! persistent profile, the CloudFront/AWS-WAF cookie lands, and every later page
//! for that host is fetched with a plain HTTP request carrying the harvested
//! cookies. Blocked or cold pages fall back to the webview.
//!
//! wry objects are thread-bound, so the webview lives on the UI thread and is
//! driven from `eframe`'s update loop by [`BrowserSession::service`]. Worker
//! threads call [`fetch_page`]; it tries the warm cookie path inline and only
//! queues a job when the webview is actually needed, blocking on a reply
//! channel while the UI thread pumps the navigation.

use crate::net;
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use ureq::Agent;
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{Rect as WryRect, WebView, WebViewBuilder};

/// Minimum body length before a page counts as fully rendered (same threshold
/// the JS build uses to tell a challenge page from the real document).
pub const MIN_HTML_LEN: usize = 20_000;
const NAV_ATTEMPTS: u32 = 3;
const READY_TIMEOUT: Duration = Duration::from_secs(45);
const RETRY_GAP: Duration = Duration::from_secs(3);
const PROBE_INTERVAL: Duration = Duration::from_millis(300);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);

const BLOCK_MARKERS: [&str; 4] = [
    "error: the request could not be satisfied",
    "request blocked",
    "challenge-container",
    "awswafintegration",
];

/// Report from the page probe. `b` is the block-marker hit, `n` the body length, `rs` readyState.
const PROBE_JS: &str = r#"(() => {
  try {
    const body = document.body;
    const html = body ? body.innerHTML : '';
    const title = document.title || '';
    const isErrTitle = /^ERROR:/i.test(title.trim());
    const hasFatal = /ERROR: The request could not be satisfied/i.test(html);
    const hasSoft = /Request blocked|challenge-container|AwsWafIntegration/i.test(html);
    const blocked = isErrTitle || hasFatal || (html.length < 60000 && hasSoft);
    return { t: title, n: html.length, b: blocked, u: location.href, rs: document.readyState || '' };
  } catch (e) {
    return { t: '', n: 0, b: true, u: '', rs: '' };
  }
})()"#;

const HTML_JS: &str = r#"(() => {
  try {
    const el = document.documentElement || document.body;
    if (!el) return '';
    return el.outerHTML || '';
  } catch (e) {
    return '__FETCH3D_JS_ERR__:' + String(e);
  }
})()"#;

/// Compact fallback if full `outerHTML` hits a WebView2 ExecuteScript IPC/size/surrogate failure.
const HTML_FALLBACK_JS: &str = r#"(() => {
  try {
    const root = document.documentElement;
    if (!root) return '';
    const clone = root.cloneNode(true);
    clone.querySelectorAll('style, svg, noscript').forEach((n) => n.remove());
    clone.querySelectorAll('script').forEach((s) => {
      const t = s.textContent || '';
      const ty = (s.getAttribute('type') || '').toLowerCase();
      if (ty.includes('json') || /mview|marmoset|data-mview/i.test(t)) return;
      s.remove();
    });
    return clone.outerHTML || '';
  } catch (e) {
    return '__FETCH3D_JS_ERR__:' + String(e);
  }
})()"#;

#[derive(Clone, Debug)]
pub struct Page {
    pub url: String,
    pub status: u16,
    pub title: String,
    pub html: String,
}

struct PageRequest {
    url: String,
    reply: Sender<Result<Page, String>>,
}

static QUEUE: OnceLock<Mutex<VecDeque<PageRequest>>> = OnceLock::new();
static SERVICE_LIVE: AtomicBool = AtomicBool::new(false);
static WARM: AtomicBool = AtomicBool::new(false);
static COOKIES: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();

fn queue() -> &'static Mutex<VecDeque<PageRequest>> {
    QUEUE.get_or_init(|| Mutex::new(VecDeque::new()))
}

fn cookies() -> &'static Mutex<HashMap<String, String>> {
    COOKIES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Host without scheme/port, or the whole trimmed string when it is not a URL.
pub fn host_of(url: &str) -> String {
    let trimmed = url.trim();
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    after_scheme
        .split(['/', '?', '#', ':'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn site_label(host: &str) -> String {
    host.trim_start_matches("www.").split('.').next().unwrap_or("").to_string()
}

/// Returns the exact block marker that fired, or `None` when the page looks valid.
pub fn block_reason(html: &str, title: &str) -> Option<&'static str> {
    if html.trim().is_empty() {
        return Some("empty html");
    }
    let lower = html.to_ascii_lowercase();
    let is_full_page = html.len() >= 60_000;
    for marker in BLOCK_MARKERS {
        // Real rendered CGTrader pages (100 KB+) carry the AWS WAF JS SDK (`AwsWafIntegration`)
        // and script strings like "request blocked" / "challenge-container" in <head>/<script>.
        // Only treat those markers as a live block on small (<60 KB) challenge shells.
        if is_full_page && marker != "error: the request could not be satisfied" {
            continue;
        }
        if lower.contains(marker) {
            return Some(marker);
        }
    }
    if title.trim().to_ascii_uppercase().starts_with("ERROR:") {
        return Some("error title");
    }
    None
}

/// Port of `looksBlocked` from `browser.js`.
pub fn looks_blocked(html: &str, title: &str) -> bool {
    block_reason(html, title).is_some()
}

fn normalize_nav_url(url: &str) -> String {
    let no_hash = url.trim().split('#').next().unwrap_or("");
    let no_scheme = no_hash
        .strip_prefix("https://")
        .or_else(|| no_hash.strip_prefix("http://"))
        .unwrap_or(no_hash);
    no_scheme.trim_end_matches('/').to_ascii_lowercase()
}

fn probe_matches_url(current: &str, target: &str) -> bool {
    if current.trim().is_empty() {
        return false;
    }
    normalize_nav_url(current) == normalize_nav_url(target)
}

fn looks_challenging(title: &str) -> bool {
    title.trim().to_ascii_lowercase().starts_with("just a moment")
}

/// The direct request is only trusted when the body really belongs to the site
/// we asked for — the JS build hard-coded `cgtrader` here.
fn page_belongs(html: &str, host: &str) -> bool {
    let label = site_label(host);
    label.is_empty() || html.to_ascii_lowercase().contains(&label)
}

fn direct_request(agent: &Agent, url: &str, cookies: &str) -> Option<Page> {
    let mut headers: Vec<(&str, &str)> = vec![(
        "Accept",
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    )];
    if !cookies.is_empty() {
        headers.push(("Cookie", cookies));
    }
    let reply = net::get(agent, url, &headers).ok()?;
    let html = reply.text();
    let host = host_of(url);
    if reply.ok()
        && html.len() >= MIN_HTML_LEN
        && !looks_blocked(&html, "")
        && page_belongs(&html, &host)
    {
        Some(Page { url: url.to_string(), status: reply.status, title: String::new(), html })
    } else {
        None
    }
}

fn fetch_via_webview(url: &str) -> Result<Page, String> {
    if !SERVICE_LIVE.load(Ordering::Relaxed) {
        if crate::cgtrader::is_cgtrader_url(url) {
            return crate::bridge::fetch_page_via_bridge(url);
        }
        return Err("stealth browser needs the Fetch3D window — run the app without --cli/--mcp".into());
    }
    let (tx, rx) = mpsc::channel();
    queue()
        .lock()
        .map_err(|_| "browser queue poisoned".to_string())?
        .push_back(PageRequest { url: url.to_string(), reply: tx });
    match rx.recv_timeout(REQUEST_TIMEOUT) {
        Ok(result) => result,
        Err(_) => Err(format!("stealth browser timed out after {}s on {url}", REQUEST_TIMEOUT.as_secs())),
    }
}

/// Fetch a WAF-protected page. Warm sessions with harvested cookies go straight
/// through a plain HTTP request; everything else is routed to the webview.
pub fn fetch_page(agent: &Agent, url: &str, log: &mut dyn FnMut(String)) -> Result<Page, String> {
    let host = host_of(url);
    if WARM.load(Ordering::Relaxed) {
        let cookie_header = cookies().lock().map(|m| m.get(&host).cloned()).ok().flatten();
        if let Some(jar) = cookie_header {
            log(format!("Warm cookie jar for {host}, direct request"));
            if let Some(page) = direct_request(agent, url, &jar) {
                return Ok(page);
            }
            log("Direct request blocked or incomplete, falling back to the webview".into());
        }
    }
    fetch_via_webview(url)
}

struct Job {
    url: String,
    reply: Sender<Result<Page, String>>,
    attempt: u32,
    stage: Stage,
    nav_started: Instant,
    deadline: Instant,
    title: String,
    probe_seen: bool,
    grab_empty_count: u32,
    last_reason: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_markers_match_the_js_detector() {
        assert!(looks_blocked("<html>ERROR: The request could not be satisfied</html>", ""));
        assert!(looks_blocked("<div id=\"challenge-container\"></div>", ""));
        assert!(looks_blocked("<script>AwsWafIntegration</script>", ""));
        assert!(looks_blocked("", "Some Model"));
        assert!(looks_blocked("<html>ok</html>", "ERROR: nope"));
        assert!(!looks_blocked("<html>real page</html>", "Model 3D"));
        let pad = "x".repeat(65_000);
        assert!(!looks_blocked(&format!("<html><head><script>AwsWafIntegration</script></head><body>{pad}</body></html>"), "3D model Capybara | CGTrader"));
        assert!(!looks_blocked(&format!("<html><div id=\"challenge-container\"></div>{pad}</html>"), "3D model | CGTrader"));
        assert!(looks_blocked(&format!("<html>ERROR: The request could not be satisfied {pad}</html>"), ""));
    }

    #[test]
    fn host_and_site_label_are_derived_from_the_url() {
        assert_eq!(host_of("https://www.cgtrader.com/3d-models/x-1"), "www.cgtrader.com");
        assert_eq!(host_of("http://EXAMPLE.com:8080/a"), "example.com");
        assert_eq!(site_label("www.cgtrader.com"), "cgtrader");
        assert!(page_belongs("<html>cgtrader model</html>", "www.cgtrader.com"));
        assert!(!page_belongs("<html>cloudfront error</html>", "www.cgtrader.com"));
    }

    #[test]
    fn challenging_titles_are_treated_as_not_ready() {
        assert!(looks_challenging("Just a moment..."));
        assert!(!looks_challenging("Ferrari 458 - CGTrader"));
    }

    #[test]
    fn probe_url_match_rejects_stale_previous_page() {
        assert!(probe_matches_url(
            "https://www.cgtrader.com/3d-models?licenses%5B%5D=has_marmoset&order=popular&page=2#top",
            "https://www.cgtrader.com/3d-models?licenses%5B%5D=has_marmoset&order=popular&page=2/"
        ));
        assert!(!probe_matches_url(
            "https://www.cgtrader.com/3d-models?licenses%5B%5D=has_marmoset&order=popular",
            "https://www.cgtrader.com/3d-models?licenses%5B%5D=has_marmoset&order=popular&page=2"
        ));
        assert!(!probe_matches_url(
            "",
            "https://www.cgtrader.com/3d-print-models/art/sculpture/jesus-crucifxion"
        ));
    }
}

#[derive(Clone, Copy)]
enum Slot {
    Ready,
    Html,
}

enum Stage {
    Navigate,
    Poll,
    RetryAt(Instant),
    Grab,
}

impl Job {
    fn stage_name(&self) -> &'static str {
        match self.stage {
            Stage::Navigate => "navigate",
            Stage::Poll => "waiting for page",
            Stage::RetryAt(_) => "retry pause",
            Stage::Grab => "reading html",
        }
    }
}

pub struct BrowserSession {
    webview: Option<WebView>,
    job: Option<Job>,
    ready_slot: Arc<Mutex<Option<String>>>,
    html_slot: Arc<Mutex<Option<String>>>,
    last_probe: Instant,
    dead: Option<String>,
    init_failures: u32,
}

impl Default for BrowserSession {
    fn default() -> Self {
        Self {
            webview: None,
            job: None,
            ready_slot: Arc::new(Mutex::new(None)),
            html_slot: Arc::new(Mutex::new(None)),
            last_probe: Instant::now() - PROBE_INTERVAL,
            dead: None,
            init_failures: 0,
        }
    }
}

impl BrowserSession {
    /// Drain the global request queue against the webview. Call once per frame.
    /// `log` receives the same lifecycle notes `browser.js` prints.
    pub fn service(&mut self, frame: &eframe::Frame, log: &mut dyn FnMut(String)) {
        SERVICE_LIVE.store(true, Ordering::Relaxed);

        if let Some(err) = self.dead.clone() {
            self.fail_queue(&err);
            return;
        }

        if self.job.is_none() {
            self.job = queue().lock().ok().and_then(|mut q| q.pop_front()).map(|req| Job {
                url: req.url,
                reply: req.reply,
                attempt: 0,
                stage: Stage::Navigate,
                nav_started: Instant::now(),
                deadline: Instant::now(),
                title: String::new(),
                probe_seen: false,
                grab_empty_count: 0,
                last_reason: None,
            });
        }

        let Some(mut job) = self.job.take() else { return };

        if let Err(e) = self.ensure_webview(frame) {
            // A locked WebView2 profile (0x800700AA) is transient: another
            // instance or a leftover msedgewebview2 may still be shutting down.
            // Fail this request only, and poison the session after three tries.
            self.init_failures += 1;
            log(format!("webview init failed ({}): {e}", self.init_failures));
            let msg = if e.contains("0x800700AA") || e.to_lowercase().contains("kullanımda") {
                format!(
                    "{e} — the WebView2 profile is locked; close every other Fetch3D window (and leftover msedgewebview2 processes) and retry"
                )
            } else {
                e
            };
            if self.init_failures >= 3 {
                self.dead = Some(msg.clone());
                self.fail_queue(&msg);
            }
            let _ = job.reply.send(Err(msg));
            return;
        }
        self.init_failures = 0;

        let url = job.url.clone();
        let attempt = job.attempt;
        let stage = job.stage_name();
        if self.step(&mut job) {
            if job.stage_name() != stage || job.attempt != attempt {
                log(format!(
                    "{url} — attempt {}/{NAV_ATTEMPTS} now {}",
                    job.attempt.max(1),
                    job.stage_name()
                ));
            }
            self.job = Some(job);
        } else {
            log(format!("{url} — finished"));
        }
    }

    fn fail_queue(&self, err: &str) {
        if let Ok(mut q) = queue().lock() {
            while let Some(req) = q.pop_front() {
                let _ = req.reply.send(Err(err.to_string()));
            }
        }
    }

    /// Create the hidden webview.
    ///
    /// The shared profile folder is the app's, so a second Fetch3D window (or a
    /// leftover `msedgewebview2` from a killed run) can hold it: WebView2 then
    /// fails with `0x800700AA`. The second pass retries on a per-process profile,
    /// which no other instance can lock — the cost is a cold cookie jar.
    fn ensure_webview(&mut self, frame: &eframe::Frame) -> Result<(), String> {
        if self.webview.is_some() {
            return Ok(());
        }
        match self.build_webview(frame) {
            Ok(wv) => {
                self.webview = Some(wv);
                return Ok(());
            }
            Err(first) => {
                if !first.contains("0x800700AA") && !first.to_lowercase().contains("kullanımda") {
                    return Err(first);
                }
                let unique = crate::config::app_data_dir()
                    .join(format!("webview-{}", std::process::id()));
                if std::fs::create_dir_all(&unique).is_err() {
                    return Err(first);
                }
                std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &unique);
                match self.build_webview(frame) {
                    Ok(wv) => {
                        self.webview = Some(wv);
                        Ok(())
                    }
                    Err(second) => Err(format!("{second} (shared profile locked: {first})")),
                }
            }
        }
    }

    fn build_webview(&self, frame: &eframe::Frame) -> Result<WebView, String> {
        let bounds = WryRect {
            position: LogicalPosition::new(0.0, 0.0).into(),
            size: LogicalSize::new(1280.0, 900.0).into(),
        };
        WebViewBuilder::new()
            .with_url("about:blank")
            .with_bounds(bounds)
            .with_visible(false)
            .with_focused(false)
            .with_autoplay(false)
            .with_background_color((4, 10, 13, 255))
            .with_initialization_script(
                // Same anti-detection nudge the Playwright session installs.
                "Object.defineProperty(navigator, 'webdriver', { get: () => undefined });",
            )
            .build_as_child(frame)
            .map_err(|e| format!("stealth WebView2 init failed: {e}"))
    }

    fn probe(&mut self, js: &'static str, which: Slot) {
        let Some(wv) = &self.webview else { return };
        let slot = match which {
            Slot::Ready => &self.ready_slot,
            Slot::Html => &self.html_slot,
        };
        let sink = Arc::clone(slot);
        let _ = wv.evaluate_script_with_callback(js, move |result| {
            if let Ok(mut guard) = sink.lock() {
                *guard = Some(result);
            }
        });
    }

    fn take_slot(&self, slot: &Arc<Mutex<Option<String>>>) -> Option<String> {
        slot.lock().ok().and_then(|mut g| g.take())
    }

    fn harvest_cookies(&self, url: &str) {
        let Some(wv) = &self.webview else { return };
        let Ok(list) = wv.cookies_for_url(url) else { return };
        if list.is_empty() {
            return;
        }
        let header = list
            .iter()
            .map(|c| format!("{}={}", c.name(), c.value()))
            .collect::<Vec<_>>()
            .join("; ");
        let host = host_of(url);
        if let Ok(mut jar) = cookies().lock() {
            jar.insert(host, header);
        }
        WARM.store(true, Ordering::Relaxed);
    }

    fn finish(&self, job: &mut Job, page: Page) {
        self.harvest_cookies(&job.url);
        let _ = job.reply.send(Ok(page));
    }

    fn fail(&self, job: &mut Job, err: String) {
        let _ = job.reply.send(Err(err));
    }

    /// Advance one job. Returns false when the job is finished.
    fn step(&mut self, job: &mut Job) -> bool {
        match job.stage {
            Stage::Navigate => {
                let loaded = match &self.webview {
                    Some(wv) => wv.load_url(&job.url),
                    None => return false,
                };
                if let Err(e) = loaded {
                    self.fail(job, format!("navigation to {} failed: {e}", job.url));
                    return false;
                }
                job.attempt += 1;
                job.stage = Stage::Poll;
                let now = Instant::now();
                job.nav_started = now;
                job.deadline = now + READY_TIMEOUT;
                job.probe_seen = false;
                job.grab_empty_count = 0;
                job.last_reason = None;
                self.take_slot(&self.ready_slot);
                self.take_slot(&self.html_slot);
                // Wait one probe interval before reading DOM so load_url() finishes leaving the old page.
                self.last_probe = now;
                true
            }
            Stage::Poll => {
                let now = Instant::now();
                if let Some(raw) = self.take_slot(&self.ready_slot) {
                    job.probe_seen = true;
                    let probe: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
                    let title = probe.get("t").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let len = probe.get("n").and_then(|v| v.as_u64()).unwrap_or(0);
                    let blocked = probe.get("b").and_then(|v| v.as_bool()).unwrap_or(true);
                    let cur_url = probe.get("u").and_then(|v| v.as_str()).unwrap_or("");
                    let ready_state = probe.get("rs").and_then(|v| v.as_str()).unwrap_or("");
                    // Ignore stale probes from the previously loaded page while load_url() is still switching.
                    let on_target = probe_matches_url(cur_url, &job.url)
                        || (now.duration_since(job.nav_started) >= Duration::from_secs(3)
                            && !cur_url.is_empty()
                            && cur_url != "about:blank");
                    let dom_ready = ready_state == "complete" || ready_state == "interactive" || ready_state.is_empty();
                    if on_target {
                        job.title = title.clone();
                        if len as usize >= MIN_HTML_LEN && dom_ready && !blocked && !looks_challenging(&title) {
                            job.stage = Stage::Grab;
                            job.deadline = now + READY_TIMEOUT;
                            job.grab_empty_count = 0;
                            self.take_slot(&self.html_slot);
                            self.probe(HTML_JS, Slot::Html);
                            self.last_probe = now;
                            return true;
                        }
                    }
                }
                if now >= job.deadline {
                    return self.retry_or_give_up(job);
                }
                if now.duration_since(self.last_probe) >= PROBE_INTERVAL {
                    self.probe(PROBE_JS, Slot::Ready);
                    self.last_probe = now;
                }
                true
            }
            Stage::RetryAt(at) => {
                if Instant::now() >= at {
                    job.stage = Stage::Navigate;
                }
                true
            }
            Stage::Grab => {
                let now = Instant::now();
                if let Some(raw) = self.take_slot(&self.html_slot) {
                    let html = serde_json::from_str::<String>(&raw)
                        .unwrap_or_else(|_| raw.trim_matches('"').to_string());
                    let title = job.title.clone();
                    if let Some(js_err) = html.strip_prefix("__FETCH3D_JS_ERR__:") {
                        job.last_reason = Some(format!("js error: {js_err}"));
                        return self.retry_or_give_up(job);
                    }
                    // WebView2 ExecuteScript can transiently return "" / "null" during a frame swap
                    // or fail on huge raw outerHTML; retry, then fall back to stripped HTML_FALLBACK_JS.
                    if html.trim().is_empty() || raw.trim() == "null" {
                        job.grab_empty_count += 1;
                        job.last_reason = Some(format!(
                            "empty html, {} bytes (raw={}, try={})",
                            html.len(),
                            raw.len(),
                            job.grab_empty_count
                        ));
                        if now < job.deadline && job.grab_empty_count < 12 {
                            self.last_probe = now;
                            return true;
                        }
                        return self.retry_or_give_up(job);
                    }
                    if let Some(reason) = block_reason(&html, &title) {
                        job.last_reason = Some(format!("{reason}, {} bytes", html.len()));
                        return self.retry_or_give_up(job);
                    }
                    let page = Page {
                        url: job.url.clone(),
                        status: 0,
                        title,
                        html,
                    };
                    self.finish(job, page);
                    return false;
                }
                if now >= job.deadline {
                    return self.retry_or_give_up(job);
                }
                if now.duration_since(self.last_probe) >= PROBE_INTERVAL {
                    let script = if job.grab_empty_count >= 3 {
                        HTML_FALLBACK_JS
                    } else {
                        HTML_JS
                    };
                    self.probe(script, Slot::Html);
                    self.last_probe = now;
                }
                true
            }
        }
    }

    fn retry_or_give_up(&mut self, job: &mut Job) -> bool {
        if job.attempt >= NAV_ATTEMPTS {
            let reason = if job.probe_seen {
                let extra = job
                    .last_reason
                    .as_deref()
                    .map(|r| format!(", reason={r}"))
                    .unwrap_or_default();
                format!(
                    "WAF challenge not cleared after {NAV_ATTEMPTS} attempts (title={:?}{extra}): {}",
                    job.title, job.url
                )
            } else {
                format!(
                    "the embedded WebView2 never answered a probe for {} — the hidden window could not load the page",
                    job.url
                )
            };
            self.fail(job, reason);
            return false;
        }
        job.stage = Stage::RetryAt(Instant::now() + RETRY_GAP);
        true
    }
}
