//! Marmoset Viewer (`.mview`) integration backed by Fetch3D's bundled
//! `cgtrader/src/pipeline.js` converter (`convertMview`).
//!
//! Only `.mview` payloads are handled here. Resolving a CGTrader product page to
//! its viewer URL goes through `crate::browser` and page parsing through
//! `crate::cgtrader`.

use crate::blender;
use crate::config::AppConfig;
use crate::net;
use crate::sketchfab::{safe_dir_name, ModelInfo};
use serde_json::json;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use ureq::Agent;

pub fn is_mview(input: &str) -> bool {
    let trimmed = input.trim().trim_matches('"');
    if trimmed.is_empty() {
        return false;
    }
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    without_query.to_ascii_lowercase().ends_with(".mview")
}

pub fn find_pipeline_js() -> Option<PathBuf> {
    let mut candidates = vec![
        crate::config::exe_dir().join("cgtrader").join("src").join("pipeline.js"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("cgtrader").join("src").join("pipeline.js"),
    ];
    if let Ok(cwd) = std::env::current_dir() {
        candidates.push(cwd.join("cgtrader").join("src").join("pipeline.js"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn is_http_url(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn is_generic_stem(stem: &str) -> bool {
    let lower = stem.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "" | "mview" | "mview_model" | "marmosetviewer" | "viewer" | "model" | "scene"
    ) || lower.chars().all(|c| c.is_ascii_digit())
        || lower
            .strip_prefix("scene")
            .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

fn stem_from_input(input: &str) -> String {
    let trimmed = input.trim().trim_matches('"');
    let clean = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let file_name = clean.rsplit(['/', '\\']).next().unwrap_or("mview_model");
    let decoded = crate::convert::percent_decode(file_name);
    let raw_stem = Path::new(&decoded)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("mview_model");
    let stem = safe_dir_name(raw_stem, "mview");
    if is_generic_stem(&stem) {
        if let Some(id) = trimmed
            .split("/uploads/files/")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
        {
            return format!("{id}_{stem}");
        }
        if !is_http_url(trimmed) && Path::new(trimmed).is_file() {
            if let Ok(info) = inspect_mview_info(trimmed) {
                let title = safe_dir_name(&info.name, "");
                if !title.is_empty() && !is_generic_stem(&title) {
                    return title;
                }
            }
        }
    }
    stem
}

fn cache_path_for(url: &str) -> Result<PathBuf, String> {
    let stem = stem_from_input(url);
    let cache_name = url
        .split("/uploads/files/")
        .nth(1)
        .and_then(|rest| rest.split('/').next())
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()))
        .map(|id| {
            let prefix = format!("{id}_");
            if stem.starts_with(&prefix) { stem.clone() } else { format!("{prefix}{stem}") }
        })
        .unwrap_or_else(|| {
            // Include a deterministic hash of the query-stripped URL so identical filenames
            // from different hosts/paths never collide in the temp cache.
            let base = url.split(['?', '#']).next().unwrap_or(url);
            let mut h: u64 = 0xcbf29ce484222325;
            for b in base.bytes() {
                h ^= b as u64;
                h = h.wrapping_mul(0x100000001b3);
            }
            format!("{h:016x}_{stem}")
        });
    let dir = std::env::temp_dir().join("fetch3d-mview");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    Ok(dir.join(format!("{cache_name}.mview")))
}

fn stream_mview(
    agent: &Agent,
    url: &str,
    dest: &Path,
    log: &mut dyn FnMut(String),
    on_frac: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<u64, String> {
    log(format!("Downloading .mview: {url}"));
    let started = std::time::Instant::now();
    let mut last_log = started;
    let bytes = net::download_stream(
        agent,
        url,
        dest,
        &[("Accept", "application/octet-stream,*/*")],
        cancel,
        &mut |done, total| {
            if let Some(t) = total.filter(|&t| t > 0) {
                on_frac((done as f64 / t as f64).clamp(0.0, 1.0) as f32);
            }
            let now = std::time::Instant::now();
            if now.duration_since(last_log).as_millis() >= 2000 {
                last_log = now;
                let secs = now.duration_since(started).as_secs_f64().max(0.001);
                let speed = done as f64 / secs / 1_048_576.0;
                if let Some(t) = total.filter(|&t| t > 0) {
                    log(format!(
                        "Downloading: {:.1} / {:.1} MB ({speed:.2} MB/s)",
                        done as f64 / 1_048_576.0,
                        t as f64 / 1_048_576.0
                    ));
                } else {
                    log(format!(
                        "Downloading: {:.1} MB ({speed:.2} MB/s)",
                        done as f64 / 1_048_576.0
                    ));
                }
            }
        },
    )?;
    let secs = started.elapsed().as_secs_f64().max(0.001);
    let speed = bytes as f64 / secs / 1_048_576.0;
    log(format!(
        "Saved .mview ({:.1} MB in {secs:.1}s, {speed:.2} MB/s) -> {}",
        bytes as f64 / 1_048_576.0,
        dest.display()
    ));
    Ok(bytes)
}

/// Cache a remote `.mview` in the temp dir so the archive can be inspected from
/// disk and reused on Download without downloading the same bytes twice.
pub fn cache_remote_mview(
    agent: &Agent,
    url: &str,
    log: &mut dyn FnMut(String),
    on_frac: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<PathBuf, String> {
    let dest = cache_path_for(url)?;
    if dest.is_file() {
        if let Ok(meta) = std::fs::metadata(&dest) {
            if meta.len() > 0 {
                log(format!("Using cached archive {}", dest.display()));
                return Ok(dest);
            }
        }
    }
    stream_mview(agent, url, &dest, log, on_frac, cancel)?;
    Ok(dest)
}

/// Read metadata (`title`, `author`, `vertices`, `triangles`, `materials`, `textures`)
/// directly from a local `.mview` archive without extracting it to disk.
pub fn inspect_mview_info(input: &str) -> Result<ModelInfo, String> {
    let trimmed = input.trim().trim_matches('"');
    if is_http_url(trimmed) {
        return Err("remote .mview URLs must be downloaded first before inspecting metadata".into());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_file() {
        return Err(format!(".mview file not found: {}", path.display()));
    }
    let node = crate::config::find_node()
        .ok_or("node.exe not found (expected bundled node\\node.exe or on PATH) — required for .mview inspection")?;
    let pipeline_js = find_pipeline_js()
        .ok_or("bundled cgtrader/src/pipeline.js not found next to Fetch3D.exe")?;
    let mview_js = pipeline_js
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("mview.js");
    let js = r#"
const [mviewJs, filePath] = process.argv.slice(2);
const { readMviewFile } = require(mviewJs);
const { parsed } = readMviewFile(filePath);
const se = parsed.byName.get('scene.json');
if (!se) throw new Error('scene.json missing in archive');
const scene = JSON.parse(se.data.toString('utf8'));
const meshes = Array.isArray(scene.meshes) ? scene.meshes : [];
const mats = Array.isArray(scene.materials) ? scene.materials : [];
let verts = 0, tris = 0;
for (const m of meshes) {
  verts += Number(m.vertexCount) || 0;
  for (const s of (Array.isArray(m.subMeshes) ? m.subMeshes : [])) {
    tris += Math.floor((Number(s.indexCount) || 0) / 3);
  }
}
const texNames = new Set();
for (const m of mats) {
  for (const k of ['albedoTex','alphaTex','normalTex','reflectivityTex','glossTex','emissiveTex','extrasTex']) {
    if (m && m[k]) texNames.add(m[k]);
  }
}
const meta = scene.metaData || {};
console.log(JSON.stringify({
  name: meta.title || '',
  author: meta.author || '',
  verts, tris,
  mesh_count: meshes.length,
  material_names: mats.map(m => m && m.name).filter(Boolean),
  tex_count: texNames.size
}));
"#;
    let mut cmd = Command::new(&node);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .arg("-")
        .arg(&mview_js)
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start node for .mview inspect: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(js.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("node stdin write failed: {e}"));
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("failed waiting on node: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            ".mview inspect failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let v: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("invalid .mview metadata JSON: {e}"))?;
    let stem = stem_from_input(trimmed);
    let name = v["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(String::from)
        .unwrap_or(stem.clone());
    let mats: Vec<&str> = v["material_names"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| x.as_str()).collect())
        .unwrap_or_default();
    let description = format!(
        "Marmoset Viewer (.mview) — {} mesh(es), {} material(s): {}",
        v["mesh_count"].as_u64().unwrap_or(0),
        mats.len(),
        if mats.is_empty() {
            "(none)".to_string()
        } else {
            mats.join(", ")
        }
    );
    Ok(ModelInfo {
        uid: format!("mview-{stem}"),
        name,
        author: v["author"].as_str().unwrap_or("").to_string(),
        description,
        face_count: v["tris"].as_u64().unwrap_or(0),
        vertex_count: v["verts"].as_u64().unwrap_or(0),
        animation_count: 0,
        texture_count: v["tex_count"].as_u64().unwrap_or(0),
        thumbnail_url: String::new(),
        osgjs_url: String::new(),
        binz_key: String::new(),
        viewer_urls: Vec::new(),
        source_url: trimmed.to_string(),
    })
}

/// Extract embedded `thumbnail.jpg` bytes directly from a local `.mview` archive.
pub fn extract_mview_thumbnail(input: &str) -> Result<Vec<u8>, String> {
    let trimmed = input.trim().trim_matches('"');
    let path = PathBuf::from(trimmed);
    if !path.is_file() {
        return Err(format!(".mview file not found: {}", path.display()));
    }
    let node = crate::config::find_node()
        .ok_or("node.exe not found (expected bundled node\\node.exe or on PATH)")?;
    let pipeline_js = find_pipeline_js()
        .ok_or("bundled cgtrader/src/pipeline.js not found next to Fetch3D.exe")?;
    let mview_js = pipeline_js
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("mview.js");
    let js = r#"
const [mviewJs, filePath] = process.argv.slice(2);
const { readMviewFile } = require(mviewJs);
const { parsed } = readMviewFile(filePath);
const th = parsed.byName.get('thumbnail.jpg');
if (!th) process.exit(2);
process.stdout.write(th.data);
"#;
    let mut cmd = Command::new(&node);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .arg("-")
        .arg(&mview_js)
        .arg(&path)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot start node for .mview thumbnail: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        if let Err(e) = stdin.write_all(js.as_bytes()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("node stdin write failed: {e}"));
        }
    }
    let output = child
        .wait_with_output()
        .map_err(|e| format!("failed waiting on node: {e}"))?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err("no thumbnail.jpg found inside .mview archive".into());
    }
    Ok(output.stdout)
}

/// Output folder a `.mview` input lands in (uses `name_hint` when known so
/// generic names like `MarmosetViewer.mview` never collide across products).
pub fn out_dir_for_named(cfg: &AppConfig, input: &str, name_hint: Option<&str>) -> PathBuf {
    let stem = name_hint
        .map(|h| safe_dir_name(h, "mview"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| stem_from_input(input));
    PathBuf::from(cfg.output_path.trim()).join(stem)
}

/// Files every requested format produces; `None` when one is missing.
fn wanted_outputs(cfg: &AppConfig) -> Vec<&'static str> {
    let mut wanted = Vec::new();
    if cfg.wants("glb") {
        wanted.push("model.glb");
    }
    if cfg.wants("obj") {
        wanted.push("model.obj");
    }
    if cfg.wants("blend") {
        wanted.push("model.blend");
    }
    if cfg.wants("gltf") {
        wanted.push("model.gltf");
    }
    if cfg.wants("fbx") {
        wanted.push("model.fbx");
    }
    if wanted.is_empty() {
        wanted.push("model.glb");
    }
    wanted
}

pub(crate) fn read_model_info(dir: &Path) -> Option<serde_json::Value> {
    std::fs::read_to_string(dir.join("_source").join("model_info.json"))
        .or_else(|_| std::fs::read_to_string(dir.join("model_info.json")))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

fn looks_valid_model_file(path: &Path, name: &str) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if meta.len() == 0 {
        return false;
    }
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 64];
    let n = f.read(&mut head).unwrap_or(0);
    let head = &head[..n];
    match name {
        "model.glb" => head.starts_with(b"glTF"),
        // Blender 5.x saves zstd-compressed `.blend` files (`28 B5 2F FD`); older ones use `BLENDER` or gzip.
        "model.blend" => {
            head.starts_with(b"BLENDER")
                || head.starts_with(&[0x28, 0xB5, 0x2F, 0xFD])
                || head.starts_with(&[0x1F, 0x8B])
        }
        "model.gltf" => head
            .iter()
            .find(|b| !b.is_ascii_whitespace())
            .is_some_and(|&b| b == b'{'),
        _ => true,
    }
}

fn norm_source_url(url: &str) -> &str {
    url.trim()
        .split(['?', '#'])
        .next()
        .unwrap_or(url.trim())
        .trim_end_matches('/')
}

/// `Some(list)` when the folder already holds valid, non-corrupt outputs for
/// every requested format matching the current source URL and options.
pub fn already_converted(
    dir: &Path,
    cfg: &AppConfig,
    expected_source_url: Option<&str>,
) -> Option<String> {
    if !dir.is_dir() {
        return None;
    }
    if let Some(info) = read_model_info(dir) {
        if let Some(expected) = expected_source_url.map(norm_source_url) {
            if expected.starts_with("http") {
                if let Some(stored) = info
                    .get("source_url")
                    .and_then(|v| v.as_str())
                    .map(norm_source_url)
                    .filter(|s| s.starts_with("http"))
                {
                    if !stored.eq_ignore_ascii_case(expected) {
                        return None;
                    }
                }
            }
        }
        if cfg.include_textures && info.get("include_textures").and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
        if cfg.include_materials && info.get("include_materials").and_then(|v| v.as_bool()) == Some(false) {
            return None;
        }
    }
    let wanted = wanted_outputs(cfg);
    let mut present = Vec::new();
    for file in wanted {
        if !looks_valid_model_file(&dir.join(file), file) {
            return None;
        }
        present.push(file);
    }
    Some(present.join(", "))
}

/// Convert a local `.mview` file or direct `.mview` URL using `convertMview`
/// from the bundled `cgtrader/src/pipeline.js`.
pub fn process_mview(
    agent: &Agent,
    cfg: &AppConfig,
    input: &str,
    log: &mut dyn FnMut(String),
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<String, String> {
    process_mview_named(agent, cfg, input, None, log, progress, cancel)
}

pub fn process_mview_named(
    agent: &Agent,
    cfg: &AppConfig,
    input: &str,
    name_hint: Option<&str>,
    log: &mut dyn FnMut(String),
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<String, String> {
    if cfg.output_path.trim().is_empty() {
        return Err("output_path is empty — set it in Settings".into());
    }
    let node = crate::config::find_node()
        .ok_or("node.exe not found (expected bundled node\\node.exe or on PATH) — required for .mview conversion")?;
    let pipeline_js = find_pipeline_js().ok_or(
        "bundled cgtrader/src/pipeline.js not found next to Fetch3D.exe",
    )?;

    let trimmed = input.trim().trim_matches('"');
    let stem = name_hint
        .map(|h| safe_dir_name(h, "mview"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| stem_from_input(trimmed));
    let out_dir = PathBuf::from(cfg.output_path.trim()).join(&stem);
    if let Some(done) = already_converted(&out_dir, cfg, Some(trimmed)) {
        log(format!("Already downloaded and verified ({done}) — skipping"));
        progress(1.0);
        return Ok(format!("already present: {}", out_dir.display()));
    }
    let created_out_dir = !out_dir.exists();
    std::fs::create_dir_all(&out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let res = process_mview_inner(
        agent,
        cfg,
        trimmed,
        &stem,
        &out_dir,
        &node,
        &pipeline_js,
        log,
        progress,
        cancel,
    );
    if res.is_err() && created_out_dir {
        let out_root = PathBuf::from(cfg.output_path.trim());
        crate::jobs::safe_remove_dir(&out_root, &out_dir, log);
    }
    res
}

#[allow(clippy::too_many_arguments)]
fn process_mview_inner(
    agent: &Agent,
    cfg: &AppConfig,
    trimmed: &str,
    stem: &str,
    out_dir: &Path,
    node: &Path,
    pipeline_js: &Path,
    log: &mut dyn FnMut(String),
    progress: &mut dyn FnMut(f32),
    cancel: &AtomicBool,
) -> Result<String, String> {
    let out_dir = out_dir.to_path_buf();

    let want_glb = cfg.wants("glb");
    let want_obj = cfg.wants("obj");
    let want_blend = cfg.wants("blend") || cfg.wants("fbx") || cfg.wants("gltf");
    // Build .blend through Fetch3D's shared blender::gltf_to_blend so CGTrader gets
    // the same studio lighting, Fog Glow, refraction, and mesh cleanup as Sketchfab.
    let node_needs_glb = want_glb || want_blend;
    let format_arg = match (node_needs_glb, want_obj) {
        (true, true) => "both",
        (true, false) => "glb",
        (false, true) => "obj",
        (false, false) => "mview",
    };

    let js = r#"
const [pipelinePath, mviewPath, outDir, format] = process.argv.slice(2);
const { convertMview } = require(pipelinePath);
const res = convertMview(mviewPath, outDir, { format, log: (m) => console.log(m) });
console.log('MVIEW_RESULT:' + JSON.stringify(res.scene || {}));
"#;

    let mut skip_cache = false;
    let mut scene_meta: Option<serde_json::Value> = None;
    for attempt in 0..2 {
        let mut used_cache: Option<PathBuf> = None;
        let mview_path = if is_http_url(trimmed) {
            progress(0.20);
            let dst = out_dir.join(format!("{stem}.mview"));
            let source_dst = out_dir.join("_source").join(format!("{stem}.mview"));
            // Reuse the Fetch temp cache when valid so Fetch -> Download never downloads twice;
            // if conversion fails on a cached file, evict it and retry fresh automatically.
            let cached = if !skip_cache {
                cache_path_for(trimmed).ok().filter(|p| {
                    p.is_file() && std::fs::metadata(p).map(|m| m.len() > 64).unwrap_or(false)
                })
            } else {
                None
            };
            if let Some(cached_path) = cached {
                log(format!("Reusing cached .mview ({})", cached_path.display()));
                used_cache = Some(cached_path.clone());
                if !dst.is_file() && !source_dst.is_file() {
                    let tmp_dst = dst.with_extension(format!("mview.{}.part", std::process::id()));
                    if std::fs::copy(&cached_path, &tmp_dst).is_ok() {
                        if std::fs::rename(&tmp_dst, &dst).is_err() {
                            let _ = std::fs::remove_file(&tmp_dst);
                        }
                    } else {
                        let _ = std::fs::remove_file(&tmp_dst);
                    }
                }
                progress(0.40);
                if dst.is_file() {
                    dst
                } else if source_dst.is_file() {
                    source_dst
                } else {
                    cached_path
                }
            } else {
                stream_mview(
                    agent,
                    trimmed,
                    &dst,
                    log,
                    &mut |f| progress(0.20 + f * 0.20),
                    cancel,
                )?;
                progress(0.40);
                dst
            }
        } else {
            let p = PathBuf::from(trimmed);
            if !p.is_file() {
                return Err(format!(".mview file not found: {}", p.display()));
            }
            progress(0.40);
            p
        };

        log(format!("Converting .mview -> {format_arg} via bundled converter"));
        progress(0.45);

        let mut cmd = Command::new(node);
        if let Ok(exe) = std::env::current_exe() {
            cmd.env("FETCH3D_EXE", exe);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd
            .arg("-")
            .arg(pipeline_js)
            .arg(&mview_path)
            .arg(&out_dir)
            .arg(format_arg)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start node for .mview: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            if let Err(e) = stdin.write_all(js.as_bytes()) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("node stdin write failed: {e}"));
            }
        }
        let stderr_handle = child.stderr.take().map(|mut err_pipe| {
            std::thread::spawn(move || {
                let mut buf = String::new();
                let _ = err_pipe.read_to_string(&mut buf);
                buf
            })
        });
        let mut stdout_tail = String::new();
        let mut cancelled = false;
        scene_meta = None;
        if let Some(stdout) = child.stdout.take() {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if cancel.load(Ordering::Relaxed) {
                    let _ = child.kill();
                    cancelled = true;
                    break;
                }
                if let Some(json_str) = line.strip_prefix("MVIEW_RESULT:") {
                    if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(json_str) {
                        scene_meta = Some(parsed);
                    }
                } else if !line.trim().is_empty() {
                    let t = line.trim();
                    if t.starts_with("GLB") || t.contains("GLB hazırlanıyor") {
                        progress(0.55);
                    } else if t.starts_with("OBJ") {
                        progress(0.68);
                    }
                    stdout_tail = t.to_string();
                    log(t.to_string());
                }
            }
        }
        let stderr = stderr_handle
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        let status = child
            .wait()
            .map_err(|e| format!("failed waiting on node: {e}"))?;
        if cancelled || cancel.load(Ordering::Relaxed) {
            return Err("cancelled by user".into());
        }
        if status.success() {
            break;
        }
        if attempt == 0 && used_cache.is_some() && is_http_url(trimmed) {
            if let Some(cp) = used_cache {
                let _ = std::fs::remove_file(&cp);
            }
            let _ = std::fs::remove_file(out_dir.join(format!("{stem}.mview")));
            let _ = std::fs::remove_file(out_dir.join("_source").join(format!("{stem}.mview")));
            log("Cached .mview failed — cleared stale cache and downloading a fresh copy".into());
            skip_cache = true;
            continue;
        }
        let detail = if stderr.trim().is_empty() {
            stdout_tail.as_str()
        } else {
            stderr.trim()
        };
        return Err(format!(".mview conversion failed: {detail}"));
    }
    progress(0.72);

    let mut produced = Vec::new();
    let glb_path = out_dir.join("model.glb");
    if want_glb && glb_path.is_file() {
        produced.push("model.glb".to_string());
    }
    if want_obj && out_dir.join("model.obj").is_file() {
        produced.push("model.obj".to_string());
    }

    let has_blender = blender::is_available(&cfg.blender_path);
    if cfg.wants("gltf") && !has_blender && glb_path.is_file() {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled by user".into());
        }
        let gltf = out_dir.join("model.gltf");
        crate::convert::unpack_glb_to_gltf(&glb_path, &gltf, log)?;
        produced.push("model.gltf".into());
        progress(0.92);
    }

    let need_blender = cfg.wants("blend")
        || cfg.wants("fbx")
        || (cfg.wants("gltf") && has_blender);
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
            progress(0.84);
            if cfg.wants("blend") {
                produced.push("model.blend".into());
            }
            if cfg.wants("fbx") {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled by user".into());
                }
                let fbx = out_dir.join("model.fbx");
                blender::blend_export(&cfg.blender_path, &blend_path, &fbx, "fbx", &out_dir, log)?;
                produced.push("model.fbx".into());
                progress(0.90);
            }
            if cfg.wants("gltf") {
                if cancel.load(Ordering::Relaxed) {
                    return Err("cancelled by user".into());
                }
                let gltf = out_dir.join("model.gltf");
                blender::blend_export(&cfg.blender_path, &blend_path, &gltf, "gltf", &out_dir, log)?;
                produced.push("model.gltf".into());
                progress(0.96);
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
    }

    let title = scene_meta
        .as_ref()
        .and_then(|s| s.get("title"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&stem);
    let author = scene_meta
        .as_ref()
        .and_then(|s| s.get("author"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let info_json = json!({
        "name": title,
        "folder": stem,
        "author": author,
        "source": "marmoset-mview",
        "source_url": trimmed,
        "include_textures": cfg.include_textures,
        "include_materials": cfg.include_materials,
        "formats": produced,
        "scene": scene_meta,
    });
    if let Ok(text) = serde_json::to_string_pretty(&info_json) {
        let _ = net::write_atomic(&out_dir.join("model_info.json"), text.as_bytes());
    }
    crate::jobs::tidy_model_dir(&out_dir);

    let summary = format!(
        "{stem} -> {} ({})",
        out_dir.display(),
        if produced.is_empty() {
            "extracted".to_string()
        } else {
            produced.join(", ")
        }
    );
    log(format!("Done: {summary}"));
    progress(1.0);
    Ok(out_dir.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_mview_paths_and_urls() {
        assert!(is_mview(r#"C:\models\character.mview"#));
        assert!(is_mview(r#""C:\models\character.MVIEW""#));
        assert!(is_mview("https://cdn.example.com/scene.mview?sig=abc"));
        assert!(!is_mview("https://sketchfab.com/3d-models/foo-0123456789abcdef0123456789abcdef"));
        assert!(!is_mview(r#"C:\models\character.glb"#));
    }

    #[test]
    fn extracts_safe_stem() {
        assert_eq!(stem_from_input(r#"C:\dir\MaleBase02.mview"#), "MaleBase02");
        assert_eq!(stem_from_input("https://cdn.example.com/hero_01.mview?x=1"), "hero_01");
        assert_eq!(
            stem_from_input("https://cgtfiles.s3.amazonaws.com/uploads/files/2829013/Tory%20in%20White%20Dress-CGT.mview"),
            "Tory in White Dress-CGT"
        );
        assert_eq!(
            stem_from_input("https://cgtfiles.s3.amazonaws.com/uploads/files/5285158/1.mview"),
            "5285158_1"
        );
    }

    #[test]
    fn already_converted_verifies_magic_source_and_options() {
        let dir = std::env::temp_dir().join(format!("fetch3d-smart-skip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("_source")).unwrap();
        let mut cfg = AppConfig::default();
        cfg.formats = vec!["glb".into(), "blend".into()];
        cfg.include_textures = true;
        cfg.include_materials = true;

        std::fs::write(dir.join("model.glb"), b"glTF\x02\x00\x00\x00").unwrap();
        std::fs::write(dir.join("model.blend"), &[0x28, 0xB5, 0x2F, 0xFD, 0, 0]).unwrap();
        std::fs::write(
            dir.join("_source").join("model_info.json"),
            r#"{"source_url":"https://example.com/a.mview","include_textures":true,"include_materials":true}"#,
        )
        .unwrap();

        assert!(already_converted(&dir, &cfg, Some("https://example.com/a.mview?sig=1")).is_some());
        // Different source URL forces rebuild.
        assert!(already_converted(&dir, &cfg, Some("https://example.com/b.mview")).is_none());
        // Enabling textures after a textureless run forces rebuild.
        std::fs::write(
            dir.join("_source").join("model_info.json"),
            r#"{"source_url":"https://example.com/a.mview","include_textures":false}"#,
        )
        .unwrap();
        assert!(already_converted(&dir, &cfg, Some("https://example.com/a.mview")).is_none());
        // Corrupt header forces rebuild.
        std::fs::write(
            dir.join("_source").join("model_info.json"),
            r#"{"source_url":"https://example.com/a.mview","include_textures":true}"#,
        )
        .unwrap();
        std::fs::write(dir.join("model.glb"), b"CORRUPT").unwrap();
        assert!(already_converted(&dir, &cfg, Some("https://example.com/a.mview")).is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
