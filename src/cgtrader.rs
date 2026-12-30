//! CGTrader page parsing — Rust port of the product/listing helpers in
//! `cgtrader-viewer-downloader/src/cgtrader.js`.
//!
//! Viewer URLs sit inside JSON payloads that are entity-encoded (sometimes
//! twice), so the page is decoded before matching and no match is allowed to run
//! through a quote. The extracted `.mview` links feed `crate::mview`.

use regex::Regex;
use std::sync::OnceLock;

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).unwrap_or_else(|_| Regex::new(r"$^").expect("empty pattern"))
}

fn static_re<'a>(slot: &'a OnceLock<Regex>, pattern: &str) -> &'a Regex {
    slot.get_or_init(|| re(pattern))
}

pub fn decode_entities(text: &str) -> String {
    static HEX: OnceLock<Regex> = OnceLock::new();
    static DEC: OnceLock<Regex> = OnceLock::new();

    let mut out = text
        .replace("&quot;", "\"")
        .replace("&QUOT;", "\"")
        .replace("&#34;", "\"")
        .replace("&#x22;", "\"")
        .replace("&#X22;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#X27;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&LT;", "<")
        .replace("&gt;", ">")
        .replace("&GT;", ">")
        .replace("&nbsp;", " ")
        .replace("&NBSP;", " ");
    out = static_re(&HEX, r"(?i)&#x([0-9a-f]+);")
        .replace_all(&out, |caps: &regex::Captures| {
            u32::from_str_radix(&caps[1], 16)
                .ok()
                .and_then(char::from_u32)
                .map(String::from)
                .unwrap_or_default()
        })
        .into_owned();
    out = static_re(&DEC, r"&#(\d+);")
        .replace_all(&out, |caps: &regex::Captures| {
            caps[1]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .map(String::from)
                .unwrap_or_default()
        })
        .into_owned();
    out.replace("&amp;", "&")
}

pub fn strip_tags(html: &str) -> String {
    static TAGS: OnceLock<Regex> = OnceLock::new();
    static COMMENTS: OnceLock<Regex> = OnceLock::new();
    static SPACES: OnceLock<Regex> = OnceLock::new();

    // Strip HTML comments before tags so a '>' inside a comment never leaks trailing comment text.
    let no_comments = static_re(&COMMENTS, r"(?s)<!--.*?-->").replace_all(html, " ");
    let stripped = static_re(&TAGS, r"<[^>]*>").replace_all(&no_comments, " ");
    let decoded = decode_entities(&stripped);
    static_re(&SPACES, r"\s+").replace_all(&decoded, " ").trim().to_string()
}

fn first_match(text: &str, patterns: &[&str]) -> String {
    for pattern in patterns {
        let regex = re(pattern);
        if let Some(caps) = regex.captures(text) {
            if let Some(m) = caps.get(1) {
                return strip_tags(m.as_str());
            }
        }
    }
    String::new()
}

#[derive(Clone, Debug, Default)]
pub struct Product {
    pub id: String,
    pub title: String,
    pub author: String,
    pub description: String,
    pub image_url: String,
    pub face_count: u64,
    pub vertex_count: u64,
    pub mview_urls: Vec<String>,
}

impl Product {
    /// First viewer archive — the one the .mview pipeline downloads.
    pub fn primary_mview(&self) -> Option<&str> {
        self.mview_urls.first().map(|s| s.as_str())
    }
}

fn normalise_mview(candidate: &str) -> Option<String> {
    static VALID: OnceLock<Regex> = OnceLock::new();
    static DOUBLED: OnceLock<Regex> = OnceLock::new();

    let mut value = candidate.replace("&amp;", "&");
    if let Some(pos) = value.find("&quot;") {
        value.truncate(pos);
    }
    let value = value.trim_end_matches([',', ')', '.', ';']).to_string();
    let valid = static_re(
        &VALID,
        r#"(?i)^https?://[^"'\s<>]+\.mview(?:\?[^"'\s<>]*)?$"#,
    );
    if !valid.is_match(&value) || static_re(&DOUBLED, r"(?i)\.mview.*\.mview").is_match(&value) {
        return None;
    }
    Some(value)
}

pub fn parse_product(html: &str, url: &str) -> Product {
    static MVIEW: OnceLock<Regex> = OnceLock::new();
    static MODEL_ID: OnceLock<Regex> = OnceLock::new();
    static MVIEW_ID: OnceLock<Regex> = OnceLock::new();
    static STYLE: OnceLock<Regex> = OnceLock::new();
    static SCRIPT: OnceLock<Regex> = OnceLock::new();
    static POLYS: OnceLock<Regex> = OnceLock::new();
    static VERTS: OnceLock<Regex> = OnceLock::new();

    let decoded = decode_entities(&decode_entities(html)).replace("\\u002f", "/").replace("\\/", "/");

    let mut mview_urls: Vec<String> = Vec::new();
    for source in [&decoded, &html.to_string()] {
        for found in static_re(&MVIEW, r#"(?i)https?://[^"'\s<>\\&]+?\.mview(?:\?[^"'\s<>\\]*)?"#)
            .find_iter(source)
        {
            if let Some(clean) = normalise_mview(found.as_str()) {
                if !mview_urls.iter().any(|u| u == &clean) {
                    mview_urls.push(clean);
                }
            }
        }
    }

    let title = first_match(
        html,
        &[
            r"(?is)<h1[^>]*>([\s\S]*?)</h1>",
            r#"(?i)<meta[^>]+property=["']og:title["'][^>]+content=["']([^"']+)["']"#,
            r#"(?i)<meta[^>]+content=["']([^"']+)["'][^>]+property=["']og:title["']"#,
            r"(?is)<title[^>]*>([\s\S]*?)</title>",
        ],
    );

    let mut id = String::new();
    if let Some(caps) = static_re(&MODEL_ID, r"(?is)Model ID[\s\S]{0,260}?(\d{4,})").captures(html) {
        id = caps[1].to_string();
    }
    if id.is_empty() {
        for pattern in [
            r#"(?i)wishlist[^>]{0,200}data-item-id=["'](\d+)["']"#,
            r#"(?i)data-item-id=["'](\d+)["']"#,
        ] {
            if let Some(caps) = re(pattern).captures(html) {
                id = caps[1].to_string();
                break;
            }
        }
    }
    if id.is_empty() {
        if let Some(found) = mview_urls
            .iter()
            .filter_map(|u| static_re(&MVIEW_ID, r"(?i)/uploads/files/(\d+)/").captures(u))
            .next()
        {
            id = found[1].to_string();
        }
    }
    if id.is_empty() {
        if let Some(path) = url.split(['?', '#']).next() {
            if let Some(caps) = re(r"-(\d{5,})$").captures(path.trim_end_matches('/')) {
                id = caps[1].to_string();
            }
        }
    }

    let scriptless = static_re(&STYLE, r"(?is)<style\b[^>]*>[\s\S]*?</style>")
        .replace_all(html, " ")
        .into_owned();
    let scriptless = static_re(&SCRIPT, r"(?is)<script\b[^>]*>[\s\S]*?</script>")
        .replace_all(&scriptless, " ")
        .into_owned();

    let mut author = first_match(
        &scriptless,
        &[
            r#"(?is)<a\b[^>]*class=["'][^"']*seller-area__header-content-username[^"']*["'][^>]*>([\s\S]*?)</a>"#,
            r#"(?i)href=["'](?:/designers/|https://www\.cgtrader\.com/designers/)([^"'/?#]+)["']"#,
        ],
    );
    if author.starts_with("http") {
        author = author.rsplit('/').next().unwrap_or("").to_string();
    }
    if author.len() > 120 || author.contains('{') || author.contains('}') {
        author.clear();
    }

    let image_url = first_match(
        html,
        &[
            r#"(?i)<meta[^>]+property=["']og:image["'][^>]+content=["']([^"']+)["']"#,
            r#"(?i)<meta[^>]+content=["']([^"']+)["'][^>]+property=["']og:image["']"#,
        ],
    );
    let description = first_match(
        html,
        &[
            r#"(?i)<meta[^>]+property=["']og:description["'][^>]+content=["']([^"']+)["']"#,
            r#"(?i)<meta[^>]+name=["']description["'][^>]+content=["']([^"']+)["']"#,
        ],
    );
    let face_count = static_re(&POLYS, r#"(?i)"(?:polygons|polygon_count)"\s*:\s*(\d+)"#)
        .captures(&decoded)
        .and_then(|c| c[1].parse::<u64>().ok())
        .unwrap_or(0);
    let vertex_count = static_re(&VERTS, r#"(?i)"(?:vertices|vertex_count)"\s*:\s*(\d+)"#)
        .captures(&decoded)
        .and_then(|c| c[1].parse::<u64>().ok())
        .unwrap_or(0);

    Product {
        id,
        title,
        author,
        description,
        image_url,
        face_count,
        vertex_count,
        mview_urls,
    }
}

fn host_is_cgtrader(url: &str) -> bool {
    let host = crate::browser::host_of(url);
    host == "cgtrader.com" || host.ends_with(".cgtrader.com")
}

fn parts(url: &str) -> Vec<String> {
    let trimmed = url.split(['?', '#']).next().unwrap_or(url);
    let after_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let path = match after_scheme.find('/') {
        Some(pos) => &after_scheme[pos + 1..],
        None => "",
    };
    path.split('/')
        .filter(|p| !p.is_empty())
        .map(|p| p.to_ascii_lowercase())
        .collect()
}

pub fn is_cgtrader_url(url: &str) -> bool {
    let trimmed = url.trim();
    if !(trimmed.to_ascii_lowercase().starts_with("http://")
        || trimmed.to_ascii_lowercase().starts_with("https://"))
    {
        return false;
    }
    host_is_cgtrader(trimmed)
}

pub fn is_product_url(url: &str) -> bool {
    if !host_is_cgtrader(url) {
        return false;
    }
    let parts = parts(url);
    let Some(head) = parts.first() else { return false };
    match head.as_str() {
        "3d-model" | "3d-model-packs" => parts.len() >= 2,
        "3d-models" | "free-3d-models" | "3d-print-models" => parts.len() >= 4,
        "items" => parts.len() >= 2,
        _ => false,
    }
}

/// A listing is a search page or a category index. The `3d-models` family is a
/// listing below four path segments (`/3d-models/vehicle/car`) and a product from
/// four up (`/3d-models/vehicle/car/roadster-123456`), matching `isProductUrl`
/// in `cgtrader.js`.
pub fn is_listing_url(url: &str) -> bool {
    if !host_is_cgtrader(url) {
        return false;
    }
    let parts = parts(url);
    let head = parts.first().map(|s| s.as_str()).unwrap_or("");
    match head {
        "search" | "designers" => true,
        "3d-models" | "free-3d-models" | "3d-print-models" => {
            // A slug that carries an id or uuid is a product even at short depth.
            let last = parts.last().map(|s| s.as_str()).unwrap_or("");
            let has_id = re(r"-\d{5,}$").is_match(last)
                || re(r"-[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-").is_match(last);
            parts.len() < 4 && !has_id
        }
        _ => false,
    }
}

/// Accepts a product URL, a bare/bare-scheme CGTrader URL, or a numeric model id
/// (`6485933` → `…/3d-model/6485933`), matching `normalizeTarget` in the CLI.
pub fn normalize_target(input: &str) -> Result<String, String> {
    let trimmed = input.trim().trim_matches('"').trim_matches('\'').trim();
    if trimmed.is_empty() {
        return Err("empty CGTrader target".into());
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) && trimmed.len() >= 3 {
        return Ok(format!("https://www.cgtrader.com/3d-model/{trimmed}"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return Ok(trimmed.to_string());
    }
    if lower.starts_with("www.cgtrader.com/") || lower.starts_with("cgtrader.com/") {
        return Ok(format!("https://{}", trimmed.trim_start_matches('/')));
    }
    Err(format!(
        "not a CGTrader URL or model id: {trimmed}"
    ))
}

#[derive(Clone, Debug)]
pub struct ListingItem {
    pub id: String,
    pub url: String,
}

fn absolute(href: &str, page_url: &str) -> String {
    let decoded = decode_entities(href).trim().to_string();
    let lower = decoded.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return decoded;
    }
    if decoded.starts_with("//") {
        return format!("https:{decoded}");
    }
    if decoded.starts_with('/') {
        let host = crate::browser::host_of(page_url);
        return format!("https://{host}{decoded}");
    }
    decoded
}

/// Port of `parseListing`: the article cards first, then a href sweep as fallback.
pub fn parse_listing(html: &str, page_url: &str) -> Vec<ListingItem> {
    static ARTICLE: OnceLock<Regex> = OnceLock::new();
    static HREF: OnceLock<Regex> = OnceLock::new();

    let mut items: Vec<ListingItem> = Vec::new();
    let mut seen: Vec<String> = Vec::new();

    let article = static_re(
        &ARTICLE,
        r#"(?is)<article[^>]*class="[^"]*card-3d-model__article[^"]*"[^>]*data-model-id="(\d+)"[^>]*>([\s\S]*?)</article>"#,
    );
    for caps in article.captures_iter(html) {
        let id = caps.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let body = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let href = re(r#"(?i)href="(https://www\.cgtrader\.com/[^"]+)"#)
            .captures(body)
            .or_else(|| re(r#"(?i)href="(/[^"]+)"#).captures(body));
        let Some(href) = href else { continue };
        let url = absolute(&href[1], page_url);
        if url.is_empty() || seen.iter().any(|u| u == &url) {
            continue;
        }
        seen.push(url.clone());
        items.push(ListingItem { id, url });
    }

    // Sweep for product hrefs too (not only as a fallback): category pages mix
    // article cards with plain links, and the id-keyed dedupe keeps it clean.
    {
        let sweep = static_re(
            &HREF,
            r##"(?i)href="(?:https://www\.cgtrader\.com)?(/(?:free-3d-models|3d-models|3d-model-packs|3d-print-models|3d-model)/[^"#?]+)"##,
        );
        for caps in sweep.captures_iter(html) {
            let url = absolute(&caps[1], page_url);
            // Category links (`/3d-models/aircraft`) live in the sidebar; only real
            // product paths are collected here.
            if !is_product_url(&url) || seen.iter().any(|u| u == &url) {
                continue;
            }
            seen.push(url.clone());
            items.push(ListingItem { id: String::new(), url });
        }
    }

    items
}

pub fn with_page(url: &str, page: u32) -> String {
    let (base, _) = url.split_once('?').unwrap_or((url, ""));
    if !url.contains('?') {
        return if page <= 1 {
            base.to_string()
        } else {
            format!("{base}?page={page}")
        };
    }
    let mut kept: Vec<String> = url
        .split_once('?')
        .map(|(_, q)| {
            q.split('&')
                .filter(|pair| !pair.to_ascii_lowercase().starts_with("page="))
                .filter(|pair| !pair.is_empty())
                .map(|p| p.to_string())
                .collect()
        })
        .unwrap_or_default();
    if page > 1 {
        kept.push(format!("page={page}"));
    }
    if kept.is_empty() {
        base.to_string()
    } else {
        format!("{base}?{}", kept.join("&"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_double_encoded_viewer_urls() {
        let html = r#"<script>var bad='href="/designers/script_fake"';{"v":"https:\/\/cdn.cgtrader.com\/uploads\/files\/12345\/viewer.mview?a=1\u0026b=2"}</script><a href="/designers/real_artist">a</a>"#;
        let product = parse_product(html, "https://www.cgtrader.com/3d-models/x-12345");
        assert_eq!(product.mview_urls.len(), 1);
        assert!(product.mview_urls[0].starts_with("https://cdn.cgtrader.com/uploads/files/12345/viewer.mview"));
        assert_eq!(product.id, "12345");
        assert_eq!(product.author, "real_artist");
    }

    #[test]
    fn classifies_product_and_listing_urls() {
        assert!(is_product_url("https://www.cgtrader.com/3d-models/vehicle/car/roadster-123456"));
        assert!(!is_listing_url("https://www.cgtrader.com/3d-models/vehicle/car/roadster-123456"));
        assert!(!is_listing_url(
            "https://www.cgtrader.com/3d-models/character/fantasy-character/death-knight-d822ca1c-6d50-415e-933a-b6d7ccac9221"
        ));
        assert!(is_listing_url("https://www.cgtrader.com/3d-models"));
        assert!(is_listing_url("https://www.cgtrader.com/search?keywords=car&has_marmoset=1"));
        assert!(!is_product_url("https://sketchfab.com/3d-models/thing-abc"));
    }

    #[test]
    fn real_listing_fixture_parses_when_provided() {
        // Offline parity check against the node parser; set the fixture path to run.
        let Ok(path) = std::env::var("CGTRADER_LISTING_FIXTURE") else {
            return;
        };
        let html = std::fs::read_to_string(&path).expect("fixture readable");
        let items = parse_listing(
            &html,
            "https://www.cgtrader.com/search?keywords=knight&has_marmoset=1",
        );
        println!("fixture items: {}", items.len());
        assert!(items.len() > 20, "expected a full listing page, got {}", items.len());
        assert!(items.iter().all(|i| i.url.contains("cgtrader.com/")));
        let listings = items.iter().filter(|i| is_listing_url(&i.url)).count();
        println!("items misread as listings: {listings}");
        assert_eq!(listings, 0, "category links leaked into the results");
    }

    #[test]
    fn listing_cards_and_hrefs_are_extracted() {
        let html = r#"
          <article class="card-3d-model__article" data-model-id="111" data-x="1">
            <a href="https://www.cgtrader.com/3d-models/character/knight/death-knight-111">x</a>
          </article>
          <a href="/3d-models/vehicle/car/roadster-222">y</a>
        "#;
        let items = parse_listing(html, "https://www.cgtrader.com/3d-models");
        assert!(items.iter().any(|i| i.id == "111" && i.url.ends_with("death-knight-111")));
        assert!(items
            .iter()
            .any(|i| i.url == "https://www.cgtrader.com/3d-models/vehicle/car/roadster-222"));
    }

    #[test]
    fn targets_accept_ids_and_bare_hosts() {
        assert_eq!(
            normalize_target("6485933").unwrap(),
            "https://www.cgtrader.com/3d-model/6485933"
        );
        assert_eq!(
            normalize_target("cgtrader.com/3d-models/x/y-1").unwrap(),
            "https://cgtrader.com/3d-models/x/y-1"
        );
        assert!(normalize_target("https://sketchfab.com/x").is_ok());
        assert!(normalize_target("nonsense").is_err());
    }

    #[test]
    fn page_parameter_is_replaced_not_appended() {
        assert_eq!(
            with_page("https://www.cgtrader.com/search?keywords=car&page=2", 3),
            "https://www.cgtrader.com/search?keywords=car&page=3"
        );
        assert_eq!(
            with_page("https://www.cgtrader.com/search?keywords=car&page=2", 1),
            "https://www.cgtrader.com/search?keywords=car"
        );
    }
}
