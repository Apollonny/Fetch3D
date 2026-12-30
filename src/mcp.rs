//! Built-in MCP (Model Context Protocol) JSON-RPC 2.0 server over stdio.
//! Launch with: `Fetch3D.exe --mcp`

use crate::config::{self, AppConfig};
use crate::jobs::{self, Event};
use crate::{net, sketchfab};
use serde_json::{json, Value};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

const PROTOCOL_VERSION: &str = "2024-11-05";

pub fn run_stdio() -> ! {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                let _ = writeln!(out, "{err}");
                let _ = out.flush();
                continue;
            }
        };

        if let Some(resp) = handle_request(&req) {
            let _ = writeln!(out, "{resp}");
            let _ = out.flush();
        }
    }
    std::process::exit(0);
}

pub fn handle_request(req: &Value) -> Option<Value> {
    handle_request_with_enabled(req, AppConfig::load().mcp_enabled)
}

pub fn handle_request_with_enabled(req: &Value, mcp_enabled: bool) -> Option<Value> {
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    let id = req.get("id").cloned();

    // Notifications (no id) require no response.
    if id.is_none() {
        return None;
    }
    let id = id.unwrap_or(Value::Null);
    let params = req.get("params").cloned().unwrap_or(Value::Null);

    let result = match method {
        "initialize" => Ok(json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": { "tools": {} },
            "serverInfo": {
                "name": "fetch3d",
                "version": env!("CARGO_PKG_VERSION")
            },
            "instructions": "Fetch3D lets you search Sketchfab and Fab models, inspect Sketchfab/Fab/CGTrader/.mview metadata, download and convert models to GLB/GLTF/BLEND/FBX/OBJ, export extra formats from already-downloaded folders (with raw sources tucked under _source/), and manage Fetch3D settings. In headless --mcp mode, CGTrader product pages require the Fetch3D GUI window (WebView2); Sketchfab, Fab, direct .mview URLs, local .mview files, and downloaded folders work directly."
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({ "tools": tools_schema() })),
        "tools/call" => {
            if !mcp_enabled {
                Err((-32000, "MCP server is disabled in Fetch3D Settings.".into()))
            } else {
                let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
                let target = args
                    .get("url")
                    .or_else(|| args.get("folder"))
                    .or_else(|| args.get("query"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if target.is_empty() {
                    crate::bridge::push_log(&format!("[MCP] -> {name}"));
                } else {
                    crate::bridge::push_log(&format!("[MCP] -> {name}: {target}"));
                }
                let started = std::time::Instant::now();
                let res = call_tool(name, &args);
                let elapsed_ms = started.elapsed().as_millis();
                if res.get("isError").and_then(|v| v.as_bool()) == Some(true) {
                    let detail = res
                        .get("content")
                        .and_then(|c| c.as_array())
                        .and_then(|a| a.first())
                        .and_then(|item| item.get("text"))
                        .and_then(|t| t.as_str())
                        .and_then(|s| s.lines().next())
                        .unwrap_or("error");
                    crate::bridge::push_log(&format!("[MCP] <- {name} ERROR ({elapsed_ms}ms): {detail}"));
                } else {
                    crate::bridge::push_log(&format!("[MCP] <- {name} OK ({elapsed_ms}ms)"));
                }
                Ok(res)
            }
        }
        _ => Err((-32601, format!("Method not found: {method}"))),
    };

    Some(match result {
        Ok(res) => json!({ "jsonrpc": "2.0", "id": id, "result": res }),
        Err((code, msg)) => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": msg }
        }),
    })
}

/// Return PIDs of all running `Fetch3D.exe --mcp` processes (sorted).
pub fn find_running_mcp_pids() -> Vec<u32> {
    let mut cmd = std::process::Command::new("powershell");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let Ok(out) = cmd
        .args([
            "-NoProfile",
            "-Command",
            "Get-CimInstance Win32_Process -Filter \"Name='Fetch3D.exe' OR Name='fetch3d.exe'\" | Where-Object { $_.CommandLine -match '--mcp' } | Select-Object -ExpandProperty ProcessId",
        ])
        .output()
    else {
        return Vec::new();
    };
    let mut pids: Vec<u32> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect();
    pids.sort();
    pids.dedup();
    pids
}

fn tools_schema() -> Value {
    let override_props = json!({
        "output_path": { "type": "string", "description": "Directory to save downloaded models." },
        "formats": {
            "type": "array",
            "items": { "type": "string", "enum": ["blend", "gltf", "glb", "obj", "fbx"] },
            "description": "Output formats to export."
        },
        "include_textures": { "type": "boolean" },
        "include_animations": { "type": "boolean" },
        "include_materials": { "type": "boolean" },
        "unscramble_textures": { "type": "boolean" }
    });

    let mut download_props = override_props.as_object().cloned().unwrap_or_default();
    download_props.insert(
        "url".into(),
        json!({ "type": "string", "description": "Sketchfab model URL (or 32-hex UID), CGTrader URL, or local/direct .mview path/URL." }),
    );

    let mut batch_props = override_props.as_object().cloned().unwrap_or_default();
    batch_props.insert(
        "urls".into(),
        json!({
            "type": "array",
            "items": { "type": "string" },
            "description": "List of Sketchfab or CGTrader URLs to download."
        }),
    );

    let mut set_cfg_props = override_props.as_object().cloned().unwrap_or_default();
    set_cfg_props.insert(
        "blender_path".into(),
        json!({ "type": "string", "description": "Path to blender.exe." }),
    );

    json!([
        {
            "name": "list_categories",
            "description": "List valid Sketchfab category slugs and display names for use with search_sketchfab.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "compare_models",
            "description": "Compare two or more Sketchfab URLs/UIDs, CGTrader URLs, .mview files/URLs, and/or downloaded model folders side by side (triangles/faces, vertices, animations, textures, rig).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "urls": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Sketchfab URLs/32-hex UIDs, CGTrader URLs, or .mview files/URLs to compare."
                    },
                    "folders": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Downloaded model folder paths to compare."
                    }
                }
            }
        },
        {
            "name": "browse_models_grid",
            "description": "Search Sketchfab and return a single numbered visual contact-sheet image alongside matching metadata so you can browse and compare up to 12 models in one call.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search keywords (e.g. 'rigged knight', 'animated dragon')." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 12, "description": "Number of models to show in the grid (default 6, max 12)." },
                    "sort_by": {
                        "type": "string",
                        "enum": ["likes", "views", "recent", "relevance"],
                        "description": "Sort order (default 'likes')."
                    },
                    "category": { "type": "string", "description": "Optional Sketchfab category slug." },
                    "animated": { "type": "boolean", "description": "Only return animated models." },
                    "staffpicked": { "type": "boolean", "description": "Only return staff-picked models." },
                    "min_face_count": { "type": "integer", "minimum": 0 },
                    "max_face_count": { "type": "integer", "minimum": 1 },
                    "pbr_type": { "type": "string", "enum": ["metalness", "specular"] },
                    "cursor": { "type": "string", "description": "Pagination cursor from a previous call." }
                },
                "required": ["query"]
            }
        },
        {
            "name": "search_sketchfab",
            "description": "Search Sketchfab 3D models with keyword, sorting, category, polygon budget, animation, PBR, and pagination filters.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search keywords (e.g. 'low poly sword', 'cyberpunk car')." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Max results per page (default 10)." },
                    "sort_by": {
                        "type": "string",
                        "enum": ["likes", "views", "recent", "relevance"],
                        "description": "Sort order (default 'likes')."
                    },
                    "category": { "type": "string", "description": "Optional Sketchfab category slug (e.g. 'characters-creatures', 'cars-vehicles', 'weapons-military')." },
                    "animated": { "type": "boolean", "description": "Only return animated models." },
                    "staffpicked": { "type": "boolean", "description": "Only return staff-picked models." },
                    "min_face_count": { "type": "integer", "minimum": 0, "description": "Minimum polygon/face count." },
                    "max_face_count": { "type": "integer", "minimum": 1, "description": "Maximum polygon/face count." },
                    "pbr_type": {
                        "type": "string",
                        "enum": ["metalness", "specular"],
                        "description": "Optional PBR workflow filter."
                    },
                    "cursor": { "type": "string", "description": "Optional pagination cursor returned by previous search." },
                    "include_images": { "type": "boolean", "description": "If true, also attaches thumbnail images as MCP image blocks (up to 6 results) so the AI can visually inspect them." }
                },
                "required": ["query"]
            }
        },
        {
            "name": "search_fab",
            "description": "Search Fab (fab.com) 3D listings with keyword, limit, and pagination cursor.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search keywords (e.g. 'paladin', 'wooden crate')." },
                    "only_3d_preview": { "type": "boolean", "description": "Verify each listing via /i/listings/{uid} and only return ones with a 3D WebGL2 preview." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 24, "description": "Max results per page (default 10)." },
                    "cursor": { "type": "string", "description": "Optional pagination cursor returned by previous search." }
                },
                "required": ["query"]
            }
        },
        {
            "name": "preview_model_image",
            "description": "Return a model's preview image as an MCP image content block so the AI can visually inspect it. Accepts a Sketchfab URL/UID, CGTrader URL, local/direct .mview file, or downloaded model folder (thumbnail.png or thumbnail.jpg).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Sketchfab URL/32-hex UID, CGTrader URL, or .mview file/URL." },
                    "folder": { "type": "string", "description": "Path to a downloaded model folder containing thumbnail.png or thumbnail.jpg." },
                    "max_size": { "type": "integer", "minimum": 128, "maximum": 1280, "description": "Max image dimension in pixels (default 768)." }
                }
            }
        },
        {
            "name": "fetch_model_info",
            "description": "Fetch full metadata (name, author, description, polygons, vertices, animations, textures, thumbnail, viewer/embed URL) for a Sketchfab model, CGTrader URL, or local/direct .mview file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Sketchfab URL/32-hex UID, CGTrader URL, or .mview file/URL." }
                },
                "required": ["url"]
            }
        },
        {
            "name": "download_model",
            "description": "Download, unscramble textures, and convert a Sketchfab or CGTrader model with optional per-call format/path/option overrides.",
            "inputSchema": {
                "type": "object",
                "properties": download_props,
                "required": ["url"]
            }
        },
        {
            "name": "batch_download",
            "description": "Download multiple Sketchfab/CGTrader models sequentially with optional format/path/option overrides.",
            "inputSchema": {
                "type": "object",
                "properties": batch_props,
                "required": ["urls"]
            }
        },
        {
            "name": "get_config",
            "description": "Read the current Fetch3D configuration and detected tool paths.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "set_config",
            "description": "Update and save Fetch3D configuration (output_path, blender_path, formats, include_textures, include_animations, include_materials, unscramble_textures).",
            "inputSchema": {
                "type": "object",
                "properties": set_cfg_props
            }
        },
        {
            "name": "list_downloaded_models",
            "description": "List downloaded model folders inside output_path with source, exported formats/files, and metadata.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "output_path": { "type": "string", "description": "Optional directory to scan (defaults to configured output_path)." },
                    "source": {
                        "type": "string",
                        "enum": ["all", "sketchfab", "cgtrader", "fab", "mview"],
                        "description": "Optional source filter (default 'all')."
                    }
                }
            }
        },
        {
            "name": "get_downloaded_model",
            "description": "Inspect one downloaded model folder: full model_info.json, texture_info.json (from _source/ or legacy root), source, and exported file sizes.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to a downloaded model folder." }
                },
                "required": ["folder"]
            }
        },
        {
            "name": "detect_tools",
            "description": "Auto-detect blender.exe, osgconv.exe, and default output directory.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "get_model_files",
            "description": "Return categorized absolute paths (blend, gltf, bin, glb, fbx, obj, mtl, thumbnail png/jpg, source_dir, source_mview, textures) for a downloaded model folder.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to a downloaded model folder." }
                },
                "required": ["folder"]
            }
        },
        {
            "name": "export_model_format",
            "description": "Convert an already-downloaded model folder (model.gltf / model.blend) into extra formats without re-downloading.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to a downloaded model folder containing model.gltf or model.blend." },
                    "formats": {
                        "type": "array",
                        "items": { "type": "string", "enum": ["glb", "blend", "obj", "fbx"] },
                        "description": "Target export formats."
                    }
                },
                "required": ["folder", "formats"]
            }
        },
        {
            "name": "open_folder",
            "description": "Open a folder in Windows Explorer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path to open (defaults to configured output_path)." }
                }
            }
        },
        {
            "name": "inspect_model",
            "description": "Analyze and validate a downloaded model folder (model.gltf or model.glb): source, triangles, vertices, material count, texture dimensions, bounding box, scale, rig/skins, animations, and validation warnings.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Path to a downloaded model folder containing model.gltf or model.glb." }
                },
                "required": ["folder"]
            }
        },
        {
            "name": "delete_downloaded_model",
            "description": "Delete a downloaded model folder (strictly restricted to subfolders inside the configured output_path).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Subfolder inside output_path to delete." }
                },
                "required": ["folder"]
            }
        }
    ])
}

fn ok_json(v: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default() }],
        "isError": false
    })
}

fn err_text(msg: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg.into() }],
        "isError": true
    })
}

fn apply_overrides(cfg: &mut AppConfig, args: &Value) {
    if let Some(s) = args.get("output_path").and_then(|v| v.as_str()) {
        if !s.trim().is_empty() {
            cfg.output_path = s.trim().to_string();
        }
    }
    if let Some(s) = args.get("blender_path").and_then(|v| v.as_str()) {
        cfg.blender_path = s.trim().to_string();
    }
    if let Some(arr) = args.get("formats").and_then(|v| v.as_array()) {
        let valid: Vec<String> = arr
            .iter()
            .filter_map(|v| v.as_str())
            .map(|s| s.trim().to_lowercase())
            .filter(|s| matches!(s.as_str(), "blend" | "gltf" | "glb" | "obj" | "fbx"))
            .collect();
        if !valid.is_empty() {
            cfg.formats = valid;
        }
    }
    if let Some(b) = args.get("include_textures").and_then(|v| v.as_bool()) {
        cfg.include_textures = b;
    }
    if let Some(b) = args.get("include_animations").and_then(|v| v.as_bool()) {
        cfg.include_animations = b;
    }
    if let Some(b) = args.get("include_materials").and_then(|v| v.as_bool()) {
        cfg.include_materials = b;
    }
    if let Some(b) = args.get("unscramble_textures").and_then(|v| v.as_bool()) {
        cfg.unscramble_textures = b;
    }
}

fn call_tool(name: &str, args: &Value) -> Value {
    match name {
        "list_categories" => {
            let agent = net::agent();
            let reply = match net::get(
                &agent,
                "https://api.sketchfab.com/v3/categories",
                &[("Accept", "application/json")],
            ) {
                Ok(r) => r,
                Err(e) => return err_text(format!("categories request failed: {e}")),
            };
            if !reply.ok() {
                return err_text(format!("Sketchfab categories returned HTTP {}", reply.status));
            }
            let parsed: Value = match serde_json::from_slice(&reply.body) {
                Ok(v) => v,
                Err(e) => return err_text(format!("invalid categories JSON: {e}")),
            };
            let cats: Vec<Value> = parsed
                .get("results")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|c| {
                            json!({
                                "slug": c.get("slug").and_then(|v| v.as_str()).unwrap_or(""),
                                "name": c.get("name").and_then(|v| v.as_str()).unwrap_or("")
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            ok_json(json!({ "count": cats.len(), "categories": cats }))
        }
        "compare_models" => {
            let mut entries: Vec<Value> = Vec::new();
            let mut errors: Vec<String> = Vec::new();
            if let Some(urls) = args.get("urls").and_then(|v| v.as_array()) {
                let agent = net::agent();
                for u in urls.iter().filter_map(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                    if crate::mview::is_mview(u) {
                        match crate::mview::inspect_mview_info(u) {
                            Ok(info) => entries.push(json!({
                                "source": "mview",
                                "ref": u,
                                "name": info.name,
                                "author": info.author,
                                "faces": info.face_count,
                                "vertices": info.vertex_count,
                                "animations": 0,
                                "textures": info.texture_count,
                                "has_rig": Value::Null
                            })),
                            Err(e) => errors.push(format!("{u}: {e}")),
                        }
                        continue;
                    }
                    if crate::fab::is_fab_url(u) {
                        let mut log = |_m: String| {};
                        match crate::fab::fetch_model_info(&agent, u, &mut log) {
                            Ok(info) => entries.push(json!({
                                "source": "fab",
                                "ref": u,
                                "name": info.name,
                                "author": info.author,
                                "faces": info.face_count,
                                "vertices": info.vertex_count,
                                "animations": info.animation_count,
                                "textures": info.texture_count,
                                "has_rig": Value::Null
                            })),
                            Err(e) => errors.push(format!("{u}: {e}")),
                        }
                        continue;
                    }
                    if crate::cgtrader::is_cgtrader_url(u) {
                        let mut log = |_m: String| {};
                        match jobs::resolve_cgtrader_product(&agent, u, &mut log) {
                            Ok((product, _)) => {
                                let info = jobs::model_info_from_cgtrader(&product, u);
                                entries.push(json!({
                                    "source": "cgtrader",
                                    "ref": u,
                                    "name": info.name,
                                    "author": info.author,
                                    "faces": info.face_count,
                                    "vertices": info.vertex_count,
                                    "animations": 0,
                                    "textures": info.texture_count,
                                    "mview_count": product.mview_urls.len(),
                                    "has_rig": Value::Null
                                }));
                            }
                            Err(e) => errors.push(format!("{u}: {e}")),
                        }
                        continue;
                    }
                    let mut log = |_m: String| {};
                    match sketchfab::fetch_model_info(&agent, u, &mut log) {
                        Ok(info) => entries.push(json!({
                            "source": "sketchfab",
                            "ref": u,
                            "name": info.name,
                            "author": info.author,
                            "faces": info.face_count,
                            "vertices": info.vertex_count,
                            "animations": info.animation_count,
                            "textures": info.texture_count,
                            "has_rig": Value::Null
                        })),
                        Err(e) => errors.push(format!("{u}: {e}")),
                    }
                }
            }
            if let Some(folders) = args.get("folders").and_then(|v| v.as_array()) {
                for f in folders.iter().filter_map(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) {
                    match inspect_model_folder(Path::new(f)) {
                        Ok(r) => {
                            let name = Path::new(f)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| f.to_string());
                            entries.push(json!({
                                "source": "local",
                                "ref": f,
                                "name": name,
                                "faces": r["geometry"]["triangles"],
                                "vertices": r["geometry"]["vertices"],
                                "materials": r["geometry"]["material_count"],
                                "animations": r["rig_and_animation"]["animation_count"],
                                "textures": r["textures"]["count"],
                                "has_rig": r["rig_and_animation"]["has_rig"],
                                "valid": r["valid"]
                            }));
                        }
                        Err(e) => errors.push(format!("{f}: {e}")),
                    }
                }
            }
            if entries.is_empty() {
                return err_text("provide at least one valid URL in 'urls' or folder in 'folders'");
            }
            let lowest_faces = entries
                .iter()
                .min_by_key(|e| e["faces"].as_u64().unwrap_or(u64::MAX))
                .and_then(|e| e["name"].as_str());
            let most_animations = entries
                .iter()
                .max_by_key(|e| e["animations"].as_u64().unwrap_or(0))
                .and_then(|e| e["name"].as_str());
            let most_textures = entries
                .iter()
                .max_by_key(|e| e["textures"].as_u64().unwrap_or(0))
                .and_then(|e| e["name"].as_str());
            ok_json(json!({
                "count": entries.len(),
                "summary": {
                    "lowest_faces": lowest_faces,
                    "most_animations": most_animations,
                    "most_textures": most_textures
                },
                "models": entries,
                "errors": errors
            }))
        }
        "browse_models_grid" => {
            let Some(query) = args.get("query").and_then(|v| v.as_str()).map(str::trim) else {
                return err_text("missing required argument: query");
            };
            if query.is_empty() {
                return err_text("query cannot be empty");
            }
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(6)
                .clamp(1, 12);
            let url = build_search_url(query, limit, args);
            let agent = net::agent();
            let reply = match net::get(&agent, &url, &[("Accept", "application/json")]) {
                Ok(r) => r,
                Err(e) => return err_text(format!("search failed: {e}")),
            };
            if !reply.ok() {
                return err_text(format!("Sketchfab search returned HTTP {}", reply.status));
            }
            let parsed: Value = match serde_json::from_slice(&reply.body) {
                Ok(v) => v,
                Err(e) => return err_text(format!("invalid search JSON: {e}")),
            };
            let next_cursor = parsed
                .get("cursors")
                .and_then(|c| c.get("next"))
                .and_then(|v| v.as_str())
                .map(String::from);
            let mut items = Vec::new();
            let mut thumb_urls = Vec::new();
            if let Some(arr) = parsed.get("results").and_then(|v| v.as_array()) {
                for (i, r) in arr.iter().take(limit as usize).enumerate() {
                    let uid = r.get("uid").and_then(|v| v.as_str()).unwrap_or("");
                    let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let author = r
                        .get("user")
                        .and_then(|u| u.get("displayName"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let viewer_url = r
                        .get("viewerUrl")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.contains("/none-"))
                        .map(String::from)
                        .unwrap_or_else(|| format!("https://sketchfab.com/models/{uid}"));
                    let thumb = r
                        .get("thumbnails")
                        .and_then(|t| t.get("images"))
                        .and_then(|a| a.as_array())
                        .and_then(|imgs| {
                            imgs.iter()
                                .min_by_key(|im| {
                                    im.get("width")
                                        .and_then(|w| w.as_u64())
                                        .unwrap_or(0)
                                        .abs_diff(480)
                                })
                                .and_then(|im| im.get("url").and_then(|u| u.as_str()))
                        })
                        .unwrap_or("")
                        .to_string();
                    thumb_urls.push(thumb);
                    items.push(json!({
                        "index": i + 1,
                        "uid": uid,
                        "name": name,
                        "author": author,
                        "url": viewer_url,
                        "face_count": r.get("faceCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "vertex_count": r.get("vertexCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "animation_count": r.get("animationCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "like_count": r.get("likeCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "view_count": r.get("viewCount").and_then(|v| v.as_u64()).unwrap_or(0),
                    }));
                }
            }
            if items.is_empty() {
                return ok_json(json!({ "query": query, "count": 0, "results": [], "next_cursor": next_cursor }));
            }

            let tiles: Vec<(usize, Option<image::DynamicImage>)> = {
                let slots: std::sync::Mutex<Vec<Option<image::DynamicImage>>> =
                    std::sync::Mutex::new(vec![None; thumb_urls.len()]);
                let next_idx = std::sync::atomic::AtomicUsize::new(0);
                let workers = thumb_urls.len().min(4);
                std::thread::scope(|s| {
                    for _ in 0..workers {
                        s.spawn(|| loop {
                            let idx = next_idx.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if idx >= thumb_urls.len() {
                                break;
                            }
                            let u = &thumb_urls[idx];
                            if u.is_empty() {
                                continue;
                            }
                            if let Ok(r) = net::get(&agent, u, &[("Accept", "image/*")]) {
                                if r.ok() && !r.body.is_empty() {
                                    if let Ok(img) = image::load_from_memory(&r.body) {
                                        if let Ok(mut guard) = slots.lock() {
                                            guard[idx] = Some(img);
                                        }
                                    }
                                }
                            }
                        });
                    }
                });
                slots
                    .into_inner()
                    .unwrap_or_else(|e| e.into_inner())
                    .into_iter()
                    .enumerate()
                    .map(|(i, img)| (i + 1, img))
                    .collect()
            };
            let loaded = tiles.iter().filter(|(_, img)| img.is_some()).count();
            let (b64, mime) = match build_contact_sheet(&tiles) {
                Ok(pair) => pair,
                Err(e) => return err_text(format!("contact sheet failed: {e}")),
            };
            let summary = serde_json::to_string_pretty(&json!({
                "query": query,
                "count": items.len(),
                "loaded_thumbnails": loaded,
                "next_cursor": next_cursor,
                "results": items,
            }))
            .unwrap_or_default();
            json!({
                "isError": false,
                "content": [
                    { "type": "text", "text": summary },
                    { "type": "image", "data": b64, "mimeType": mime }
                ]
            })
        }
        "search_sketchfab" => {
            let Some(query) = args.get("query").and_then(|v| v.as_str()).map(str::trim) else {
                return err_text("missing required argument: query");
            };
            if query.is_empty() {
                return err_text("query cannot be empty");
            }
            let limit = args
                .get("limit")
                .and_then(|v| v.as_u64())
                .unwrap_or(10)
                .clamp(1, 24);
            let url = build_search_url(query, limit, args);
            let agent = net::agent();
            let reply = match net::get(&agent, &url, &[("Accept", "application/json")]) {
                Ok(r) => r,
                Err(e) => return err_text(format!("search failed: {e}")),
            };
            if !reply.ok() {
                return err_text(format!("Sketchfab search returned HTTP {}", reply.status));
            }
            let parsed: Value = match serde_json::from_slice(&reply.body) {
                Ok(v) => v,
                Err(e) => return err_text(format!("invalid search JSON: {e}")),
            };
            let next_cursor = parsed
                .get("cursors")
                .and_then(|c| c.get("next"))
                .and_then(|v| v.as_str())
                .map(String::from);
            let mut items = Vec::new();
            if let Some(arr) = parsed.get("results").and_then(|v| v.as_array()) {
                for r in arr.iter().take(limit as usize) {
                    let uid = r.get("uid").and_then(|v| v.as_str()).unwrap_or("");
                    let name = r.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let author = r
                        .get("user")
                        .and_then(|u| u.get("displayName"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("");
                    let viewer_url = r
                        .get("viewerUrl")
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.contains("/none-"))
                        .map(String::from)
                        .unwrap_or_else(|| format!("https://sketchfab.com/models/{uid}"));
                    let thumb = r
                        .get("thumbnails")
                        .and_then(|t| t.get("images"))
                        .and_then(|a| a.as_array())
                        .and_then(|imgs| {
                            imgs.iter()
                                .min_by_key(|im| {
                                    im.get("width")
                                        .and_then(|w| w.as_u64())
                                        .unwrap_or(0)
                                        .abs_diff(720)
                                })
                                .and_then(|im| im.get("url").and_then(|u| u.as_str()))
                        })
                        .unwrap_or("");
                    let categories: Vec<&str> = r
                        .get("categories")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|c| c.get("slug").and_then(|s| s.as_str()))
                                .collect()
                        })
                        .unwrap_or_default();
                    let tags: Vec<&str> = r
                        .get("tags")
                        .and_then(|v| v.as_array())
                        .map(|a| {
                            a.iter()
                                .filter_map(|t| t.get("name").and_then(|s| s.as_str()))
                                .take(8)
                                .collect()
                        })
                        .unwrap_or_default();
                    items.push(json!({
                        "uid": uid,
                        "name": name,
                        "author": author,
                        "url": viewer_url,
                        "embed_url": format!("https://sketchfab.com/models/{uid}/embed?autostart=1&ui_theme=dark"),
                        "face_count": r.get("faceCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "vertex_count": r.get("vertexCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "animation_count": r.get("animationCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "like_count": r.get("likeCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "view_count": r.get("viewCount").and_then(|v| v.as_u64()).unwrap_or(0),
                        "license": r.get("license").and_then(|l| l.get("label")).and_then(|v| v.as_str()),
                        "categories": categories,
                        "tags": tags,
                        "published_at": r.get("publishedAt").and_then(|v| v.as_str()),
                        "thumbnail_url": thumb
                    }));
                }
            }
            let summary = json!({
                "query": query,
                "count": items.len(),
                "next_cursor": next_cursor,
                "results": items
            });
            if args.get("include_images").and_then(|v| v.as_bool()) == Some(true) {
                let mut content = vec![json!({
                    "type": "text",
                    "text": serde_json::to_string_pretty(&summary).unwrap_or_default()
                })];
                for item in items.iter().take(6) {
                    if let Some(turl) = item.get("thumbnail_url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                        if let Ok((b64, mime)) = fetch_image_base64(&agent, turl, 512) {
                            content.push(json!({
                                "type": "text",
                                "text": format!(
                                    "{} (uid: {}, faces: {})",
                                    item.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                                    item.get("uid").and_then(|v| v.as_str()).unwrap_or(""),
                                    item.get("face_count").and_then(|v| v.as_u64()).unwrap_or(0)
                                )
                            }));
                            content.push(json!({
                                "type": "image",
                                "data": b64,
                                "mimeType": mime
                            }));
                        }
                    }
                }
                json!({ "content": content, "isError": false })
            } else {
                ok_json(summary)
            }
        }
        "search_fab" => {
            let Some(query) = args.get("query").and_then(|v| v.as_str()).map(str::trim) else {
                return err_text("missing required argument: query");
            };
            if query.is_empty() {
                return err_text("query cannot be empty");
            }
            let only_3d = args.get("only_3d_preview").and_then(|v| v.as_bool()).unwrap_or(false);
            let limit = args.get("limit").and_then(|v| v.as_u64()).unwrap_or(10).clamp(1, 24) as usize;
            let cursor = args
                .get("cursor")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let agent = net::agent();
            match crate::fab::search_fab_filtered(&agent, query, only_3d, false, None, limit, cursor) {
                Ok(v) => ok_json(v),
                Err(e) => err_text(e),
            }
        }
        "preview_model_image" => {
            let max_size = args
                .get("max_size")
                .and_then(|v| v.as_u64())
                .unwrap_or(768)
                .clamp(128, 1280) as u32;
            if let Some(folder) = args
                .get("folder")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                let path = Path::new(folder);
                let thumb_png = path.join("thumbnail.png");
                let thumb_jpg = path.join("thumbnail.jpg");
                let src = if thumb_png.is_file() {
                    Some(thumb_png)
                } else if thumb_jpg.is_file() {
                    Some(thumb_jpg)
                } else {
                    std::fs::read_dir(path.join("textures"))
                        .ok()
                        .and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.is_file()))
                };
                let Some(img_path) = src else {
                    return err_text(format!("no thumbnail or texture image found in {folder}"));
                };
                let bytes = match std::fs::read(&img_path) {
                    Ok(b) => b,
                    Err(e) => return err_text(format!("cannot read {}: {e}", img_path.display())),
                };
                match encode_image_base64(&bytes, max_size) {
                    Ok((b64, mime)) => json!({
                        "content": [
                            { "type": "text", "text": format!("Preview from {}", img_path.display()) },
                            { "type": "image", "data": b64, "mimeType": mime }
                        ],
                        "isError": false
                    }),
                    Err(e) => err_text(e),
                }
            } else if let Some(url) = args
                .get("url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                if crate::mview::is_mview(url) {
                    return match crate::mview::extract_mview_thumbnail(url)
                        .and_then(|bytes| encode_image_base64(&bytes, max_size))
                    {
                        Ok((b64, mime)) => json!({
                            "content": [
                                { "type": "text", "text": format!("Preview from .mview: {url}") },
                                { "type": "image", "data": b64, "mimeType": mime }
                            ],
                            "isError": false
                        }),
                        Err(e) => err_text(e),
                    };
                }
                if crate::fab::is_fab_url(url) {
                    let agent = net::agent();
                    let mut log = |_m: String| {};
                    let info = match crate::fab::fetch_model_info(&agent, url, &mut log) {
                        Ok(i) => i,
                        Err(e) => return err_text(e),
                    };
                    if info.thumbnail_url.is_empty() {
                        return err_text("Fab listing has no preview image");
                    }
                    return match fetch_image_base64(&agent, &info.thumbnail_url, max_size) {
                        Ok((b64, mime)) => json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": format!("{} by {} ({} tex set(s), {} anim(s))", info.name, info.author, info.texture_count, info.animation_count)
                                },
                                { "type": "image", "data": b64, "mimeType": mime }
                            ],
                            "isError": false
                        }),
                        Err(e) => err_text(e),
                    };
                }
                if crate::cgtrader::is_cgtrader_url(url) {
                    let agent = net::agent();
                    let mut log = |_m: String| {};
                    let (product, _) = match jobs::resolve_cgtrader_product(&agent, url, &mut log) {
                        Ok(pair) => pair,
                        Err(e) => return err_text(e),
                    };
                    let info = jobs::model_info_from_cgtrader(&product, url);
                    if info.thumbnail_url.is_empty() {
                        return err_text("CGTrader page has no preview image");
                    }
                    return match fetch_image_base64(&agent, &info.thumbnail_url, max_size) {
                        Ok((b64, mime)) => json!({
                            "content": [
                                {
                                    "type": "text",
                                    "text": format!(
                                        "{} by {} ({} polys, {} verts, {} viewer archive(s))",
                                        info.name, info.author, info.face_count, info.vertex_count, product.mview_urls.len()
                                    )
                                },
                                { "type": "image", "data": b64, "mimeType": mime }
                            ],
                            "isError": false
                        }),
                        Err(e) => err_text(e),
                    };
                }
                let agent = net::agent();
                let mut logs = Vec::new();
                let mut log = |m: String| logs.push(m);
                let info = match sketchfab::fetch_model_info(&agent, url, &mut log) {
                    Ok(i) => i,
                    Err(e) => return err_text(e),
                };
                if info.thumbnail_url.is_empty() {
                    return err_text("model has no thumbnail_url");
                }
                match fetch_image_base64(&agent, &info.thumbnail_url, max_size) {
                    Ok((b64, mime)) => json!({
                        "content": [
                            {
                                "type": "text",
                                "text": format!(
                                    "{} by {} ({} faces, {} verts, {} anims, {} textures)",
                                    info.name, info.author, info.face_count, info.vertex_count, info.animation_count, info.texture_count
                                )
                            },
                            { "type": "image", "data": b64, "mimeType": mime }
                        ],
                        "isError": false
                    }),
                    Err(e) => err_text(e),
                }
            } else {
                err_text("provide either 'url' or 'folder'")
            }
        }
        "fetch_model_info" => {
            let Some(url) = args.get("url").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: url");
            };
            if crate::mview::is_mview(url) {
                return match crate::mview::inspect_mview_info(url) {
                    Ok(info) => ok_json(json!({ "info": info, "source": "marmoset-mview" })),
                    Err(e) => err_text(e),
                };
            }
            if crate::fab::is_fab_url(url) {
                let agent = net::agent();
                let mut logs = Vec::new();
                let mut log = |m: String| logs.push(m);
                return match crate::fab::fetch_model_info(&agent, url, &mut log) {
                    Ok(info) => ok_json(json!({
                        "info": info,
                        "source": "fab",
                        "embed_url": info.osgjs_url,
                        "logs": logs
                    })),
                    Err(e) => err_text(e),
                };
            }
            if crate::cgtrader::is_cgtrader_url(url) {
                let agent = net::agent();
                let mut logs = Vec::new();
                let mut log = |m: String| logs.push(m);
                return match jobs::resolve_cgtrader_product(&agent, url, &mut log) {
                    Ok((product, _)) => {
                        let info = jobs::model_info_from_cgtrader(&product, url);
                        ok_json(json!({
                            "info": info,
                            "source": "cgtrader",
                            "mview_urls": product.mview_urls,
                            "logs": logs
                        }))
                    }
                    Err(e) => err_text(e),
                };
            }
            let agent = net::agent();
            let mut logs = Vec::new();
            let mut log = |m: String| logs.push(m);
            match sketchfab::fetch_model_info(&agent, url, &mut log) {
                Ok(info) => ok_json(json!({
                    "info": info,
                    "embed_url": format!("https://sketchfab.com/models/{}/embed?autostart=1&ui_theme=dark", info.uid),
                    "logs": logs
                })),
                Err(e) => err_text(e),
            }
        }
        "download_model" => {
            let Some(url) = args.get("url").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: url");
            };
            let mut cfg = AppConfig::load();
            apply_overrides(&mut cfg, args);
            let agent = net::agent();
            let cancel = Arc::new(AtomicBool::new(false));
            let mut logs = Vec::new();
            let mut emit = |ev: Event| {
                if let Event::Log(line) = ev {
                    crate::bridge::push_log(&format!("[MCP] {line}"));
                    logs.push(line);
                }
            };
            match jobs::process_url(&agent, &cfg, url, &mut emit, &cancel) {
                Ok(summary) => ok_json(json!({
                    "ok": true,
                    "source": url_source(url),
                    "folder": jobs::extract_done_folder(&summary),
                    "summary": summary,
                    "output_path": cfg.output_path,
                    "formats": cfg.formats,
                    "logs": logs
                })),
                Err(e) => err_text(format!("{e}\nLogs:\n{}", logs.join("\n"))),
            }
        }
        "batch_download" => {
            let Some(arr) = args.get("urls").and_then(|v| v.as_array()) else {
                return err_text("missing required argument: urls");
            };
            let urls: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if urls.is_empty() {
                return err_text("urls list is empty");
            }
            let mut cfg = AppConfig::load();
            apply_overrides(&mut cfg, args);
            let agent = net::agent();
            let cancel = Arc::new(AtomicBool::new(false));
            let mut items = Vec::new();
            let mut ok_count = 0usize;
            let mut fail_count = 0usize;
            for url in &urls {
                let mut emit = |_ev: Event| {};
                match jobs::process_url(&agent, &cfg, url, &mut emit, &cancel) {
                    Ok(summary) => {
                        ok_count += 1;
                        items.push(json!({
                            "url": url,
                            "ok": true,
                            "source": url_source(url),
                            "folder": jobs::extract_done_folder(&summary),
                            "summary": summary
                        }));
                    }
                    Err(error) => {
                        fail_count += 1;
                        items.push(json!({ "url": url, "ok": false, "error": error }));
                    }
                }
            }
            ok_json(json!({
                "ok_count": ok_count,
                "fail_count": fail_count,
                "items": items
            }))
        }
        "get_config" => {
            let cfg = AppConfig::load();
            ok_json(json!({
                "config": cfg,
                "detected": {
                    "blender": config::detect_blender(),
                    "osgconv": config::detect_osgconv(),
                    "default_output_dir": config::default_output_dir().to_string_lossy()
                }
            }))
        }
        "set_config" => {
            let mut cfg = AppConfig::load();
            apply_overrides(&mut cfg, args);
            match cfg.save() {
                Ok(()) => ok_json(json!({ "saved": true, "config": cfg })),
                Err(e) => err_text(format!("save failed: {e}")),
            }
        }
        "list_downloaded_models" => {
            let cfg = AppConfig::load();
            let root = args
                .get("output_path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from(&cfg.output_path));
            let source_filter = args
                .get("source")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_else(|| "all".to_string());
            let Ok(entries) = std::fs::read_dir(&root) else {
                return ok_json(json!({ "output_path": root.to_string_lossy(), "count": 0, "models": [] }));
            };
            let mut models = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let summary = summarize_model_folder(&path);
                let src = summary["source"].as_str().unwrap_or("sketchfab");
                let keep = match source_filter.as_str() {
                    "" | "all" => true,
                    "cgtrader" | "mview" | "marmoset-mview" => src == "marmoset-mview",
                    other => src == other,
                };
                if keep {
                    models.push(summary);
                }
            }
            ok_json(json!({
                "output_path": root.to_string_lossy(),
                "count": models.len(),
                "models": models
            }))
        }
        "get_downloaded_model" => {
            let Some(folder) = args.get("folder").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: folder");
            };
            let path = Path::new(folder);
            if !path.is_dir() {
                return err_text(format!("folder not found: {folder}"));
            }
            let info = read_meta_json(path, "model_info.json");
            let texture_info = read_meta_json(path, "texture_info.json");
            let source_dir = path.join("_source");
            let summary = summarize_model_folder(path);
            ok_json(json!({
                "source": summary["source"],
                "source_dir": source_dir.is_dir().then(|| source_dir.to_string_lossy().into_owned()),
                "summary": summary,
                "model_info": info,
                "texture_info": texture_info
            }))
        }
        "detect_tools" => ok_json(json!({
            "blender": config::detect_blender(),
            "osgconv": config::detect_osgconv(),
            "default_output_dir": config::default_output_dir().to_string_lossy()
        })),
        "get_model_files" => {
            let Some(folder) = args.get("folder").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: folder");
            };
            let path = Path::new(folder);
            if !path.is_dir() {
                return err_text(format!("folder not found: {folder}"));
            }
            let opt_file = |name: &str| {
                let p = path.join(name);
                p.is_file().then(|| p.to_string_lossy().into_owned())
            };
            let thumbnail = opt_file("thumbnail.png").or_else(|| opt_file("thumbnail.jpg"));
            let source_dir = path.join("_source");
            let source_mview = find_mview_in(&source_dir).or_else(|| find_mview_in(path));
            let mut textures = Vec::new();
            if let Ok(entries) = std::fs::read_dir(path.join("textures")) {
                for e in entries.flatten() {
                    let p = e.path();
                    let fname = e.file_name().to_string_lossy().into_owned();
                    if p.is_file() && !fname.starts_with('.') {
                        textures.push(p.to_string_lossy().into_owned());
                    }
                }
            }
            ok_json(json!({
                "folder": path.to_string_lossy(),
                "blend": opt_file("model.blend"),
                "gltf": opt_file("model.gltf"),
                "bin": opt_file("model.bin"),
                "glb": opt_file("model.glb"),
                "fbx": opt_file("model.fbx"),
                "obj": opt_file("model.obj"),
                "mtl": opt_file("model.mtl"),
                "thumbnail": thumbnail,
                "source_dir": source_dir.is_dir().then(|| source_dir.to_string_lossy().into_owned()),
                "source_mview": source_mview,
                "texture_count": textures.len(),
                "textures": textures
            }))
        }
        "export_model_format" => {
            let Some(folder) = args.get("folder").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: folder");
            };
            let Some(fmt_arr) = args.get("formats").and_then(|v| v.as_array()) else {
                return err_text("missing required argument: formats");
            };
            let workdir = Path::new(folder);
            if !workdir.is_dir() {
                return err_text(format!("folder not found: {folder}"));
            }
            let cfg = AppConfig::load();
            let blender_path = config::detect_blender().unwrap_or(cfg.blender_path);
            let gltf_path = {
                let g = workdir.join("model.gltf");
                if g.is_file() { g } else { workdir.join("model.glb") }
            };
            let blend_path = workdir.join("model.blend");
            let mut logs = Vec::new();
            let mut produced = Vec::new();
            for v in fmt_arr {
                let fmt = v.as_str().unwrap_or("").trim().to_lowercase();
                match fmt.as_str() {
                    "glb" if gltf_path.is_file() => {
                        let out = workdir.join("model.glb");
                        let mut log = |m: String| logs.push(m);
                        match crate::convert::pack_glb(&gltf_path, &out, &mut log) {
                            Ok(()) => produced.push(out.to_string_lossy().into_owned()),
                            Err(e) => return err_text(format!("GLB export failed: {e}")),
                        }
                    }
                    "blend" if gltf_path.is_file() => {
                        let mut log = |m: String| logs.push(m);
                        match crate::blender::gltf_to_blend(&blender_path, &gltf_path, &blend_path, workdir, &mut log) {
                            Ok(()) => produced.push(blend_path.to_string_lossy().into_owned()),
                            Err(e) => return err_text(format!("Blend export failed: {e}")),
                        }
                    }
                    "obj" | "fbx" => {
                        if !blend_path.is_file() {
                            if !gltf_path.is_file() {
                                return err_text("neither model.blend nor model.gltf found in folder");
                            }
                            let mut log = |m: String| logs.push(m);
                            if let Err(e) = crate::blender::gltf_to_blend(&blender_path, &gltf_path, &blend_path, workdir, &mut log) {
                                return err_text(format!("intermediate .blend creation failed: {e}"));
                            }
                        }
                        let out = workdir.join(format!("model.{fmt}"));
                        let mut log = |m: String| logs.push(m);
                        match crate::blender::blend_export(&blender_path, &blend_path, &out, &fmt, workdir, &mut log) {
                            Ok(()) => produced.push(out.to_string_lossy().into_owned()),
                            Err(e) => return err_text(format!("{fmt} export failed: {e}")),
                        }
                    }
                    other => return err_text(format!("unsupported format or missing source for: {other}")),
                }
            }
            ok_json(json!({ "ok": true, "produced": produced, "logs": logs }))
        }
        "open_folder" => {
            let cfg = AppConfig::load();
            let target = args
                .get("path")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .unwrap_or(cfg.output_path);
            if !Path::new(&target).is_dir() {
                return err_text(format!("folder not found: {target}"));
            }
            match std::process::Command::new("explorer").arg(&target).spawn() {
                Ok(_) => ok_json(json!({ "opened": target })),
                Err(e) => err_text(format!("cannot open explorer: {e}")),
            }
        }
        "inspect_model" => {
            let Some(folder) = args.get("folder").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: folder");
            };
            match inspect_model_folder(Path::new(folder)) {
                Ok(report) => ok_json(report),
                Err(e) => err_text(e),
            }
        }
        "delete_downloaded_model" => {
            let Some(folder) = args.get("folder").and_then(|v| v.as_str()) else {
                return err_text("missing required argument: folder");
            };
            let cfg = AppConfig::load();
            let Ok(root) = std::fs::canonicalize(&cfg.output_path) else {
                return err_text("output_path does not exist");
            };
            let Ok(target) = std::fs::canonicalize(folder) else {
                return err_text(format!("folder not found: {folder}"));
            };
            // Strictly refuse deleting anything outside output_path or output_path itself.
            if target == root || !target.starts_with(&root) {
                return err_text("refused: folder must be a subfolder inside configured output_path");
            }
            match std::fs::remove_dir_all(&target) {
                Ok(()) => ok_json(json!({ "deleted": target.to_string_lossy() })),
                Err(e) => err_text(format!("delete failed: {e}")),
            }
        }
        _ => err_text(format!("unknown tool: {name}")),
    }
}

fn build_search_url(query: &str, limit: u64, args: &Value) -> String {
    let encoded = percent_encode(query);
    let mut url = format!("https://api.sketchfab.com/v3/search?type=models&q={encoded}&count={limit}");
    match args
        .get("sort_by")
        .and_then(|v| v.as_str())
        .unwrap_or("likes")
    {
        "likes" => url.push_str("&sort_by=-likeCount"),
        "views" => url.push_str("&sort_by=-viewCount"),
        "recent" => url.push_str("&sort_by=-publishedAt"),
        _ => {}
    }
    if let Some(cat) = args
        .get("category")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        url.push_str(&format!("&categories={}", percent_encode(cat)));
    }
    if args.get("animated").and_then(|v| v.as_bool()) == Some(true) {
        url.push_str("&animated=true");
    }
    if args.get("staffpicked").and_then(|v| v.as_bool()) == Some(true) {
        url.push_str("&staffpicked=true");
    }
    if let Some(min_f) = args.get("min_face_count").and_then(|v| v.as_u64()) {
        url.push_str(&format!("&min_face_count={min_f}"));
    }
    if let Some(max_f) = args.get("max_face_count").and_then(|v| v.as_u64()) {
        url.push_str(&format!("&max_face_count={max_f}"));
    }
    if let Some(pbr) = args
        .get("pbr_type")
        .and_then(|v| v.as_str())
        .filter(|s| matches!(*s, "metalness" | "specular"))
    {
        url.push_str(&format!("&pbr_type={pbr}"));
    }
    if let Some(cur) = args
        .get("cursor")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        url.push_str(&format!("&cursor={}", percent_encode(cur)));
    }
    url
}

fn digit_glyph_5x7(c: char) -> [u8; 7] {
    match c {
        '0' => [0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110],
        '1' => [0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110],
        '2' => [0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111],
        '3' => [0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110],
        '4' => [0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010],
        '5' => [0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110],
        '6' => [0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110],
        '7' => [0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000],
        '8' => [0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110],
        '9' => [0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100],
        _ => [0b01010, 0b01010, 0b11111, 0b01010, 0b11111, 0b01010, 0b01010], // '#'
    }
}

fn draw_badge_text(canvas: &mut image::RgbImage, x0: u32, y0: u32, text: &str, scale: u32, color: image::Rgb<u8>) {
    let mut cx = x0;
    for ch in text.chars() {
        let rows = digit_glyph_5x7(ch);
        for (ry, row) in rows.iter().enumerate() {
            for rx in 0..5u32 {
                if (row >> (4 - rx)) & 1 == 1 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let px = cx + rx * scale + sx;
                            let py = y0 + ry as u32 * scale + sy;
                            if px < canvas.width() && py < canvas.height() {
                                canvas.put_pixel(px, py, color);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

fn build_contact_sheet(tiles: &[(usize, Option<image::DynamicImage>)]) -> Result<(String, &'static str), String> {
    let n = tiles.len().max(1);
    let cols = if n <= 2 { n } else if n <= 4 { 2 } else { 3 };
    let rows = n.div_ceil(cols);
    let tw = 360u32;
    let th = 240u32;
    let pad = 10u32;
    let w = cols as u32 * tw + (cols as u32 + 1) * pad;
    let h = rows as u32 * th + (rows as u32 + 1) * pad;

    let bg = image::Rgb([4u8, 10, 13]);
    let card_bg = image::Rgb([11u8, 22, 29]);
    let badge_bg = image::Rgb([0u8, 229, 255]);
    let mut canvas = image::RgbImage::from_pixel(w, h, bg);

    for (slot, (index, maybe_img)) in tiles.iter().enumerate() {
        let ox = pad + (slot % cols) as u32 * (tw + pad);
        let oy = pad + (slot / cols) as u32 * (th + pad);
        for y in oy..oy + th {
            for x in ox..ox + tw {
                canvas.put_pixel(x, y, card_bg);
            }
        }
        if let Some(img) = maybe_img {
            let fitted = img.resize(tw, th, image::imageops::FilterType::Triangle).to_rgb8();
            let fx = ox + (tw.saturating_sub(fitted.width())) / 2;
            let fy = oy + (th.saturating_sub(fitted.height())) / 2;
            image::imageops::overlay(&mut canvas, &fitted, fx as i64, fy as i64);
        }
        let label = format!("#{index}");
        let scale = 2u32;
        let bw = label.len() as u32 * 6 * scale + 10;
        let bh = 7 * scale + 8;
        for y in (oy + 8)..(oy + 8 + bh).min(h) {
            for x in (ox + 8)..(ox + 8 + bw).min(w) {
                canvas.put_pixel(x, y, badge_bg);
            }
        }
        draw_badge_text(&mut canvas, ox + 14, oy + 12, &label, scale, bg);
    }

    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82);
    encoder
        .encode_image(&canvas)
        .map_err(|e| format!("jpeg encode failed: {e}"))?;
    use base64::Engine as _;
    Ok((base64::engine::general_purpose::STANDARD.encode(out), "image/jpeg"))
}

fn fetch_image_base64(agent: &ureq::Agent, url: &str, max_size: u32) -> Result<(String, &'static str), String> {
    let reply = net::get(agent, url, &[("Accept", "image/*")])?;
    if !reply.ok() || reply.body.is_empty() {
        return Err(format!("image request returned HTTP {}", reply.status));
    }
    encode_image_base64(&reply.body, max_size)
}

fn encode_image_base64(bytes: &[u8], max_size: u32) -> Result<(String, &'static str), String> {
    use base64::Engine;
    let img = image::load_from_memory(bytes).map_err(|e| format!("image decode failed: {e}"))?;
    let resized = if img.width() > max_size || img.height() > max_size {
        img.thumbnail(max_size, max_size)
    } else {
        img
    };
    let mut png_bytes = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut png_bytes);
    resized
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    Ok((
        base64::engine::general_purpose::STANDARD.encode(&png_bytes),
        "image/png",
    ))
}

pub(crate) fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push_str("%20");
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn inspect_model_folder(folder: &Path) -> Result<Value, String> {
    if !folder.is_dir() {
        return Err(format!("folder not found: {}", folder.display()));
    }
    let gltf_path = folder.join("model.gltf");
    let glb_path = folder.join("model.glb");
    let mut warnings: Vec<String> = Vec::new();
    let mut vertices = 0u64;
    let mut triangles = 0u64;
    let mut mesh_count = 0usize;
    let mut primitive_count = 0usize;
    let mut material_count = 0usize;
    let mut node_count = 0usize;
    let mut skin_count = 0usize;
    let mut joint_count = 0usize;
    let mut anim_names: Vec<String> = Vec::new();
    let mut has_normals = false;
    let mut min_b = [f64::INFINITY; 3];
    let mut max_b = [f64::NEG_INFINITY; 3];
    let mut missing_buffers: Vec<String> = Vec::new();

    let parsed_doc: Option<Value> = if gltf_path.is_file() {
        let text = std::fs::read_to_string(&gltf_path)
            .map_err(|e| format!("cannot read model.gltf: {e}"))?;
        Some(
            serde_json::from_str(&text)
                .map_err(|e| format!("invalid model.gltf JSON: {e}"))?,
        )
    } else if glb_path.is_file() {
        let raw = std::fs::read(&glb_path)
            .map_err(|e| format!("cannot read model.glb: {e}"))?;
        if raw.len() >= 20 && &raw[0..4] == b"glTF" {
            let chunk_len = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
            let chunk_type = &raw[16..20];
            if chunk_type == b"JSON" && raw.len() >= 20 + chunk_len {
                Some(
                    serde_json::from_slice(&raw[20..20 + chunk_len])
                        .map_err(|e| format!("invalid GLB JSON chunk: {e}"))?,
                )
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    if let Some(doc) = parsed_doc {

        if let Some(bufs) = doc.get("buffers").and_then(|v| v.as_array()) {
            for b in bufs {
                let uri = b.get("uri").and_then(|v| v.as_str()).unwrap_or("");
                if !uri.is_empty() && !uri.starts_with("data:") && !folder.join(uri).is_file() {
                    missing_buffers.push(uri.to_string());
                }
            }
        }
        if !missing_buffers.is_empty() {
            warnings.push(format!("Missing buffer file(s): {}", missing_buffers.join(", ")));
        }

        let accessors = doc.get("accessors").and_then(|v| v.as_array());
        if let Some(meshes) = doc.get("meshes").and_then(|v| v.as_array()) {
            mesh_count = meshes.len();
            for m in meshes {
                let Some(prims) = m.get("primitives").and_then(|v| v.as_array()) else {
                    continue;
                };
                if prims.is_empty() {
                    warnings.push("Found mesh with zero primitives".into());
                }
                for p in prims {
                    primitive_count += 1;
                    let attrs = p.get("attributes");
                    if attrs.and_then(|a| a.get("NORMAL")).is_some() {
                        has_normals = true;
                    }
                    let mut prim_verts = 0u64;
                    if let (Some(accs), Some(pos_idx)) = (
                        accessors,
                        attrs
                            .and_then(|a| a.get("POSITION"))
                            .and_then(|v| v.as_u64())
                            .map(|x| x as usize),
                    ) {
                        if let Some(acc) = accs.get(pos_idx) {
                            prim_verts = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
                            vertices += prim_verts;
                            if let (Some(mn), Some(mx)) = (
                                acc.get("min").and_then(|v| v.as_array()),
                                acc.get("max").and_then(|v| v.as_array()),
                            ) {
                                if mn.len() == 3 && mx.len() == 3 {
                                    for axis in 0..3 {
                                        if let (Some(a), Some(b)) = (mn[axis].as_f64(), mx[axis].as_f64()) {
                                            min_b[axis] = min_b[axis].min(a);
                                            max_b[axis] = max_b[axis].max(b);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    let mode = p.get("mode").and_then(|v| v.as_u64()).unwrap_or(4);
                    let elem_count = if let (Some(accs), Some(idx_i)) = (
                        accessors,
                        p.get("indices").and_then(|v| v.as_u64()).map(|x| x as usize),
                    ) {
                        accs.get(idx_i)
                            .and_then(|a| a.get("count"))
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0)
                    } else {
                        prim_verts
                    };
                    triangles += match mode {
                        4 => elem_count / 3,                  // TRIANGLES
                        5 | 6 => elem_count.saturating_sub(2), // TRIANGLE_STRIP / TRIANGLE_FAN
                        _ => 0,
                    };
                }
            }
        }
        material_count = doc
            .get("materials")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        node_count = doc
            .get("nodes")
            .and_then(|v| v.as_array())
            .map(|a| a.len())
            .unwrap_or(0);
        if let Some(skins) = doc.get("skins").and_then(|v| v.as_array()) {
            skin_count = skins.len();
            for s in skins {
                joint_count += s
                    .get("joints")
                    .and_then(|v| v.as_array())
                    .map(|a| a.len())
                    .unwrap_or(0);
            }
        }
        if let Some(anims) = doc.get("animations").and_then(|v| v.as_array()) {
            for (i, a) in anims.iter().enumerate() {
                let name = a
                    .get("name")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from)
                    .unwrap_or_else(|| format!("animation_{i}"));
                anim_names.push(name);
            }
        }
        if material_count == 0 {
            warnings.push("No materials defined in glTF".into());
        }
        if !has_normals && vertices > 0 {
            warnings.push("No NORMAL attributes found on meshes".into());
        }
    } else {
        warnings.push("neither model.gltf nor model.glb found — geometry/rig metrics skipped".into());
    }

    let bbox = if min_b[0].is_finite() && max_b[0].is_finite() {
        let size = [
            max_b[0] - min_b[0],
            max_b[1] - min_b[1],
            max_b[2] - min_b[2],
        ];
        let max_dim = size[0].max(size[1]).max(size[2]);
        json!({
            "min": min_b,
            "max": max_b,
            "size": size,
            "max_dimension": max_dim
        })
    } else {
        Value::Null
    };

    let mut textures = Vec::new();
    let mut non_pot = 0usize;
    let mut oversized = 0usize;
    if let Ok(entries) = std::fs::read_dir(folder.join("textures")) {
        for e in entries.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            if !p.is_file() || name.starts_with('.') {
                continue;
            }
            let bytes = p.metadata().map(|m| m.len()).unwrap_or(0);
            let dims = image::image_dimensions(&p).ok();
            if let Some((w, h)) = dims {
                if !w.is_power_of_two() || !h.is_power_of_two() {
                    non_pot += 1;
                }
                if w > 4096 || h > 4096 {
                    oversized += 1;
                }
                textures.push(json!({ "name": name, "width": w, "height": h, "bytes": bytes }));
            } else {
                textures.push(json!({ "name": name, "width": Value::Null, "height": Value::Null, "bytes": bytes }));
            }
        }
    }
    if non_pot > 0 {
        warnings.push(format!("{non_pot} texture(s) are not power-of-two"));
    }
    if oversized > 0 {
        warnings.push(format!("{oversized} texture(s) exceed 4096px"));
    }

    let info = read_meta_json(folder, "model_info.json");
    let source = model_source_of(folder, info.as_ref());
    Ok(json!({
        "folder": folder.to_string_lossy(),
        "source": source,
        "has_gltf": gltf_path.is_file(),
        "has_glb": glb_path.is_file(),
        "geometry": {
            "triangles": triangles,
            "vertices": vertices,
            "mesh_count": mesh_count,
            "primitive_count": primitive_count,
            "material_count": material_count,
            "node_count": node_count,
            "has_normals": has_normals
        },
        "bounding_box": bbox,
        "rig_and_animation": {
            "has_rig": skin_count > 0,
            "skin_count": skin_count,
            "joint_count": joint_count,
            "has_animations": !anim_names.is_empty(),
            "animation_count": anim_names.len(),
            "animation_names": anim_names
        },
        "textures": {
            "count": textures.len(),
            "non_power_of_two": non_pot,
            "oversized_over_4096": oversized,
            "items": textures
        },
        "valid": warnings.is_empty(),
        "warnings": warnings
    }))
}

fn url_source(url: &str) -> &'static str {
    if crate::mview::is_mview(url) {
        "marmoset-mview"
    } else if crate::fab::is_fab_url(url) {
        "fab"
    } else if crate::cgtrader::is_cgtrader_url(url) {
        "cgtrader"
    } else {
        "sketchfab"
    }
}

/// Read metadata JSON from `_source/<name>` first, falling back to legacy root `<name>`.
fn read_meta_json(folder: &Path, name: &str) -> Option<Value> {
    std::fs::read_to_string(folder.join("_source").join(name))
        .or_else(|_| std::fs::read_to_string(folder.join(name)))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
}

fn find_mview_in(dir: &Path) -> Option<String> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case("mview"))
                    .unwrap_or(false)
        })
        .map(|p| p.to_string_lossy().into_owned())
}

fn model_source_of(folder: &Path, info: Option<&Value>) -> String {
    if let Some(s) = info
        .and_then(|v| v.get("source"))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
    {
        return s.to_string();
    }
    if find_mview_in(&folder.join("_source")).is_some() || find_mview_in(folder).is_some() {
        return "marmoset-mview".to_string();
    }
    "sketchfab".to_string()
}

fn summarize_model_folder(path: &Path) -> Value {
    let mut files = Vec::new();
    let mut formats = Vec::new();
    if let Ok(entries) = std::fs::read_dir(path) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() {
                let size = e.metadata().map(|m| m.len()).unwrap_or(0);
                let name = e.file_name().to_string_lossy().into_owned();
                if let Some(ext) = name.strip_prefix("model.") {
                    if matches!(ext, "blend" | "gltf" | "glb" | "fbx" | "obj") {
                        formats.push(ext.to_string());
                    }
                }
                files.push(json!({ "name": name, "bytes": size }));
            }
        }
    }
    formats.sort();
    let tex_count = std::fs::read_dir(path.join("textures"))
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.path().is_file() && !e.file_name().to_string_lossy().starts_with('.'))
                .count()
        })
        .unwrap_or(0);
    let info = read_meta_json(path, "model_info.json");
    let source = model_source_of(path, info.as_ref());
    let name = info
        .as_ref()
        .and_then(|v| v.get("name"))
        .and_then(|v| v.as_str())
        .map(String::from)
        .unwrap_or_else(|| {
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    json!({
        "name": name,
        "source": source,
        "folder": path.to_string_lossy(),
        "formats": formats,
        "has_source_dir": path.join("_source").is_dir(),
        "texture_files": tex_count,
        "files": files
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_initialize_and_tools_list() {
        let init = handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }))
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "fetch3d");

        let list = handle_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/list"
        }))
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 18);
        assert!(tools.iter().any(|t| t["name"] == "browse_models_grid"));
        assert!(tools.iter().any(|t| t["name"] == "list_categories"));
        assert!(tools.iter().any(|t| t["name"] == "compare_models"));
        assert!(tools.iter().any(|t| t["name"] == "download_model"));
        assert!(tools.iter().any(|t| t["name"] == "search_sketchfab"));
        assert!(tools.iter().any(|t| t["name"] == "search_fab"));
        assert!(tools.iter().any(|t| t["name"] == "preview_model_image"));
        assert!(tools.iter().any(|t| t["name"] == "inspect_model"));
        assert!(tools.iter().any(|t| t["name"] == "export_model_format"));
        assert!(tools.iter().any(|t| t["name"] == "delete_downloaded_model"));
    }

    #[test]
    fn percent_encode_encodes_spaces_and_symbols() {
        assert_eq!(percent_encode("low poly sword"), "low%20poly%20sword");
        assert_eq!(percent_encode("a&b=c"), "a%26b%3Dc");
    }

    #[test]
    fn build_search_url_applies_filters_and_sorting() {
        let u = build_search_url(
            "dragon girl",
            5,
            &json!({
                "sort_by": "recent",
                "category": "characters-creatures",
                "animated": true,
                "max_face_count": 50000,
                "pbr_type": "metalness",
                "cursor": "abc123"
            }),
        );
        assert!(u.contains("q=dragon%20girl"));
        assert!(u.contains("count=5"));
        assert!(u.contains("sort_by=-publishedAt"));
        assert!(u.contains("categories=characters-creatures"));
        assert!(u.contains("animated=true"));
        assert!(u.contains("max_face_count=50000"));
        assert!(u.contains("pbr_type=metalness"));
        assert!(u.contains("cursor=abc123"));
    }

    #[test]
    fn inspect_model_counts_triangle_strip_and_fan_modes() {
        let dir = std::env::temp_dir().join(format!("fetch3d_inspect_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gltf = json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "uri": "data:application/octet-stream;base64,", "byteLength": 0 }],
            "accessors": [
                { "count": 4, "componentType": 5126, "type": "VEC3", "min": [0,0,0], "max": [1,2,3] },
                { "count": 6, "componentType": 5123, "type": "SCALAR" },
                { "count": 5, "componentType": 5123, "type": "SCALAR" }
            ],
            "meshes": [{
                "primitives": [
                    { "mode": 4, "attributes": { "POSITION": 0 }, "indices": 1 },
                    { "mode": 5, "attributes": { "POSITION": 0 }, "indices": 1 },
                    { "mode": 6, "attributes": { "POSITION": 0 }, "indices": 2 }
                ]
            }],
            "materials": [{ "name": "mat" }]
        });
        std::fs::write(dir.join("model.gltf"), gltf.to_string()).unwrap();
        let report = inspect_model_folder(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        // mode 4: 6/3 = 2, mode 5: 6-2 = 4, mode 6: 5-2 = 3 => 9 triangles
        assert_eq!(report["geometry"]["triangles"], 9);
        assert_eq!(report["geometry"]["vertices"], 12);
    }

    #[test]
    fn mcp_notification_returns_none() {
        let resp = handle_request(&json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        }));
        assert!(resp.is_none());
    }

    #[test]
    fn mcp_disabled_rejects_tool_calls() {
        let resp = handle_request_with_enabled(
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": "detect_tools", "arguments": {} }
            }),
            false,
        )
        .unwrap();
        assert_eq!(resp["error"]["code"], -32000);
        assert!(resp["error"]["message"].as_str().unwrap().contains("disabled"));
    }

    #[test]
    fn browse_models_grid_builds_numbered_jpeg_sheet() {
        let img_a = image::DynamicImage::new_rgb8(64, 48);
        let img_b = image::DynamicImage::new_rgb8(32, 64);
        let (b64, mime) = build_contact_sheet(&[(1, Some(img_a)), (2, None), (3, Some(img_b))]).unwrap();
        assert_eq!(mime, "image/jpeg");
        use base64::Engine as _;
        let raw = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let decoded = image::load_from_memory(&raw).unwrap();
        // 3 tiles -> 2 cols x 2 rows: 2*360 + 3*10 = 750, 2*240 + 3*10 = 510
        assert_eq!((decoded.width(), decoded.height()), (750, 510));
    }

    #[test]
    fn apply_overrides_filters_invalid_formats() {
        let mut cfg = AppConfig::default();
        apply_overrides(
            &mut cfg,
            &json!({
                "output_path": "C:\\Models",
                "formats": ["glb", "invalid_ext", "FBX"],
                "include_animations": false
            }),
        );
        assert_eq!(cfg.output_path, "C:\\Models");
        assert_eq!(cfg.formats, vec!["glb", "fbx"]);
        assert!(!cfg.include_animations);
    }

    #[test]
    fn mcp_reads_cgtrader_source_layout_and_filters_by_source() {
        let root = std::env::temp_dir().join(format!("fetch3d_mcp_cgt_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let cgt = root.join("Knight (123)");
        let sf = root.join("Fox");
        std::fs::create_dir_all(cgt.join("_source")).unwrap();
        std::fs::create_dir_all(sf.join("_source")).unwrap();
        std::fs::write(cgt.join("model.glb"), b"glTF").unwrap();
        std::fs::write(cgt.join("model.mtl"), b"newmtl").unwrap();
        std::fs::write(cgt.join("thumbnail.jpg"), b"jpg").unwrap();
        std::fs::write(cgt.join("_source").join("scene.mview"), b"mv").unwrap();
        std::fs::write(
            cgt.join("_source").join("model_info.json"),
            r#"{"name":"Knight","source":"marmoset-mview"}"#,
        )
        .unwrap();
        std::fs::write(sf.join("model.gltf"), b"{}").unwrap();
        std::fs::write(sf.join("thumbnail.png"), b"png").unwrap();
        std::fs::write(
            sf.join("_source").join("model_info.json"),
            r#"{"name":"Fox"}"#,
        )
        .unwrap();

        let files_res = call_tool("get_model_files", &json!({ "folder": cgt.to_string_lossy() }));
        let files: Value = serde_json::from_str(files_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert!(files["thumbnail"].as_str().unwrap().ends_with("thumbnail.jpg"));
        assert!(files["source_mview"].as_str().unwrap().ends_with("scene.mview"));
        assert!(files["mtl"].as_str().unwrap().ends_with("model.mtl"));

        let detail_res = call_tool("get_downloaded_model", &json!({ "folder": cgt.to_string_lossy() }));
        let detail: Value = serde_json::from_str(detail_res["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(detail["source"], "marmoset-mview");
        assert_eq!(detail["model_info"]["name"], "Knight");

        let list_cgt = call_tool(
            "list_downloaded_models",
            &json!({ "output_path": root.to_string_lossy(), "source": "cgtrader" }),
        );
        let parsed_cgt: Value = serde_json::from_str(list_cgt["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed_cgt["count"], 1);
        assert_eq!(parsed_cgt["models"][0]["name"], "Knight");

        let list_sf = call_tool(
            "list_downloaded_models",
            &json!({ "output_path": root.to_string_lossy(), "source": "sketchfab" }),
        );
        let parsed_sf: Value = serde_json::from_str(list_sf["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(parsed_sf["count"], 1);
        assert_eq!(parsed_sf["models"][0]["name"], "Fox");

        assert_eq!(url_source("https://www.cgtrader.com/3d-models/foo"), "cgtrader");
        assert_eq!(url_source("https://cgtfiles.s3.amazonaws.com/1.mview"), "marmoset-mview");
        assert_eq!(url_source("https://sketchfab.com/models/abc"), "sketchfab");

        let _ = std::fs::remove_dir_all(&root);
    }
}
