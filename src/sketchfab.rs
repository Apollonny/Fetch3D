use crate::binz;
use crate::net;
use crate::unscramble;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use ureq::Agent;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ModelInfo {
    pub uid: String,
    pub name: String,
    pub author: String,
    pub description: String,
    pub face_count: u64,
    pub vertex_count: u64,
    pub animation_count: u64,
    pub texture_count: u64,
    pub thumbnail_url: String,
    pub osgjs_url: String,
    /// Per-model `.binz` decryption key (`files[0].p[0].b`); empty for legacy models.
    #[serde(default)]
    pub binz_key: String,
    /// All Marmoset `.mview` viewer URLs discovered on a CGTrader product page.
    #[serde(default)]
    pub viewer_urls: Vec<String>,
    pub source_url: String,
}

#[derive(Clone, Debug)]
pub struct TextureFile {
    pub name: String,
    /// Texture-set name from the metadata (`apollo_albedo.jpg`); drives glTF channel mapping.
    pub tex_name: String,
    /// Authoritative Sketchfab texture object UID (`results[].uid`) matching `options.materials`.
    pub tex_uid: String,
    pub url: String,
    pub offset: Option<i32>,
    pub path: PathBuf,
}

pub fn extract_uid(url: &str) -> Option<String> {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    static BARE_RE: OnceLock<Regex> = OnceLock::new();
    let trimmed = url.trim();
    let re = URL_RE.get_or_init(|| {
        Regex::new(r"(?i)sketchfab\.com/(?:3d-models/[^/?#]*?|models/|i/models/|embed/)([0-9a-f]{32})")
            .expect("valid sketchfab url regex")
    });
    if let Some(caps) = re.captures(trimmed) {
        return Some(caps[1].to_lowercase());
    }
    let bare = BARE_RE.get_or_init(|| Regex::new(r"^[0-9a-fA-F]{32}$").expect("valid uid regex"));
    if bare.is_match(trimmed) {
        return Some(trimmed.to_lowercase());
    }
    None
}

pub fn safe_dir_name(name: &str, uid: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut prev_space = false;
    for ch in name.chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_' | '(' | ')' | '.') {
            out.push(ch);
            prev_space = false;
        } else if ch.is_whitespace() || matches!(ch, '|' | '/' | '\\' | ':' | ',') {
            if !prev_space && !out.is_empty() {
                out.push(' ');
                prev_space = true;
            }
        }
    }
    let cleaned: String = out
        .trim()
        .trim_end_matches('.')
        .chars()
        .take(80)
        .collect::<String>()
        .trim_end()
        .to_string();
    if cleaned.is_empty() {
        return format!("model-{uid}");
    }
    let stem = cleaned.split('.').next().unwrap_or(&cleaned).to_ascii_uppercase();
    let is_reserved = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if is_reserved {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

fn direct_str(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.to_string())
}

fn find_str(v: &Value, key: &str) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(Value::String(s)) = map.get(key) {
                if !s.trim().is_empty() {
                    return Some(s.clone());
                }
            }
            for (_, child) in map {
                if let Some(found) = find_str(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_str(child, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_u64(v: &Value, key: &str) -> Option<u64> {
    match v {
        Value::Object(map) => {
            if let Some(n) = map.get(key).and_then(|x| x.as_u64()) {
                return Some(n);
            }
            for (_, child) in map {
                if let Some(found) = find_u64(child, key) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_u64(child, key) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn find_url_suffix(v: &Value, suffix: &str) -> Option<String> {
    match v {
        Value::Object(map) => {
            for (_, child) in map {
                if let Some(found) = find_url_suffix(child, suffix) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_url_suffix(child, suffix) {
                    return Some(found);
                }
            }
            None
        }
        Value::String(s) => {
            if s.starts_with("http") && s.to_lowercase().ends_with(suffix) {
                Some(s.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn pick_thumbnail(v: &Value) -> String {
    fn consider_list(list: &[Value], best: &mut Option<(u64, String)>) {
        for item in list {
            let url = item.get("url").and_then(|x| x.as_str());
            let width = item.get("width").and_then(|x| x.as_u64()).unwrap_or(0);
            if let Some(url) = url {
                let score = width.abs_diff(1024);
                if best.as_ref().map(|(s, _)| score < *s).unwrap_or(true) {
                    *best = Some((score, url.to_string()));
                }
            }
        }
    }
    fn walk(v: &Value, best: &mut Option<(u64, String)>) {
        match v {
            Value::Object(map) => {
                if let Some(thumbs) = map.get("thumbnails") {
                    match thumbs {
                        Value::Array(list) => consider_list(list, best),
                        Value::Object(obj) => {
                            if let Some(Value::Array(list)) = obj.get("images") {
                                consider_list(list, best);
                            }
                        }
                        _ => {}
                    }
                }
                for (_, child) in map {
                    walk(child, best);
                }
            }
            Value::Array(items) => {
                for child in items {
                    walk(child, best);
                }
            }
            _ => {}
        }
    }
    let mut best: Option<(u64, String)> = None;
    walk(v, &mut best);
    best.map(|(_, url)| url).unwrap_or_default()
}

fn html_unescape(input: &str) -> String {
    crate::cgtrader::decode_entities(input)
}

fn parse_prefetched_json(html: &str) -> Result<Value, String> {
    let marker = "id=\"js-dom-data-prefetched-data\"";
    let start = html.find(marker).ok_or("embed page has no prefetched data block")?;
    let after = &html[start..];
    let gt = after.find('>').ok_or("malformed prefetched data tag")?;
    let body = &after[gt + 1..];
    let end = body
        .find("</div>")
        .or_else(|| body.find("</script>"))
        .ok_or("prefetched data block is not terminated")?;
    let mut raw = html_unescape(body[..end].trim());
    if let Some(stripped) = raw.strip_prefix("<!--") {
        raw = stripped.to_string();
    }
    if let Some(stripped) = raw.strip_suffix("-->") {
        raw = stripped.to_string();
    }
    serde_json::from_str::<Value>(raw.trim())
        .map_err(|e| format!("embedded model data is not valid JSON: {e}"))
}

fn fetch_embed_json(agent: &Agent, uid: &str, log: &mut dyn FnMut(String)) -> Result<Value, String> {
    let embed_url = format!("https://sketchfab.com/models/{uid}/embed");
    log(format!("Fetching embed page: {embed_url}"));
    let reply = net::get(agent, &embed_url, &[("Accept", "text/html,application/xhtml+xml")])?;
    if !reply.ok() {
        return Err(format!("embed page returned HTTP {}", reply.status));
    }
    parse_prefetched_json(&reply.text())
}

/// Extract Sketchfab's authoritative `options.materials` channel-to-texture-UID bindings
/// from the embed HTML so `convert::fixup_gltf` never has to guess from texture filenames.
pub fn extract_material_bindings(embed_html: &str) -> Option<Value> {
    let doc = parse_prefetched_json(embed_html).ok()?;
    let obj = doc.as_object()?;
    let mut options_materials: Option<&serde_json::Map<String, Value>> = None;
    for val in obj.values() {
        if let Some(mats) = val
            .get("options")
            .and_then(|o| o.get("materials"))
            .and_then(Value::as_object)
        {
            options_materials = Some(mats);
            break;
        }
    }
    let mats = options_materials?;
    let mut out = Vec::new();
    for (key, mat) in mats {
        if key == "updatedAt" {
            continue;
        }
        let Some(name) = mat.get("name").and_then(Value::as_str) else {
            continue;
        };
        let Some(channels) = mat.get("channels").and_then(Value::as_object) else {
            continue;
        };
        let mut ch_out = serde_json::Map::new();
        for ch_name in [
            "AlbedoPBR",
            "DiffusePBR",
            "DiffuseColor",
            "MetalnessPBR",
            "RoughnessPBR",
            "GlossinessPBR",
            "NormalMap",
            "EmitColor",
            "AOPBR",
            "Opacity",
        ] {
            let Some(ch) = channels.get(ch_name).and_then(Value::as_object) else {
                continue;
            };
            if !ch.get("enable").and_then(Value::as_bool).unwrap_or(false) {
                continue;
            }
            let mut entry = serde_json::Map::new();
            if let Some(uid) = ch
                .get("texture")
                .and_then(|t| t.get("uid"))
                .and_then(Value::as_str)
            {
                entry.insert("uid".into(), Value::String(uid.to_ascii_lowercase()));
            }
            if let Some(factor) = ch.get("factor").and_then(Value::as_f64) {
                entry.insert("factor".into(), Value::from(factor));
            }
            if let Some(color) = ch.get("color").and_then(Value::as_array) {
                entry.insert("color".into(), Value::Array(color.clone()));
            }
            if let Some(kind) = ch.get("type").and_then(Value::as_str) {
                entry.insert("type".into(), Value::String(kind.to_string()));
            }
            if ch.get("flipY").and_then(Value::as_bool) == Some(true) {
                entry.insert("flip_y".into(), Value::Bool(true));
            }
            if ch.get("invert").and_then(Value::as_bool) == Some(true) {
                entry.insert("invert".into(), Value::Bool(true));
            }
            if !entry.is_empty() {
                ch_out.insert(ch_name.into(), Value::Object(entry));
            }
        }
        let double_sided = mat
            .get("cullFace")
            .and_then(Value::as_str)
            .map(|c| c.eq_ignore_ascii_case("DISABLE"))
            .unwrap_or(false);
        out.push(serde_json::json!({
            "name": name,
            "double_sided": double_sided,
            "channels": ch_out,
        }));
    }
    if out.is_empty() {
        None
    } else {
        Some(Value::Array(out))
    }
}

pub fn save_material_bindings_from_html(embed_html: &str, workdir: &Path, log: &mut dyn FnMut(String)) -> bool {
    let Some(bindings) = extract_material_bindings(embed_html) else {
        return false;
    };
    let count = bindings.as_array().map(Vec::len).unwrap_or(0);
    let Ok(bytes) = serde_json::to_vec_pretty(&bindings) else {
        return false;
    };
    if net::write_atomic(&workdir.join("material_bindings.json"), &bytes).is_ok() {
        log(format!("Saved authoritative material bindings ({count} material(s))"));
        return true;
    }
    false
}

pub fn fetch_and_save_material_bindings(
    agent: &Agent,
    uid: &str,
    workdir: &Path,
    log: &mut dyn FnMut(String),
) -> bool {
    if workdir.join("material_bindings.json").is_file() {
        return true;
    }
    match binz::fetch_embed_html(agent, uid) {
        Ok(html) => save_material_bindings_from_html(&html, workdir, log),
        Err(e) => {
            log(format!("Could not fetch embed material bindings: {e}"));
            false
        }
    }
}

fn find_diter_b(v: &Value) -> Option<String> {
    match v {
        Value::Object(map) => {
            if let Some(Value::Array(p)) = map.get("p") {
                for entry in p {
                    if let Some(b) = entry.get("b").and_then(|x| x.as_str()) {
                        if b.len() > 100 {
                            return Some(b.to_string());
                        }
                    }
                }
            }
            for (_, child) in map {
                if let Some(found) = find_diter_b(child) {
                    return Some(found);
                }
            }
            None
        }
        Value::Array(items) => {
            for child in items {
                if let Some(found) = find_diter_b(child) {
                    return Some(found);
                }
            }
            None
        }
        _ => None,
    }
}

fn parse_model_info(v: &Value, source_url: &str, uid: &str) -> Result<ModelInfo, String> {
    let osgjs_url = find_str(v, "osgjsUrl")
        .or_else(|| find_url_suffix(v, ".osgjs"))
        .ok_or("viewer info carries no osgjsUrl — the model may be private or deleted")?;

    let name = direct_str(v, "name")
        .or_else(|| find_str(v, "name"))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("model-{uid}"));

    let author = v
        .get("user")
        .and_then(|u| u.get("displayName").or_else(|| u.get("username")))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .or_else(|| find_str(v, "displayName"))
        .or_else(|| find_str(v, "username"))
        .unwrap_or_default();

    let description = direct_str(v, "description")
        .or_else(|| find_str(v, "description"))
        .unwrap_or_default();

    Ok(ModelInfo {
        uid: uid.to_string(),
        name,
        author,
        description,
        face_count: find_u64(v, "faceCount").unwrap_or(0),
        vertex_count: find_u64(v, "vertexCount").unwrap_or(0),
        animation_count: find_u64(v, "animationCount").unwrap_or(0),
        texture_count: find_u64(v, "textureCount").unwrap_or(0),
        thumbnail_url: pick_thumbnail(v),
        osgjs_url,
        binz_key: find_diter_b(v).unwrap_or_default(),
        viewer_urls: Vec::new(),
        source_url: source_url.trim().to_string(),
    })
}

pub fn fetch_model_info(agent: &Agent, url: &str, log: &mut dyn FnMut(String)) -> Result<ModelInfo, String> {
    let uid = extract_uid(url).ok_or_else(|| {
        "invalid URL — paste a Sketchfab model link (https://sketchfab.com/3d-models/<slug>-<32-hex-uid>)".to_string()
    })?;
    let api = format!("https://sketchfab.com/i/models/{uid}");
    let referer = format!("https://sketchfab.com/models/{uid}/embed");
    log(format!("Fetching viewer info: {api}"));
    let reply = net::get(
        agent,
        &api,
        &[
            ("Accept", "application/json"),
            ("Referer", referer.as_str()),
        ],
    )?;

    let value: Value = if reply.ok() {
        match serde_json::from_slice::<Value>(&reply.body) {
            Ok(v) => v,
            Err(_) => {
                log("viewer info endpoint answered with non-JSON; falling back to embed page".into());
                fetch_embed_json(agent, &uid, log)?
            }
        }
    } else {
        log(format!(
            "viewer info endpoint returned HTTP {}; falling back to embed page",
            reply.status
        ));
        fetch_embed_json(agent, &uid, log)?
    };

    let info = parse_model_info(&value, url, &uid)?;
    log(format!(
        "Model: {} by {} — {} faces, {} verts, {} anims, {} textures",
        info.name,
        if info.author.is_empty() { "unknown" } else { &info.author },
        info.face_count,
        info.vertex_count,
        info.animation_count,
        info.texture_count
    ));
    Ok(info)
}

pub fn download_thumbnail(
    agent: &Agent,
    info: &ModelInfo,
    workdir: &Path,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    if info.thumbnail_url.is_empty() {
        return Ok(());
    }
    let dest = workdir.join("thumbnail.png");
    let reply = net::get(agent, &info.thumbnail_url, &[("Accept", "image/*")])?;
    if !reply.ok() {
        return Err(format!("thumbnail returned HTTP {}", reply.status));
    }
    net::write_atomic(&dest, &reply.body)?;
    log(format!("Thumbnail saved: {}", dest.display()));
    Ok(())
}

fn file_name_from_url(url: &str, fallback: &str) -> String {
    let no_query = url.split(['?', '#']).next().unwrap_or(url);
    let raw = no_query.rsplit('/').next().unwrap_or(fallback);
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect();
    if cleaned.is_empty() {
        fallback.to_string()
    } else {
        cleaned
    }
}

/// Deduplicate sanitized filenames by inserting `_2`, `_3`, ... before the extension
/// (preserving compound `.bin.gz`) so colliding assets never overwrite each other.
fn unique_file_name(name: &str, used: &mut BTreeSet<String>) -> String {
    let key = name.to_ascii_lowercase();
    if used.insert(key) {
        return name.to_string();
    }
    let (stem, ext) = if let Some(base) = name.strip_suffix(".bin.gz") {
        (base, ".bin.gz")
    } else if let Some((base, e)) = name.rsplit_once('.') {
        if !base.is_empty() && !e.is_empty() {
            (base, &name[base.len()..])
        } else {
            (name, "")
        }
    } else {
        (name, "")
    };
    let mut n = 2usize;
    loop {
        let candidate = format!("{stem}_{n}{ext}");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

/// Download the viewer bundle into `workdir` and return the scene file to convert.
///
/// Current models serve encrypted `.binz` files: download each one, unwrap it
/// with the viewer's WASM decryptor (via Node), and land `file.osgjs` +
/// `model_file.bin` (+ wireframe) beside each other. Legacy models serve plain
/// `model.osgjs` plus `.bin.gz` buffers, taken as-is.
pub fn download_osgjs_bundle(
    agent: &Agent,
    info: &ModelInfo,
    workdir: &Path,
    log: &mut dyn FnMut(String),
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<PathBuf, String> {
    let referer = format!("https://sketchfab.com/models/{}/embed", info.uid);
    if info.osgjs_url.to_lowercase().contains(".binz") {
        return download_binz_bundle(agent, info, workdir, &referer, log, cancel, progress);
    }
    let osgjs_path = workdir.join("model.osgjs");
    log(format!("Downloading osgjs: {}", info.osgjs_url));
    let mut noop = |_: u64, _: Option<u64>| {};
    let osgjs_bytes = net::download_stream(
        agent,
        &info.osgjs_url,
        &osgjs_path,
        &[("Referer", referer.as_str()), ("Accept", "*/*")],
        cancel,
        &mut noop,
    )?;
    log(format!("Saved model.osgjs ({osgjs_bytes} bytes)"));
    progress(0.25);

    let raw = std::fs::read(&osgjs_path)
        .map_err(|e| format!("cannot read {}: {e}", osgjs_path.display()))?;
    let text = String::from_utf8_lossy(&raw);
    static BIN_RE: OnceLock<Regex> = OnceLock::new();
    let re = BIN_RE.get_or_init(|| {
        Regex::new(r#""File"\s*:\s*"([^"]+\.bin\.gz)""#).expect("valid bin.gz regex")
    });
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut used_names: BTreeSet<String> = BTreeSet::new();
    let mut buf_urls: Vec<(String, String)> = Vec::new();
    for caps in re.captures_iter(&text) {
        let reference = &caps[1];
        let url = if reference.starts_with("http") {
            reference.to_string()
        } else {
            format!(
                "https://media.sketchfab.com/models/{}/{}",
                info.uid,
                reference.trim_start_matches('/')
            )
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let raw_name = file_name_from_url(&url, "buffer.bin.gz");
        if !raw_name.ends_with(".bin.gz") {
            return Err(format!("buffer reference is not a .bin.gz archive: {raw_name}"));
        }
        let name = unique_file_name(&raw_name, &mut used_names);
        buf_urls.push((name, url));
    }
    let buf_total = buf_urls.len().max(1);
    let mut buffers = 0usize;
    for (idx, (name, url)) in buf_urls.into_iter().enumerate() {
        let dst = workdir.join(&name);
        if dst.is_file() && std::fs::metadata(&dst).map(|m| m.len() > 0).unwrap_or(false) {
            log(format!("Cached buffer {name}"));
        } else {
            log(format!("Downloading buffer: {name}"));
            let started = std::time::Instant::now();
            let mut last_frac = 0.0f32;
            let bytes = net::download_stream(
                agent,
                &url,
                &dst,
                &[("Referer", referer.as_str()), ("Accept", "*/*")],
                cancel,
                &mut |done, total| {
                    if let Some(t) = total.filter(|&t| t > 0) {
                        let f = (done as f64 / t as f64).clamp(0.0, 1.0) as f32;
                        if f - last_frac >= 0.02 || f >= 1.0 {
                            last_frac = f;
                            progress(0.25 + 0.75 * ((idx as f32 + f) / buf_total as f32));
                        }
                    }
                },
            )?;
            let secs = started.elapsed().as_secs_f64().max(0.001);
            log(format!(
                "Saved {name} ({:.1} MB, {:.2} MB/s)",
                bytes as f64 / 1_048_576.0,
                bytes as f64 / secs / 1_048_576.0
            ));
        }
        buffers += 1;
        progress(0.25 + 0.75 * (buffers as f32 / buf_total as f32));
    }
    log(format!(
        "osgjs bundle complete: model.osgjs + {buffers} buffer(s)"
    ));
    Ok(osgjs_path)
}

fn download_binz_bundle(
    agent: &Agent,
    info: &ModelInfo,
    workdir: &Path,
    referer: &str,
    log: &mut dyn FnMut(String),
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Result<PathBuf, String> {
    if info.binz_key.is_empty() {
        return Err(
            "viewer info carries no .binz decryption key (files[0].p[0].b) — cannot unwrap this model"
                .into(),
        );
    }
    let base = info
        .osgjs_url
        .rsplit_once('/')
        .map(|(dir, _)| dir.to_string())
        .ok_or("malformed osgjsUrl")?;

    let files: [(&str, &str, bool); 3] = [
        ("file.binz", "file.osgjs", true),
        ("model_file.binz", "model_file.bin", true),
        ("model_file_wireframe.binz", "model_file_wireframe.bin", false),
    ];
    for (idx, (name, _, required)) in files.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled by user".into());
        }
        let dst = workdir.join(name);
        if dst.is_file() && std::fs::metadata(&dst).map(|m| m.len() > 0).unwrap_or(false) {
            log(format!("Cached {name}"));
            progress((idx as f32 + 1.0) / files.len() as f32 * 0.85);
            continue;
        }
        let url = format!("{base}/{name}");
        log(format!("Downloading {name}..."));
        let started = std::time::Instant::now();
        let mut last_log = started;
        let step_base = idx as f32 / files.len() as f32 * 0.85;
        let step_span = 0.85 / files.len() as f32;
        match net::download_stream(
            agent,
            &url,
            &dst,
            &[("Referer", referer), ("Accept", "*/*")],
            cancel,
            &mut |done, total| {
                if let Some(t) = total.filter(|&t| t > 0) {
                    progress(step_base + step_span * (done as f64 / t as f64).clamp(0.0, 1.0) as f32);
                }
                let now = std::time::Instant::now();
                if now.duration_since(last_log).as_millis() >= 2000 {
                    last_log = now;
                    let secs = now.duration_since(started).as_secs_f64().max(0.001);
                    let speed = done as f64 / secs / 1_048_576.0;
                    if let Some(t) = total.filter(|&t| t > 0) {
                        log(format!(
                            "Downloading {name}: {:.1} / {:.1} MB ({speed:.2} MB/s)",
                            done as f64 / 1_048_576.0,
                            t as f64 / 1_048_576.0
                        ));
                    }
                }
            },
        ) {
            Ok(bytes) => {
                let secs = started.elapsed().as_secs_f64().max(0.001);
                log(format!(
                    "Saved {name} ({:.1} MB in {secs:.1}s, {:.2} MB/s)",
                    bytes as f64 / 1_048_576.0,
                    bytes as f64 / secs / 1_048_576.0
                ));
            }
            Err(e) if cancel.load(Ordering::Relaxed) => return Err(e),
            Err(e) => {
                if *required {
                    return Err(format!("{name} download failed: {e}"));
                }
                log(format!("{name} not present ({e}), continuing without wireframe"));
            }
        }
    }

    let embed_html = binz::fetch_embed_html(agent, &info.uid)?;
    save_material_bindings_from_html(&embed_html, workdir, log);
    let (wasm, static_key) = binz::extract_wasm_and_key(agent, &embed_html, log)?;
    let (wasm_path, harness_path) = binz::stage_harness(workdir, &wasm)?;

    let mut result: Result<PathBuf, String> = Err("no .binz files decrypted".into());
    for (name, out_name, required) in &files {
        let src = workdir.join(name);
        if !src.is_file() {
            continue;
        }
        let dst = workdir.join(out_name);
        match binz::decrypt_file(&wasm_path, &harness_path, &src, &info.binz_key, &static_key, &dst, log) {
            Ok(()) => {
                if *name == "file.binz" {
                    result = Ok(dst);
                }
            }
            Err(e) => {
                if *required {
                    result = Err(e);
                    break;
                }
                log(format!("Wireframe decrypt skipped: {e}"));
            }
        }
    }

    let _ = std::fs::remove_file(&harness_path);
    let _ = std::fs::remove_file(&wasm_path);
    result
}

fn collect_texture_refs(
    v: &Value,
    parent_uid: Option<&str>,
    out: &mut Vec<(String, Option<i32>, Option<String>, Option<String>)>,
) {
    match v {
        Value::Object(map) => {
            let tex_name = map.get("name").and_then(|x| x.as_str()).map(|s| s.to_string());
            let own_uid = map
                .get("uid")
                .and_then(|x| x.as_str())
                .filter(|s| s.len() >= 16 && s.chars().all(|c| c.is_ascii_hexdigit()))
                .map(|s| s.to_ascii_lowercase());
            let cur_uid = own_uid.as_deref().or(parent_uid);
            let mut offset: Option<i32> = None;
            for key in ["offset", "pk", "unscramble"] {
                if let Some(n) = map.get(key).and_then(|x| x.as_i64()) {
                    offset = Some(n.clamp(i32::MIN as i64, i32::MAX as i64) as i32);
                }
            }
            for key in ["url", "image", "images", "src", "download", "file"] {
                if let Some(Value::String(s)) = map.get(key) {
                    if is_image_url(s) {
                        out.push((s.clone(), offset, tex_name.clone(), cur_uid.map(str::to_string)));
                    }
                }
            }
            // A texture entry carries every generated size under "images" (e.g.
            // 4096px and 8192px JPEGs of the same map). Download only the largest
            // rendition instead of every size, and skip the rest of that array.
            let mut handled_images = false;
            if let Some(Value::Array(images)) = map.get("images") {
                let mut best: Option<(u64, String, Option<i32>)> = None;
                for image in images {
                    let Some(url) = image.get("url").and_then(|x| x.as_str()) else {
                        continue;
                    };
                    if !is_image_url(url) {
                        continue;
                    }
                    let width = image.get("width").and_then(|x| x.as_u64()).unwrap_or(0);
                    let image_offset = image
                        .get("pk")
                        .or_else(|| image.get("offset"))
                        .and_then(|x| x.as_i64())
                        .map(|n| n.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
                        .or(offset);
                    if best.as_ref().map(|(w, _, _)| width > *w).unwrap_or(true) {
                        best = Some((width, url.to_string(), image_offset));
                    }
                }
                if let Some((_, url, image_offset)) = best {
                    out.push((url, image_offset, tex_name.clone(), cur_uid.map(str::to_string)));
                    handled_images = true;
                }
            }
            for (key, child) in map {
                if handled_images && key == "images" {
                    continue;
                }
                collect_texture_refs(child, cur_uid, out);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect_texture_refs(child, parent_uid, out);
            }
        }
        _ => {}
    }
}

fn is_image_url(s: &str) -> bool {
    if !(s.starts_with("http://") || s.starts_with("https://")) {
        return false;
    }
    let lower = s.split('?').next().unwrap_or(s).to_lowercase();
    [".jpg", ".jpeg", ".png", ".tga", ".webp", ".dds", ".bmp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub fn fetch_texture_metadata(agent: &Agent, uid: &str, log: &mut dyn FnMut(String)) -> Option<Value> {
    let api = format!("https://sketchfab.com/i/models/{uid}/textures");
    let referer = format!("https://sketchfab.com/models/{uid}/embed");
    log(format!("Fetching texture metadata: {api}"));
    let reply = match net::get(
        agent,
        &api,
        &[("Accept", "application/json"), ("Referer", referer.as_str())],
    ) {
        Ok(r) => r,
        Err(e) => {
            log(format!("Texture metadata request failed: {e}"));
            return None;
        }
    };
    if !reply.ok() {
        log(format!("Texture metadata returned HTTP {}", reply.status));
        return None;
    }
    match serde_json::from_slice::<Value>(&reply.body) {
        Ok(v) => Some(v),
        Err(e) => {
            log(format!("Texture metadata is not valid JSON: {e}"));
            None
        }
    }
}

pub fn download_animations(
    agent: &Agent,
    uid: &str,
    workdir: &Path,
    log: &mut dyn FnMut(String),
    cancel: &AtomicBool,
) -> usize {
    let api = format!("https://sketchfab.com/i/models/{uid}/animations");
    let referer = format!("https://sketchfab.com/models/{uid}/embed");
    log(format!("Fetching animation metadata: {api}"));
    let reply = match net::get(
        agent,
        &api,
        &[("Accept", "application/json"), ("Referer", referer.as_str())],
    ) {
        Ok(r) => r,
        Err(e) => {
            log(format!("Animation metadata request failed: {e}"));
            return 0;
        }
    };
    if !reply.ok() {
        log(format!("Animation metadata returned HTTP {}", reply.status));
        return 0;
    }
    let Ok(meta) = serde_json::from_slice::<Value>(&reply.body) else {
        log("Animation metadata is not valid JSON".into());
        return 0;
    };
    let Some(results) = meta.get("results").and_then(Value::as_array) else {
        return 0;
    };
    let mut saved = 0usize;
    let mut used_names: BTreeSet<String> = BTreeSet::new();
    for entry in results {
        let Some(url) = entry.get("url").and_then(Value::as_str) else {
            continue;
        };
        let anim_uid = entry.get("uid").and_then(Value::as_str).unwrap_or("anim");
        let name = entry.get("name").and_then(Value::as_str).unwrap_or(anim_uid);
        let fallback = format!("{anim_uid}.bin.gz");
        let file_name = unique_file_name(&file_name_from_url(url, &fallback), &mut used_names);
        // osgconv resolves relative .bin.gz references right beside file.osgjs.
        let dst = workdir.join(&file_name);
        if dst.is_file() && std::fs::metadata(&dst).map(|m| m.len() > 0).unwrap_or(false) {
            log(format!("Cached animation {name} -> {file_name}"));
            saved += 1;
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut noop = |_: u64, _: Option<u64>| {};
        match net::download_stream(
            agent,
            url,
            &dst,
            &[("Referer", referer.as_str())],
            cancel,
            &mut noop,
        ) {
            Ok(bytes) => {
                log(format!("Saved animation {name} -> {file_name} ({bytes} bytes)"));
                saved += 1;
            }
            Err(e) if cancel.load(Ordering::Relaxed) => {
                log(format!("Animation download cancelled: {e}"));
                break;
            }
            Err(e) => log(format!("Animation {name} failed: {e}")),
        }
    }
    log(format!("Downloaded {saved}/{} animation clip(s)", results.len()));
    saved
}

pub fn download_textures(
    agent: &Agent,
    uid: &str,
    workdir: &Path,
    log: &mut dyn FnMut(String),
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(f32),
) -> Vec<TextureFile> {
    let Some(meta) = fetch_texture_metadata(agent, uid, log) else {
        return Vec::new();
    };
    let mut refs: Vec<(String, Option<i32>, Option<String>, Option<String>)> = Vec::new();
    collect_texture_refs(&meta, None, &mut refs);
    if refs.is_empty() {
        log("Texture metadata carried no image URLs; textures will be skipped".into());
        return Vec::new();
    }

    let tex_dir = workdir.join("textures");
    if let Err(e) = std::fs::create_dir_all(&tex_dir) {
        log(format!("Cannot create {}: {e}", tex_dir.display()));
        return Vec::new();
    }
    let referer = format!("https://sketchfab.com/models/{uid}/embed");
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut names: BTreeSet<String> = BTreeSet::new();
    let mut tasks: Vec<(usize, String, String, String, String, Option<i32>, PathBuf)> = Vec::new();

    for (index, (url, offset, tex_name, tex_uid)) in refs.into_iter().enumerate() {
        if !seen.insert(url.clone()) {
            continue;
        }
        let raw_name = format!("{:02}_{}", index, file_name_from_url(&url, "texture.png"));
        let name = unique_file_name(&raw_name, &mut names);
        let dest = tex_dir.join(&name);
        tasks.push((index, name, tex_name.unwrap_or_default(), tex_uid.unwrap_or_default(), url, offset, dest));
    }

    // Track already-unscrambled textures so resuming a folder never double-unscrambles (which corrupts them).
    let unscrambled_log = tex_dir.join(".unscrambled");
    let already_unscrambled: BTreeSet<String> = std::fs::read_to_string(&unscrambled_log)
        .map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default();

    let total = tasks.len();
    let worker_count = total.clamp(1, 6);
    log(format!(
        "Downloading {total} texture(s) using {worker_count} parallel worker(s)..."
    ));

    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let (res_tx, res_rx) = std::sync::mpsc::channel::<(usize, Option<TextureFile>, String)>();
    let mut ordered: Vec<(usize, Option<TextureFile>, String)> = Vec::with_capacity(total);
    let mut finished = 0usize;

    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let tasks = &tasks;
            let next_idx = &next_idx;
            let referer = &referer;
            let already_unscrambled = &already_unscrambled;
            let tx = res_tx.clone();
            scope.spawn(move || loop {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                let i = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= tasks.len() {
                    break;
                }
                let (order, ref name, ref tex_name, ref tex_uid, ref url, offset, ref dest) = tasks[i];
                // Resume cleanly if a valid non-empty file (or its unscrambled .png) is already on disk
                let png_dest = dest.with_extension("png");
                let cached_path = if already_unscrambled.contains(name)
                    && std::fs::metadata(&png_dest).map(|m| m.is_file() && m.len() > 0).unwrap_or(false)
                {
                    Some(png_dest)
                } else if std::fs::metadata(dest).map(|m| m.is_file() && m.len() > 0).unwrap_or(false) {
                    Some(dest.clone())
                } else {
                    None
                };
                if let Some(existing) = cached_path {
                    let len = std::fs::metadata(&existing).map(|m| m.len()).unwrap_or(0);
                    let msg = format!("Cached texture {name} ({len} bytes)");
                    let tf = TextureFile {
                        name: name.clone(),
                        tex_name: tex_name.clone(),
                        tex_uid: tex_uid.clone(),
                        url: url.clone(),
                        offset,
                        path: existing,
                    };
                    let _ = tx.send((order, Some(tf), msg));
                    continue;
                }
                let mut noop = |_: u64, _: Option<u64>| {};
                let (file, msg) = match net::download_stream(
                    agent,
                    url,
                    dest,
                    &[("Referer", referer.as_str()), ("Accept", "image/*")],
                    cancel,
                    &mut noop,
                ) {
                    Ok(bytes) => (
                        Some(TextureFile {
                            name: name.clone(),
                            tex_name: tex_name.clone(),
                            tex_uid: tex_uid.clone(),
                            url: url.clone(),
                            offset,
                            path: dest.clone(),
                        }),
                        format!("Saved texture {name} ({bytes} bytes)"),
                    ),
                    Err(e) if cancel.load(Ordering::Relaxed) => (None, format!("Texture {name} cancelled: {e}")),
                    Err(e) => (None, format!("Texture {name} failed: {e}")),
                };
                let _ = tx.send((order, file, msg));
            });
        }
        drop(res_tx);
        for item in res_rx {
            finished += 1;
            progress(finished as f32 / total.max(1) as f32);
            log(item.2.clone());
            ordered.push(item);
        }
    });

    ordered.sort_by_key(|(order, _, _)| *order);
    let mut out: Vec<TextureFile> = Vec::with_capacity(ordered.len());
    for (_, file, _) in ordered {
        if let Some(tf) = file {
            out.push(tf);
        }
    }
    if !out.is_empty() {
        let entries: Vec<Value> = out
            .iter()
            .map(|t| {
                serde_json::json!({
                    "name": t.name,
                    "tex_name": t.tex_name,
                    "tex_uid": t.tex_uid,
                    "url": t.url,
                    "offset": t.offset,
                })
            })
            .collect();
        let manifest = serde_json::json!({ "uid": uid, "textures": entries });
        if let Ok(json_text) = serde_json::to_string_pretty(&manifest) {
            if let Err(e) = net::write_atomic(&workdir.join("texture_info.json"), json_text.as_bytes()) {
                log(format!("Could not write texture manifest: {e}"));
            }
        }
    }
    out
}

/// Decode each texture with an offset (forced or metadata-derived), apply the
/// permutation, and save the result as PNG beside the original.
pub fn unscramble_textures(
    textures: &[TextureFile],
    forced_offset: i32,
    log: &mut dyn FnMut(String),
) -> usize {
    let marker_path = textures
        .first()
        .and_then(|t| t.path.parent())
        .map(|d| d.join(".unscrambled"));
    let mut done_set: BTreeSet<String> = marker_path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default();

    let mut done = 0usize;
    let mut pending: Vec<&TextureFile> = Vec::new();
    for tex in textures {
        if forced_offset < 0 && done_set.contains(&tex.name) {
            done += 1;
            log(format!("Skipping {} (already unscrambled)", tex.name));
            continue;
        }
        let pk = if forced_offset >= 0 { Some(forced_offset) } else { tex.offset };
        let Some(pk) = pk else {
            log(format!("No scramble pk for {} — leaving it as downloaded", tex.name));
            continue;
        };
        if pk == -1 {
            continue;
        }
        pending.push(tex);
    }

    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 6)
        .min(pending.len().max(1));
    let next_idx = std::sync::atomic::AtomicUsize::new(0);
    let (res_tx, res_rx) = std::sync::mpsc::channel::<(Option<String>, String)>();
    std::thread::scope(|scope| {
        for _ in 0..worker_count {
            let pending = &pending;
            let next_idx = &next_idx;
            let tx = res_tx.clone();
            scope.spawn(move || loop {
                let i = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if i >= pending.len() {
                    break;
                }
                let tex = pending[i];
                let pk = if forced_offset >= 0 { forced_offset } else { tex.offset.unwrap_or(-1) };
                let bytes = match std::fs::read(&tex.path) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = tx.send((None, format!("Cannot read {}: {e}", tex.name)));
                        continue;
                    }
                };
                let mut image = match image::load_from_memory(&bytes) {
                    Ok(i) => i.to_rgba8(),
                    Err(e) => {
                        let _ = tx.send((None, format!("Cannot decode {}: {e}", tex.name)));
                        continue;
                    }
                };
                let (w, h) = image.dimensions();
                let total = w as i64 * h as i64;
                let offset = if total > 0 {
                    -(((pk as i64) * 64) % total) as i32
                } else {
                    pk
                };
                if let Err(e) = unscramble::unscramble(image.as_mut(), w as usize, h as usize, offset, false) {
                    let _ = tx.send((None, format!("Unscramble refused for {}: {e}", tex.name)));
                    continue;
                }
                let out_path = tex.path.with_extension("png");
                let tmp_path = out_path.with_extension(format!("png.{}.{}.part", std::process::id(), i));
                match image.save_with_format(&tmp_path, image::ImageFormat::Png).and_then(|()| {
                    std::fs::rename(&tmp_path, &out_path).map_err(|e| image::ImageError::IoError(e))
                }) {
                    Ok(()) => {
                        // Remove redundant raw scrambled file (e.g. .jpeg) once decoded .png is saved
                        if out_path != tex.path {
                            let _ = std::fs::remove_file(&tex.path);
                        }
                        let msg = format!(
                            "Unscrambled {} ({}x{}, pk {pk}, offset {offset}) -> {}",
                            tex.name,
                            w,
                            h,
                            out_path
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default()
                        );
                        let _ = tx.send((Some(tex.name.clone()), msg));
                    }
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp_path);
                        let _ = tx.send((None, format!("Cannot write {}: {e}", out_path.display())));
                    }
                }
            });
        }
        drop(res_tx);
        for (saved_name, msg) in res_rx {
            if let Some(name) = saved_name {
                done += 1;
                if forced_offset < 0 {
                    done_set.insert(name);
                    if let Some(p) = &marker_path {
                        let text: String = done_set.iter().map(|s| format!("{s}\n")).collect();
                        let _ = net::write_atomic(p, text.as_bytes());
                    }
                }
            }
            log(msg);
        }
    });
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_file_name_preserves_extensions_on_collision() {
        let mut used = BTreeSet::new();
        assert_eq!(unique_file_name("00_albedo.png", &mut used), "00_albedo.png");
        assert_eq!(unique_file_name("00_albedo.PNG", &mut used), "00_albedo_2.PNG");
        assert_eq!(unique_file_name("anim.bin.gz", &mut used), "anim.bin.gz");
        assert_eq!(unique_file_name("anim.bin.gz", &mut used), "anim_2.bin.gz");
    }
}
