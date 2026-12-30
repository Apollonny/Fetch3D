//! Fab (fab.com) integration backed by Fetch3D's bundled `fab/src/cli.mjs`
//! (`--json-events` NDJSON contract) + instant public API info fetching.

use crate::config::AppConfig;
use crate::sketchfab::ModelInfo;
use crate::{blender, mview, net};
use regex::Regex;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use ureq::Agent;

const ORIGIN: &str = "https://www.fab.com";
/// Bump whenever Fab capture/UV/skinning output changes so stale cached folders auto-refresh.
pub const FAB_PIPELINE_VERSION: u32 = 17;

pub fn build_search_url(
    query: &str,
    limit: usize,
    cursor: Option<&str>,
) -> String {
    let count = limit.clamp(1, 24);
    let mut url = format!("{ORIGIN}/i/listings/search?count={count}&currency=USD&listing_types=3d-model");
    let q = query.trim();
    if !q.is_empty() {
        url.push_str(&format!("&q={}", crate::mcp::percent_encode(q)));
    }
    if let Some(cur) = cursor.map(str::trim).filter(|s| !s.is_empty()) {
        url.push_str(&format!("&cursor={}", crate::mcp::percent_encode(cur)));
    }
    url
}

/// Extracts `(preview_uid, viewer_url)` only for ready, succeeded 3D model preview entries.
fn ready_model_media(m: &Value) -> Option<(String, String)> {
    if m.get("type").and_then(Value::as_str) != Some("model") {
        return None;
    }
    if let Some(status) = m.get("processingStatus").and_then(Value::as_str) {
        if !status.eq_ignore_ascii_case("succeeded") {
            return None;
        }
    }
    let puid = m.get("previewUid").and_then(Value::as_str)?.trim();
    if puid.is_empty() {
        return None;
    }
    let vurl = m
        .get("mediaUrl")
        .and_then(Value::as_str)
        .filter(|s| s.contains("/dope/"))
        .map(str::to_string)
        .unwrap_or_else(|| format!("{ORIGIN}/dope/{puid}"));
    Some((puid.to_string(), vurl))
}

/// Returns `Some(true)` when `/i/previews/{uid}` ships downloadable 3D payloads,
/// `Some(false)` when definitely missing/incomplete, or `None` on transient HTTP errors.
fn preview_has_3d_payload(agent: &Agent, preview_uid: &str) -> Option<bool> {
    let url = format!("{ORIGIN}/i/previews/{preview_uid}");
    let reply = net::get(agent, &url, &[("Accept", "application/json")]).ok()?;
    if reply.status == 404 {
        return Some(false);
    }
    if !reply.ok() {
        return None;
    }
    let manifest: Value = serde_json::from_slice(&reply.body).ok()?;
    if let Some(status) = manifest.get("processingStatus").and_then(Value::as_str) {
        if !status.eq_ignore_ascii_case("succeeded") {
            return Some(false);
        }
    }
    let ok = manifest
        .get("files")
        .and_then(Value::as_array)
        .map(|files| {
            files.iter().any(|f| {
                f.get("modelFileUrl")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
                    && f.get("bufferFileUrl")
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
            })
        })
        .unwrap_or(false);
    Some(ok)
}

/// Returns `(preview_count, first_viewer_url)` for a Fab listing UID using `/i/listings/{uid}`
/// plus `/i/previews/{puid}` payload verification, cached in memory for the session.
pub fn probe_3d_previews(agent: &Agent, uid: &str) -> (u64, String) {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, (u64, String)>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    if let Ok(g) = cache.lock() {
        if let Some(hit) = g.get(uid) {
            return hit.clone();
        }
    }
    let detail_url = format!("{ORIGIN}/i/listings/{uid}?currency=USD");
    let detail = match get_json(agent, &detail_url) {
        Ok(d) => d,
        Err(_) => {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let Ok(d) = get_json(agent, &detail_url) else {
                return (0, String::new());
            };
            d
        }
    };
    let candidates: Vec<(String, String)> = detail
        .get("medias")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(ready_model_media).collect())
        .unwrap_or_default();
    let mut had_transient_err = false;
    let mut previews: Vec<String> = Vec::new();
    for (puid, url) in candidates {
        match preview_has_3d_payload(agent, &puid) {
            Some(true) => previews.push(url),
            Some(false) => {}
            None => had_transient_err = true,
        }
    }
    let res = (
        previews.len() as u64,
        previews.into_iter().next().unwrap_or_default(),
    );
    if !had_transient_err {
        if let Ok(mut g) = cache.lock() {
            if g.len() > 2000 {
                g.clear();
            }
            g.insert(uid.to_string(), res.clone());
        }
    }
    res
}

/// Anonymous search against Fab's public `/i/listings/search` endpoint.
/// Supports parallel `only_3d_preview` verification.
pub fn search_fab_filtered(
    agent: &Agent,
    query: &str,
    only_3d_preview: bool,
    animated_only: bool,
    category: Option<&str>,
    limit: usize,
    cursor: Option<&str>,
) -> Result<Value, String> {
    let never = AtomicBool::new(false);
    search_fab_filtered_stream(
        agent,
        query,
        only_3d_preview,
        animated_only,
        category,
        limit,
        cursor,
        &never,
        |_, _| {},
    )
}

/// Same as `search_fab_filtered`, but invokes `on_page(items, next_cursor)` as soon as
/// each page finishes probing so the Store UI paints the first Fab cards immediately.
#[allow(clippy::too_many_arguments)]
pub fn search_fab_filtered_stream<F>(
    agent: &Agent,
    query: &str,
    only_3d_preview: bool,
    animated_only: bool,
    category: Option<&str>,
    limit: usize,
    cursor: Option<&str>,
    cancel: &AtomicBool,
    mut on_page: F,
) -> Result<Value, String>
where
    F: FnMut(Vec<Value>, Option<String>),
{
    let want = limit.clamp(1, 36);
    let max_pages = if only_3d_preview { 3 } else { 1 };
    let fetch_count = if only_3d_preview { 24 } else { want.min(24) };
    // Unfiltered Fab `3d-model` returns ~1/24 items with 3D previews; `q=3d` boosts hit rate ~10x.
    let effective_query = if only_3d_preview && query.trim().is_empty() {
        "3d"
    } else {
        query
    };
    let mut cur = cursor.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let mut results: Vec<Value> = Vec::new();
    let mut next_cursor = Value::Null;

    for _ in 0..max_pages {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut url = build_search_url(effective_query, fetch_count, cur.as_deref());
        if let Some(cat) = category.map(str::trim).filter(|s| !s.is_empty()) {
            url.push_str(&format!("&categories={}", crate::mcp::percent_encode(cat)));
        }
        if animated_only {
            url.push_str("&tags=animated");
        }
        let data = get_json(agent, &url)?;
        let raw = data.get("results").and_then(Value::as_array);
        let raw_len = raw.map(|a| a.len()).unwrap_or(0);
        let mut candidates: Vec<Value> = Vec::new();
        if let Some(arr) = raw {
            for r in arr {
                let is_free = r.get("isFree").and_then(Value::as_bool).unwrap_or(false);
                let uid = r.get("uid").and_then(Value::as_str).unwrap_or("");
                if uid.is_empty() {
                    continue;
                }
                let formats: Vec<&str> = r
                    .get("assetFormats")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|f| {
                                f.get("assetFormatType")
                                    .and_then(|t| t.get("code"))
                                    .and_then(Value::as_str)
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let rating = r
                    .get("ratings")
                    .and_then(|rt| rt.get("averageRating"))
                    .and_then(Value::as_f64);
                let rating_count = r
                    .get("ratings")
                    .and_then(|rt| rt.get("totalRatings"))
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let price_val = r
                    .get("startingPrice")
                    .and_then(|sp| sp.get("price"))
                    .and_then(Value::as_f64);
                candidates.push(json!({
                    "uid": uid,
                    "title": r.get("title").and_then(Value::as_str).unwrap_or("(untitled)"),
                    "listing_type": r.get("listingType").and_then(Value::as_str),
                    "is_free": is_free,
                    "price": price_val,
                    "rating": rating,
                    "rating_count": rating_count,
                    "seller": r.get("user").and_then(|u| u.get("sellerName")).and_then(Value::as_str),
                    "formats": formats,
                    "thumbnail_url": card_thumbnail(r),
                    "url": format!("{ORIGIN}/listings/{uid}"),
                }));
            }
        }
        next_cursor = data
            .get("cursors")
            .and_then(|c| c.get("next"))
            .cloned()
            .unwrap_or(Value::Null);
        let next_cur_opt = next_cursor.as_str().map(str::to_string);
        let mut page_items: Vec<Value> = Vec::new();
        if only_3d_preview && !candidates.is_empty() {
            // Bounded parallel check (12 workers) balances speed vs Fab 403 throttling.
            let slots: std::sync::Mutex<Vec<(u64, String)>> =
                std::sync::Mutex::new(vec![(0, String::new()); candidates.len()]);
            let next_idx = std::sync::atomic::AtomicUsize::new(0);
            let workers = candidates.len().min(12);
            std::thread::scope(|s| {
                for _ in 0..workers {
                    s.spawn(|| loop {
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                        if idx >= candidates.len() {
                            break;
                        }
                        let uid = candidates[idx]["uid"].as_str().unwrap_or("");
                        let res = probe_3d_previews(agent, uid);
                        if let Ok(mut g) = slots.lock() {
                            g[idx] = res;
                        }
                    });
                }
            });
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let probed = slots.into_inner().unwrap_or_else(|e| e.into_inner());
            for (mut item, (count, viewer_url)) in candidates.into_iter().zip(probed) {
                if count == 0 {
                    continue;
                }
                item["preview_count"] = json!(count);
                item["viewer_url"] = json!(viewer_url);
                page_items.push(item);
                if results.len() + page_items.len() >= want {
                    break;
                }
            }
        } else {
            for item in candidates {
                page_items.push(item);
                if results.len() + page_items.len() >= want {
                    break;
                }
            }
        }
        if !page_items.is_empty() {
            on_page(page_items.clone(), next_cur_opt.clone());
            results.extend(page_items);
        }
        cur = next_cur_opt;
        if results.len() >= want || cur.is_none() || raw_len == 0 {
            break;
        }
    }
    Ok(json!({
        "query": query.trim(),
        "only_3d_preview": only_3d_preview,
        "count": results.len(),
        "next_cursor": next_cursor,
        "results": results,
    }))
}

pub fn is_fab_url(input: &str) -> bool {
    let lower = input.trim().to_ascii_lowercase();
    lower.contains("fab.com/listings/") || lower.contains("fab.com/dope/")
}

/// Returns `(is_preview, uuid)` for a Fab listing or `/dope/` preview URL.
pub fn extract_ref(input: &str) -> Option<(bool, String)> {
    static UUID_RE: OnceLock<Regex> = OnceLock::new();
    let raw = input.trim();
    if !is_fab_url(raw) {
        return None;
    }
    let re = UUID_RE.get_or_init(|| {
        Regex::new(r"(?i)[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}")
            .expect("valid uuid regex")
    });
    let uid = re.find(raw)?.as_str().to_ascii_lowercase();
    let is_preview = raw.to_ascii_lowercase().contains("/dope/");
    Some((is_preview, uid))
}

pub fn find_cli_mjs() -> Option<PathBuf> {
    let mut candidates = vec![
        crate::config::exe_dir().join("fab").join("src").join("cli.mjs"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fab").join("src").join("cli.mjs"),
    ];
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("fab").join("src").join("cli.mjs"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn get_json(agent: &Agent, url: &str) -> Result<Value, String> {
    let reply = net::get(agent, url, &[("Accept", "application/json")])?;
    if reply.status == 403 {
        return Err(format!(
            "Fab returned HTTP 403 (Cloudflare challenge) for {url} — retry in a moment"
        ));
    }
    if reply.status == 404 {
        return Err(format!("Fab resource not found: {url}"));
    }
    if !reply.ok() {
        return Err(format!("Fab HTTP {} for {url}", reply.status));
    }
    serde_json::from_slice(&reply.body).map_err(|e| format!("invalid Fab JSON: {e}"))
}

fn card_thumbnail(listing: &Value) -> String {
    let Some(thumbs) = listing.get("thumbnails").and_then(Value::as_array) else {
        return String::new();
    };
    let mut best_url = String::new();
    let mut best_diff = u64::MAX;
    for t in thumbs {
        if let Some(images) = t.get("images").and_then(Value::as_array) {
            for img in images {
                let w = img.get("width").and_then(Value::as_u64).unwrap_or(0);
                if w < 160 {
                    continue;
                }
                if let Some(u) = img.get("url").and_then(Value::as_str) {
                    let diff = w.abs_diff(480);
                    if !u.is_empty() && diff < best_diff {
                        best_diff = diff;
                        best_url = u.to_string();
                    }
                }
            }
        } else if let Some(u) = t.get("mediaUrl").and_then(Value::as_str) {
            if best_url.is_empty() && !u.is_empty() {
                best_url = u.to_string();
            }
        }
    }
    if best_url.is_empty() {
        best_thumbnail(listing)
    } else {
        best_url
    }
}

fn best_thumbnail(listing: &Value) -> String {
    let Some(thumbs) = listing.get("thumbnails").and_then(Value::as_array) else {
        return String::new();
    };
    let mut best_url = String::new();
    let mut best_w = 0u64;
    for t in thumbs {
        if let Some(images) = t.get("images").and_then(Value::as_array) {
            for img in images {
                let w = img.get("width").and_then(Value::as_u64).unwrap_or(0);
                if let Some(u) = img.get("url").and_then(Value::as_str) {
                    if w >= best_w && !u.is_empty() {
                        best_w = w;
                        best_url = u.to_string();
                    }
                }
            }
        } else if let Some(u) = t.get("mediaUrl").and_then(Value::as_str) {
            if best_url.is_empty() && !u.is_empty() {
                best_url = u.to_string();
            }
        }
    }
    best_url
}

/// Instant metadata fetch using Fab's public JSON endpoints (no Chrome needed).
pub fn fetch_model_info(
    agent: &Agent,
    url: &str,
    log: &mut dyn FnMut(String),
) -> Result<ModelInfo, String> {
    let (is_preview, uid) = extract_ref(url)
        .ok_or_else(|| "invalid Fab URL — paste a fab.com/listings/<uuid> or fab.com/dope/<uuid> link".to_string())?;

    let (title, author, description, thumb, preview_uid, viewer_urls) = if is_preview {
        log(format!("Fetching Fab preview info: {uid}"));
        let manifest = get_json(agent, &format!("{ORIGIN}/i/previews/{uid}"))?;
        let name = manifest
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Fab Preview")
            .to_string();
        let viewer = format!("{ORIGIN}/dope/{uid}");
        (name, String::new(), "Fab 3D WebGL2 preview".to_string(), String::new(), uid.clone(), vec![viewer])
    } else {
        log(format!("Fetching Fab listing info: {uid}"));
        let data = get_json(agent, &format!("{ORIGIN}/i/listings/{uid}?currency=USD"))?;
        let name = data
            .get("title")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Fab Model")
            .to_string();
        let seller = data
            .get("user")
            .and_then(|u| u.get("sellerName"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let desc = data
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or("")
            .chars()
            .take(2000)
            .collect::<String>();
        let thumb = best_thumbnail(&data);
        let previews: Vec<(String, String)> = data
            .get("medias")
            .and_then(Value::as_array)
            .map(|arr| arr.iter().filter_map(ready_model_media).collect())
            .unwrap_or_default();
        if previews.is_empty() {
            return Err(
                "no 3D preview on this Fab listing — this item does not expose a WebGL2 preview viewer".into(),
            );
        }
        let first_uid = previews[0].0.clone();
        let urls = previews.into_iter().map(|(_, u)| u).collect();
        (name, seller, desc, thumb, first_uid, urls)
    };

    let tex_count = get_json(agent, &format!("{ORIGIN}/i/previews/{preview_uid}/textures"))
        .ok()
        .and_then(|v| v.get("results").and_then(Value::as_array).map(|a| a.len() as u64))
        .unwrap_or(0);
    let anim_count = get_json(agent, &format!("{ORIGIN}/i/previews/{preview_uid}/animations"))
        .ok()
        .and_then(|v| v.get("results").and_then(Value::as_array).map(|a| a.len() as u64))
        .unwrap_or(0);

    let viewer_url = viewer_urls
        .first()
        .cloned()
        .unwrap_or_else(|| format!("{ORIGIN}/dope/{preview_uid}"));
    log(format!(
        "Loaded Fab info: {title} — {tex_count} tex set(s), {anim_count} anim(s), {} viewer(s)",
        viewer_urls.len()
    ));

    Ok(ModelInfo {
        uid: format!("fab-{preview_uid}"),
        name: title,
        author,
        description,
        face_count: 0,
        vertex_count: 0,
        animation_count: anim_count,
        texture_count: tex_count,
        thumbnail_url: thumb,
        osgjs_url: viewer_url,
        binz_key: String::new(),
        viewer_urls,
        source_url: url.trim().to_string(),
    })
}

fn is_valid_cached_fab(dir: &Path, cfg: &AppConfig, url: &str) -> bool {
    let Some(info) = mview::read_model_info(dir) else {
        return false;
    };
    let ver = info.get("fab_version").and_then(Value::as_u64).unwrap_or(0);
    if ver < FAB_PIPELINE_VERSION as u64 {
        return false;
    }
    mview::already_converted(dir, cfg, Some(url)).is_some()
}

fn find_cached_dir(out_root: &Path, url: &str, cfg: &AppConfig) -> Option<PathBuf> {
    let entries = std::fs::read_dir(out_root).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        if is_valid_cached_fab(&path, cfg, url) {
            return Some(path);
        }
    }
    None
}

fn save_thumbnail(agent: &Agent, url: &str, out_dir: &Path, log: &mut dyn FnMut(String)) {
    if url.trim().is_empty() {
        return;
    }
    let Ok(reply) = net::get(agent, url, &[("Accept", "image/*")]) else {
        return;
    };
    if !reply.ok() || reply.body.is_empty() {
        return;
    }
    let ext = if reply.body.starts_with(b"\x89PNG") { "png" } else { "jpg" };
    let path = out_dir.join(format!("thumbnail.{ext}"));
    if std::fs::write(&path, &reply.body).is_ok() {
        log(format!("Saved thumbnail: thumbnail.{ext}"));
    }
}

/// Drive the bundled `fab/src/cli.mjs rip --json-events` converter, then run
/// optional Blender exports so Fab matches Sketchfab & CGTrader output layout.
pub fn process_fab(
    agent: &Agent,
    cfg: &AppConfig,
    url: &str,
    log: &mut dyn FnMut(String),
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<String, String> {
    if cfg.output_path.trim().is_empty() {
        return Err("output_path is empty — set it in Settings".into());
    }
    if cfg.formats.is_empty() {
        return Err("no output format selected — tick blend/gltf/glb/obj/fbx in Settings".into());
    }
    let node = crate::config::find_node()
        .ok_or_else(|| "node.exe not found (expected bundled node\\node.exe or on PATH) — required for Fab preview capture".to_string())?;
    let cli = find_cli_mjs()
        .ok_or_else(|| "bundled fab/src/cli.mjs not found next to Fetch3D.exe".to_string())?;
    let out_root = PathBuf::from(cfg.output_path.trim());
    std::fs::create_dir_all(&out_root)
        .map_err(|e| format!("cannot create output folder {}: {e}", out_root.display()))?;
    if let Some(cached) = find_cached_dir(&out_root, url, cfg) {
        log(format!("Already downloaded and verified ({}) — skipping", cached.display()));
        progress(1.0);
        return Ok(format!("already present: {}", cached.display()));
    }

    let before_dirs: std::collections::HashSet<std::ffi::OsString> = std::fs::read_dir(&out_root)
        .map(|it| {
            it.flatten()
                .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
                .map(|e| e.file_name())
                .collect()
        })
        .unwrap_or_default();

    let mut cmd = Command::new(&node);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.arg(&cli)
        .arg("rip")
        .arg(url.trim())
        .arg("--out")
        .arg(&out_root)
        .arg("--max-tex")
        .arg("2048")
        .arg("--json-events");
    if let Ok(exe) = std::env::current_exe() {
        cmd.env("FETCH3D_BIN", exe);
    }
    if !cfg.include_textures {
        cmd.arg("--no-textures");
    }
    if !cfg.include_animations {
        cmd.arg("--no-anims");
    }
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());

    log(format!("Running Fab capture: {}", url.trim()));
    progress(0.03);
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("cannot start node for Fab capture: {e}"))?;

    let stdout = child.stdout.take().ok_or("cannot capture Fab stdout")?;
    let stderr = child.stderr.take();
    let stderr_handle = stderr.map(|se| {
        std::thread::spawn(move || {
            let mut out = String::new();
            for line in BufReader::new(se).lines().map_while(Result::ok) {
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&line);
            }
            out
        })
    });

    let mut done_dir: Option<PathBuf> = None;
    let mut done_glb: Option<PathBuf> = None;
    let mut active_dir: Option<PathBuf> = None;
    let mut active_dir_created = false;
    let mut done_stats = Value::Null;
    let mut meta_title = String::new();
    let mut meta_seller = String::new();
    let mut meta_thumb = String::new();
    let mut last_error: Option<String> = None;

    let cleanup_new_dirs = |active: &Option<PathBuf>, created: bool, log: &mut dyn FnMut(String)| {
        let mut removed = false;
        if created {
            if let Some(d) = active {
                crate::jobs::safe_remove_dir(&out_root, d, log);
                removed = true;
            }
        }
        if !removed {
            if let Ok(entries) = std::fs::read_dir(&out_root) {
                for entry in entries.flatten() {
                    if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        continue;
                    }
                    if !before_dirs.contains(&entry.file_name()) {
                        crate::jobs::safe_remove_dir(&out_root, &entry.path(), log);
                    }
                }
            }
        }
    };

    let (line_tx, line_rx) = std::sync::mpsc::channel::<String>();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line_tx.send(line).is_err() {
                break;
            }
        }
    });

    let kill_tree = |child: &mut std::process::Child| {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let pid = child.id().to_string();
            let _ = std::process::Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid])
                .creation_flags(0x0800_0000)
                .status();
        }
        let _ = child.kill();
        let _ = child.wait();
    };

    loop {
        if cancel.load(Ordering::Relaxed) {
            kill_tree(&mut child);
            cleanup_new_dirs(&active_dir, active_dir_created, log);
            return Err("cancelled by user".into());
        }
        let line = match line_rx.recv_timeout(std::time::Duration::from_millis(100)) {
            Ok(l) => l,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(ev) = serde_json::from_str::<Value>(trimmed) else {
            log(trimmed.to_string());
            continue;
        };
        match ev.get("event").and_then(Value::as_str).unwrap_or("") {
            "log" => {
                if let Some(m) = ev.get("message").and_then(Value::as_str) {
                    let msg = m.trim();
                    if !msg.is_empty() {
                        log(msg.to_string());
                    }
                }
            }
            "progress" => {
                if let Some(p) = ev.get("percent").and_then(Value::as_f64) {
                    progress(((p as f32) / 100.0 * 0.78).clamp(0.03, 0.80));
                }
            }
            "dir" => {
                if let Some(d) = ev.get("dir").and_then(Value::as_str) {
                    active_dir = Some(PathBuf::from(d));
                    active_dir_created = ev.get("created").and_then(Value::as_bool).unwrap_or(false);
                }
            }
            "meta" => {
                if let Some(t) = ev.get("title").and_then(Value::as_str) {
                    meta_title = t.to_string();
                }
                if let Some(s) = ev.get("seller").and_then(Value::as_str) {
                    meta_seller = s.to_string();
                }
                if let Some(th) = ev.get("thumbnailUrl").and_then(Value::as_str) {
                    meta_thumb = th.to_string();
                }
            }
            "done" => {
                if let Some(d) = ev.get("dir").and_then(Value::as_str) {
                    done_dir = Some(PathBuf::from(d));
                }
                if let Some(g) = ev.get("glb").and_then(Value::as_str) {
                    done_glb = Some(PathBuf::from(g));
                }
                done_stats = ev.get("stats").cloned().unwrap_or(Value::Null);
            }
            "error" => {
                if let Some(m) = ev.get("message").and_then(Value::as_str) {
                    last_error = Some(m.to_string());
                    log(format!("Fab error: {m}"));
                }
            }
            _ => {}
        }
    }

    let status = child.wait().map_err(|e| format!("Fab wait failed: {e}"))?;
    let stderr_text = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();

    if !status.success() {
        let code = status.code().unwrap_or(-1);
        cleanup_new_dirs(&active_dir, active_dir_created, log);
        let detail = last_error
            .or_else(|| (!stderr_text.trim().is_empty()).then(|| stderr_text.trim().to_string()))
            .unwrap_or_else(|| format!("exit code {code}"));
        return Err(match code {
            3 => format!("Fab Cloudflare challenge (HTTP 403): {detail}"),
            4 => format!("no 3D preview on this Fab listing: {detail}"),
            _ => format!("Fab capture failed: {detail}"),
        });
    }

    let out_dir = done_dir.ok_or_else(|| "Fab capture finished without reporting output directory".to_string())?;
    let raw_glb = done_glb.ok_or_else(|| "Fab capture finished without reporting GLB path".to_string())?;
    let glb_path = out_dir.join("model.glb");
    if raw_glb != glb_path && raw_glb.is_file() {
        if glb_path.exists() {
            let _ = std::fs::remove_file(&glb_path);
        }
        std::fs::rename(&raw_glb, &glb_path)
            .map_err(|e| format!("cannot rename {} -> model.glb: {e}", raw_glb.display()))?;
    }

    let has_blender = blender::is_available(&cfg.blender_path);
    let want_glb = cfg.wants("glb");
    let mut produced: Vec<String> = Vec::new();
    if want_glb && glb_path.is_file() {
        produced.push("model.glb".into());
    }
    if cfg.wants("gltf") && !has_blender && glb_path.is_file() {
        if cancel.load(Ordering::Relaxed) {
            cleanup_new_dirs(&Some(out_dir.clone()), active_dir_created, log);
            return Err("cancelled by user".into());
        }
        let gltf = out_dir.join("model.gltf");
        crate::convert::unpack_glb_to_gltf(&glb_path, &gltf, log)?;
        produced.push("model.gltf".into());
        progress(0.90);
    }
    if cfg.wants("obj") && !has_blender && glb_path.is_file() {
        if cancel.load(Ordering::Relaxed) {
            cleanup_new_dirs(&Some(out_dir.clone()), active_dir_created, log);
            return Err("cancelled by user".into());
        }
        let obj = out_dir.join("model.obj");
        crate::convert::export_gltf_to_obj(&glb_path, &obj, log)?;
        produced.push("model.obj".into());
        progress(0.94);
    }

    let need_blender = cfg.wants("blend")
        || cfg.wants("fbx")
        || (has_blender && (cfg.wants("obj") || cfg.wants("gltf")));
    if need_blender && glb_path.is_file() {
        if !has_blender {
            let mut skipped = Vec::new();
            if cfg.wants("blend") {
                skipped.push("BLEND");
            }
            if cfg.wants("fbx") {
                skipped.push("FBX");
            }
            log(format!(
                "Blender not found — skipped {} (set Blender path in Settings). Saved available outputs.",
                skipped.join(", ")
            ));
        } else {
            let blend_path = out_dir.join("model.blend");
            blender::gltf_to_blend(&cfg.blender_path, &glb_path, &blend_path, &out_dir, log)?;
            progress(0.86);
            if cfg.wants("blend") {
                produced.push("model.blend".into());
            }
            for (idx, fmt) in ["fbx", "obj", "gltf"].iter().enumerate() {
                if !cfg.wants(fmt) {
                    continue;
                }
                if cancel.load(Ordering::Relaxed) {
                    cleanup_new_dirs(&Some(out_dir.clone()), active_dir_created, log);
                    return Err("cancelled by user".into());
                }
                let target = out_dir.join(format!("model.{fmt}"));
                blender::blend_export(&cfg.blender_path, &blend_path, &target, fmt, &out_dir, log)?;
                produced.push(format!("model.{fmt}"));
                progress(0.88 + (idx as f32 + 1.0) * 0.03);
            }
            if !cfg.wants("blend") {
                let _ = std::fs::remove_file(&blend_path);
            }
        }
    }
    if !want_glb && !produced.is_empty() {
        let _ = std::fs::remove_file(&glb_path);
    }
    if !cfg.include_textures {
        let _ = std::fs::remove_dir_all(out_dir.join("textures"));
    } else if !meta_thumb.is_empty() {
        save_thumbnail(agent, &meta_thumb, &out_dir, log);
    }

    let folder = out_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fab_model".into());
    let info_json = json!({
        "name": if meta_title.is_empty() { &folder } else { &meta_title },
        "folder": folder,
        "author": meta_seller,
        "source": "fab",
        "fab_version": FAB_PIPELINE_VERSION,
        "source_url": url.trim(),
        "include_textures": cfg.include_textures,
        "include_materials": cfg.include_materials,
        "formats": produced,
        "face_count": done_stats.get("triangles").and_then(Value::as_u64).unwrap_or(0),
        "vertex_count": done_stats.get("vertices").and_then(Value::as_u64).unwrap_or(0),
        "animation_count": done_stats.get("animations").and_then(Value::as_u64).unwrap_or(0),
        "bones": done_stats.get("bones").and_then(Value::as_u64).unwrap_or(0),
        "has_skin": done_stats.get("hasSkin").and_then(Value::as_bool).unwrap_or(false),
    });
    if let Ok(text) = serde_json::to_string_pretty(&info_json) {
        let _ = crate::net::write_atomic(&out_dir.join("model_info.json"), text.as_bytes());
    }
    crate::jobs::tidy_model_dir(&out_dir);

    let summary = format!(
        "{} -> {} ({})",
        if meta_title.is_empty() { &folder } else { &meta_title },
        out_dir.display(),
        if produced.is_empty() { "done".to_string() } else { produced.join(", ") }
    );
    log(format!("Done: {summary}"));
    progress(1.0);
    Ok(summary)
}

fn decode_image_path(path: &str) -> Result<(image::RgbaImage, Option<image::ImageFormat>), String> {
    let reader = image::ImageReader::open(path)
        .map_err(|e| format!("open {path}: {e}"))?
        .with_guessed_format()
        .map_err(|e| format!("format {path}: {e}"))?;
    let fmt = reader.format();
    let img = reader.decode().map_err(|e| format!("decode {path}: {e}"))?;
    Ok((img.to_rgba8(), fmt))
}

fn encode_rgba_to_file(img: &image::RgbaImage, out_path: &str, mime: &str, quality: u8) -> Result<(), String> {
    use image::ImageEncoder;
    if let Some(parent) = Path::new(out_path).parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("mkdir: {e}"))?;
    }
    let tmp = format!("{out_path}.{}.part", std::process::id());
    let res = (|| -> Result<(), String> {
        let f = std::fs::File::create(&tmp).map_err(|e| format!("create {tmp}: {e}"))?;
        let mut w = std::io::BufWriter::new(f);
        if mime == "image/png" {
            image::codecs::png::PngEncoder::new(&mut w)
                .write_image(img.as_raw(), img.width(), img.height(), image::ExtendedColorType::Rgba8)
                .map_err(|e| format!("encode png: {e}"))?;
        } else {
            let rgb = image::DynamicImage::ImageRgba8(img.clone()).to_rgb8();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut w, quality)
                .encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ExtendedColorType::Rgb8)
                .map_err(|e| format!("encode jpeg: {e}"))?;
        }
        use std::io::Write;
        w.flush().map_err(|e| format!("flush: {e}"))?;
        Ok(())
    })();
    if let Err(e) = res {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, out_path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename {tmp} -> {out_path}: {e}")
    })
}

fn resize_if_needed(img: image::RgbaImage, w: u32, h: u32) -> image::RgbaImage {
    if img.width() == w && img.height() == h {
        img
    } else {
        image::imageops::resize(&img, w.max(1), h.max(1), image::imageops::FilterType::Triangle)
    }
}

fn has_real_alpha(img: &image::RgbaImage) -> bool {
    let raw = img.as_raw();
    let px = (raw.len() / 4).max(1);
    let step = (px / 8192).max(1) * 4;
    let mut i = 3;
    while i < raw.len() {
        if raw[i] < 250 {
            return true;
        }
        i += step;
    }
    false
}

fn exec_fab_tex_job(job: &Value) -> Value {
    let op = job.get("op").and_then(Value::as_str).unwrap_or("");
    let res: Result<Value, String> = (|| match op {
        "unscramble" => {
            let path = job.get("path").and_then(Value::as_str).ok_or("missing path")?;
            let out_base = job.get("outBase").and_then(Value::as_str).ok_or("missing outBase")?;
            let pk = job.get("pk").and_then(Value::as_i64).unwrap_or(-1);
            let pv = job.get("pv").and_then(Value::as_i64).unwrap_or(0);
            let max_tex = job.get("maxTex").and_then(Value::as_u64).unwrap_or(2048) as u32;
            let (mut img, fmt) = decode_image_path(path)?;
            let (w, h) = img.dimensions();
            let mut did_unscramble = false;
            if pk >= 0 && pv == 1 && w % 8 == 0 && h % 8 == 0 {
                let total = (w as i64) * (h as i64);
                let offset = if total > 0 { -((pk * 64) % total) as i32 } else { pk as i32 };
                crate::unscramble::unscramble(img.as_mut(), w as usize, h as usize, offset, false)?;
                did_unscramble = true;
            }
            let keep_png = fmt == Some(image::ImageFormat::Png) && has_real_alpha(&img);
            let (tw, th) = if max_tex > 0 && w.max(h) > max_tex {
                let s = max_tex as f64 / w.max(h) as f64;
                (((w as f64 * s).round() as u32).max(1), ((h as f64 * s).round() as u32).max(1))
            } else {
                (w, h)
            };
            let img = resize_if_needed(img, tw, th);
            let (mime, ext) = if keep_png { ("image/png", "png") } else { ("image/jpeg", "jpg") };
            let out_path = format!("{out_base}.{ext}");
            encode_rgba_to_file(&img, &out_path, mime, 94)?;
            Ok(json!({
                "ok": true,
                "outPath": out_path,
                "mime": mime,
                "width": img.width(),
                "height": img.height(),
                "unscrambled": did_unscramble,
            }))
        }
        "is_grayscale_mask" => {
            let path = job.get("path").and_then(Value::as_str).ok_or("missing path")?;
            let (img, _) = decode_image_path(path)?;
            let d = img.as_raw();
            let step = ((d.len() / 4) / 4096).max(1) * 4;
            let (mut total, mut gray, mut dark, mut bright) = (0usize, 0usize, 0usize, 0usize);
            let mut i = 0;
            while i + 2 < d.len() {
                let (r, g, b) = (d[i] as i32, d[i + 1] as i32, d[i + 2] as i32);
                total += 1;
                if (r - g).abs() <= 12 && (g - b).abs() <= 12 {
                    gray += 1;
                }
                if r < 64 {
                    dark += 1;
                }
                if r > 192 {
                    bright += 1;
                }
                i += step;
            }
            let is_mask = total > 0 && (gray as f64 / total as f64) >= 0.95 && dark > 0 && bright > 0;
            Ok(json!({ "ok": true, "isMask": is_mask }))
        }
        "flip_normal" => {
            let path = job.get("path").and_then(Value::as_str).ok_or("missing path")?;
            let out_path = job.get("outPath").and_then(Value::as_str).ok_or("missing outPath")?;
            let (mut img, _) = decode_image_path(path)?;
            for px in img.as_mut().chunks_exact_mut(4) {
                px[1] = 255 - px[1];
            }
            encode_rgba_to_file(&img, out_path, "image/jpeg", 94)?;
            Ok(json!({
                "ok": true,
                "outPath": out_path,
                "mime": "image/jpeg",
                "width": img.width(),
                "height": img.height(),
            }))
        }
        "bake_opacity" => {
            let op_path = job.get("opPath").and_then(Value::as_str).ok_or("missing opPath")?;
            let out_path = job.get("outPath").and_then(Value::as_str).ok_or("missing outPath")?;
            let w = job.get("width").and_then(Value::as_u64).ok_or("missing width")? as u32;
            let h = job.get("height").and_then(Value::as_u64).ok_or("missing height")? as u32;
            let invert = job.get("invert").and_then(Value::as_bool).unwrap_or(false);
            let af = job.get("alphaFactor").and_then(Value::as_f64).unwrap_or(1.0);
            let mut base = if let Some(bp) = job.get("basePath").and_then(Value::as_str) {
                resize_if_needed(decode_image_path(bp)?.0, w, h)
            } else {
                let bc = job.get("baseColor").and_then(Value::as_array);
                let ch = |idx: usize| -> u8 {
                    (bc.and_then(|a| a.get(idx)).and_then(Value::as_f64).unwrap_or(1.0) * 255.0)
                        .round()
                        .clamp(0.0, 255.0) as u8
                };
                image::RgbaImage::from_pixel(w.max(1), h.max(1), image::Rgba([ch(0), ch(1), ch(2), 255]))
            };
            let op_img = resize_if_needed(decode_image_path(op_path)?.0, base.width(), base.height());
            for (bp, op_px) in base.as_mut().chunks_exact_mut(4).zip(op_img.as_raw().chunks_exact(4)) {
                let mut a = op_px[0] as f64;
                if invert {
                    a = 255.0 - a;
                }
                bp[3] = ((bp[3] as f64 * a * af) / 255.0).round().clamp(0.0, 255.0) as u8;
            }
            encode_rgba_to_file(&base, out_path, "image/png", 94)?;
            Ok(json!({
                "ok": true,
                "outPath": out_path,
                "mime": "image/png",
                "width": base.width(),
                "height": base.height(),
            }))
        }
        "pack_mr" => {
            let out_path = job.get("outPath").and_then(Value::as_str).ok_or("missing outPath")?;
            let w = job.get("width").and_then(Value::as_u64).ok_or("missing width")? as u32;
            let h = job.get("height").and_then(Value::as_u64).ok_or("missing height")? as u32;
            let rough_factor = job.get("roughFactor").and_then(Value::as_f64).unwrap_or(1.0);
            let metal_factor = job.get("metalFactor").and_then(Value::as_f64).unwrap_or(0.0);
            let is_gloss = job.get("isGloss").and_then(Value::as_bool).unwrap_or(false);
            let r_img = match job.get("roughPath").and_then(Value::as_str) {
                Some(p) => Some(resize_if_needed(decode_image_path(p)?.0, w, h)),
                None => None,
            };
            let m_img = match job.get("metalPath").and_then(Value::as_str) {
                Some(p) => Some(resize_if_needed(decode_image_path(p)?.0, w, h)),
                None => None,
            };
            let r_const = (rough_factor * 255.0).round().clamp(0.0, 255.0) as u8;
            let m_const = (metal_factor * 255.0).round().clamp(0.0, 255.0) as u8;
            let (ow, oh) = (w.max(1), h.max(1));
            let mut out = image::RgbaImage::new(ow, oh);
            let total = (ow as usize) * (oh as usize);
            let r_raw = r_img.as_ref().map(|i| i.as_raw());
            let m_raw = m_img.as_ref().map(|i| i.as_raw());
            let dst = out.as_mut();
            for i in 0..total {
                let mut r = r_raw.map_or(r_const, |raw| raw[i * 4]);
                if is_gloss && r_raw.is_some() {
                    r = 255 - r;
                }
                if r_raw.is_some() && rough_factor < 0.999 && !is_gloss {
                    r = (r as f64 * rough_factor).round().clamp(0.0, 255.0) as u8;
                }
                let mut m = m_raw.map_or(m_const, |raw| raw[i * 4]);
                if m_raw.is_some() && metal_factor > 0.001 && metal_factor < 0.999 {
                    m = (m as f64 * metal_factor).round().clamp(0.0, 255.0) as u8;
                }
                let o = i * 4;
                dst[o] = 255;
                dst[o + 1] = r;
                dst[o + 2] = m;
                dst[o + 3] = 255;
            }
            encode_rgba_to_file(&out, out_path, "image/jpeg", 92)?;
            Ok(json!({
                "ok": true,
                "outPath": out_path,
                "mime": "image/jpeg",
                "width": ow,
                "height": oh,
            }))
        }
        _ => Err(format!("unknown op: {op}")),
    })();
    match res {
        Ok(v) => v,
        Err(e) => json!({ "ok": false, "error": e }),
    }
}

/// Native parallel texture processor invoked by `fab/src/materials.mjs` via `--fab-tex-batch`.
/// Reads a JSON array of jobs from stdin, processes them across CPU cores, and prints JSON results.
pub fn run_fab_tex_batch() -> i32 {
    use std::io::{Read, Write};
    let mut input = String::new();
    if std::io::stdin().read_to_string(&mut input).is_err() {
        return 1;
    }
    let Ok(jobs) = serde_json::from_str::<Vec<Value>>(&input) else {
        return 2;
    };
    if jobs.is_empty() {
        let _ = std::io::stdout().write_all(b"[]");
        return 0;
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8)
        .min(jobs.len());
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<Value>>> =
        (0..jobs.len()).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| loop {
                let idx = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if idx >= jobs.len() {
                    break;
                }
                let out = exec_fab_tex_job(&jobs[idx]);
                if let Ok(mut slot) = results[idx].lock() {
                    *slot = Some(out);
                }
            });
        }
    });
    let ordered: Vec<Value> = results
        .into_iter()
        .map(|m| m.into_inner().ok().flatten().unwrap_or_else(|| json!({ "ok": false, "error": "missing result" })))
        .collect();
    let Ok(bytes) = serde_json::to_vec(&ordered) else {
        return 3;
    };
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    if out.write_all(&bytes).is_ok() && out.flush().is_ok() { 0 } else { 4 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_parses_fab_urls() {
        assert!(is_fab_url("https://www.fab.com/listings/a9bdc4ab-2ef2-4c65-84e9-552a4b56339e"));
        assert!(is_fab_url("https://www.fab.com/dope/2dec3cf3-e053-4f16-ab2a-a7bd200b6bd5"));
        assert!(!is_fab_url("https://sketchfab.com/3d-models/foo"));
        assert!(!is_fab_url("https://www.cgtrader.com/3d-models/foo"));

        assert_eq!(
            extract_ref("https://www.fab.com/dope/2dec3cf3-e053-4f16-ab2a-a7bd200b6bd5"),
            Some((true, "2dec3cf3-e053-4f16-ab2a-a7bd200b6bd5".into()))
        );
        assert_eq!(
            extract_ref("https://www.fab.com/listings/a9bdc4ab-2ef2-4c65-84e9-552a4b56339e"),
            Some((false, "a9bdc4ab-2ef2-4c65-84e9-552a4b56339e".into()))
        );
    }

    #[test]
    fn builds_fab_search_url_and_validates_cache_version() {
        let u = build_search_url("wooden crate", 50, Some("next=1"));
        assert!(u.contains("q=wooden%20crate"));
        assert!(!u.contains("is_free="));
        assert!(u.contains("count=24"));
        assert!(u.contains("cursor=next%3D1"));

        let dir = std::env::temp_dir().join(format!("fetch3d-fab-ver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("_source")).unwrap();
        let mut cfg = AppConfig::default();
        cfg.formats = vec!["glb".into()];
        std::fs::write(dir.join("model.glb"), b"glTF\x02\x00\x00\x00").unwrap();
        let url = "https://www.fab.com/listings/a9bdc4ab-2ef2-4c65-84e9-552a4b56339e";

        std::fs::write(
            dir.join("_source").join("model_info.json"),
            format!(r#"{{"source":"fab","source_url":"{url}","include_textures":true,"include_materials":true,"fab_version":{}}}"#, FAB_PIPELINE_VERSION - 1),
        ).unwrap();
        assert!(!is_valid_cached_fab(&dir, &cfg, url));

        std::fs::write(
            dir.join("_source").join("model_info.json"),
            format!(r#"{{"source":"fab","source_url":"{url}","include_textures":true,"include_materials":true,"fab_version":{}}}"#, FAB_PIPELINE_VERSION),
        ).unwrap();
        assert!(is_valid_cached_fab(&dir, &cfg, url));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ready_model_media_rejects_pending_and_missing_uid() {
        let ok = json!({
            "type": "model",
            "processingStatus": "succeeded",
            "previewUid": "abc-123",
            "mediaUrl": "https://www.fab.com/dope/abc-123"
        });
        assert!(ready_model_media(&ok).is_some());

        let pending = json!({
            "type": "model",
            "processingStatus": "pending",
            "previewUid": "abc-123"
        });
        assert!(ready_model_media(&pending).is_none());

        let image = json!({
            "type": "image",
            "processingStatus": "succeeded",
            "previewUid": "abc-123"
        });
        assert!(ready_model_media(&image).is_none());

        let no_uid = json!({
            "type": "model",
            "processingStatus": "succeeded"
        });
        assert!(ready_model_media(&no_uid).is_none());
    }

    #[test]
    fn fab_tex_batch_ops_preserve_pixels_and_alpha() {
        use image::ImageEncoder;
        let dir = std::env::temp_dir().join(format!("fetch3d-fab-tex-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Alpha PNG with pk=0 (identity) keeps PNG mime and alpha channel.
        let alpha_src = dir.join("alpha_src.png");
        let mut rgba = image::RgbaImage::from_pixel(16, 16, image::Rgba([20, 120, 220, 128]));
        rgba.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        {
            let f = std::fs::File::create(&alpha_src).unwrap();
            image::codecs::png::PngEncoder::new(f)
                .write_image(rgba.as_raw(), 16, 16, image::ExtendedColorType::Rgba8)
                .unwrap();
        }
        let res = exec_fab_tex_job(&json!({
            "op": "unscramble",
            "path": alpha_src,
            "outBase": dir.join("alpha_out"),
            "pk": 0,
            "pv": 1,
            "maxTex": 16,
        }));
        assert_eq!(res["ok"], true);
        assert_eq!(res["mime"], "image/png");
        assert_eq!(res["unscrambled"], true);
        let decoded = decode_image_path(res["outPath"].as_str().unwrap()).unwrap().0;
        assert_eq!(decoded.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(decoded.get_pixel(4, 4).0[3], 128);

        // 2. Opaque PNG converts to JPEG to match Chrome path.
        let opaque_src = dir.join("opaque.png");
        image::RgbaImage::from_pixel(16, 16, image::Rgba([40, 80, 120, 255]))
            .save(&opaque_src)
            .unwrap();
        let res2 = exec_fab_tex_job(&json!({
            "op": "unscramble",
            "path": opaque_src,
            "outBase": dir.join("opaque_out"),
            "pk": -1,
            "pv": 0,
            "maxTex": 8,
        }));
        assert_eq!(res2["ok"], true);
        assert_eq!(res2["mime"], "image/jpeg");
        assert_eq!(res2["width"], 8);

        // 3. Grayscale mask detection (dark + bright gray pixels).
        let mask_path = dir.join("mask.png");
        let mut mask = image::RgbaImage::from_pixel(16, 16, image::Rgba([250, 250, 250, 255]));
        for x in 0..8 {
            for y in 0..16 {
                mask.put_pixel(x, y, image::Rgba([10, 10, 10, 255]));
            }
        }
        mask.save(&mask_path).unwrap();
        let mres = exec_fab_tex_job(&json!({ "op": "is_grayscale_mask", "path": mask_path }));
        assert_eq!(mres["ok"], true);
        assert_eq!(mres["isMask"], true);

        // 4. Normal green-channel flip.
        let n_in = dir.join("norm.png");
        let n_out = dir.join("norm_gl.jpg");
        image::RgbaImage::from_pixel(8, 8, image::Rgba([128, 30, 255, 255]))
            .save(&n_in)
            .unwrap();
        let nres = exec_fab_tex_job(&json!({ "op": "flip_normal", "path": n_in, "outPath": n_out }));
        assert_eq!(nres["ok"], true);
        let nf = decode_image_path(n_out.to_str().unwrap()).unwrap().0;
        assert!(nf.get_pixel(4, 4).0[1] > 210);

        // 5. Opacity bake + metallic-roughness pack.
        let op_out = dir.join("op_baked.png");
        let ores = exec_fab_tex_job(&json!({
            "op": "bake_opacity",
            "basePath": opaque_src,
            "opPath": mask_path,
            "outPath": op_out,
            "invert": false,
            "alphaFactor": 1.0,
            "width": 16,
            "height": 16,
        }));
        assert_eq!(ores["ok"], true);
        let baked = decode_image_path(op_out.to_str().unwrap()).unwrap().0;
        assert!(baked.get_pixel(0, 0).0[3] < 20);
        assert!(baked.get_pixel(12, 0).0[3] > 240);

        let mr_out = dir.join("mr.jpg");
        let mrres = exec_fab_tex_job(&json!({
            "op": "pack_mr",
            "roughPath": mask_path,
            "metalFactor": 0.8,
            "roughFactor": 1.0,
            "isGloss": false,
            "outPath": mr_out,
            "width": 16,
            "height": 16,
        }));
        assert_eq!(mrres["ok"], true);
        let mr = decode_image_path(mr_out.to_str().unwrap()).unwrap().0;
        assert!(mr.get_pixel(12, 0).0[1] > 235);
        assert!(mr.get_pixel(12, 0).0[2] > 180);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
