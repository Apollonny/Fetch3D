//! Unified multi-site Store search across Sketchfab, Fab, and CGTrader.
//!
//! Runs enabled sources in parallel threads so one slow or rate-limited site
//! never blocks the others, and verifies 3D previews per site (native on
//! Sketchfab, `licenses[]=has_marmoset` on CGTrader, parallel `/i/listings/{uid}` check
//! on Fab).

use crate::mcp::percent_encode;
use crate::{browser, cgtrader, fab, net};
use regex::Regex;
use serde_json::Value;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use ureq::Agent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreSource {
    All,
    Sketchfab,
    Fab,
    CgTrader,
}

impl StoreSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Sketchfab => "Sketchfab",
            Self::Fab => "Fab",
            Self::CgTrader => "CGTrader",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreSort {
    Relevance,
    Likes,
    Views,
    Recent,
}

impl StoreSort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Relevance => "Relevance",
            Self::Likes => "Likes",
            Self::Views => "Views",
            Self::Recent => "Recent",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreCategory {
    All,
    Characters,
    Animals,
    Vehicles,
    Weapons,
    Environments,
    Architecture,
    Furniture,
    Nature,
    Electronics,
    Clothing,
    Food,
}

impl StoreCategory {
    pub const ALL: [Self; 12] = [
        Self::All,
        Self::Characters,
        Self::Animals,
        Self::Vehicles,
        Self::Weapons,
        Self::Environments,
        Self::Architecture,
        Self::Furniture,
        Self::Nature,
        Self::Electronics,
        Self::Clothing,
        Self::Food,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Characters => "Characters",
            Self::Animals => "Animals",
            Self::Vehicles => "Vehicles",
            Self::Weapons => "Weapons",
            Self::Environments => "Environments",
            Self::Architecture => "Architecture",
            Self::Furniture => "Furniture",
            Self::Nature => "Nature",
            Self::Electronics => "Electronics",
            Self::Clothing => "Clothing",
            Self::Food => "Food",
        }
    }

    pub fn sketchfab_slug(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Characters => Some("characters-creatures"),
            Self::Animals => Some("animals-pets"),
            Self::Vehicles => Some("cars-vehicles"),
            Self::Weapons => Some("weapons-military"),
            Self::Environments => Some("places-travel"),
            Self::Architecture => Some("architecture"),
            Self::Furniture => Some("furniture-home"),
            Self::Nature => Some("nature-plants"),
            Self::Electronics => Some("electronics-gadgets"),
            Self::Clothing => Some("fashion-style"),
            Self::Food => Some("food-drink"),
        }
    }

    pub fn fab_slug(self) -> Option<&'static str> {
        match self {
            Self::All | Self::Animals => None,
            Self::Characters => Some("characters-creatures"),
            Self::Vehicles => Some("vehicles-transportation"),
            Self::Weapons => Some("weapons-combat"),
            Self::Environments => Some("environments"),
            Self::Architecture => Some("buildings-architecture"),
            Self::Furniture => Some("furniture-fixtures"),
            Self::Nature => Some("nature-plants"),
            Self::Electronics => Some("electronics-technology"),
            Self::Clothing => Some("clothing-accessories"),
            Self::Food => Some("food-drink"),
        }
    }

    pub fn cgtrader_path(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Characters => Some("character"),
            Self::Animals => Some("animals"),
            Self::Vehicles => Some("vehicle"),
            Self::Weapons => Some("military"),
            Self::Environments => Some("exterior"),
            Self::Architecture => Some("architectural"),
            Self::Furniture => Some("furniture"),
            Self::Nature => Some("plant"),
            Self::Electronics => Some("electronics"),
            Self::Clothing => Some("character/clothing"),
            Self::Food => Some("food"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct StoreQuery {
    pub query: String,
    pub source: StoreSource,
    pub category: StoreCategory,
    pub sort: StoreSort,
    pub only_3d_preview: bool,
    pub animated_only: bool,
    pub max_faces: Option<u64>,
    pub page: u32,
    pub sf_cursor: Option<String>,
    pub fab_cursor: Option<String>,
}

#[derive(Debug, Clone)]
pub struct StoreItem {
    pub source: &'static str,
    pub title: String,
    pub author: String,
    pub url: String,
    pub thumbnail_url: String,
    pub face_count: u64,
    pub animation_count: u64,
    pub has_3d_preview: bool,
    pub rating: Option<f32>,
    pub rating_count: u64,
}

#[derive(Debug)]
pub struct StoreSourceBatch {
    pub source: &'static str,
    pub items: Vec<StoreItem>,
    pub note: String,
    pub sf_cursor: Option<String>,
    pub fab_cursor: Option<String>,
    pub cgt_has_more: bool,
}

pub fn build_sketchfab_url(q: &StoreQuery) -> String {
    let trimmed = q.query.trim();
    let mut url = String::from("https://api.sketchfab.com/v3/search?type=models&count=24");
    if !trimmed.is_empty() {
        url.push_str(&format!("&q={}", percent_encode(trimmed)));
    }
    match q.sort {
        StoreSort::Likes => url.push_str("&sort_by=-likeCount"),
        StoreSort::Views => url.push_str("&sort_by=-viewCount"),
        StoreSort::Recent => url.push_str("&sort_by=-publishedAt"),
        StoreSort::Relevance if trimmed.is_empty() => url.push_str("&sort_by=-likeCount"),
        StoreSort::Relevance => {}
    }
    if let Some(cat) = q.category.sketchfab_slug() {
        url.push_str(&format!("&categories={cat}"));
    }
    if q.animated_only {
        url.push_str("&animated=true");
    }
    if let Some(max_f) = q.max_faces {
        url.push_str(&format!("&max_face_count={max_f}"));
    }
    if let Some(cur) = q.sf_cursor.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        url.push_str(&format!("&cursor={}", percent_encode(cur)));
    }
    url
}

pub fn build_cgtrader_url(q: &StoreQuery) -> String {
    let trimmed = q.query.trim();
    let mut params: Vec<String> = Vec::new();
    if !trimmed.is_empty() {
        params.push(format!("keywords={}", percent_encode(trimmed)));
    }
    if q.only_3d_preview {
        params.push("licenses%5B%5D=has_marmoset".into());
    }
    if q.animated_only {
        params.push("animated=1".into());
    }
    match q.sort {
        StoreSort::Likes | StoreSort::Views => params.push("order=popular".into()),
        StoreSort::Recent => params.push("order=newest".into()),
        StoreSort::Relevance if trimmed.is_empty() => params.push("order=popular".into()),
        StoreSort::Relevance => {}
    }
    if q.page > 1 {
        params.push(format!("page={}", q.page));
    }
    let base = match q.category.cgtrader_path() {
        Some(path) => format!("https://www.cgtrader.com/3d-models/{path}"),
        None => "https://www.cgtrader.com/3d-models".to_string(),
    };
    if params.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", params.join("&"))
    }
}

fn search_sketchfab(
    agent: &Agent,
    q: &StoreQuery,
) -> Result<(Vec<StoreItem>, Option<String>), String> {
    let url = build_sketchfab_url(q);
    let reply = net::get(agent, &url, &[("Accept", "application/json")])?;
    if !reply.ok() {
        return Err(format!("Sketchfab HTTP {}", reply.status));
    }
    let parsed: Value =
        serde_json::from_slice(&reply.body).map_err(|e| format!("Sketchfab JSON: {e}"))?;
    let next_cursor = parsed
        .get("cursors")
        .and_then(|c| c.get("next"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let mut items = Vec::new();
    if let Some(arr) = parsed.get("results").and_then(Value::as_array) {
        for r in arr {
            let uid = r.get("uid").and_then(Value::as_str).unwrap_or("");
            if uid.is_empty() {
                continue;
            }
            let viewer_url = r
                .get("viewerUrl")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| format!("https://sketchfab.com/3d-models/{uid}"));
            let thumb = r
                .get("thumbnails")
                .and_then(|t| t.get("images"))
                .and_then(Value::as_array)
                .and_then(|imgs| {
                    imgs.iter()
                        .min_by_key(|im| {
                            im.get("width")
                                .and_then(Value::as_u64)
                                .unwrap_or(0)
                                .abs_diff(480)
                        })
                        .and_then(|im| im.get("url").and_then(Value::as_str))
                })
                .unwrap_or("")
                .to_string();
            let author = r
                .get("user")
                .and_then(|u| u.get("displayName").or_else(|| u.get("username")))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            items.push(StoreItem {
                source: "sketchfab",
                title: r
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("(untitled)")
                    .to_string(),
                author,
                url: viewer_url,
                thumbnail_url: thumb,
                face_count: r.get("faceCount").and_then(Value::as_u64).unwrap_or(0),
                animation_count: r.get("animationCount").and_then(Value::as_u64).unwrap_or(0),
                has_3d_preview: true,
                rating: None,
                rating_count: r.get("likeCount").and_then(Value::as_u64).unwrap_or(0),
            });
        }
    }
    Ok((items, next_cursor))
}

fn map_fab_item(r: &Value, only_3d_preview: bool) -> Option<StoreItem> {
    let url = r.get("url").and_then(Value::as_str).unwrap_or("").to_string();
    if url.is_empty() {
        return None;
    }
    let preview_count = r.get("preview_count").and_then(Value::as_u64).unwrap_or(0);
    Some(StoreItem {
        source: "fab",
        title: r
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("(untitled)")
            .to_string(),
        author: r
            .get("seller")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        url,
        thumbnail_url: r
            .get("thumbnail_url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        face_count: 0,
        animation_count: 0,
        has_3d_preview: if only_3d_preview { true } else { preview_count > 0 },
        rating: r.get("rating").and_then(Value::as_f64).map(|v| v as f32),
        rating_count: r.get("rating_count").and_then(Value::as_u64).unwrap_or(0),
    })
}

fn search_fab_stream<F>(
    agent: &Agent,
    q: &StoreQuery,
    cancel: &AtomicBool,
    mut on_page: F,
) -> Result<(usize, Option<String>), String>
where
    F: FnMut(Vec<StoreItem>, Option<String>),
{
    // Fab has no top-level Animals taxonomy; fall back to keyword when query is blank.
    let fab_query = if q.category == StoreCategory::Animals && q.query.trim().is_empty() {
        "animal"
    } else {
        q.query.as_str()
    };
    let mut total = 0usize;
    let val = fab::search_fab_filtered_stream(
        agent,
        fab_query,
        q.only_3d_preview,
        q.animated_only,
        q.category.fab_slug(),
        36,
        q.fab_cursor.as_deref(),
        cancel,
        |page_vals, next_cur| {
            let items: Vec<StoreItem> = page_vals
                .iter()
                .filter_map(|r| map_fab_item(r, q.only_3d_preview))
                .collect();
            if !items.is_empty() {
                total += items.len();
                on_page(items, next_cur);
            }
        },
    )?;
    let next_cursor = val
        .get("next_cursor")
        .and_then(Value::as_str)
        .map(str::to_string);
    Ok((total, next_cursor))
}

fn title_from_cgt_url(url: &str) -> String {
    let slug = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("CGTrader model");
    let words: Vec<&str> = slug
        .split('-')
        .filter(|w| !w.is_empty() && !w.chars().all(|c| c.is_ascii_digit()))
        .collect();
    if words.is_empty() {
        return slug.to_string();
    }
    let joined = words.join(" ");
    let mut chars = joined.chars();
    match chars.next() {
        Some(f) => f.to_uppercase().collect::<String>() + chars.as_str(),
        None => joined,
    }
}

fn floor_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

fn ceil_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
}

fn extract_cgt_thumb(html: &str, item_id: &str, item_url: &str) -> String {
    static IMG_RE: OnceLock<Regex> = OnceLock::new();
    let slug = item_url
        .split(['?', '#'])
        .next()
        .unwrap_or(item_url)
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let pos = (!item_id.is_empty())
        .then(|| html.find(&format!("data-model-id=\"{item_id}\"")))
        .flatten()
        .or_else(|| (!slug.is_empty()).then(|| html.find(slug)).flatten());
    let Some(pos) = pos else {
        return String::new();
    };
    let start = floor_char_boundary(html, pos.saturating_sub(1400));
    let end = ceil_char_boundary(html, pos + 2600);
    let slice = &html[start..end];
    let re = IMG_RE.get_or_init(|| {
        Regex::new(r#"(?i)(?:data-src|data-original|src|srcset)="(https://[^"'\s>]*cgtrader\.com/[^"'\s>,]+\.(?:jpg|jpeg|png|webp)(?:\?[^"'\s>,]*)?)""#)
            .expect("valid cgt thumb regex")
    });
    for caps in re.captures_iter(slice) {
        let u = caps[1].replace("&amp;", "&");
        let lower = u.to_ascii_lowercase();
        if lower.contains("avatar") || lower.contains("logo") || lower.contains("/icons/") || lower.contains("placeholder") {
            continue;
        }
        return u;
    }
    String::new()
}

fn search_cgtrader(
    agent: &Agent,
    q: &StoreQuery,
) -> Result<(Vec<StoreItem>, bool), String> {
    let url = build_cgtrader_url(q);
    let mut noop = |_m: String| {};
    let page = browser::fetch_page(agent, &url, &mut noop)?;
    let parsed = cgtrader::parse_listing(&page.html, &url);
    // Only trust structured model cards when present so sidebar/footer links cannot leak in.
    let card_only: Vec<_> = parsed.iter().filter(|li| !li.id.is_empty()).cloned().collect();
    let listings = if !card_only.is_empty() { card_only } else { parsed };
    let has_more = listings.len() >= 18;
    let items: Vec<StoreItem> = listings
        .into_iter()
        .take(36)
        .map(|li| {
            let thumb = extract_cgt_thumb(&page.html, &li.id, &li.url);
            StoreItem {
                source: "cgtrader",
                title: title_from_cgt_url(&li.url),
                author: String::new(),
                url: li.url,
                thumbnail_url: thumb,
                face_count: 0,
                animation_count: 0,
                has_3d_preview: q.only_3d_preview,
                rating: None,
                rating_count: 0,
            }
        })
        .collect();
    Ok((items, has_more))
}

/// Runs enabled sources in parallel and invokes `on_batch` as soon as EACH
/// source finishes so fast APIs (Sketchfab ~0.3s) paint immediately.
pub fn search_store_stream<F>(q: &StoreQuery, cancel: &AtomicBool, on_batch: F)
where
    F: Fn(StoreSourceBatch) + Sync,
{
    let want_sf = matches!(q.source, StoreSource::All | StoreSource::Sketchfab);
    let want_fab = matches!(q.source, StoreSource::All | StoreSource::Fab);
    let want_cgt = matches!(q.source, StoreSource::All | StoreSource::CgTrader);

    let agent = net::shared_agent();
    std::thread::scope(|s| {
        if want_sf {
            s.spawn(|| {
                let mut cur_in = q.sf_cursor.clone();
                for page_i in 0..2 {
                    let mut pq = q.clone();
                    pq.sf_cursor = cur_in;
                    let res = search_sketchfab(agent, &pq);
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    match res {
                        Ok((items, next_cur)) => {
                            let more = next_cur.clone();
                            on_batch(StoreSourceBatch {
                                source: "sketchfab",
                                note: format!("Sketchfab: {}", items.len()),
                                items,
                                sf_cursor: next_cur,
                                fab_cursor: None,
                                cgt_has_more: false,
                            });
                            if more.is_none() || page_i == 1 {
                                break;
                            }
                            cur_in = more;
                        }
                        Err(e) => {
                            if page_i == 0 {
                                on_batch(StoreSourceBatch {
                                    source: "sketchfab",
                                    note: format!("Sketchfab err: {e}"),
                                    items: Vec::new(),
                                    sf_cursor: None,
                                    fab_cursor: None,
                                    cgt_has_more: false,
                                });
                            }
                            break;
                        }
                    }
                }
            });
        }
        if want_fab {
            s.spawn(|| {
                let lbl = if q.only_3d_preview { "Fab (3D)" } else { "Fab" };
                let res = search_fab_stream(agent, q, cancel, |items, next_cur| {
                    if cancel.load(Ordering::Relaxed) {
                        return;
                    }
                    on_batch(StoreSourceBatch {
                        source: "fab",
                        note: format!("{lbl}: {}", items.len()),
                        items,
                        sf_cursor: None,
                        fab_cursor: next_cur,
                        cgt_has_more: false,
                    });
                });
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                match res {
                    Ok((total, cur)) if total == 0 => {
                        on_batch(StoreSourceBatch {
                            source: "fab",
                            note: format!("{lbl}: 0"),
                            items: Vec::new(),
                            sf_cursor: None,
                            fab_cursor: cur,
                            cgt_has_more: false,
                        });
                    }
                    Err(e) => {
                        on_batch(StoreSourceBatch {
                            source: "fab",
                            note: format!("Fab err: {e}"),
                            items: Vec::new(),
                            sf_cursor: None,
                            fab_cursor: None,
                            cgt_has_more: false,
                        });
                    }
                    Ok(_) => {}
                }
            });
        }
        if want_cgt {
            s.spawn(|| {
                let res = search_cgtrader(agent, q);
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let batch = match res {
                    Ok((items, more)) => StoreSourceBatch {
                        source: "cgtrader",
                        note: format!(
                            "CGTrader{}: {}",
                            if q.only_3d_preview { " (3D)" } else { "" },
                            items.len()
                        ),
                        items,
                        sf_cursor: None,
                        fab_cursor: None,
                        cgt_has_more: more,
                    },
                    Err(e) => StoreSourceBatch {
                        source: "cgtrader",
                        note: format!("CGTrader err: {e}"),
                        items: Vec::new(),
                        sf_cursor: None,
                        fab_cursor: None,
                        cgt_has_more: false,
                    },
                };
                on_batch(batch);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_store_urls_with_3d_filters() {
        let q = StoreQuery {
            query: "dragon knight".into(),
            source: StoreSource::All,
            category: StoreCategory::Characters,
            sort: StoreSort::Likes,
            only_3d_preview: true,
            animated_only: true,
            max_faces: Some(50_000),
            page: 2,
            sf_cursor: Some("cur1".into()),
            fab_cursor: None,
        };
        let sf = build_sketchfab_url(&q);
        assert!(sf.contains("q=dragon%20knight"));
        assert!(sf.contains("categories=characters-creatures"));
        assert!(sf.contains("sort_by=-likeCount"));
        assert!(sf.contains("animated=true"));
        assert!(sf.contains("max_face_count=50000"));
        assert!(sf.contains("cursor=cur1"));

        let cgt = build_cgtrader_url(&q);
        assert!(cgt.starts_with("https://www.cgtrader.com/3d-models/character?"));
        assert!(cgt.contains("keywords=dragon%20knight"));
        assert!(cgt.contains("licenses%5B%5D=has_marmoset"));
        assert!(cgt.contains("animated=1"));
        assert!(!cgt.contains("free=1"));
        assert!(cgt.contains("order=popular"));
        assert!(cgt.contains("page=2"));
    }

    #[test]
    fn derives_readable_title_from_cgt_slug() {
        assert_eq!(
            title_from_cgt_url("https://www.cgtrader.com/3d-models/character/fantasy/orc-warrior-5285158"),
            "Orc warrior"
        );
    }

    #[test]
    fn empty_query_builds_browse_urls() {
        let q = StoreQuery {
            query: "   ".into(),
            source: StoreSource::All,
            category: StoreCategory::All,
            sort: StoreSort::Relevance,
            only_3d_preview: true,
            animated_only: false,
            max_faces: None,
            page: 1,
            sf_cursor: None,
            fab_cursor: None,
        };
        let sf = build_sketchfab_url(&q);
        assert!(!sf.contains("&q="));
        assert!(sf.contains("sort_by=-likeCount"));
        let cgt = build_cgtrader_url(&q);
        assert!(cgt.starts_with("https://www.cgtrader.com/3d-models?"));
        assert!(!cgt.contains("keywords="));
        assert!(cgt.contains("licenses%5B%5D=has_marmoset"));
        assert!(!cgt.contains("animated=1"));
        assert!(cgt.contains("order=popular"));
    }

    #[test]
    fn extracts_cgt_thumb_by_id_or_slug_and_skips_avatars() {
        let html = r#"
          <article class="card">
            <img src="https://img1.cgtrader.com/avatars/u.jpg">
            <img data-src="https://img2.cgtrader.com/items/999/orc.webp">
            <a href="/3d-models/character/orc-warrior-999">Orc</a>
          </article>
        "#;
        assert_eq!(
            extract_cgt_thumb(html, "", "https://www.cgtrader.com/3d-models/character/orc-warrior-999"),
            "https://img2.cgtrader.com/items/999/orc.webp"
        );
    }
}
