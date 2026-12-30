use crate::config::AppConfig;
use crate::sketchfab::{self, ModelInfo};
use crate::{blender, convert, mview, net};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc::Sender, Arc};
use std::thread;
use ureq::Agent;

pub type CancelToken = Arc<AtomicBool>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    FetchingInfo,
    Downloading,
    Converting,
}

#[derive(Debug)]
pub enum Event {
    Log(String),
    Phase(Phase),
    Progress(f32),
    Info(ModelInfo),
    InfoFetched,
    Thumbnail {
        url: String,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
    PathPicked {
        target: &'static str,
        path: String,
    },
    Done(String),
    Failed(String),
    Cancelled,
    BatchItem {
        url: String,
        ok: bool,
        message: String,
    },
    BatchDone {
        ok: usize,
        failed: usize,
    },
    StoreBatch(crate::store::StoreSourceBatch),
    StoreDone,
    StoreThumb {
        url: String,
        width: usize,
        height: usize,
        rgba: Vec<u8>,
    },
}

fn is_cancelled(cancel: &CancelToken) -> bool {
    cancel.load(Ordering::Relaxed)
}

fn check_cancelled(cancel: &CancelToken) -> Result<(), String> {
    if is_cancelled(cancel) {
        Err("cancelled by user".into())
    } else {
        Ok(())
    }
}

/// Safely removes an in-progress model folder only when it is a direct child of
/// `root`. Retries briefly on Windows so freshly killed child processes release locks.
pub(crate) fn safe_remove_dir(root: &Path, dir: &Path, log: &mut dyn FnMut(String)) -> bool {
    let root_norm = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let dir_norm = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    if dir_norm == root_norm || dir_norm.parent() != Some(root_norm.as_path()) {
        log(format!("Skipped unsafe cleanup path: {}", dir.display()));
        return false;
    }
    if !dir_norm.exists() {
        return true;
    }
    let mut last_err = None;
    for attempt in 0..6 {
        match std::fs::remove_dir_all(&dir_norm) {
            Ok(()) => {
                log(format!("Cleaned up cancelled/partial folder: {}", dir.display()));
                return true;
            }
            Err(e) => {
                last_err = Some(e);
                if attempt < 5 {
                    std::thread::sleep(std::time::Duration::from_millis(150));
                }
            }
        }
    }
    if let Some(e) = last_err {
        log(format!("Warning: could not remove partial folder {}: {e}", dir.display()));
    }
    false
}

fn strip_trailing_uuid(slug: &str) -> &str {
    // CGTrader URLs frequently end with `-xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx` (36 chars + `-`).
    let bytes = slug.as_bytes();
    if bytes.len() > 37 && bytes[bytes.len() - 37] == b'-' {
        let tail = &slug[slug.len() - 36..];
        let is_uuid = tail.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            _ => b.is_ascii_hexdigit(),
        });
        if is_uuid {
            return &slug[..slug.len() - 37];
        }
    }
    slug
}

fn folder_hint_for_product(product: &crate::cgtrader::Product, page_url: &str) -> Option<String> {
    let title = product.title.trim();
    let label = if !title.is_empty() && title != product.id {
        title.to_string()
    } else {
        let slug = page_url
            .split(['?', '#'])
            .next()
            .unwrap_or(page_url)
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .trim();
        let clean_slug = strip_trailing_uuid(slug);
        if !clean_slug.is_empty() && clean_slug != product.id {
            let spaced = clean_slug.replace('-', " ");
            let mut chars = spaced.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        } else {
            return (!product.id.is_empty()).then(|| product.id.clone());
        }
    };
    if product.id.is_empty() {
        Some(label)
    } else {
        Some(format!("{label} ({})", product.id))
    }
}

fn is_source_artifact(name: &str, is_dir: bool) -> bool {
    if is_dir {
        return name.eq_ignore_ascii_case("extracted");
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "model_info.json" | "texture_info.json" | "material_bindings.json" | "file.osgjs" | "model.osgjs" | "model.blend1"
    ) || lower.starts_with("model_file")
        || lower.ends_with(".mview")
        || lower.ends_with(".binz")
        || lower.ends_with(".bin.gz")
}

/// Move raw source archives, intermediates, and metadata into `_source/` so the
/// model folder root only contains final exports, `textures/`, and thumbnail.
pub fn tidy_model_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let to_move: Vec<(PathBuf, String)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if name == "_source" {
                return None;
            }
            is_source_artifact(&name, p.is_dir()).then_some((p, name))
        })
        .collect();
    if to_move.is_empty() {
        return;
    }
    let source_dir = dir.join("_source");
    if std::fs::create_dir_all(&source_dir).is_err() {
        return;
    }
    for (src, name) in to_move {
        let dst = source_dir.join(&name);
        if std::fs::rename(&src, &dst).is_err() && dst.exists() {
            // Windows rename refuses to overwrite an existing destination; move via backup
            // so a failed rename never destroys the previous _source entry.
            let bak = source_dir.join(format!("{}.bak.{}", name, std::process::id()));
            let backed = std::fs::rename(&dst, &bak).is_ok();
            if std::fs::rename(&src, &dst).is_ok() {
                if backed {
                    if bak.is_dir() {
                        let _ = std::fs::remove_dir_all(&bak);
                    } else {
                        let _ = std::fs::remove_file(&bak);
                    }
                }
            } else if backed {
                let _ = std::fs::rename(&bak, &dst);
            }
        }
    }
}

pub(crate) fn resolve_cgtrader_product(
    agent: &Agent,
    url: &str,
    log: &mut dyn FnMut(String),
) -> Result<(crate::cgtrader::Product, Option<String>), String> {
    if crate::cgtrader::is_listing_url(url) {
        // Listing gates still carry viewer links in the page payload, so this is
        // a hint for the log, never a hard stop on the fetch.
        log("CGTrader listing/search page — looking for the first product viewer on it".into());
    } else if !crate::cgtrader::is_product_url(url) {
        log("CGTrader URL is not a recognised product path, trying the page anyway".into());
    }
    log(format!("Fetching CGTrader page through the stealth browser: {url}"));
    let page = crate::browser::fetch_page(agent, url, log)?;
    if page.status != 0 {
        log(format!("Page HTTP {}", page.status));
    }
    if !page.title.trim().is_empty() {
        log(format!("Page title: {}", page.title.trim()));
    }
    if page.url != url.trim() {
        log(format!("Landed on: {}", page.url));
    }
    let product = crate::cgtrader::parse_product(&page.html, url);
    if !product.title.is_empty() {
        log(format!(
            "Page: {} by {}",
            product.title,
            if product.author.is_empty() { "unknown" } else { &product.author }
        ));
    }
    if product.mview_urls.len() > 1 {
        log(format!("{} viewer archives on the page", product.mview_urls.len()));
    }
    if product.primary_mview().is_none() {
        return Err(
            "no Marmoset (.mview) viewer on this CGTrader page — the asset ships no viewable model payload; download it from the product page instead".into(),
        );
    }
    let hint = folder_hint_for_product(&product, url);
    Ok((product, hint))
}

fn resolve_cgtrader_with_hint(
    agent: &Agent,
    url: &str,
    log: &mut dyn FnMut(String),
) -> Result<(String, Option<String>), String> {
    let (product, hint) = resolve_cgtrader_product(agent, url, log)?;
    let target = product
        .primary_mview()
        .ok_or("no Marmoset (.mview) viewer on this CGTrader page")?
        .to_string();
    log(format!("Marmoset viewer archive: {target}"));
    Ok((target, hint))
}

pub(crate) fn model_info_from_cgtrader(product: &crate::cgtrader::Product, source_url: &str) -> ModelInfo {
    let description = if product.description.trim().is_empty() {
        format!(
            "CGTrader Marmoset Viewer (.mview) — {} viewer archive(s) on page",
            product.mview_urls.len()
        )
    } else {
        product.description.clone()
    };
    let name = if product.title.trim().is_empty() {
        if product.id.is_empty() {
            "CGTrader Model".to_string()
        } else {
            format!("CGTrader #{}", product.id)
        }
    } else {
        product.title.clone()
    };
    let mview_url = product.primary_mview().unwrap_or_default().to_string();
    ModelInfo {
        uid: format!("cgt-{}", if product.id.is_empty() { "model" } else { &product.id }),
        name,
        author: product.author.clone(),
        description,
        face_count: product.face_count,
        vertex_count: product.vertex_count,
        animation_count: 0,
        texture_count: 0,
        thumbnail_url: product.image_url.clone(),
        osgjs_url: mview_url,
        binz_key: String::new(),
        viewer_urls: product.mview_urls.clone(),
        source_url: source_url.to_string(),
    }
}

/// Extract the saved model folder from Sketchfab (`name -> path (exts)`),
/// cached (`already present: path`), or bare CGTrader/`.mview` directory paths.
pub fn extract_done_folder(message: &str) -> Option<String> {
    if let Some((_, rest)) = message.rsplit_once(" -> ") {
        let folder = rest
            .rsplit_once(" (")
            .map(|(p, _)| p)
            .unwrap_or(rest)
            .trim();
        return (!folder.is_empty()).then(|| folder.to_string());
    }
    if let Some(folder) = message.strip_prefix("already present: ").map(str::trim) {
        return (!folder.is_empty()).then(|| folder.to_string());
    }
    let trimmed = message.trim();
    if Path::new(trimmed).is_dir() {
        return Some(trimmed.to_string());
    }
    None
}

/// Map a bare model id or a scheme-less CGTrader URL onto a real URL; anything
/// else is passed through trimmed (the CLI's `normalizeTarget`).
pub fn normalize_input(input: &str) -> String {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let digits = trimmed.chars().all(|c| c.is_ascii_digit());
    let cgt = trimmed.to_ascii_lowercase().contains("cgtrader");
    if digits || cgt {
        if let Ok(url) = crate::cgtrader::normalize_target(trimmed) {
            return url;
        }
    }
    trimmed.to_string()
}

/// Walk a CGTrader search/category page set and download the models that carry
/// a Marmoset viewer. Port of `downloadFromListing` from `pipeline.js`.
fn crawl_listing(
    agent: &Agent,
    cfg: &AppConfig,
    start_url: &str,
    emit: &mut dyn FnMut(Event),
    cancel: &CancelToken,
) -> Result<String, String> {
    // Automatic safe defaults for listing crawls (user can stop anytime with Cancel).
    const AUTO_LISTING_PAGES: u32 = 3;
    const AUTO_LISTING_LIMIT: usize = 10;
    let pages = AUTO_LISTING_PAGES;
    let limit = AUTO_LISTING_LIMIT;
    let mut downloaded = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut seen: Vec<String> = Vec::new();

    for page in 1..=pages {
        check_cancelled(cancel)?;
        if downloaded >= limit {
            break;
        }
        let page_url = crate::cgtrader::with_page(start_url, page);
        emit(Event::Log(format!("Listing page {page}/{pages}: {page_url}")));
        let html = {
            let mut log = |m: String| emit(Event::Log(m));
            crate::browser::fetch_page(agent, &page_url, &mut log)?.html
        };
        let items = crate::cgtrader::parse_listing(&html, &page_url);
        emit(Event::Log(format!(
            "{} product link(s) on page {page}",
            items.len()
        )));
        if items.is_empty() {
            break;
        }
        for item in items {
            check_cancelled(cancel)?;
            if downloaded >= limit {
                break;
            }
            // A card can carry only the model id; build the canonical URL from it.
            let item_url = if item.url.is_empty() && !item.id.is_empty() {
                format!("https://www.cgtrader.com/3d-model/{}", item.id)
            } else {
                item.url.clone()
            };
            if item_url.is_empty()
                || crate::cgtrader::is_listing_url(&item_url)
                || seen.iter().any(|u| u == &item_url)
            {
                continue;
            }
            let item = crate::cgtrader::ListingItem {
                id: item.id,
                url: item_url,
            };
            seen.push(item.url.clone());
            emit(Event::Log(format!(
                "--- [{}/{}] {}",
                downloaded + 1,
                limit,
                item.url
            )));
            let item_base = downloaded as f32 / limit as f32;
            let item_span = 1.0 / limit as f32;
            let mut item_emit = |ev: Event| match ev {
                Event::Progress(p) => emit(Event::Progress((item_base + p * item_span).clamp(0.0, 1.0))),
                other => emit(other),
            };
            match process_url(agent, cfg, &item.url, &mut item_emit, cancel) {
                Ok(message) => {
                    let skipped_one = message.starts_with("already present")
                        || message.contains("no Marmoset");
                    if skipped_one {
                        skipped += 1;
                    } else {
                        downloaded += 1;
                    }
                    emit(Event::BatchItem {
                        url: item.url.clone(),
                        ok: true,
                        message,
                    });
                }
                Err(e) if e.contains("no Marmoset (.mview) viewer") => {
                    skipped += 1;
                    emit(Event::Log("no viewer on this model, skipped".into()));
                }
                Err(e) if is_cancelled(cancel) => {
                    return Err(e);
                }
                Err(e) => {
                    failed += 1;
                    emit(Event::BatchItem {
                        url: item.url.clone(),
                        ok: false,
                        message: e,
                    });
                }
            }
        }
    }

    let summary = format!(
        "listing done: {downloaded} downloaded, {skipped} skipped, {failed} failed"
    );
    emit(Event::Log(summary.clone()));
    if downloaded == 0 && failed == 0 {
        return Err(format!(
            "no downloadable models found on that listing ({skipped} without a Marmoset viewer)"
        ));
    }
    Ok(summary)
}

fn publish_mview_info(emit: &dyn Fn(Event), agent: &Agent, target: &str, cancel: &CancelToken) {
    // Remote archives have to sit on disk before node can read the zip index.
    let local = if target.to_ascii_lowercase().starts_with("http://")
        || target.to_ascii_lowercase().starts_with("https://")
    {
        let mut log = |m: String| emit(Event::Log(m));
        let mut prog = |f: f32| emit(Event::Progress(0.05 + f * 0.90));
        match mview::cache_remote_mview(agent, target, &mut log, &mut prog, cancel) {
            Ok(path) => path.to_string_lossy().into_owned(),
            Err(_) if is_cancelled(cancel) => {
                emit(Event::Cancelled);
                return;
            }
            Err(e) => {
                emit(Event::Failed(e));
                return;
            }
        }
    } else {
        target.to_string()
    };
    match mview::inspect_mview_info(&local) {
        Ok(mut info) => {
            // Keep the viewer URL on the card, not the temp cache path.
            info.source_url = target.to_string();
            let thumb_key = info.source_url.clone();
            emit(Event::Log(format!(
                "Loaded .mview: {} — {} tris, {} verts, {} textures",
                info.name, info.face_count, info.vertex_count, info.texture_count
            )));
            emit(Event::Info(info));
            if let Ok(bytes) = mview::extract_mview_thumbnail(&local) {
                if let Ok(img) = image::load_from_memory(&bytes) {
                    let rgba = img.to_rgba8();
                    emit(Event::Thumbnail {
                        url: thumb_key,
                        width: rgba.width() as usize,
                        height: rgba.height() as usize,
                        rgba: rgba.into_raw(),
                    });
                }
            }
            // Closes the Fetch job: without this the UI stays on
            // "Fetching model info..." even though the info has landed.
            emit(Event::InfoFetched);
        }
        Err(e) => emit(Event::Failed(e)),
    }
}

pub fn spawn_fetch(ctx: egui::Context, tx: Sender<Event>, url: String, cancel: CancelToken) {
    thread::spawn(move || {
        let agent = net::agent();
        let emit = |ev: Event| {
            let _ = tx.send(ev);
            ctx.request_repaint();
        };
        if is_cancelled(&cancel) {
            emit(Event::Cancelled);
            return;
        }
        emit(Event::Phase(Phase::FetchingInfo));
        let url = normalize_input(&url);
        if url.is_empty() {
            emit(Event::Failed("paste a model URL first".into()));
            return;
        }
        if mview::is_mview(&url) {
            publish_mview_info(&emit, &agent, &url, &cancel);
            return;
        }
        if crate::fab::is_fab_url(&url) {
            let res = {
                let mut log = |m: String| emit(Event::Log(m));
                crate::fab::fetch_model_info(&agent, &url, &mut log)
            };
            match res {
                Ok(info) => {
                    if is_cancelled(&cancel) {
                        emit(Event::Cancelled);
                    } else {
                        emit(Event::Info(info));
                        emit(Event::Progress(1.0));
                        emit(Event::InfoFetched);
                    }
                }
                Err(_) if is_cancelled(&cancel) => emit(Event::Cancelled),
                Err(e) => emit(Event::Failed(e)),
            }
            return;
        }
        if crate::cgtrader::is_cgtrader_url(&url) {
            if crate::cgtrader::is_listing_url(&url) {
                // Preview a listing: count the cards, inspect the first viewer model.
                let page = {
                    let mut log = |m: String| emit(Event::Log(m));
                    crate::browser::fetch_page(&agent, &url, &mut log)
                };
                let page = match page {
                    Ok(p) => p,
                    Err(e) => {
                        emit(Event::Failed(e));
                        return;
                    }
                };
                let items = crate::cgtrader::parse_listing(&page.html, &url);
                emit(Event::Log(format!(
                    "Listing page: {} product link(s) — loading first viewer model",
                    items.len()
                )));
                if items.is_empty() {
                    emit(Event::Failed("no product links on that CGTrader listing page".into()));
                    return;
                }
                let mut found: Option<(crate::cgtrader::Product, String)> = None;
                let mut last_err = "no viewer models found on that CGTrader listing page".to_string();
                for item in items.iter().take(10) {
                    if is_cancelled(&cancel) {
                        emit(Event::Cancelled);
                        return;
                    }
                    let res = {
                        let mut log = |m: String| emit(Event::Log(m));
                        resolve_cgtrader_product(&agent, &item.url, &mut log)
                    };
                    match res {
                        Ok((product, _)) => {
                            found = Some((product, item.url.clone()));
                            break;
                        }
                        Err(e) if e.contains("no Marmoset (.mview) viewer") => {
                            last_err = e;
                            emit(Event::Log(format!("No viewer on {}, trying next", item.url)));
                        }
                        Err(e) => {
                            last_err = e;
                            break;
                        }
                    }
                }
                match found {
                    Some((product, item_url)) => {
                        let info = model_info_from_cgtrader(&product, &item_url);
                        emit(Event::Info(info));
                        emit(Event::Progress(1.0));
                        emit(Event::InfoFetched);
                    }
                    None => emit(Event::Failed(last_err)),
                }
                return;
            }
            // Instant Fetch: read title/author/stats/thumbnail straight from the HTML page
            // without downloading the multi-tens-of-MB .mview archive until Download is clicked.
            let res = {
                let mut log = |m: String| emit(Event::Log(m));
                resolve_cgtrader_product(&agent, &url, &mut log)
            };
            match res {
                Ok((product, _)) => {
                    let info = model_info_from_cgtrader(&product, &url);
                    emit(Event::Log(format!(
                        "Loaded CGTrader info: {} — {} polys, {} verts, {} viewer(s)",
                        info.name,
                        info.face_count,
                        info.vertex_count,
                        product.mview_urls.len()
                    )));
                    emit(Event::Info(info));
                    emit(Event::Progress(1.0));
                    emit(Event::InfoFetched);
                }
                Err(e) => emit(Event::Failed(e)),
            }
            return;
        }
        let result = {
            let mut log = |m: String| emit(Event::Log(m));
            sketchfab::fetch_model_info(&agent, &url, &mut log)
        };
        match result {
            Ok(info) => {
                if is_cancelled(&cancel) {
                    emit(Event::Cancelled);
                } else {
                    emit(Event::Info(info));
                    emit(Event::InfoFetched);
                }
            }
            Err(_) if is_cancelled(&cancel) => emit(Event::Cancelled),
            Err(e) => emit(Event::Failed(e)),
        }
    });
}

pub fn spawn_thumbnail(ctx: egui::Context, tx: Sender<Event>, url: String) {
    thread::spawn(move || {
        let agent = net::agent();
        let reply = match net::get(&agent, &url, &[("Accept", "image/*")]) {
            Ok(r) => r,
            Err(e) => {
                let _ = tx.send(Event::Log(format!("Thumbnail fetch failed: {e}")));
                ctx.request_repaint();
                return;
            }
        };
        if !reply.ok() || reply.body.is_empty() {
            let _ = tx.send(Event::Log(format!(
                "Thumbnail unavailable (HTTP {})",
                reply.status
            )));
            ctx.request_repaint();
            return;
        }
        let mut img = match image::load_from_memory(&reply.body) {
            Ok(img) => img,
            Err(e) => {
                let _ = tx.send(Event::Log(format!("Thumbnail decode failed: {e}")));
                ctx.request_repaint();
                return;
            }
        };
        if img.width() > 1024 || img.height() > 1024 {
            img = img.thumbnail(1024, 1024);
        }
        let rgba = img.to_rgba8();
        let _ = tx.send(Event::Thumbnail {
            url,
            width: rgba.width() as usize,
            height: rgba.height() as usize,
            rgba: rgba.into_raw(),
        });
        ctx.request_repaint();
    });
}

pub fn spawn_browse_folder(ctx: egui::Context, tx: Sender<Event>, target: &'static str, initial: String) {
    thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let escaped = initial.replace('\'', "''");
        let script = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.FolderBrowserDialog; if (Test-Path -LiteralPath '{escaped}') {{ $d.SelectedPath = '{escaped}' }}; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.SelectedPath }}"
        );
        if let Ok(out) = std::process::Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script])
            .output()
        {
            let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !picked.is_empty() {
                let _ = tx.send(Event::Log(format!("Picked {target}: {picked}")));
                let _ = tx.send(Event::PathPicked { target, path: picked });
                ctx.request_repaint();
            }
        }
    });
}

pub fn spawn_browse_file(ctx: egui::Context, tx: Sender<Event>, target: &'static str, filter: &'static str, initial: String) {
    thread::spawn(move || {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let escaped = initial.replace('\'', "''");
        let script = format!(
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Filter = '{filter}'; if (Test-Path -LiteralPath '{escaped}') {{ if (Test-Path -LiteralPath '{escaped}' -PathType Container) {{ $d.InitialDirectory = '{escaped}' }} else {{ $d.InitialDirectory = Split-Path -LiteralPath '{escaped}' -Parent }} }}; if ($d.ShowDialog() -eq 'OK') {{ Write-Output $d.FileName }}"
        );
        if let Ok(out) = std::process::Command::new("powershell")
            .creation_flags(CREATE_NO_WINDOW)
            .args(["-NoProfile", "-NonInteractive", "-STA", "-Command", &script])
            .output()
        {
            let picked = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !picked.is_empty() {
                let _ = tx.send(Event::Log(format!("Picked {target}: {picked}")));
                let _ = tx.send(Event::PathPicked { target, path: picked });
                ctx.request_repaint();
            }
        }
    });
}

/// Run one URL through the whole pipeline: info -> osgjs -> textures -> unscramble
/// -> osgconv glTF -> glTF fixup -> Blender .blend -> optional obj/fbx export.
pub fn process_url(
    agent: &Agent,
    cfg: &AppConfig,
    url: &str,
    emit: &mut dyn FnMut(Event),
    cancel: &CancelToken,
) -> Result<String, String> {
    check_cancelled(cancel)?;
    let url = normalize_input(url);
    let url = url.as_str();
    if url.is_empty() {
        return Err("empty URL".into());
    }
    if mview::is_mview(url) {
        emit(Event::Phase(Phase::Converting));
        emit(Event::Progress(0.10));
        let emit_cell = std::cell::RefCell::new(&mut *emit);
        let mut log = |m: String| (emit_cell.borrow_mut())(Event::Log(m));
        let mut prog = |p: f32| (emit_cell.borrow_mut())(Event::Progress(p));
        let result = mview::process_mview(agent, cfg, url, &mut log, &mut prog, cancel);
        check_cancelled(cancel)?;
        return result;
    }
    if crate::fab::is_fab_url(url) {
        emit(Event::Phase(Phase::Downloading));
        emit(Event::Progress(0.03));
        let emit_cell = std::cell::RefCell::new(&mut *emit);
        let mut log = |m: String| (emit_cell.borrow_mut())(Event::Log(m));
        let mut prog = |p: f32| (emit_cell.borrow_mut())(Event::Progress(p));
        let result = crate::fab::process_fab(agent, cfg, url, &mut log, &mut prog, cancel);
        check_cancelled(cancel)?;
        return result;
    }
    if crate::cgtrader::is_cgtrader_url(url) {
        if crate::cgtrader::is_listing_url(url) {
            emit(Event::Phase(Phase::FetchingInfo));
            emit(Event::Progress(0.05));
            return crawl_listing(agent, cfg, url, emit, cancel);
        }
        emit(Event::Phase(Phase::FetchingInfo));
        emit(Event::Progress(0.05));
        let (target, hint) = {
            let mut log = |m: String| emit(Event::Log(m));
            resolve_cgtrader_with_hint(agent, url, &mut log)?
        };
        emit(Event::Progress(0.15));
        emit(Event::Log(format!(
            "Output folder: {}",
            mview::out_dir_for_named(cfg, &target, hint.as_deref()).display()
        )));
        check_cancelled(cancel)?;
        emit(Event::Phase(Phase::Converting));
        let emit_cell = std::cell::RefCell::new(&mut *emit);
        let mut log = |m: String| (emit_cell.borrow_mut())(Event::Log(m));
        let mut prog = |p: f32| (emit_cell.borrow_mut())(Event::Progress(p));
        let result = mview::process_mview_named(agent, cfg, &target, hint.as_deref(), &mut log, &mut prog, cancel);
        check_cancelled(cancel)?;
        return result;
    }

    let uid = sketchfab::extract_uid(url).ok_or_else(|| {
        "invalid URL — paste a Sketchfab/CGTrader/Fab model link or a .mview file path/URL".to_string()
    })?;

    emit(Event::Phase(Phase::FetchingInfo));
    let info = {
        let mut log = |m: String| emit(Event::Log(m));
        sketchfab::fetch_model_info(agent, url, &mut log)?
    };
    check_cancelled(cancel)?;
    emit(Event::Info(info.clone()));
    emit(Event::Progress(0.05));

    emit(Event::Phase(Phase::Downloading));
    if cfg.output_path.trim().is_empty() {
        return Err("output_path is empty — set it in Settings".into());
    }
    if cfg.formats.is_empty() {
        return Err("no output format selected — tick blend/gltf/glb/obj/fbx in Settings".into());
    }
    let out_root = PathBuf::from(cfg.output_path.trim());
    std::fs::create_dir_all(&out_root)
        .map_err(|e| format!("cannot create output folder {}: {e}", out_root.display()))?;
    let workdir = out_root.join(sketchfab::safe_dir_name(&info.name, &uid));
    if let Some(done) = mview::already_converted(&workdir, cfg, Some(url)) {
        emit(Event::Log(format!(
            "Already downloaded and verified ({done}) — skipping"
        )));
        emit(Event::Progress(1.0));
        return Ok(format!("{} -> {} ({done})", info.name, workdir.display()));
    }
    let created_workdir = !workdir.exists();
    std::fs::create_dir_all(&workdir)
        .map_err(|e| format!("cannot create model folder {}: {e}", workdir.display()))?;
    let outcome: Result<Vec<String>, String> = (|| {
        emit(Event::Log(format!("Work folder: {}", workdir.display())));
        let mut info_val = serde_json::to_value(&info).map_err(|e| e.to_string())?;
        if let Some(obj) = info_val.as_object_mut() {
            obj.insert("include_textures".into(), serde_json::Value::Bool(cfg.include_textures));
            obj.insert("include_materials".into(), serde_json::Value::Bool(cfg.include_materials));
        }
        let info_json = serde_json::to_string_pretty(&info_val).map_err(|e| e.to_string())?;
        crate::net::write_atomic(&workdir.join("model_info.json"), info_json.as_bytes())
            .map_err(|e| format!("cannot write model_info.json: {e}"))?;

        if cfg.include_textures && !info.thumbnail_url.is_empty() {
            let mut log = |m: String| emit(Event::Log(m));
            if let Err(e) = sketchfab::download_thumbnail(agent, &info, &workdir, &mut log) {
                log(format!("Thumbnail skipped: {e}"));
            }
        }

        check_cancelled(cancel)?;
        let scene_path = {
            let emit_cell = std::cell::RefCell::new(&mut *emit);
            let mut log = |m: String| (emit_cell.borrow_mut())(Event::Log(m));
            let mut prog = |f: f32| (emit_cell.borrow_mut())(Event::Progress(0.05 + f * 0.10));
            sketchfab::download_osgjs_bundle(agent, &info, &workdir, &mut log, cancel, &mut prog)?
        };
        check_cancelled(cancel)?;
        emit(Event::Progress(0.15));

        let mut downloaded_textures: Vec<crate::sketchfab::TextureFile> = Vec::new();
        if cfg.include_textures {
            if cfg.include_materials && !workdir.join("material_bindings.json").is_file() {
                let mut log = |m: String| emit(Event::Log(m));
                sketchfab::fetch_and_save_material_bindings(agent, &info.uid, &workdir, &mut log);
            }
            let textures = {
                let emit_cell = std::cell::RefCell::new(&mut *emit);
                let mut log = |m: String| (emit_cell.borrow_mut())(Event::Log(m));
                let mut prog = |f: f32| (emit_cell.borrow_mut())(Event::Progress(0.15 + f * 0.15));
                sketchfab::download_textures(agent, &info.uid, &workdir, &mut log, cancel, &mut prog)
            };
            check_cancelled(cancel)?;
            emit(Event::Progress(0.3));
            if !textures.is_empty() {
                // The viewer-info payload carries no textureCount for this model;
                // show the real number once the metadata has been walked.
                let mut updated = info.clone();
                updated.texture_count = textures.len() as u64;
                emit(Event::Info(updated));
            }
            if cfg.unscramble_textures && !textures.is_empty() {
                let mut log = |m: String| emit(Event::Log(m));
                // Always read scramble offset from texture metadata automatically
                let done = sketchfab::unscramble_textures(&textures, -1, &mut log);
                log(format!("Unscrambled {done}/{} texture(s)", textures.len()));
            }
            downloaded_textures = textures;
        }
        emit(Event::Progress(0.45));

        if cfg.include_animations && info.animation_count > 0 {
            check_cancelled(cancel)?;
            let mut log = |m: String| emit(Event::Log(m));
            sketchfab::download_animations(agent, &info.uid, &workdir, &mut log, cancel);
        }

        emit(Event::Phase(Phase::Converting));
        check_cancelled(cancel)?;
        let scene_name = scene_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "model.osgjs".to_string());
        let osgconv_path = if !cfg.osgconv_path.trim().is_empty() && Path::new(cfg.osgconv_path.trim()).is_file() {
            cfg.osgconv_path.trim().to_string()
        } else {
            crate::config::detect_osgconv().unwrap_or_else(|| cfg.osgconv_path.clone())
        };
        let gltf_path = {
            let mut log = |m: String| emit(Event::Log(m));
            convert::run_osgconv(&osgconv_path, &workdir, &scene_name, "model.gltf", &mut log)?
        };
        check_cancelled(cancel)?;
        emit(Event::Progress(0.6));

        {
            check_cancelled(cancel)?;
            let mut log = |m: String| emit(Event::Log(m));
            convert::fixup_gltf(
                &gltf_path,
                &workdir,
                &downloaded_textures,
                cfg.include_materials,
                cfg.include_animations,
                &mut log,
            )?;
        }
        emit(Event::Progress(0.7));

        let has_blender = blender::is_available(&cfg.blender_path);
        let mut produced: Vec<String> = Vec::new();
        if cfg.wants("gltf") {
            produced.push("model.gltf".into());
        }
        let direct_glb_failed = if cfg.wants("glb") {
            let glb_path = workdir.join("model.glb");
            let mut log = |m: String| emit(Event::Log(m));
            match convert::pack_glb(&gltf_path, &glb_path, &mut log) {
                Ok(()) => {
                    produced.push("model.glb".into());
                    false
                }
                Err(error) => {
                    log(format!("Direct GLB pack failed ({error}); exporting with Blender"));
                    true
                }
            }
        } else {
            false
        };
        if cfg.wants("obj") && !has_blender {
            check_cancelled(cancel)?;
            let obj = workdir.join("model.obj");
            let mut log = |m: String| emit(Event::Log(m));
            convert::export_gltf_to_obj(&gltf_path, &obj, &mut log)?;
            produced.push("model.obj".into());
        }
        let wants_blender = cfg.wants("blend")
            || cfg.wants("fbx")
            || (cfg.wants("obj") && has_blender)
            || direct_glb_failed;
        if wants_blender {
            if !has_blender {
                let mut skipped = Vec::new();
                if cfg.wants("blend") {
                    skipped.push("BLEND");
                }
                if cfg.wants("fbx") {
                    skipped.push("FBX");
                }
                if direct_glb_failed {
                    skipped.push("GLB");
                }
                emit(Event::Log(format!(
                    "Blender not found — skipped {} (set Blender path in Settings). Saved available outputs.",
                    skipped.join(", ")
                )));
            } else {
                check_cancelled(cancel)?;
                let blend_path = workdir.join("model.blend");
                {
                    let mut log = |m: String| emit(Event::Log(m));
                    blender::gltf_to_blend(&cfg.blender_path, &gltf_path, &blend_path, &workdir, &mut log)?;
                }
                check_cancelled(cancel)?;
                emit(Event::Progress(0.85));
                if cfg.wants("blend") {
                    produced.push("model.blend".into());
                }
                if cfg.wants("obj") {
                    check_cancelled(cancel)?;
                    let obj = workdir.join("model.obj");
                    let mut log = |m: String| emit(Event::Log(m));
                    blender::blend_export(&cfg.blender_path, &blend_path, &obj, "obj", &workdir, &mut log)?;
                    produced.push("model.obj".into());
                }
                if cfg.wants("fbx") {
                    check_cancelled(cancel)?;
                    let fbx = workdir.join("model.fbx");
                    let mut log = |m: String| emit(Event::Log(m));
                    blender::blend_export(&cfg.blender_path, &blend_path, &fbx, "fbx", &workdir, &mut log)?;
                    produced.push("model.fbx".into());
                }
                if direct_glb_failed {
                    check_cancelled(cancel)?;
                    let glb = workdir.join("model.glb");
                    let mut log = |m: String| emit(Event::Log(m));
                    blender::blend_export(&cfg.blender_path, &blend_path, &glb, "glb", &workdir, &mut log)?;
                    produced.push("model.glb".into());
                }
            }
        }

        if produced.is_empty() {
            return Err("no output format selected — tick blend/gltf/glb/obj/fbx in Settings (FBX/BLEND require Blender)".into());
        }
        tidy_model_dir(&workdir);
        check_cancelled(cancel)?;
        Ok(produced)
    })();
    let produced = match outcome {
        Ok(p) => p,
        Err(e) => {
            if created_workdir {
                let mut log = |m: String| emit(Event::Log(m));
                safe_remove_dir(&out_root, &workdir, &mut log);
            }
            return Err(e);
        }
    };
    emit(Event::Progress(1.0));
    emit(Event::Log(format!(
        "Done: {} -> {}",
        info.name,
        produced.join(", ")
    )));
    Ok(format!(
        "{} -> {} ({})",
        info.name,
        workdir.display(),
        produced.join(", ")
    ))
}

pub fn spawn_download(
    ctx: egui::Context,
    tx: Sender<Event>,
    cfg: AppConfig,
    url: String,
    cancel: CancelToken,
) {
    thread::spawn(move || {
        let agent = net::agent();
        let mut emit = |ev: Event| {
            let _ = tx.send(ev);
            ctx.request_repaint();
        };
        match process_url(&agent, &cfg, &url, &mut emit, &cancel) {
            Ok(message) => emit(Event::Done(message)),
            Err(_) if is_cancelled(&cancel) => emit(Event::Cancelled),
            Err(message) => emit(Event::Failed(message)),
        }
    });
}

pub fn spawn_batch(
    ctx: egui::Context,
    tx: Sender<Event>,
    cfg: AppConfig,
    urls: Vec<String>,
    cancel: CancelToken,
) {
    thread::spawn(move || {
        let agent = net::agent();
        let total = urls.len().max(1);
        let mut ok = 0usize;
        let mut failed = 0usize;
        for (index, url) in urls.iter().enumerate() {
            if is_cancelled(&cancel) {
                break;
            }
            let base = index as f32 / total as f32;
            let span = 1.0 / total as f32;
            {
                let mut emit = |ev: Event| {
                    let ev = match ev {
                        Event::Progress(p) => Event::Progress((base + p * span).clamp(0.0, 1.0)),
                        other => other,
                    };
                    let _ = tx.send(ev);
                    ctx.request_repaint();
                };
                emit(Event::Log(format!("=== [{}/{}] {url}", index + 1, total)));
                match process_url(&agent, &cfg, url, &mut emit, &cancel) {
                    Ok(message) => {
                        ok += 1;
                        emit(Event::BatchItem {
                            url: url.clone(),
                            ok: true,
                            message,
                        });
                    }
                    Err(_) if is_cancelled(&cancel) => break,
                    Err(message) => {
                        failed += 1;
                        emit(Event::BatchItem {
                            url: url.clone(),
                            ok: false,
                            message,
                        });
                    }
                }
            }
        }
        if is_cancelled(&cancel) {
            let _ = tx.send(Event::Log(format!(
                "Batch cancelled: {ok} ok, {failed} failed"
            )));
            let _ = tx.send(Event::Cancelled);
        } else {
            let _ = tx.send(Event::BatchDone { ok, failed });
        }
        ctx.request_repaint();
    });
}

pub fn spawn_store_search(
    ctx: egui::Context,
    tx: Sender<Event>,
    query: crate::store::StoreQuery,
    already_cached: std::collections::HashSet<String>,
    cancel: CancelToken,
) {
    thread::spawn(move || {
        crate::store::search_store_stream(&query, &cancel, |batch| {
            let mut seen = std::collections::HashSet::new();
            let urls: Vec<String> = batch
                .items
                .iter()
                .map(|i| i.thumbnail_url.clone())
                .filter(|u| !u.is_empty() && !already_cached.contains(u) && seen.insert(u.clone()))
                .collect();
            let _ = tx.send(Event::StoreBatch(batch));
            ctx.request_repaint();
            if !urls.is_empty() && !is_cancelled(&cancel) {
                spawn_store_thumbs(ctx.clone(), tx.clone(), urls, cancel.clone());
            }
        });
        if !is_cancelled(&cancel) {
            let _ = tx.send(Event::StoreDone);
            ctx.request_repaint();
        }
    });
}

pub fn spawn_store_thumbs(
    ctx: egui::Context,
    tx: Sender<Event>,
    urls: Vec<String>,
    cancel: CancelToken,
) {
    if urls.is_empty() {
        return;
    }
    thread::spawn(move || {
        let agent = net::shared_agent();
        let next_idx = std::sync::atomic::AtomicUsize::new(0);
        let workers = urls.len().min(32);
        thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| loop {
                    if is_cancelled(&cancel) {
                        break;
                    }
                    let idx = next_idx.fetch_add(1, Ordering::Relaxed);
                    if idx >= urls.len() {
                        break;
                    }
                    let u = &urls[idx];
                    let referer = if u.contains("cgtrader.com") {
                        "https://www.cgtrader.com/"
                    } else if u.contains("fab.com") {
                        "https://www.fab.com/"
                    } else {
                        "https://sketchfab.com/"
                    };
                    let Ok(reply) = net::get(
                        agent,
                        u,
                        &[
                            ("Accept", "image/webp,image/png,image/jpeg,image/*"),
                            ("Referer", referer),
                        ],
                    ) else {
                        continue;
                    };
                    if !reply.ok() || reply.body.is_empty() || is_cancelled(&cancel) {
                        continue;
                    }
                    let Ok(img) = image::load_from_memory(&reply.body) else {
                        continue;
                    };
                    // Skip expensive CPU resize for already-compact card images (GPU filters natively).
                    let resized = if img.width() > 640 || img.height() > 400 {
                        img.thumbnail(440, 248)
                    } else {
                        img
                    };
                    let rgba = resized.to_rgba8();
                    let _ = tx.send(Event::StoreThumb {
                        url: u.clone(),
                        width: rgba.width() as usize,
                        height: rgba.height() as usize,
                        rgba: rgba.into_raw(),
                    });
                    ctx.request_repaint();
                });
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_hint_is_readable_and_strips_uuid() {
        let p_with_title = crate::cgtrader::Product {
            id: "2078557".into(),
            title: "Knights".into(),
            ..Default::default()
        };
        assert_eq!(
            folder_hint_for_product(
                &p_with_title,
                "https://www.cgtrader.com/3d-models/character/fantasy/knights-fcd4e356-0953-4b2e-a479-817806a38a6a"
            ),
            Some("Knights (2078557)".into())
        );

        let p_slug_only = crate::cgtrader::Product {
            id: "2078557".into(),
            title: String::new(),
            ..Default::default()
        };
        assert_eq!(
            folder_hint_for_product(
                &p_slug_only,
                "https://www.cgtrader.com/3d-models/character/fantasy/knights-fcd4e356-0953-4b2e-a479-817806a38a6a"
            ),
            Some("Knights (2078557)".into())
        );

        assert_eq!(
            sketchfab::safe_dir_name("Galactic Scythe of the Universe | Gameready", "abc"),
            "Galactic Scythe of the Universe Gameready"
        );
    }

    #[test]
    fn tidy_model_dir_moves_only_source_artifacts() {
        let root = std::env::temp_dir().join(format!("fetch3d-tidy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("extracted")).unwrap();
        std::fs::create_dir_all(root.join("textures")).unwrap();
        for f in [
            "model.blend",
            "model.gltf",
            "model.bin",
            "model.obj",
            "model.mtl",
            "thumbnail.png",
            "model_info.json",
            "texture_info.json",
            "file.osgjs",
            "file.binz",
            "model_file.bin",
            "model_file_wireframe.bin",
            "model.blend1",
            "scene.mview",
            "anim.bin.gz",
        ] {
            std::fs::write(root.join(f), b"x").unwrap();
        }
        tidy_model_dir(&root);

        for keep in [
            "model.blend",
            "model.gltf",
            "model.bin",
            "model.obj",
            "model.mtl",
            "thumbnail.png",
            "textures",
        ] {
            assert!(root.join(keep).exists(), "expected at root: {keep}");
        }
        for moved in [
            "extracted",
            "model_info.json",
            "texture_info.json",
            "file.osgjs",
            "file.binz",
            "model_file.bin",
            "model_file_wireframe.bin",
            "model.blend1",
            "scene.mview",
            "anim.bin.gz",
        ] {
            assert!(!root.join(moved).exists(), "should have moved: {moved}");
            assert!(
                root.join("_source").join(moved).exists(),
                "expected in _source: {moved}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn safe_remove_dir_only_deletes_direct_children() {
        let base = std::env::temp_dir().join(format!("fetch3d-safe-rm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("Models");
        let child = root.join("partial_model");
        let sibling = base.join("Other");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();
        std::fs::write(child.join("part.tmp"), b"x").unwrap();

        let mut logs = Vec::new();
        assert!(!safe_remove_dir(&root, &root, &mut |m| logs.push(m)));
        assert!(root.exists());
        assert!(!safe_remove_dir(&root, &sibling, &mut |m| logs.push(m)));
        assert!(sibling.exists());
        assert!(safe_remove_dir(&root, &child, &mut |m| logs.push(m)));
        assert!(!child.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
