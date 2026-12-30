use crate::sketchfab::TextureFile;
use base64::Engine as _;
use image::GenericImageView;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Run a child process with captured stdio. Returns (success, stdout, stderr).
pub fn run_process(
    program: &Path,
    args: &[String],
    cwd: &Path,
    envs: &[(&str, String)],
) -> Result<(bool, String, String), String> {
    if !program.is_file() {
        return Err(format!("executable not found: {}", program.display()));
    }
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.current_dir(cwd).args(args);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let output = cmd
        .output()
        .map_err(|e| format!("cannot start {}: {e}", program.display()))?;
    Ok((
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    ))
}

fn tail(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.len() <= max {
        trimmed.to_string()
    } else {
        trimmed[trimmed.len() - max..].to_string()
    }
}

fn resolve_osgconv(configured: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(configured.trim());
    if path.is_file() {
        return Ok(path);
    }
    Err(format!(
        "osgconv not found at '{}' — set the osgconv path in Settings (the folder holding osgconv.exe and osgPlugins-*)",
        configured
    ))
}

/// Strip leftover dequantization metadata (`vtx_bbl_*`, `vtx_h_*`, `uv_<N>_bbl_*`, `uv_<N>_h_*`)
/// from geometries whose `Vertex` or `TexCoord<N>` arrays are already uncompressed `Float32Array`s.
/// Older `osgdb_osgjs.dll` crashes with `FATAL: Failed to decode vertex array!` when it sees both.
fn sanitize_osgjs_node(val: &mut Value) -> usize {
    let mut fixed = 0usize;
    match val {
        Value::Object(map) => {
            if let Some(Value::Object(geom)) = map.get_mut("osg.Geometry") {
                let (float_vtx, float_uvs) = match geom.get("VertexAttributeList").and_then(Value::as_object) {
                    Some(va) => {
                        let fv = va
                            .get("Vertex")
                            .and_then(|v| v.get("Array"))
                            .and_then(|a| a.get("Float32Array"))
                            .is_some();
                        let uvs: Vec<String> = va
                            .iter()
                            .filter_map(|(k, v)| {
                                let idx = k.strip_prefix("TexCoord")?;
                                if !idx.is_empty() && idx.chars().all(|c| c.is_ascii_digit()) {
                                    v.get("Array")
                                        .and_then(|a| a.get("Float32Array"))
                                        .is_some()
                                        .then(|| format!("uv_{idx}_"))
                                } else {
                                    None
                                }
                            })
                            .collect();
                        (fv, uvs)
                    }
                    None => (false, Vec::new()),
                };
                if float_vtx || !float_uvs.is_empty() {
                    if let Some(values) = geom
                        .get_mut("UserDataContainer")
                        .and_then(|u| u.get_mut("Values"))
                        .and_then(Value::as_array_mut)
                    {
                        let before = values.len();
                        values.retain(|entry| {
                            let name = entry.get("Name").and_then(Value::as_str).unwrap_or("");
                            if float_vtx && (name.starts_with("vtx_bbl_") || name.starts_with("vtx_h_")) {
                                return false;
                            }
                            if float_uvs
                                .iter()
                                .any(|p| name.starts_with(p) && (name.contains("_bbl_") || name.contains("_h_")))
                            {
                                return false;
                            }
                            true
                        });
                        if values.len() != before {
                            fixed += 1;
                        }
                    }
                }
                // Promote TexCoord1 -> TexCoord0 when TexCoord0 is quantized and collapsed on an axis
                // (e.g. dummy UV0 at u=1.0) while TexCoord1 holds a valid 2D UV span.
                let promote_tc1 = {
                    let udc_f = |k: &str| -> Option<f64> {
                        geom.get("UserDataContainer")?
                            .get("Values")?
                            .as_array()?
                            .iter()
                            .find(|e| e.get("Name").and_then(Value::as_str) == Some(k))?
                            .get("Value")?
                            .as_str()?
                            .parse::<f64>()
                            .ok()
                    };
                    let has_tc0 = geom.get("VertexAttributeList").and_then(|v| v.get("TexCoord0")).is_some();
                    let has_tc1 = geom.get("VertexAttributeList").and_then(|v| v.get("TexCoord1")).is_some();
                    let hx0 = udc_f("uv_0_h_x");
                    let hy0 = udc_f("uv_0_h_y");
                    let hx1 = udc_f("uv_1_h_x");
                    let hy1 = udc_f("uv_1_h_y");
                    let tc0_collapsed = matches!((hx0, hy0), (Some(x), Some(y)) if x.abs() < 1e-4 || y.abs() < 1e-4);
                    let tc1_valid = matches!((hx1, hy1), (Some(x), Some(y)) if x.abs() >= 1e-4 && y.abs() >= 1e-4);
                    has_tc0 && has_tc1 && tc0_collapsed && tc1_valid
                };
                if promote_tc1 {
                    if let Some(va) = geom.get_mut("VertexAttributeList").and_then(Value::as_object_mut) {
                        if let Some(tc1) = va.remove("TexCoord1") {
                            va.insert("TexCoord0".to_string(), tc1);
                        }
                    }
                    if let Some(values) = geom
                        .get_mut("UserDataContainer")
                        .and_then(|u| u.get_mut("Values"))
                        .and_then(Value::as_array_mut)
                    {
                        values.retain(|e| {
                            let n = e.get("Name").and_then(Value::as_str).unwrap_or("");
                            !n.starts_with("uv_0_")
                        });
                        for e in values.iter_mut() {
                            if let Some(n) = e.get("Name").and_then(Value::as_str) {
                                if let Some(rest) = n.strip_prefix("uv_1_") {
                                    e["Name"] = Value::String(format!("uv_0_{rest}"));
                                }
                            }
                        }
                    }
                    fixed += 1;
                }
            }
            for child in map.values_mut() {
                fixed += sanitize_osgjs_node(child);
            }
        }
        Value::Array(arr) => {
            for child in arr.iter_mut() {
                fixed += sanitize_osgjs_node(child);
            }
        }
        _ => {}
    }
    fixed
}

fn sanitize_osgjs_file(input: &Path, log: &mut dyn FnMut(String)) {
    let Ok(raw) = std::fs::read_to_string(input) else {
        return;
    };
    let Ok(mut doc) = serde_json::from_str::<Value>(&raw) else {
        return;
    };
    let fixed = sanitize_osgjs_node(&mut doc);
    if fixed == 0 {
        return;
    }
    if let Ok(out) = serde_json::to_string(&doc) {
        if std::fs::write(input, out).is_ok() {
            log(format!(
                "Patched {fixed} uncompressed Float32Array geometry block(s) in {} for osgconv",
                input.file_name().and_then(|n| n.to_str()).unwrap_or("scene.osgjs")
            ));
        }
    }
}

/// Convert the downloaded osgjs scene to a .gltf with OpenSceneGraph.
pub fn run_osgconv(
    osgconv: &str,
    workdir: &Path,
    input_name: &str,
    output_name: &str,
    log: &mut dyn FnMut(String),
) -> Result<PathBuf, String> {
    let exe = resolve_osgconv(osgconv)?;
    let input = workdir.join(input_name);
    let output = workdir.join(output_name);
    if !input.is_file() {
        return Err(format!("source scene missing: {}", input.display()));
    }
    if input_name.to_ascii_lowercase().ends_with(".osgjs") {
        sanitize_osgjs_file(&input, log);
    }
    log(format!("Converting {input_name} -> {output_name} via osgconv"));
    let envs: Vec<(&str, String)> = exe
        .parent()
        .map(|dir| vec![("OSG_LIBRARY_PATH", dir.to_string_lossy().into_owned())])
        .unwrap_or_default();
    let args = vec![input_name.to_string(), output_name.to_string()];
    let (ok, _stdout, stderr) = run_process(&exe, &args, workdir, &envs)?;
    if !ok {
        return Err(format!("osgconv failed: {}", tail(&stderr, 600)));
    }
    if !output.is_file() {
        return Err(format!(
            "osgconv exited cleanly but {output_name} was not written (is the gltf plugin present in osgPlugins-*?)"
        ));
    }
    log(format!(
        "glTF written: {output_name} ({} bytes)",
        std::fs::metadata(&output).map(|m| m.len()).unwrap_or(0)
    ));
    Ok(output)
}

fn textures_dir(workdir: &Path) -> PathBuf {
    workdir.join("textures")
}

fn stem_of(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Point every glTF image at the real file on disk (downloaded, or unscrambled PNG).
/// osgconv's glTF writer drops image references, so when downloaded textures are
/// known, rebuild images/textures/material channels here from the texture names.
/// When `include_materials` is off, collapse to one default material and drop texture refs.
/// When `include_animations` is off, drop the animation tracks.
pub fn fixup_gltf(
    gltf_path: &Path,
    workdir: &Path,
    textures: &[TextureFile],
    include_materials: bool,
    include_animations: bool,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let text = std::fs::read_to_string(gltf_path)
        .map_err(|e| format!("cannot read {}: {e}", gltf_path.display()))?;
    let mut gltf: Value =
        serde_json::from_str(&text).map_err(|e| format!("glTF JSON is malformed: {e}"))?;

    let tex_names: Vec<String> = match std::fs::read_dir(textures_dir(workdir)) {
        Ok(entries) => entries
            .flatten()
            .filter(|e| e.path().is_file())
            .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
            .collect(),
        Err(_) => Vec::new(),
    };

    let mut rebuilt = 0usize;
    if let Some(images) = gltf.get_mut("images").and_then(|v| v.as_array_mut()) {
        for image in images.iter_mut() {
            let Some(uri) = image.get("uri").and_then(|v| v.as_str()).map(|s| s.to_string()) else {
                continue;
            };
            if uri.starts_with("data:") {
                continue;
            }
            let base = uri.rsplit('/').next().unwrap_or(&uri).to_string();
            let chosen: Option<String> = if tex_names.iter().any(|n| n == &base) {
                Some(base.clone())
            } else {
                let wanted = stem_of(&base);
                tex_names
                    .iter()
                    .find(|n| stem_of(n).eq_ignore_ascii_case(&wanted))
                    .cloned()
            };
            if let Some(name) = chosen {
                image["uri"] = Value::String(format!("textures/{name}"));
                rebuilt += 1;
            }
        }
    }

    if include_materials && (!textures.is_empty() || !load_material_bindings(workdir).is_empty()) {
        rebuilt += inject_textures(&mut gltf, workdir, textures, log);
    }

    let mut uses_emissive_strength = false;
    if include_materials {
        if let Some(materials) = gltf.get_mut("materials").and_then(Value::as_array_mut) {
            for material in materials {
                ensure_material_fidelity(material, None);
                uses_emissive_strength |= material
                    .get("extensions")
                    .and_then(|extensions| extensions.get("KHR_materials_emissive_strength"))
                    .is_some();
            }
        }
    }
    if uses_emissive_strength {
        if let Some(object) = gltf.as_object_mut() {
            let extensions = object
                .entry("extensionsUsed")
                .or_insert_with(|| Value::Array(Vec::new()));
            if let Some(extensions) = extensions.as_array_mut() {
                if !extensions.iter().any(|name| {
                    name.as_str() == Some("KHR_materials_emissive_strength")
                }) {
                    extensions.push(Value::String("KHR_materials_emissive_strength".into()));
                }
            }
        }
    }

    if !include_materials {
        if let Some(obj) = gltf.as_object_mut() {
            obj.insert(
                "materials".into(),
                serde_json::json!([{
                    "name": "Fetch3D default",
                    "pbrMetallicRoughness": {
                        "baseColorFactor": [0.8, 0.8, 0.8, 1.0],
                        "metallicFactor": 0.0,
                        "roughnessFactor": 0.8
                    }
                }]),
            );
            if let Some(meshes) = obj.get_mut("meshes").and_then(|m| m.as_array_mut()) {
                for mesh in meshes {
                    if let Some(prims) = mesh.get_mut("primitives").and_then(|p| p.as_array_mut()) {
                        for prim in prims {
                            if let Some(map) = prim.as_object_mut() {
                                map.remove("material");
                            }
                        }
                    }
                }
            }
            obj.remove("textures");
            obj.remove("images");
            obj.remove("samplers");
        }
    }

    if include_animations {
        sanitize_animation_timestamps(&mut gltf, workdir, log);
    } else if let Some(obj) = gltf.as_object_mut() {
        obj.remove("animations");
    }

    set_fetch3d_generator(&mut gltf);
    convert_strips_to_triangles(&mut gltf, workdir, log);

    let pretty = serde_json::to_string_pretty(&gltf).map_err(|e| e.to_string())?;
    std::fs::write(gltf_path, pretty)
        .map_err(|e| format!("cannot write {}: {e}", gltf_path.display()))?;
    if include_materials && !textures.is_empty() {
        let removed = prune_unused_textures(&gltf, workdir);
        if removed > 0 {
            log(format!("Removed {removed} unused intermediate texture file(s)"));
        }
    }
    log(format!(
        "Rebuilt {rebuilt} material image reference(s); include_materials={include_materials}, include_animations={include_animations}"
    ));
    Ok(())
}

fn decode_data_uri(uri: &str) -> Result<(String, Vec<u8>), String> {
    let (metadata, payload) = uri
        .strip_prefix("data:")
        .and_then(|value| value.split_once(','))
        .ok_or_else(|| "malformed data URI".to_string())?;
    let mime = metadata.split(';').next().unwrap_or("application/octet-stream");
    let bytes = if metadata.split(';').any(|part| part == "base64") {
        base64::engine::general_purpose::STANDARD
            .decode(payload)
            .map_err(|e| format!("invalid base64 data URI: {e}"))?
    } else {
        percent_decode_bytes(payload)
    };
    Ok((mime.to_string(), bytes))
}

fn percent_decode_bytes(value: &str) -> Vec<u8> {
    let raw = value.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        if raw[index] == b'%' && index + 2 < raw.len() {
            if let Ok(hex) = std::str::from_utf8(&raw[index + 1..index + 3]) {
                if let Ok(value) = u8::from_str_radix(hex, 16) {
                    bytes.push(value);
                    index += 3;
                    continue;
                }
            }
        }
        bytes.push(raw[index]);
        index += 1;
    }
    bytes
}

pub fn percent_decode(value: &str) -> String {
    String::from_utf8_lossy(&percent_decode_bytes(value)).into_owned()
}

fn image_mime_type(uri: &str) -> Result<&'static str, String> {
    match Path::new(uri.split(['?', '#']).next().unwrap_or(uri))
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Ok("image/png"),
        "jpg" | "jpeg" => Ok("image/jpeg"),
        "webp" => Ok("image/webp"),
        "ktx2" => Ok("image/ktx2"),
        extension => Err(format!("cannot infer MIME type for image extension .{extension}")),
    }
}

fn append_aligned(binary: &mut Vec<u8>, data: &[u8]) -> Result<u64, String> {
    while binary.len() % 4 != 0 {
        binary.push(0);
    }
    let offset = u64::try_from(binary.len()).map_err(|_| "GLB binary is too large".to_string())?;
    binary.extend_from_slice(data);
    while binary.len() % 4 != 0 {
        binary.push(0);
    }
    Ok(offset)
}

fn read_gltf_asset(base: &Path, uri: &str) -> Result<(Option<String>, Vec<u8>), String> {
    if uri.starts_with("data:") {
        let (mime, bytes) = decode_data_uri(uri)?;
        return Ok((Some(mime), bytes));
    }
    if uri.contains("://") {
        return Err(format!("remote asset URI cannot be packed directly: {uri}"));
    }
    let relative = PathBuf::from(percent_decode(uri));
    if relative.is_absolute() {
        return Err(format!("absolute asset URI cannot be packed: {uri}"));
    }
    let root = base
        .canonicalize()
        .map_err(|e| format!("cannot resolve GLTF folder {}: {e}", base.display()))?;
    let path = base
        .join(relative)
        .canonicalize()
        .map_err(|e| format!("cannot read GLTF asset {uri}: {e}"))?;
    if !path.starts_with(&root) {
        return Err(format!("GLTF asset escapes the model folder: {uri}"));
    }
    let bytes = std::fs::read(&path)
        .map_err(|e| format!("cannot read GLTF asset {}: {e}", path.display()))?;
    let mime = image_mime_type(uri).ok();
    Ok((mime.map(str::to_string), bytes))
}

fn set_fetch3d_generator(gltf: &mut Value) {
    if let Some(obj) = gltf.as_object_mut() {
        let asset = obj
            .entry("asset")
            .or_insert_with(|| serde_json::json!({ "version": "2.0" }));
        if let Some(asset_obj) = asset.as_object_mut() {
            asset_obj.entry("version").or_insert_with(|| Value::String("2.0".into()));
            asset_obj.insert("generator".into(), Value::String("Fetch3D".into()));
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Ensure every glTF animation sampler input accessor (`FLOAT` scalar) is strictly
/// increasing (`t[i] > t[i-1]`) so importers never reject duplicate/clamped times.
fn sanitize_animation_timestamps(
    gltf: &mut Value,
    workdir: &Path,
    log: &mut dyn FnMut(String),
) -> usize {
    let mut input_accessors = Vec::new();
    let mut seen_acc = std::collections::HashSet::new();
    if let Some(anims) = gltf.get("animations").and_then(Value::as_array) {
        for anim in anims {
            if let Some(samplers) = anim.get("samplers").and_then(Value::as_array) {
                for s in samplers {
                    if let Some(ai) = s.get("input").and_then(Value::as_u64) {
                        let idx = ai as usize;
                        if seen_acc.insert(idx) {
                            input_accessors.push(idx);
                        }
                    }
                }
            }
        }
    }
    if input_accessors.is_empty() {
        return 0;
    }

    let mut buf_cache: std::collections::HashMap<usize, Vec<u8>> = std::collections::HashMap::new();
    let mut fixed = 0usize;
    let mut nudged_total = 0usize;

    for ai in input_accessors {
        let Some((bvi, acc_offset, component_type, count)) = gltf
            .get("accessors")
            .and_then(Value::as_array)
            .and_then(|a| a.get(ai))
            .and_then(|acc| {
                Some((
                    acc.get("bufferView")?.as_u64()? as usize,
                    acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    acc.get("componentType")?.as_u64()?,
                    acc.get("count")?.as_u64()? as usize,
                ))
            })
        else {
            continue;
        };
        if component_type != 5126 || count < 2 {
            continue;
        }
        let Some((bi, bv_offset, bv_stride)) = gltf
            .get("bufferViews")
            .and_then(Value::as_array)
            .and_then(|bvs| bvs.get(bvi))
            .and_then(|bv| {
                Some((
                    bv.get("buffer")?.as_u64()? as usize,
                    bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    bv.get("byteStride").and_then(Value::as_u64).unwrap_or(0) as usize,
                ))
            })
        else {
            continue;
        };
        if !buf_cache.contains_key(&bi) {
            let Some(uri) = gltf
                .get("buffers")
                .and_then(Value::as_array)
                .and_then(|bs| bs.get(bi))
                .and_then(|b| b.get("uri"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Ok((_, bytes)) = read_gltf_asset(workdir, uri) else {
                continue;
            };
            buf_cache.insert(bi, bytes);
        }
        let Some(raw) = buf_cache.get(&bi) else {
            continue;
        };
        let step = if bv_stride == 0 { 4 } else { bv_stride };
        let Some(start) = bv_offset.checked_add(acc_offset) else {
            continue;
        };
        let mut times = Vec::with_capacity(count);
        let mut valid = true;
        let mut bad = 0usize;
        for i in 0..count {
            let Some(pos) = start.checked_add(i * step) else {
                valid = false;
                break;
            };
            let Some(slice) = raw.get(pos..pos + 4) else {
                valid = false;
                break;
            };
            let mut v = f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]);
            if !v.is_finite() {
                v = if i > 0 { times[i - 1] + 1e-6 } else { 0.0 };
                bad += 1;
            } else if i > 0 && v <= times[i - 1] {
                v = times[i - 1] + 1e-6;
                bad += 1;
            }
            times.push(v);
        }
        if !valid || bad == 0 {
            continue;
        }

        let min_t = times[0];
        let max_t = times[count - 1];
        let mut new_bytes = Vec::with_capacity(count * 4);
        for &t in &times {
            new_bytes.extend_from_slice(&t.to_le_bytes());
        }
        let new_uri = format!(
            "data:application/octet-stream;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&new_bytes)
        );
        let new_bi = gltf["buffers"].as_array().map(Vec::len).unwrap_or(0);
        gltf["buffers"].as_array_mut().unwrap().push(serde_json::json!({
            "byteLength": new_bytes.len(),
            "uri": new_uri
        }));
        let new_bvi = gltf["bufferViews"].as_array().map(Vec::len).unwrap_or(0);
        gltf["bufferViews"].as_array_mut().unwrap().push(serde_json::json!({
            "buffer": new_bi,
            "byteOffset": 0,
            "byteLength": new_bytes.len()
        }));
        if let Some(acc) = gltf
            .get_mut("accessors")
            .and_then(Value::as_array_mut)
            .and_then(|accs| accs.get_mut(ai))
        {
            acc["bufferView"] = Value::from(new_bvi);
            acc["byteOffset"] = Value::from(0);
            acc["min"] = serde_json::json!([min_t]);
            acc["max"] = serde_json::json!([max_t]);
        }
        buf_cache.insert(new_bi, new_bytes);
        fixed += 1;
        nudged_total += bad;
    }

    if fixed > 0 {
        log(format!(
            "Sanitized {nudged_total} non-increasing animation timestamp(s) across {fixed} sampler(s)"
        ));
    }
    fixed
}

/// Pack a fixed-up glTF and its local buffers/images directly into GLB 2.0.
/// This skips Blender for the common glTF -> GLB path and keeps the exact
/// materials and texture channels already present in the glTF.
pub fn pack_glb(gltf_path: &Path, glb_path: &Path, log: &mut dyn FnMut(String)) -> Result<(), String> {
    let text = std::fs::read_to_string(gltf_path)
        .map_err(|e| format!("cannot read {}: {e}", gltf_path.display()))?;
    let mut document: Value = serde_json::from_str(&text)
        .map_err(|e| format!("glTF JSON is malformed: {e}"))?;
    if !document.is_object() {
        return Err("glTF root is not an object".into());
    }

    let folder = gltf_path.parent().unwrap_or_else(|| Path::new("."));
    let mut binary = Vec::new();
    let old_buffers = document
        .get("buffers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut buffer_bases = Vec::with_capacity(old_buffers.len());
    for (buffer_index, buffer) in old_buffers.iter().enumerate() {
        let Some(uri) = buffer.get("uri").and_then(Value::as_str) else {
            return Err(format!("buffer {buffer_index} has no URI to pack"));
        };
        let (_, bytes) = read_gltf_asset(folder, uri)?;
        let offset = append_aligned(&mut binary, &bytes)?;
        buffer_bases.push(offset);
    }

    if let Some(views) = document.get_mut("bufferViews").and_then(Value::as_array_mut) {
        for view in views {
            let old_index = view.get("buffer").and_then(Value::as_u64).unwrap_or(0) as usize;
            let base = *buffer_bases
                .get(old_index)
                .ok_or_else(|| format!("bufferView references missing buffer {old_index}"))?;
            let offset = view.get("byteOffset").and_then(Value::as_u64).unwrap_or(0);
            view["buffer"] = Value::from(0);
            view["byteOffset"] = Value::from(base + offset);
        }
    }

    let mut packed_images = 0usize;
    let mut deduped_images = 0usize;
    // Content-hash dedup (hash -> Vec<(byte_offset, byte_len, bufferView_index)>) with exact slice check.
    let mut image_dedup: std::collections::HashMap<u64, Vec<(usize, usize, usize)>> =
        std::collections::HashMap::new();
    let image_count = document
        .get("images")
        .and_then(Value::as_array)
        .map(Vec::len)
        .unwrap_or(0);
    for image_index in 0..image_count {
        let image = &document["images"][image_index];
        let Some(uri) = image.get("uri").and_then(Value::as_str).map(str::to_string) else {
            continue;
        };
        let existing_mime = image.get("mimeType").and_then(Value::as_str).map(str::to_string);
        let (data_mime, bytes) = read_gltf_asset(folder, &uri)?;
        let mime = match data_mime.or(existing_mime) {
            Some(mime) => mime,
            None => image_mime_type(&uri)?.to_string(),
        };
        let hash = fnv1a_64(&bytes);
        let reused_view = image_dedup.get(&hash).and_then(|cands| {
            cands.iter().find_map(|&(off, len, view_idx)| {
                (len == bytes.len() && binary.get(off..off + len) == Some(bytes.as_slice()))
                    .then_some(view_idx)
            })
        });
        let view_index = if let Some(existing_view) = reused_view {
            deduped_images += 1;
            existing_view
        } else {
            let offset = append_aligned(&mut binary, &bytes)?;
            let view_index = document
                .get("bufferViews")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            document
                .as_object_mut()
                .expect("glTF object checked above")
                .entry("bufferViews")
                .or_insert_with(|| Value::Array(Vec::new()))
                .as_array_mut()
                .expect("bufferViews array created above")
                .push(serde_json::json!({
                    "buffer": 0,
                    "byteOffset": offset,
                    "byteLength": bytes.len()
                }));
            image_dedup
                .entry(hash)
                .or_default()
                .push((offset as usize, bytes.len(), view_index));
            packed_images += 1;
            view_index
        };
        let image = &mut document["images"][image_index];
        image.as_object_mut().expect("image object checked above").remove("uri");
        image["bufferView"] = Value::from(view_index);
        image["mimeType"] = Value::String(mime);
    }

    if !binary.is_empty() {
        document["buffers"] = serde_json::json!([{ "byteLength": binary.len() }]);
    } else {
        document.as_object_mut().expect("glTF object checked above").remove("buffers");
    }

    if let Some(obj) = document.as_object_mut() {
        for key in ["textures", "images", "samplers"] {
            if obj.get(key).and_then(Value::as_array).map(Vec::is_empty).unwrap_or(false) {
                obj.remove(key);
            }
        }
    }
    set_fetch3d_generator(&mut document);

    let mut json = serde_json::to_vec(&document).map_err(|e| e.to_string())?;
    while json.len() % 4 != 0 {
        json.push(b' ');
    }
    while binary.len() % 4 != 0 {
        binary.push(0);
    }
    let has_binary = !binary.is_empty();
    let total_len = 12usize
        .checked_add(8 + json.len())
        .and_then(|len| if has_binary { len.checked_add(8 + binary.len()) } else { Some(len) })
        .ok_or_else(|| "GLB size overflow".to_string())?;
    let total_len = u32::try_from(total_len).map_err(|_| "GLB exceeds the 4 GiB limit".to_string())?;

    let mut glb = Vec::with_capacity(total_len as usize);
    glb.extend_from_slice(b"glTF");
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&total_len.to_le_bytes());
    glb.extend_from_slice(&(json.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes());
    glb.extend_from_slice(&json);
    if has_binary {
        glb.extend_from_slice(&(binary.len() as u32).to_le_bytes());
        glb.extend_from_slice(&0x004E4942u32.to_le_bytes());
        glb.extend_from_slice(&binary);
    }

    crate::net::write_atomic(glb_path, &glb)?;
    if deduped_images > 0 {
        log(format!(
            "GLB packed from the glTF: {packed_images} unique image(s) ({deduped_images} deduplicated), {} bytes",
            glb.len()
        ));
    } else {
        log(format!(
            "GLB packed from the glTF: {packed_images} image(s), {} bytes",
            glb.len()
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Channels {
    albedo: Option<usize>,
    normal: Option<usize>,
    emissive: Option<usize>,
    occlusion: Option<usize>,
    metal: Option<usize>,
}

/// On-disk file for a downloaded texture: the unscrambled PNG sibling when it
/// exists, otherwise the file as downloaded.
fn chosen_file(workdir: &Path, tex: &TextureFile) -> Option<String> {
    let png_name = format!("{}.png", stem_of(&tex.name));
    if textures_dir(workdir).join(&png_name).is_file() {
        return Some(png_name);
    }
    if textures_dir(workdir).join(&tex.name).is_file() {
        return Some(tex.name.clone());
    }
    None
}

fn classify(tex: &TextureFile) -> &'static str {
    let hay = format!("{} {}", tex.tex_name, tex.name).to_lowercase();
    // Skip Sketchfab's ground shadow plane AO texture so it never stains the model's occlusion slot.
    if hay.contains("internal_ground_ao") {
        return "ignore";
    }
    // Check explicit channel words (and common PBR abbreviations like _nrm, _rgh, _mtl, _ems)
    // before ambiguous "_metal" so material prefixes like "camo_metal_armor_Diffuse.jpg" don't misroute.
    if hay.contains("normal") || hay.contains("_nrm") || hay.contains("_norm") || hay.contains("_nor.") {
        "normal"
    } else if hay.contains("roughness") || hay.contains("_rough") || hay.contains("_rgh") || hay.contains("gloss") {
        "rough"
    } else if hay.contains("emissive")
        || hay.contains("emission")
        || hay.contains("emmission")
        || hay.contains("_emit")
        || hay.contains("_ems")
    {
        "emissive"
    } else if hay.contains("opacity")
        || hay.contains("transparency")
        || hay.contains("_alpha")
        || hay.contains("alphamap")
    {
        "opacity"
    } else if hay.contains("_ao") || hay.contains("occlusion") || hay.contains("ambientocclusion") {
        "occlusion"
    } else if hay.contains("basecolor")
        || hay.contains("base_color")
        || hay.contains("albedo")
        || hay.contains("diffuse")
        || hay.contains("_diff")
        || hay.contains("_col.")
        || hay.contains("_color")
    {
        "albedo_explicit"
    } else if hay.contains("metalness")
        || hay.contains("metallic")
        || hay.contains("_metal")
        || hay.contains("_mtl")
    {
        "metal"
    } else if hay.contains("specular")
        || hay.contains("_spec")
        || hay.contains("cavity")
        || hay.contains("displacement")
        || hay.contains("_disp")
        || hay.contains("height")
        || hay.contains("bump")
        || hay.contains("curvature")
        || hay.contains("thickness")
        || hay.contains("subsurface")
        || hay.contains("clearcoat")
        || hay.contains("sheen")
        || hay.contains("anisotropy")
        || hay.contains("glossiness")
        || hay.contains("fresnel")
        || hay.contains("specularf0")
    {
        "ignore"
    } else {
        "albedo"
    }
}

/// glTF packs roughness into G and metalness into B of one texture; Sketchfab
/// ships them separately, so merge them into `textures/metalrough.png`.
/// Missing channels are filled with the authoritative scalar factor (`rough_factor` / `metal_factor`).
fn build_metalrough_ex(
    workdir: &Path,
    rough: Option<&TextureFile>,
    metal: Option<&TextureFile>,
    force_invert_rough: bool,
    rough_factor: f64,
    metal_factor: f64,
    output_name: &str,
) -> Option<String> {
    let load_red = |tex: &TextureFile| -> Option<image::DynamicImage> {
        chosen_file(workdir, tex)
            .and_then(|name| image::open(textures_dir(workdir).join(name)).ok())
    };
    let rough_img = rough.and_then(load_red);
    let metal_img = metal.and_then(load_red);
    let base = rough_img.as_ref().or(metal_img.as_ref())?;
    let (w, h) = base.dimensions();
    let mut out = image::RgbImage::new(w, h);
    let rough_rgba = rough_img.as_ref().map(|i| i.to_rgba8());
    let metal_rgba = metal_img.as_ref().map(|i| i.to_rgba8());
    let fit = |src: &image::RgbaImage| -> image::RgbaImage {
        if src.dimensions() == (w, h) {
            src.clone()
        } else {
            image::imageops::resize(src, w, h, image::imageops::FilterType::Triangle)
        }
    };
    let rough_fit = rough_rgba.as_ref().map(fit);
    let metal_fit = metal_rgba.as_ref().map(fit);
    let rough_default = (rough_factor.clamp(0.0, 1.0) * 255.0).round() as u8;
    let metal_default = (metal_factor.clamp(0.0, 1.0) * 255.0).round() as u8;
    // A gloss map is inverse roughness.
    let invert_rough = force_invert_rough
        || rough
            .map(|t| format!("{} {}", t.tex_name, t.name).to_lowercase().contains("gloss"))
            .unwrap_or(false);
    for y in 0..h {
        for x in 0..w {
            let mut g = rough_fit
                .as_ref()
                .map(|i| i.get_pixel(x, y)[0])
                .unwrap_or(rough_default);
            if rough_fit.is_some() && invert_rough {
                g = 255 - g;
            }
            let b = metal_fit
                .as_ref()
                .map(|i| i.get_pixel(x, y)[0])
                .unwrap_or(metal_default);
            out.put_pixel(x, y, image::Rgb([255, g, b]));
        }
    }
    let dest = textures_dir(workdir).join(output_name);
    out.save(&dest).ok()?;
    Some(output_name.to_string())
}

/// Convert a Sketchfab DirectX normal map (`flipY: true`, -Y green) to glTF's
/// required OpenGL convention (+Y green) into a new PNG sibling (idempotent).
fn build_opengl_normal(workdir: &Path, normal: &TextureFile, output_name: &str) -> Option<String> {
    let src_name = chosen_file(workdir, normal)?;
    let mut img = image::open(textures_dir(workdir).join(src_name)).ok()?.to_rgb8();
    for pixel in img.pixels_mut() {
        pixel[1] = 255 - pixel[1];
    }
    let dest = textures_dir(workdir).join(output_name);
    img.save(&dest).ok()?;
    Some(output_name.to_string())
}

/// glTF has no standalone opacity texture, so bake an opacity map into the
/// alpha channel of the base-color image before wiring the material.
fn build_basecolor_alpha(
    workdir: &Path,
    albedo: Option<&TextureFile>,
    opacity: &TextureFile,
    invert_opacity: bool,
    output_name: &str,
) -> Option<String> {
    let load = |tex: &TextureFile| {
        chosen_file(workdir, tex)
            .and_then(|name| image::open(textures_dir(workdir).join(name)).ok())
            .map(|image| image.to_rgba8())
    };
    let albedo_image = albedo.and_then(load);
    let opacity_image = load(opacity)?;
    let (width, height) = albedo_image
        .as_ref()
        .map(|image| image.dimensions())
        .unwrap_or_else(|| opacity_image.dimensions());
    if width == 0 || height == 0 {
        return None;
    }

    let base = albedo_image
        .map(|image| {
            if image.dimensions() == (width, height) {
                image
            } else {
                image::imageops::resize(&image, width, height, image::imageops::FilterType::Triangle)
            }
        })
        .unwrap_or_else(|| image::RgbaImage::from_pixel(width, height, image::Rgba([255; 4])));
    let alpha = if opacity_image.dimensions() == (width, height) {
        opacity_image
    } else {
        image::imageops::resize(
            &opacity_image,
            width,
            height,
            image::imageops::FilterType::Triangle,
        )
    };
    let mut combined = base;
    for (x, y, pixel) in combined.enumerate_pixels_mut() {
        let mut opacity = alpha.get_pixel(x, y)[0];
        if invert_opacity {
            opacity = 255 - opacity;
        }
        pixel[3] = ((u16::from(pixel[3]) * u16::from(opacity)) / 255) as u8;
    }

    let output = textures_dir(workdir).join(output_name);
    combined.save(&output).ok()?;
    Some(output_name.to_string())
}

fn prune_unused_textures(gltf: &Value, workdir: &Path) -> usize {
    let mut used = std::collections::HashSet::new();
    if let Some(images) = gltf.get("images").and_then(Value::as_array) {
        for img in images {
            if let Some(uri) = img.get("uri").and_then(Value::as_str) {
                if let Some(name) = uri.rsplit('/').next() {
                    if !name.is_empty() && !uri.starts_with("data:") {
                        used.insert(name.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    if used.is_empty() {
        return 0;
    }
    let tex_dir = textures_dir(workdir);
    let Ok(entries) = std::fs::read_dir(&tex_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if !used.contains(&name) && std::fs::remove_file(&p).is_ok() {
            removed += 1;
        }
    }
    removed
}

fn transparent_name(name: &str) -> bool {
    let name = name.to_lowercase();
    name.contains("glass") || name.contains("transparent") || name.contains("translucent")
}

fn ensure_material_fidelity(material: &mut Value, opacity_mode: Option<&str>) {
    let Some(object) = material.as_object_mut() else {
        return;
    };
    // osgconv copies Sketchfab's legacy diffuse placeholder scalar (e.g. 0.157 on Old Chest,
    // 0.4 on Corgi) into baseColorFactor, darkening baseColorTexture by up to 6x in glTF 2.0.
    if let Some(pbr) = object.get_mut("pbrMetallicRoughness").and_then(Value::as_object_mut) {
        if pbr.contains_key("baseColorTexture") {
            if let Some(factor) = pbr.get_mut("baseColorFactor").and_then(Value::as_array_mut) {
                if factor.len() >= 3 {
                    let (r, g, b) = (
                        factor[0].as_f64().unwrap_or(1.0),
                        factor[1].as_f64().unwrap_or(1.0),
                        factor[2].as_f64().unwrap_or(1.0),
                    );
                    let is_gray_dark = (r - g).abs() < 0.01 && (g - b).abs() < 0.01 && r < 0.99;
                    if is_gray_dark {
                        factor[0] = Value::from(1.0);
                        factor[1] = Value::from(1.0);
                        factor[2] = Value::from(1.0);
                    }
                }
                // osgconv emits baseColorFactor[3]=0.0 on some alpha-blended materials (e.g. Grey Knight CLOAK),
                // which multiplies baseColorTexture's baked alpha channel to 0 and makes the mesh invisible.
                if factor.len() >= 4 && factor[3].as_f64().unwrap_or(1.0) <= 0.001 {
                    factor[3] = Value::from(1.0);
                }
            }
        }
    }
    let name = object.get("name").and_then(Value::as_str).unwrap_or_default();
    let factor_alpha = object
        .get("pbrMetallicRoughness")
        .and_then(|pbr| pbr.get("baseColorFactor"))
        .and_then(Value::as_array)
        .and_then(|factor| factor.get(3))
        .and_then(Value::as_f64)
        .unwrap_or(1.0);
    let existing_mask = object
        .get("alphaMode")
        .and_then(Value::as_str)
        .is_some_and(|m| m.eq_ignore_ascii_case("MASK"));
    let alpha_mode = opacity_mode.or_else(|| {
        if existing_mask {
            Some("MASK")
        } else {
            (factor_alpha < 0.999 || transparent_name(name)).then_some("BLEND")
        }
    });
    if let Some(mode) = alpha_mode {
        object.insert("alphaMode".into(), Value::String(mode.into()));
        if mode == "MASK" {
            object.entry("alphaCutoff").or_insert(Value::from(0.5));
        }
        object.insert("doubleSided".into(), Value::Bool(true));
    }

    let has_emission = object.contains_key("emissiveTexture")
        || object
            .get("emissiveFactor")
            .and_then(Value::as_array)
            .map(|factor| factor.iter().any(|value| value.as_f64().unwrap_or(0.0) > 0.0))
            .unwrap_or(false);
    if has_emission {
        if object.contains_key("emissiveTexture") {
            object
                .entry("emissiveFactor")
                .or_insert_with(|| serde_json::json!([1.0, 1.0, 1.0]));
        }
        let extensions = object
            .entry("extensions")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if let Some(extensions) = extensions.as_object_mut() {
            let strength = extensions
                .entry("KHR_materials_emissive_strength")
                .or_insert_with(|| serde_json::json!({}));
            if let Some(strength) = strength.as_object_mut() {
                strength.entry("emissiveStrength").or_insert(Value::from(2.0));
            }
        }
    }
}

fn material_key(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn material_tokens(value: &str) -> Vec<String> {
    value
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .filter(|t| {
            !matches!(
                t.as_str(),
                "material"
                    | "mat"
                    | "shader"
                    | "m"
                    | "sg"
                    | "albedo"
                    | "diffuse"
                    | "diff"
                    | "basecolor"
                    | "base"
                    | "color"
                    | "col"
                    | "normal"
                    | "norm"
                    | "nrm"
                    | "roughness"
                    | "rough"
                    | "metallic"
                    | "metal"
                    | "metalness"
                    | "specular"
                    | "spec"
                    | "ao"
                    | "occlusion"
                    | "emissive"
                    | "emission"
                    | "emit"
                    | "opacity"
                    | "alpha"
                    | "translucency"
                    | "translucent"
                    | "mask"
                    | "aorm"
                    | "orm"
                    | "d"
                    | "n"
                    | "r"
                    | "t"
                    | "tex"
                    | "texture"
                    | "png"
                    | "jpg"
                    | "jpeg"
                    | "tga"
            )
        })
        .collect()
}

fn material_for_texture(tex: &TextureFile, material_names: &[String]) -> Option<usize> {
    let texture_keys = [material_key(&tex.tex_name), material_key(&stem_of(&tex.name))];
    let tex_tokens = material_tokens(&tex.tex_name);
    let tex_is_glass = transparent_name(&tex.tex_name);
    let mut best: Option<(usize, i32)> = None;
    for (index, name) in material_names.iter().enumerate() {
        let mk = material_key(name);
        if mk.len() < 3 {
            continue;
        }
        let mat_is_glass = transparent_name(name);
        let mut score: Option<i32> = None;
        for texture_key in &texture_keys {
            if texture_key.is_empty() {
                continue;
            }
            let s = if texture_key == &mk {
                Some(10_000 + mk.len() as i32)
            } else if texture_key.len() >= mk.len() + 3 && texture_key.contains(&mk) {
                Some(5_000 + mk.len() as i32)
            } else if mk.len() >= texture_key.len() + 3 && mk.contains(texture_key) {
                Some(5_000 + texture_key.len() as i32)
            } else {
                None
            };
            if let Some(val) = s {
                score = Some(score.map_or(val, |c| c.max(val)));
            }
        }
        if score.is_none() && !tex_tokens.is_empty() {
            let mat_tokens = material_tokens(name);
            let shared: i32 = mat_tokens
                .iter()
                .filter(|t| tex_tokens.iter().any(|tt| tt == *t))
                .map(|t| (t.len() as i32).max(2))
                .sum();
            if shared >= 3 {
                // Penalize glass materials stealing opaque body textures when a non-glass match shares the same tokens.
                let penalty = if mat_is_glass && !tex_is_glass { -2 } else { 0 };
                score = Some(shared * 10 + penalty);
            }
        }
        if let Some(val) = score {
            if best.map(|(_, current)| val > current).unwrap_or(true) {
                best = Some((index, val));
            }
        }
    }
    best.map(|(index, _)| index)
}

fn texture_uid_from_str(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let idx = lower.find("textures/")?;
    let rest = &lower[idx + "textures/".len()..];
    let uid = rest.split(['/', '?', '#']).next()?;
    if uid.len() >= 16 && uid.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(uid.to_string())
    } else {
        None
    }
}

fn match_material_index_for_node(node_name: &str, material_names: &[String]) -> Option<usize> {
    let nk = material_key(node_name);
    if nk.is_empty() {
        return None;
    }
    let mut best: Option<(usize, usize)> = None;
    for (idx, mat) in material_names.iter().enumerate() {
        let mk = material_key(mat);
        if mk.is_empty() {
            continue;
        }
        let score = if nk == mk {
            Some(10_000 + mk.len())
        } else if nk.contains(&mk) {
            Some(mk.len())
        } else {
            None
        };
        if let Some(s) = score {
            if best.map(|(_, cur)| s > cur).unwrap_or(true) {
                best = Some((idx, s));
            }
        }
    }
    best.map(|(i, _)| i)
}

fn collect_osg_stateset_bindings(
    node: &Value,
    parent_name: &str,
    material_names: &[String],
    out: &mut std::collections::HashMap<String, usize>,
) {
    match node {
        Value::Object(map) => {
            let mut next_parent = parent_name;
            for key in ["osg.Geometry", "osg.Node", "osg.MatrixTransform"] {
                if let Some(name) = map
                    .get(key)
                    .and_then(|v| v.get("Name"))
                    .and_then(Value::as_str)
                {
                    next_parent = name;
                }
            }
            if let Some(ss) = map.get("osg.StateSet").and_then(Value::as_object) {
                if let Some(tex_list) = ss.get("TextureAttributeList").and_then(Value::as_array) {
                    if let Some(mat_idx) = match_material_index_for_node(next_parent, material_names) {
                        for slot in tex_list {
                            let Some(items) = slot.as_array() else { continue };
                            for item in items {
                                if let Some(file) = item
                                    .get("osg.Texture")
                                    .and_then(|t| t.get("File"))
                                    .and_then(Value::as_str)
                                {
                                    if let Some(uid) = texture_uid_from_str(file) {
                                        out.entry(uid).or_insert(mat_idx);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            for v in map.values() {
                collect_osg_stateset_bindings(v, next_parent, material_names, out);
            }
        }
        Value::Array(arr) => {
            for v in arr {
                collect_osg_stateset_bindings(v, parent_name, material_names, out);
            }
        }
        _ => {}
    }
}

fn osgjs_texture_materials(
    workdir: &Path,
    material_names: &[String],
) -> std::collections::HashMap<String, usize> {
    let mut map = std::collections::HashMap::new();
    if material_names.is_empty() {
        return map;
    }
    let osg_path = [
        workdir.join("file.osgjs"),
        workdir.join("_source").join("file.osgjs"),
    ]
    .into_iter()
    .find(|p| p.is_file());
    let Some(path) = osg_path else {
        return map;
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return map;
    };
    let Ok(doc) = serde_json::from_str::<Value>(&text) else {
        return map;
    };
    collect_osg_stateset_bindings(&doc, "", material_names, &mut map);
    map
}

fn load_material_bindings(workdir: &Path) -> Vec<Value> {
    for candidate in [
        workdir.join("material_bindings.json"),
        workdir.join("_source").join("material_bindings.json"),
    ] {
        if let Ok(text) = std::fs::read_to_string(&candidate) {
            if let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(&text) {
                return arr;
            }
        }
    }
    Vec::new()
}

fn find_binding_for_material<'a>(bindings: &'a [Value], mat_name: &str, mat_count: usize) -> Option<&'a Value> {
    if bindings.is_empty() {
        return None;
    }
    if mat_count == 1 && bindings.len() == 1 {
        return bindings.first();
    }
    let mk = material_key(mat_name);
    if mk.is_empty() {
        return None;
    }
    let mat_tokens = material_tokens(mat_name);
    let mut best: Option<(&Value, i32)> = None;
    for b in bindings {
        let Some(bname) = b.get("name").and_then(Value::as_str) else { continue };
        let bk = material_key(bname);
        if bk.is_empty() {
            continue;
        }
        let score = if bk == mk {
            10_000 + bk.len() as i32
        } else if bk.len() >= 3 && mk.len() >= bk.len() && mk.contains(&bk) {
            5_000 + bk.len() as i32 - (mk.len() - bk.len()) as i32
        } else if mk.len() >= 3 && bk.len() >= mk.len() && bk.contains(&mk) {
            5_000 + mk.len() as i32 - (bk.len() - mk.len()) as i32
        } else if !mat_tokens.is_empty() {
            let btokens = material_tokens(bname);
            let shared: i32 = mat_tokens
                .iter()
                .filter(|t| btokens.iter().any(|bt| bt == *t))
                .map(|t| (t.len() as i32).max(2))
                .sum();
            if shared >= 3 { shared * 10 } else { continue }
        } else {
            continue;
        };
        if best.map(|(_, cur)| score > cur).unwrap_or(true) {
            best = Some((b, score));
        }
    }
    best.map(|(b, _)| b)
}

/// Append images/textures and bind each Sketchfab texture group to the glTF
/// material using authoritative `material_bindings.json` (`options.materials`) first,
/// then `file.osgjs` StateSet UIDs, falling back to closest material-name matching.
fn inject_textures(
    gltf: &mut Value,
    workdir: &Path,
    textures: &[TextureFile],
    log: &mut dyn FnMut(String),
) -> usize {
    if !gltf.is_object() {
        return 0;
    }
    {
        let object = gltf.as_object_mut().unwrap();
        let materials = object
            .entry("materials")
            .or_insert_with(|| Value::Array(Vec::new()));
        if materials.as_array().map(Vec::is_empty).unwrap_or(true) {
            *materials = serde_json::json!([{
                "name": "Fetch3D material",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [1.0, 1.0, 1.0, 1.0],
                    "metallicFactor": 1.0,
                    "roughnessFactor": 1.0
                }
            }]);
        }
        object.entry("samplers").or_insert_with(|| {
            Value::Array(vec![serde_json::json!({
                "magFilter": 9729,
                "minFilter": 9987,
                "wrapS": 10497,
                "wrapT": 10497
            })])
        });
        object.entry("images").or_insert_with(|| Value::Array(Vec::new()));
        object.entry("textures").or_insert_with(|| Value::Array(Vec::new()));
    }

    let material_names: Vec<String> = gltf["materials"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|material| {
            material
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
        .collect();
    let bindings = load_material_bindings(workdir);
    let mut tex_by_uid: std::collections::HashMap<String, &TextureFile> =
        std::collections::HashMap::new();
    for tex in textures {
        if !tex.tex_uid.is_empty() {
            tex_by_uid.entry(tex.tex_uid.to_ascii_lowercase()).or_insert(tex);
        }
        if let Some(url_uid) = texture_uid_from_str(&tex.url) {
            tex_by_uid.entry(url_uid).or_insert(tex);
        }
    }

    let osg_map = osgjs_texture_materials(workdir, &material_names);
    let mut groups = vec![Vec::<&TextureFile>::new(); material_names.len()];
    let mut unmatched = 0usize;
    let mut osg_matched = 0usize;
    let mut skipped_unbound = 0usize;

    // Collect every texture UID claimed by an authoritative material binding so
    // fallback heuristics for any unmatched glTF material never steal bound textures.
    let mut claimed_uids = std::collections::HashSet::new();
    let mut mat_has_binding = vec![false; material_names.len()];
    for (idx, name) in material_names.iter().enumerate() {
        if let Some(b) = find_binding_for_material(&bindings, name, material_names.len()) {
            mat_has_binding[idx] = true;
            if let Some(ch_map) = b.get("channels").and_then(Value::as_object) {
                for ch in ch_map.values() {
                    if let Some(uid) = ch.get("uid").and_then(Value::as_str) {
                        claimed_uids.insert(uid.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    let needs_fallback = mat_has_binding.iter().any(|&has| !has);
    if needs_fallback {
        for tex in textures {
            let tuid = if !tex.tex_uid.is_empty() {
                Some(tex.tex_uid.to_ascii_lowercase())
            } else {
                texture_uid_from_str(&tex.url)
            };
            if let Some(u) = &tuid {
                if claimed_uids.contains(u) {
                    continue;
                }
            }
            let exact = texture_uid_from_str(&tex.url).and_then(|uid| osg_map.get(&uid).copied());
            if let Some(index) = exact {
                if !mat_has_binding[index] {
                    groups[index].push(tex);
                    osg_matched += 1;
                }
                continue;
            }
            if let Some(index) = material_for_texture(tex, &material_names) {
                if !mat_has_binding[index] {
                    groups[index].push(tex);
                }
            } else if !osg_map.is_empty() {
                // Skip orphan/alternate-resolution textures (e.g. 2K copies when osgjs binds 4K).
                skipped_unbound += 1;
            } else if let Some(first_unmatched) = mat_has_binding.iter().position(|&h| !h) {
                if material_names.len() > 1 {
                    unmatched += 1;
                }
                groups[first_unmatched].push(tex);
            }
        }
    }

    // Clear stale orphan images/textures from osgconv when rebuilding with authoritative bindings.
    if !bindings.is_empty() && !textures.is_empty() {
        if let Some(obj) = gltf.as_object_mut() {
            obj.insert("images".into(), Value::Array(Vec::new()));
            obj.insert("textures".into(), Value::Array(Vec::new()));
        }
    }
    if osg_matched > 0 {
        if skipped_unbound > 0 {
            log(format!(
                "Matched {osg_matched} texture(s) via file.osgjs StateSet (skipped {skipped_unbound} unbound/duplicate texture(s))"
            ));
        } else {
            log(format!(
                "Matched {osg_matched} texture(s) via file.osgjs StateSet"
            ));
        }
    }
    if unmatched > 0 {
        log(format!(
            "{unmatched} texture(s) had no material-name match; assigned them to material 0"
        ));
    }

    fn push_texture(obj: &mut serde_json::Map<String, Value>, file: &str, name: &str) -> usize {
        let image_idx = obj["images"].as_array().map(Vec::len).unwrap_or(0);
        let mut image = serde_json::json!({ "uri": format!("textures/{file}") });
        if !name.is_empty() {
            image["name"] = Value::String(name.to_string());
        }
        obj["images"].as_array_mut().unwrap().push(image);
        let texture_idx = obj["textures"].as_array().map(Vec::len).unwrap_or(0);
        obj["textures"].as_array_mut().unwrap().push(serde_json::json!({
            "source": image_idx,
            "sampler": 0
        }));
        texture_idx
    }

    let Some(object) = gltf.as_object_mut() else { return 0 };
    let mut wired = 0usize;
    let mut auth_mats = 0usize;
    let mat_count = material_names.len();
    for (material_index, group) in groups.iter().enumerate() {
        let mut channels = Channels::default();
        let mut albedo_source: Option<&TextureFile> = None;
        let mut opacity_source = None;
        let mut rough_source = None;
        let mut metal_source = None;
        let mut gloss_is_rough = false;
        let mut opacity_invert = false;
        let mut opacity_mode: Option<&'static str> = None;
        let mut opacity_cutoff: Option<f64> = None;
        let mut opacity_scalar: Option<f64> = None;
        let mut albedo_scalar: Option<[f64; 3]> = None;
        let mut metal_scalar: f64 = 0.0;
        let mut rough_scalar: f64 = 1.0;
        let mut has_metal_scalar = false;
        let mut has_rough_scalar = false;
        let mut emissive_scalar: Option<([f64; 3], f64)> = None;
        let mut emissive_strength: Option<f64> = None;
        let mut force_double_sided = false;
        let mut used_binding = false;

        if let Some(binding) = find_binding_for_material(&bindings, &material_names[material_index], mat_count) {
            if binding.get("double_sided").and_then(Value::as_bool) == Some(true) {
                force_double_sided = true;
            }
            if let Some(ch_map) = binding.get("channels").and_then(Value::as_object) {
                used_binding = true;
                auth_mats += 1;
                let lookup = |name: &str| -> Option<(String, &TextureFile)> {
                    let uid = ch_map.get(name)?.get("uid")?.as_str()?.to_ascii_lowercase();
                    let tf = *tex_by_uid.get(&uid)?;
                    Some((uid, tf))
                };
                let color_of = |name: &str| -> Option<[f64; 3]> {
                    let arr = ch_map.get(name)?.get("color")?.as_array()?;
                    if arr.len() < 3 {
                        return None;
                    }
                    Some([arr[0].as_f64()?, arr[1].as_f64()?, arr[2].as_f64()?])
                };
                let factor_of = |name: &str| -> Option<f64> {
                    ch_map.get(name)?.get("factor")?.as_f64()
                };

                let albedo_pair = lookup("AlbedoPBR")
                    .or_else(|| lookup("DiffusePBR"))
                    .or_else(|| lookup("DiffuseColor"));
                let albedo_uid = albedo_pair.as_ref().map(|(u, _)| u.clone());
                if let Some((_, tex)) = albedo_pair {
                    if let Some(file) = chosen_file(workdir, tex) {
                        channels.albedo = Some(push_texture(object, &file, &tex.tex_name));
                        albedo_source = Some(tex);
                        wired += 1;
                    }
                } else {
                    albedo_scalar = color_of("AlbedoPBR")
                        .or_else(|| color_of("DiffusePBR"))
                        .or_else(|| color_of("DiffuseColor"));
                }

                // Guard against Sketchfab authoring bugs where the same albedo UID is mirrored onto
                // Metalness/Roughness/Normal/AO/Emissive channels (e.g. Mega Wyvern).
                let distinct = |name: &str| -> Option<&TextureFile> {
                    let (uid, tex) = lookup(name)?;
                    if albedo_uid.as_deref() == Some(uid.as_str()) {
                        return None;
                    }
                    Some(tex)
                };
                if let Some(tex) = distinct("NormalMap") {
                    let flip_y = ch_map
                        .get("NormalMap")
                        .and_then(|n| n.get("flip_y"))
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let file_opt = if flip_y {
                        build_opengl_normal(workdir, tex, &format!("normal-gl-{material_index:02}.png"))
                            .or_else(|| chosen_file(workdir, tex))
                    } else {
                        chosen_file(workdir, tex)
                    };
                    if let Some(file) = file_opt {
                        channels.normal = Some(push_texture(object, &file, &tex.tex_name));
                        wired += 1;
                    }
                }
                if let Some(tex) = distinct("EmitColor") {
                    let ef = factor_of("EmitColor").unwrap_or(1.0);
                    if ef > 0.0 {
                        if let Some(file) = chosen_file(workdir, tex) {
                            channels.emissive = Some(push_texture(object, &file, &tex.tex_name));
                            emissive_strength = Some(ef);
                            wired += 1;
                        }
                    }
                } else if let Some(col) = color_of("EmitColor") {
                    let ef = factor_of("EmitColor").unwrap_or(1.0);
                    if ef > 0.0 && (col[0] > 0.0 || col[1] > 0.0 || col[2] > 0.0) {
                        emissive_scalar = Some((col, ef));
                    }
                }
                if let Some(tex) = distinct("AOPBR") {
                    if let Some(file) = chosen_file(workdir, tex) {
                        channels.occlusion = Some(push_texture(object, &file, &tex.tex_name));
                        wired += 1;
                    }
                }
                if let Some(tex) = distinct("MetalnessPBR") {
                    metal_source = Some(tex);
                } else if let Some(f) = factor_of("MetalnessPBR") {
                    metal_scalar = f.clamp(0.0, 1.0);
                    has_metal_scalar = true;
                }
                if let Some(tex) = distinct("RoughnessPBR") {
                    rough_source = Some(tex);
                } else if let Some(tex) = distinct("GlossinessPBR") {
                    rough_source = Some(tex);
                    gloss_is_rough = true;
                } else if let Some(f) = factor_of("RoughnessPBR") {
                    rough_scalar = f.clamp(0.0, 1.0);
                    has_rough_scalar = true;
                } else if let Some(g) = factor_of("GlossinessPBR") {
                    rough_scalar = (1.0 - g).clamp(0.0, 1.0);
                    has_rough_scalar = true;
                }
                if let Some(op_ch) = ch_map.get("Opacity").and_then(Value::as_object) {
                    let is_mask = op_ch
                        .get("type")
                        .and_then(Value::as_str)
                        .map(|t| t.to_ascii_lowercase().contains("mask"))
                        .unwrap_or(false);
                    opacity_invert = op_ch.get("invert").and_then(Value::as_bool).unwrap_or(false);
                    let mode = if is_mask { "MASK" } else { "BLEND" };
                    if let Some((op_uid, op_tex)) = lookup("Opacity") {
                        if albedo_uid.as_deref() == Some(op_uid.as_str()) {
                            // Alpha is already stored inside the albedo PNG itself (hair/foliage/decals).
                            opacity_mode = Some(mode);
                        } else {
                            opacity_source = Some(op_tex);
                            opacity_mode = Some(mode);
                        }
                    }
                    // For alphaMask, Opacity.factor is the alphaCutoff threshold (not an alpha
                    // multiplier on baseColorFactor[3]); multiplying would make solid armor ghostly.
                    if let Some(f) = factor_of("Opacity") {
                        if is_mask {
                            if f > 0.0 && f < 1.0 {
                                opacity_cutoff = Some(f.clamp(0.0, 1.0));
                            }
                        } else if f < 0.999 {
                            opacity_scalar = Some(f.clamp(0.0, 1.0));
                            if opacity_mode.is_none() {
                                opacity_mode = Some("BLEND");
                            }
                        }
                    }
                }
            }
        }

        if !used_binding {
            let mut albedo_is_explicit = false;
            for tex in group {
                let kind = classify(tex);
                match kind {
                    "rough" => {
                        rough_source.get_or_insert(*tex);
                        continue;
                    }
                    "metal" => {
                        metal_source.get_or_insert(*tex);
                        continue;
                    }
                    "opacity" => {
                        opacity_source.get_or_insert(*tex);
                        continue;
                    }
                    "ignore" => {
                        continue;
                    }
                    _ => {}
                }
                let Some(file) = chosen_file(workdir, tex) else { continue };
                match kind {
                    "normal" => {
                        if channels.normal.is_none() {
                            channels.normal = Some(push_texture(object, &file, &tex.tex_name));
                            wired += 1;
                        }
                    }
                    "emissive" => {
                        if channels.emissive.is_none() {
                            channels.emissive = Some(push_texture(object, &file, &tex.tex_name));
                            wired += 1;
                        }
                    }
                    "occlusion" => {
                        if channels.occlusion.is_none() {
                            channels.occlusion = Some(push_texture(object, &file, &tex.tex_name));
                            wired += 1;
                        }
                    }
                    "albedo_explicit" => {
                        if !albedo_is_explicit {
                            channels.albedo = Some(push_texture(object, &file, &tex.tex_name));
                            albedo_source = Some(*tex);
                            albedo_is_explicit = true;
                            wired += 1;
                        }
                    }
                    _ => {
                        if channels.albedo.is_none() {
                            channels.albedo = Some(push_texture(object, &file, &tex.tex_name));
                            albedo_source = Some(*tex);
                            wired += 1;
                        }
                    }
                };
            }
        }

        if rough_source.is_some() || metal_source.is_some() {
            let filename = format!("metalrough-{material_index:02}.png");
            if let Some(file) = build_metalrough_ex(
                workdir,
                rough_source,
                metal_source,
                gloss_is_rough,
                rough_scalar,
                metal_scalar,
                &filename,
            ) {
                let texture_idx = push_texture(object, &file, "metalrough");
                channels.metal = Some(texture_idx);
                wired += 1;
            }
        }

        let opacity_mode = if let Some(opacity) = opacity_source {
            let name = format!("{} {}", opacity.tex_name, opacity.name).to_lowercase();
            let mode = opacity_mode.unwrap_or_else(|| {
                if name.contains("mask") || name.contains("cutout") {
                    "MASK"
                } else {
                    "BLEND"
                }
            });
            let filename = format!("basecolor-alpha-{material_index:02}.png");
            if let Some(file) = build_basecolor_alpha(
                workdir,
                albedo_source,
                opacity,
                opacity_invert,
                &filename,
            ) {
                channels.albedo = Some(push_texture(object, &file, "basecolor-alpha"));
                wired += 1;
                Some(mode)
            } else {
                log(format!("Opacity map {} could not be combined", opacity.name));
                None
            }
        } else {
            opacity_mode
        };

        let Some(materials) = object.get_mut("materials").and_then(Value::as_array_mut) else {
            continue;
        };
        let Some(material) = materials.get_mut(material_index) else {
            continue;
        };
        let Some(material_object) = material.as_object_mut() else {
            continue;
        };
        let pbr = material_object
            .entry("pbrMetallicRoughness")
            .or_insert_with(|| serde_json::json!({}));
        if let Some(index) = channels.albedo {
            pbr["baseColorTexture"] = serde_json::json!({ "index": index });
            if albedo_source.is_none() {
                if let Some(col) = albedo_scalar {
                    let alpha = opacity_scalar.unwrap_or(1.0);
                    pbr["baseColorFactor"] = serde_json::json!([col[0], col[1], col[2], alpha]);
                } else if let Some(alpha) = opacity_scalar {
                    pbr["baseColorFactor"] = serde_json::json!([1.0, 1.0, 1.0, alpha]);
                }
            } else {
                // osgconv copies Sketchfab's legacy DiffuseColor viewport-placeholder tint
                // (including saturated colors) into baseColorFactor; reset RGB to white when
                // an explicit albedo texture is bound while keeping any scalar opacity factor.
                let alpha = opacity_scalar.unwrap_or(1.0);
                pbr["baseColorFactor"] = serde_json::json!([1.0, 1.0, 1.0, alpha]);
            }
        } else if let Some(col) = albedo_scalar {
            let alpha = opacity_scalar.unwrap_or(1.0);
            pbr["baseColorFactor"] = serde_json::json!([col[0], col[1], col[2], alpha]);
        } else if let Some(alpha) = opacity_scalar {
            if let Some(arr) = pbr.get_mut("baseColorFactor").and_then(Value::as_array_mut) {
                if arr.len() >= 4 {
                    arr[3] = Value::from(alpha);
                }
            } else {
                pbr["baseColorFactor"] = serde_json::json!([1.0, 1.0, 1.0, alpha]);
            }
        }
        if let Some(index) = channels.metal {
            pbr["metallicRoughnessTexture"] = serde_json::json!({ "index": index });
            pbr["metallicFactor"] = Value::from(1.0);
            pbr["roughnessFactor"] = Value::from(1.0);
        } else {
            if has_metal_scalar {
                pbr["metallicFactor"] = Value::from(metal_scalar);
            }
            if has_rough_scalar {
                pbr["roughnessFactor"] = Value::from(rough_scalar);
            }
        }
        if let Some(index) = channels.normal {
            material_object.insert(
                "normalTexture".into(),
                serde_json::json!({ "index": index, "scale": 1.0 }),
            );
        }
        if let Some(index) = channels.emissive {
            material_object.insert("emissiveTexture".into(), serde_json::json!({ "index": index }));
            material_object.insert("emissiveFactor".into(), serde_json::json!([1.0, 1.0, 1.0]));
            if let Some(ef) = emissive_strength {
                let exts = material_object
                    .entry("extensions")
                    .or_insert_with(|| Value::Object(serde_json::Map::new()));
                if let Some(ext_obj) = exts.as_object_mut() {
                    ext_obj.insert(
                        "KHR_materials_emissive_strength".into(),
                        serde_json::json!({ "emissiveStrength": ef }),
                    );
                }
            }
        } else if let Some((col, ef)) = emissive_scalar {
            material_object.insert("emissiveFactor".into(), serde_json::json!([col[0], col[1], col[2]]));
            let exts = material_object
                .entry("extensions")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if let Some(ext_obj) = exts.as_object_mut() {
                ext_obj.insert(
                    "KHR_materials_emissive_strength".into(),
                    serde_json::json!({ "emissiveStrength": ef }),
                );
            }
        }
        if let Some(index) = channels.occlusion {
            material_object.insert("occlusionTexture".into(), serde_json::json!({ "index": index }));
        }
        if force_double_sided {
            material_object.insert("doubleSided".into(), Value::Bool(true));
        }
        if let Some(cutoff) = opacity_cutoff {
            material_object.insert("alphaCutoff".into(), Value::from(cutoff));
        }
        ensure_material_fidelity(material, opacity_mode);
    }

    if let Some(meshes) = object.get_mut("meshes").and_then(Value::as_array_mut) {
        for mesh in meshes {
            if let Some(primitives) = mesh.get_mut("primitives").and_then(Value::as_array_mut) {
                for primitive in primitives {
                    if primitive.get("material").is_none() {
                        primitive["material"] = Value::from(0);
                    }
                }
            }
        }
    }

    if object
        .get("images")
        .and_then(Value::as_array)
        .map(Vec::is_empty)
        .unwrap_or(true)
        && object
            .get("textures")
            .and_then(Value::as_array)
            .map(Vec::is_empty)
            .unwrap_or(true)
    {
        object.remove("images");
        object.remove("textures");
        object.remove("samplers");
    }

    if auth_mats > 0 {
        log(format!(
            "Applied authoritative Sketchfab material bindings to {auth_mats}/{} material(s)",
            groups.len()
        ));
    }
    log(format!(
        "Wired {wired} texture channel(s) across {} glTF material(s)",
        groups.len()
    ));
    wired
}

fn read_scalar_indices(
    raw: &[u8],
    offset: usize,
    stride: usize,
    component_type: u64,
    count: usize,
) -> Option<Vec<u32>> {
    let elem_size = match component_type {
        5121 => 1, // UNSIGNED_BYTE
        5123 => 2, // UNSIGNED_SHORT
        5125 => 4, // UNSIGNED_INT
        _ => return None,
    };
    let step = if stride == 0 { elem_size } else { stride };
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let pos = offset.checked_add(i.checked_mul(step)?)?;
        let slice = raw.get(pos..pos.checked_add(elem_size)?)?;
        let val = match component_type {
            5121 => slice[0] as u32,
            5123 => u16::from_le_bytes([slice[0], slice[1]]) as u32,
            5125 => u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]),
            _ => unreachable!(),
        };
        out.push(val);
    }
    Some(out)
}

fn encode_indices_data_uri(indices: &[u32]) -> (u64, Vec<u8>, u32, u32) {
    let mut min_v = u32::MAX;
    let mut max_v = 0u32;
    for &idx in indices {
        if idx < min_v {
            min_v = idx;
        }
        if idx > max_v {
            max_v = idx;
        }
    }
    if indices.is_empty() {
        return (5123, Vec::new(), 0, 0);
    }
    if max_v <= u16::MAX as u32 {
        let mut bytes = Vec::with_capacity(indices.len() * 2);
        for &idx in indices {
            bytes.extend_from_slice(&(idx as u16).to_le_bytes());
        }
        (5123, bytes, min_v, max_v)
    } else {
        let mut bytes = Vec::with_capacity(indices.len() * 4);
        for &idx in indices {
            bytes.extend_from_slice(&idx.to_le_bytes());
        }
        (5125, bytes, min_v, max_v)
    }
}

/// Expand indexed TRIANGLE_STRIP (mode 5) primitives to TRIANGLES (mode 4)
/// and drop degenerate stitching triangles (`a==b || b==c || a==c`) emitted by
/// osgconv so Blender and other importers don't keep loose connector edges.
fn convert_strips_to_triangles(
    gltf: &mut Value,
    workdir: &Path,
    log: &mut dyn FnMut(String),
) -> usize {
    let Some(root) = gltf.as_object() else {
        return 0;
    };
    let Some(buffers_len) = root.get("buffers").and_then(Value::as_array).map(Vec::len) else {
        return 0;
    };
    let Some(bvs_len) = root.get("bufferViews").and_then(Value::as_array).map(Vec::len) else {
        return 0;
    };
    let Some(accs_len) = root.get("accessors").and_then(Value::as_array).map(Vec::len) else {
        return 0;
    };
    if buffers_len == 0 || bvs_len == 0 || accs_len == 0 {
        return 0;
    }

    // Count references so we only overwrite buffers/bufferViews/accessors in-place
    // when they are exclusively used by a single converted primitive.
    let mut bv_refs = vec![0usize; bvs_len];
    let mut buf_refs = vec![0usize; buffers_len];
    let mut acc_refs = vec![0usize; accs_len];
    if let Some(bvs) = root.get("bufferViews").and_then(Value::as_array) {
        for bv in bvs {
            if let Some(bi) = bv.get("buffer").and_then(Value::as_u64) {
                if let Some(slot) = buf_refs.get_mut(bi as usize) {
                    *slot += 1;
                }
            }
        }
    }
    if let Some(accs) = root.get("accessors").and_then(Value::as_array) {
        for acc in accs {
            if let Some(bvi) = acc.get("bufferView").and_then(Value::as_u64) {
                if let Some(slot) = bv_refs.get_mut(bvi as usize) {
                    *slot += 1;
                }
            }
            if let Some(sparse) = acc.get("sparse").and_then(Value::as_object) {
                for key in ["indices", "values"] {
                    if let Some(bvi) = sparse
                        .get(key)
                        .and_then(|v| v.get("bufferView"))
                        .and_then(Value::as_u64)
                    {
                        if let Some(slot) = bv_refs.get_mut(bvi as usize) {
                            *slot += 1;
                        }
                    }
                }
            }
        }
    }
    if let Some(meshes) = root.get("meshes").and_then(Value::as_array) {
        for mesh in meshes {
            if let Some(prims) = mesh.get("primitives").and_then(Value::as_array) {
                for prim in prims {
                    if let Some(ai) = prim.get("indices").and_then(Value::as_u64) {
                        if let Some(slot) = acc_refs.get_mut(ai as usize) {
                            *slot += 1;
                        }
                    }
                    if let Some(attrs) = prim.get("attributes").and_then(Value::as_object) {
                        for v in attrs.values() {
                            if let Some(ai) = v.as_u64() {
                                if let Some(slot) = acc_refs.get_mut(ai as usize) {
                                    *slot += 1;
                                }
                            }
                        }
                    }
                    if let Some(targets) = prim.get("targets").and_then(Value::as_array) {
                        for t in targets {
                            if let Some(obj) = t.as_object() {
                                for v in obj.values() {
                                    if let Some(ai) = v.as_u64() {
                                        if let Some(slot) = acc_refs.get_mut(ai as usize) {
                                            *slot += 1;
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(images) = root.get("images").and_then(Value::as_array) {
        for img in images {
            if let Some(bvi) = img.get("bufferView").and_then(Value::as_u64) {
                if let Some(slot) = bv_refs.get_mut(bvi as usize) {
                    *slot += 1;
                }
            }
        }
    }

    // Collect strip primitives to convert so we don't hold conflicting mutable borrows.
    let mut targets: Vec<(usize, usize, usize)> = Vec::new();
    if let Some(meshes) = root.get("meshes").and_then(Value::as_array) {
        for (mi, mesh) in meshes.iter().enumerate() {
            if let Some(prims) = mesh.get("primitives").and_then(Value::as_array) {
                for (pi, prim) in prims.iter().enumerate() {
                    let mode = prim.get("mode").and_then(Value::as_u64).unwrap_or(4);
                    if mode == 5 {
                        if let Some(ai) = prim.get("indices").and_then(Value::as_u64) {
                            targets.push((mi, pi, ai as usize));
                        }
                    }
                }
            }
        }
    }
    if targets.is_empty() {
        return 0;
    }

    // Cache decoded buffer bytes for reads.
    let mut buf_cache: std::collections::HashMap<usize, Vec<u8>> = std::collections::HashMap::new();
    let mut converted = 0usize;
    let mut dropped_degen = 0usize;
    let mut empty_prims: Vec<(usize, usize)> = Vec::new();

    for (mi, pi, ai) in targets {
        let Some((bvi, acc_offset, component_type, count)) = gltf
            .get("accessors")
            .and_then(Value::as_array)
            .and_then(|a| a.get(ai))
            .and_then(|acc| {
                Some((
                    acc.get("bufferView")?.as_u64()? as usize,
                    acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    acc.get("componentType")?.as_u64()?,
                    acc.get("count")?.as_u64()? as usize,
                ))
            })
        else {
            continue;
        };
        let Some((bi, bv_offset, bv_stride)) = gltf
            .get("bufferViews")
            .and_then(Value::as_array)
            .and_then(|bvs| bvs.get(bvi))
            .and_then(|bv| {
                Some((
                    bv.get("buffer")?.as_u64()? as usize,
                    bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize,
                    bv.get("byteStride").and_then(Value::as_u64).unwrap_or(0) as usize,
                ))
            })
        else {
            continue;
        };

        if !buf_cache.contains_key(&bi) {
            let Some(uri) = gltf
                .get("buffers")
                .and_then(Value::as_array)
                .and_then(|bs| bs.get(bi))
                .and_then(|b| b.get("uri"))
                .and_then(Value::as_str)
            else {
                continue;
            };
            let Ok((_, bytes)) = read_gltf_asset(workdir, uri) else {
                continue;
            };
            buf_cache.insert(bi, bytes);
        }
        let Some(raw) = buf_cache.get(&bi) else {
            continue;
        };
        let Some(start) = bv_offset.checked_add(acc_offset) else {
            continue;
        };
        let Some(strip) = read_scalar_indices(raw, start, bv_stride, component_type, count) else {
            continue;
        };

        let mut tris = Vec::with_capacity(strip.len().saturating_sub(2) * 3);
        if strip.len() >= 3 {
            for i in 0..strip.len() - 2 {
                let (a, b, c) = if i % 2 == 0 {
                    (strip[i], strip[i + 1], strip[i + 2])
                } else {
                    (strip[i + 1], strip[i], strip[i + 2])
                };
                if a == b || b == c || a == c {
                    dropped_degen += 1;
                    continue;
                }
                tris.push(a);
                tris.push(b);
                tris.push(c);
            }
        }

        if tris.is_empty() {
            empty_prims.push((mi, pi));
            converted += 1;
            continue;
        }

        let (new_ct, new_bytes, min_v, max_v) = encode_indices_data_uri(&tris);
        let new_uri = format!(
            "data:application/octet-stream;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&new_bytes)
        );
        let new_byte_len = new_bytes.len();
        let new_count = tris.len();

        let exclusive = acc_refs.get(ai).copied() == Some(1)
            && bv_refs.get(bvi).copied() == Some(1)
            && buf_refs.get(bi).copied() == Some(1);

        if exclusive {
            if let Some(buf) = gltf
                .get_mut("buffers")
                .and_then(Value::as_array_mut)
                .and_then(|bs| bs.get_mut(bi))
            {
                buf["uri"] = Value::String(new_uri);
                buf["byteLength"] = Value::from(new_byte_len);
            }
            if let Some(bv) = gltf
                .get_mut("bufferViews")
                .and_then(Value::as_array_mut)
                .and_then(|bvs| bvs.get_mut(bvi))
                .and_then(Value::as_object_mut)
            {
                bv.insert("byteOffset".into(), Value::from(0));
                bv.insert("byteLength".into(), Value::from(new_byte_len));
                bv.remove("byteStride");
            }
            if let Some(acc) = gltf
                .get_mut("accessors")
                .and_then(Value::as_array_mut)
                .and_then(|accs| accs.get_mut(ai))
            {
                acc["byteOffset"] = Value::from(0);
                acc["componentType"] = Value::from(new_ct);
                acc["count"] = Value::from(new_count);
                acc["min"] = serde_json::json!([min_v]);
                acc["max"] = serde_json::json!([max_v]);
            }
            buf_cache.insert(bi, new_bytes);
        } else {
            let new_bi = gltf["buffers"].as_array().map(Vec::len).unwrap_or(0);
            gltf["buffers"].as_array_mut().unwrap().push(serde_json::json!({
                "byteLength": new_byte_len,
                "uri": new_uri
            }));
            let new_bvi = gltf["bufferViews"].as_array().map(Vec::len).unwrap_or(0);
            gltf["bufferViews"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "buffer": new_bi,
                    "byteOffset": 0,
                    "byteLength": new_byte_len,
                    "target": 34963
                }));
            let new_ai = gltf["accessors"].as_array().map(Vec::len).unwrap_or(0);
            gltf["accessors"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "bufferView": new_bvi,
                    "byteOffset": 0,
                    "componentType": new_ct,
                    "count": new_count,
                    "type": "SCALAR",
                    "min": [min_v],
                    "max": [max_v]
                }));
            if let Some(prim) = gltf
                .get_mut("meshes")
                .and_then(Value::as_array_mut)
                .and_then(|ms| ms.get_mut(mi))
                .and_then(|m| m.get_mut("primitives"))
                .and_then(Value::as_array_mut)
                .and_then(|ps| ps.get_mut(pi))
            {
                prim["indices"] = Value::from(new_ai);
            }
            buf_cache.insert(new_bi, new_bytes);
        }

        if let Some(prim) = gltf
            .get_mut("meshes")
            .and_then(Value::as_array_mut)
            .and_then(|ms| ms.get_mut(mi))
            .and_then(|m| m.get_mut("primitives"))
            .and_then(Value::as_array_mut)
            .and_then(|ps| ps.get_mut(pi))
        {
            prim["mode"] = Value::from(4);
        }
        converted += 1;
    }

    // Remove empty primitives in reverse index order so earlier indices stay valid.
    empty_prims.sort_unstable();
    for (mi, pi) in empty_prims.into_iter().rev() {
        if let Some(prims) = gltf
            .get_mut("meshes")
            .and_then(Value::as_array_mut)
            .and_then(|ms| ms.get_mut(mi))
            .and_then(|m| m.get_mut("primitives"))
            .and_then(Value::as_array_mut)
        {
            if pi < prims.len() {
                prims.remove(pi);
            }
        }
    }

    if converted > 0 {
        log(format!(
            "Converted {converted} TRIANGLE_STRIP primitive(s) to TRIANGLES (dropped {dropped_degen} degenerate triangle(s))"
        ));
    }
    converted
}

/// Unpacks a GLB 2.0 container into `model.gltf` + `model.bin` + `textures/` without Blender.
pub fn unpack_glb_to_gltf(
    glb_path: &Path,
    gltf_path: &Path,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let bytes = std::fs::read(glb_path)
        .map_err(|e| format!("cannot read {}: {e}", glb_path.display()))?;
    if bytes.len() < 20 || &bytes[0..4] != b"glTF" {
        return Err(format!("{} is not a valid GLB 2.0 file", glb_path.display()));
    }
    let json_len = u32::from_le_bytes([bytes[12], bytes[13], bytes[14], bytes[15]]) as usize;
    if 20 + json_len > bytes.len() || &bytes[16..20] != b"JSON" {
        return Err("invalid GLB JSON chunk".into());
    }
    let mut doc: Value = serde_json::from_slice(&bytes[20..20 + json_len])
        .map_err(|e| format!("GLB JSON parse error: {e}"))?;
    let bin_start = 20 + json_len;
    let bin_slice: &[u8] = if bin_start + 8 <= bytes.len() && &bytes[bin_start + 4..bin_start + 8] == b"BIN\0" {
        let bin_len = u32::from_le_bytes([
            bytes[bin_start],
            bytes[bin_start + 1],
            bytes[bin_start + 2],
            bytes[bin_start + 3],
        ]) as usize;
        let end = (bin_start + 8 + bin_len).min(bytes.len());
        &bytes[bin_start + 8..end]
    } else {
        &[]
    };

    let out_dir = gltf_path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;

    // Extract embedded images into `textures/` when present so the glTF stays clean & editable.
    let img_dir = out_dir.join("textures");
    let mut img_count = 0usize;
    let bvs: Vec<(usize, usize)> = doc
        .get("bufferViews")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .map(|bv| {
                    (
                        bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize,
                        bv.get("byteLength").and_then(Value::as_u64).unwrap_or(0) as usize,
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    if let Some(images) = doc.get_mut("images").and_then(Value::as_array_mut) {
        for (i, img) in images.iter_mut().enumerate() {
            let Some(obj) = img.as_object_mut() else { continue };
            let Some(bvi) = obj.get("bufferView").and_then(Value::as_u64) else { continue };
            let Some(&(off, len)) = bvs.get(bvi as usize) else { continue };
            if off + len > bin_slice.len() {
                continue;
            }
            let mime = obj
                .get("mimeType")
                .and_then(Value::as_str)
                .unwrap_or("image/png");
            let ext = if mime.contains("jpeg") || mime.contains("jpg") {
                "jpg"
            } else if mime.contains("webp") {
                "webp"
            } else {
                "png"
            };
            std::fs::create_dir_all(&img_dir).map_err(|e| format!("mkdir textures: {e}"))?;
            let fname = format!("gltf_img_{i:02}.{ext}");
            std::fs::write(img_dir.join(&fname), &bin_slice[off..off + len])
                .map_err(|e| format!("write {fname}: {e}"))?;
            obj.remove("bufferView");
            obj.remove("mimeType");
            obj.insert("uri".into(), Value::String(format!("textures/{fname}")));
            img_count += 1;
        }
    }

    if !bin_slice.is_empty() {
        let bin_name = gltf_path
            .file_stem()
            .map(|s| format!("{}.bin", s.to_string_lossy()))
            .unwrap_or_else(|| "model.bin".into());
        std::fs::write(out_dir.join(&bin_name), bin_slice)
            .map_err(|e| format!("write {bin_name}: {e}"))?;
        if let Some(bufs) = doc.get_mut("buffers").and_then(Value::as_array_mut) {
            if let Some(b0) = bufs.first_mut().and_then(Value::as_object_mut) {
                b0.insert("uri".into(), Value::String(bin_name));
                b0.insert("byteLength".into(), Value::from(bin_slice.len() as u64));
            }
        }
    }

    let text = serde_json::to_string_pretty(&doc).map_err(|e| format!("glTF JSON serialize: {e}"))?;
    std::fs::write(gltf_path, text)
        .map_err(|e| format!("write {}: {e}", gltf_path.display()))?;
    log(format!(
        "Unpacked GLB -> {} ({} byte(s) bin, {img_count} extracted image(s), no Blender)",
        gltf_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        bin_slice.len()
    ));
    Ok(())
}

/// Pure-Rust glTF/GLB -> Wavefront OBJ + MTL exporter (zero Blender dependency).
pub fn export_gltf_to_obj(
    input_path: &Path,
    obj_path: &Path,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    use std::fmt::Write as _;
    let raw = std::fs::read(input_path)
        .map_err(|e| format!("cannot read {}: {e}", input_path.display()))?;
    let base_dir = input_path.parent().unwrap_or_else(|| Path::new("."));

    let (doc, glb_bin): (Value, Vec<u8>) = if raw.len() >= 20 && &raw[0..4] == b"glTF" {
        let json_len = u32::from_le_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
        if 20 + json_len > raw.len() || &raw[16..20] != b"JSON" {
            return Err("invalid GLB JSON chunk".into());
        }
        let d: Value = serde_json::from_slice(&raw[20..20 + json_len])
            .map_err(|e| format!("GLB JSON parse: {e}"))?;
        let bin_start = 20 + json_len;
        let b = if bin_start + 8 <= raw.len() && &raw[bin_start + 4..bin_start + 8] == b"BIN\0" {
            let bl = u32::from_le_bytes([
                raw[bin_start],
                raw[bin_start + 1],
                raw[bin_start + 2],
                raw[bin_start + 3],
            ]) as usize;
            let end = (bin_start + 8 + bl).min(raw.len());
            raw[bin_start + 8..end].to_vec()
        } else {
            Vec::new()
        };
        (d, b)
    } else {
        let d: Value = serde_json::from_slice(&raw)
            .map_err(|e| format!("glTF JSON parse: {e}"))?;
        (d, Vec::new())
    };

    // Load all buffers once.
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    if let Some(arr) = doc.get("buffers").and_then(Value::as_array) {
        for (i, b) in arr.iter().enumerate() {
            if let Some(uri) = b.get("uri").and_then(Value::as_str) {
                if uri.starts_with("data:") {
                    let (_, decoded) = decode_data_uri(uri)?;
                    buffers.push(decoded);
                } else {
                    let p = base_dir.join(uri);
                    let bytes = std::fs::read(&p)
                        .map_err(|e| format!("cannot read buffer {}: {e}", p.display()))?;
                    buffers.push(bytes);
                }
            } else if i == 0 {
                buffers.push(glb_bin.clone());
            } else {
                buffers.push(Vec::new());
            }
        }
    }

    let acc_slice = |idx: usize| -> Option<(&[u8], usize, usize, u64, &str)> {
        let acc = doc.get("accessors")?.get(idx)?;
        let count = acc.get("count")?.as_u64()? as usize;
        let comp = acc.get("componentType")?.as_u64()?;
        let atype = acc.get("type")?.as_str()?;
        let bvi = acc.get("bufferView")?.as_u64()? as usize;
        let bv = doc.get("bufferViews")?.get(bvi)?;
        let bi = bv.get("buffer")?.as_u64()? as usize;
        let buf = buffers.get(bi)?;
        let bv_off = bv.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let acc_off = acc.get("byteOffset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let stride = bv.get("byteStride").and_then(Value::as_u64).unwrap_or(0) as usize;
        let start = bv_off + acc_off;
        if start >= buf.len() {
            return None;
        }
        Some((&buf[start..], count, stride, comp, atype))
    };

    let read_f32s = |idx: usize, comps: usize| -> Vec<[f32; 3]> {
        let Some((data, count, stride, comp, _)) = acc_slice(idx) else {
            return Vec::new();
        };
        if comp != 5126 {
            return Vec::new();
        }
        let step = if stride >= comps * 4 { stride } else { comps * 4 };
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let o = i * step;
            if o + comps * 4 > data.len() {
                break;
            }
            let x = f32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
            let y = if comps >= 2 {
                f32::from_le_bytes([data[o + 4], data[o + 5], data[o + 6], data[o + 7]])
            } else {
                0.0
            };
            let z = if comps >= 3 {
                f32::from_le_bytes([data[o + 8], data[o + 9], data[o + 10], data[o + 11]])
            } else {
                0.0
            };
            out.push([x, y, z]);
        }
        out
    };

    let read_indices = |idx: usize| -> Vec<usize> {
        let Some((data, count, stride, comp, _)) = acc_slice(idx) else {
            return Vec::new();
        };
        let bpe = match comp {
            5121 => 1,
            5123 => 2,
            5125 => 4,
            _ => return Vec::new(),
        };
        let step = if stride >= bpe { stride } else { bpe };
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let o = i * step;
            if o + bpe > data.len() {
                break;
            }
            let v = match bpe {
                1 => data[o] as usize,
                2 => u16::from_le_bytes([data[o], data[o + 1]]) as usize,
                _ => u32::from_le_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]) as usize,
            };
            out.push(v);
        }
        out
    };

    let mtl_name = obj_path
        .file_stem()
        .map(|s| format!("{}.mtl", s.to_string_lossy()))
        .unwrap_or_else(|| "model.mtl".into());
    let out_dir = obj_path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(out_dir).map_err(|e| format!("mkdir {}: {e}", out_dir.display()))?;

    let mut mtl = String::from("# Exported by Fetch3D (no Blender)\n");
    let mut mat_names: Vec<String> = Vec::new();
    if let Some(mats) = doc.get("materials").and_then(Value::as_array) {
        for (mi, mat) in mats.iter().enumerate() {
            let raw_name = mat
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("material");
            let safe: String = raw_name
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect();
            let mname = if safe.is_empty() {
                format!("mat_{mi}")
            } else {
                format!("{safe}_{mi}")
            };
            let _ = writeln!(mtl, "\nnewmtl {mname}");
            if let Some(f) = mat
                .get("pbrMetallicRoughness")
                .and_then(|p| p.get("baseColorFactor"))
                .and_then(Value::as_array)
            {
                let r = f.first().and_then(Value::as_f64).unwrap_or(1.0);
                let g = f.get(1).and_then(Value::as_f64).unwrap_or(1.0);
                let b = f.get(2).and_then(Value::as_f64).unwrap_or(1.0);
                let d = f.get(3).and_then(Value::as_f64).unwrap_or(1.0);
                let _ = writeln!(mtl, "Kd {r:.4} {g:.4} {b:.4}");
                if d < 0.999 {
                    let _ = writeln!(mtl, "d {d:.4}");
                }
            } else {
                let _ = writeln!(mtl, "Kd 0.8 0.8 0.8");
            }
            if let Some(ti) = mat
                .get("pbrMetallicRoughness")
                .and_then(|p| p.get("baseColorTexture"))
                .and_then(|t| t.get("index"))
                .and_then(Value::as_u64)
            {
                if let Some(src_i) = doc
                    .get("textures")
                    .and_then(|a| a.get(ti as usize))
                    .and_then(|t| t.get("source"))
                    .and_then(Value::as_u64)
                {
                    if let Some(uri) = doc
                        .get("images")
                        .and_then(|a| a.get(src_i as usize))
                        .and_then(|im| im.get("uri"))
                        .and_then(Value::as_str)
                    {
                        if !uri.starts_with("data:") {
                            let _ = writeln!(mtl, "map_Kd {uri}");
                        }
                    }
                }
            }
            mat_names.push(mname);
        }
    }

    let mut obj = format!("# Exported by Fetch3D (no Blender)\nmtllib {mtl_name}\n");
    let mut v_off = 1usize;
    let mut vt_off = 1usize;
    let mut vn_off = 1usize;
    let mut prim_count = 0usize;
    let mut tri_count = 0usize;

    if let Some(meshes) = doc.get("meshes").and_then(Value::as_array) {
        for (mi, mesh) in meshes.iter().enumerate() {
            let mname = mesh
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("mesh");
            let safe: String = mname
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
                .collect();
            let _ = writeln!(obj, "o {safe}_{mi}");
            let Some(prims) = mesh.get("primitives").and_then(Value::as_array) else {
                continue;
            };
            for prim in prims {
                let mode = prim.get("mode").and_then(Value::as_u64).unwrap_or(4);
                if mode != 4 {
                    continue;
                }
                let Some(attrs) = prim.get("attributes") else { continue };
                let Some(pos_i) = attrs.get("POSITION").and_then(Value::as_u64) else {
                    continue;
                };
                let pos = read_f32s(pos_i as usize, 3);
                if pos.is_empty() {
                    continue;
                }
                let nrm = attrs
                    .get("NORMAL")
                    .and_then(Value::as_u64)
                    .map(|i| read_f32s(i as usize, 3))
                    .unwrap_or_default();
                let uv = attrs
                    .get("TEXCOORD_0")
                    .and_then(Value::as_u64)
                    .map(|i| read_f32s(i as usize, 2))
                    .unwrap_or_default();
                let has_nrm = nrm.len() == pos.len();
                let has_uv = uv.len() == pos.len();

                if let Some(mat_i) = prim.get("material").and_then(Value::as_u64) {
                    if let Some(mn) = mat_names.get(mat_i as usize) {
                        let _ = writeln!(obj, "usemtl {mn}");
                    }
                }
                for p in &pos {
                    let _ = writeln!(obj, "v {:.6} {:.6} {:.6}", p[0], p[1], p[2]);
                }
                if has_uv {
                    for t in &uv {
                        let _ = writeln!(obj, "vt {:.6} {:.6}", t[0], 1.0 - t[1]);
                    }
                }
                if has_nrm {
                    for n in &nrm {
                        let _ = writeln!(obj, "vn {:.6} {:.6} {:.6}", n[0], n[1], n[2]);
                    }
                }
                let indices: Vec<usize> = prim
                    .get("indices")
                    .and_then(Value::as_u64)
                    .map(|i| read_indices(i as usize))
                    .unwrap_or_else(|| (0..pos.len()).collect());
                for tri in indices.chunks_exact(3) {
                    let (a, b, c) = (tri[0], tri[1], tri[2]);
                    if a >= pos.len() || b >= pos.len() || c >= pos.len() {
                        continue;
                    }
                    let fmt = |idx: usize| match (has_uv, has_nrm) {
                        (true, true) => format!("{}/{}/{}", v_off + idx, vt_off + idx, vn_off + idx),
                        (true, false) => format!("{}/{}", v_off + idx, vt_off + idx),
                        (false, true) => format!("{}//{}", v_off + idx, vn_off + idx),
                        (false, false) => format!("{}", v_off + idx),
                    };
                    let _ = writeln!(obj, "f {} {} {}", fmt(a), fmt(b), fmt(c));
                    tri_count += 1;
                }
                v_off += pos.len();
                if has_uv {
                    vt_off += uv.len();
                }
                if has_nrm {
                    vn_off += nrm.len();
                }
                prim_count += 1;
            }
        }
    }

    if prim_count == 0 {
        return Err("no triangle primitives found for OBJ export".into());
    }
    std::fs::write(out_dir.join(&mtl_name), mtl)
        .map_err(|e| format!("write {mtl_name}: {e}"))?;
    std::fs::write(obj_path, obj)
        .map_err(|e| format!("write {}: {e}", obj_path.display()))?;
    log(format!(
        "Exported OBJ -> {} ({prim_count} prim(s), {tri_count} tri(s), no Blender)",
        obj_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    ));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(tex_name: &str) -> TextureFile {
        TextureFile {
            name: tex_name.to_string(),
            tex_name: tex_name.to_string(),
            tex_uid: String::new(),
            url: String::new(),
            offset: None,
            path: std::path::PathBuf::from(tex_name),
        }
    }

    #[test]
    fn classify_ignores_specular_and_prefers_explicit_basecolor() {
        assert_eq!(classify(&mk("Spartan_Black_Shader_Specular.png")), "ignore");
        assert_eq!(classify(&mk("Hero_Cavity.png")), "ignore");
        assert_eq!(classify(&mk("Wall_Height.png")), "ignore");
        assert_eq!(classify(&mk("Spartan_Black_Shader_BaseColor.png")), "albedo_explicit");
        assert_eq!(classify(&mk("Chair_Diffuse.png")), "albedo_explicit");
        assert_eq!(classify(&mk("Spartan_Black_Shader_Normal.png")), "normal");
        assert_eq!(classify(&mk("Spartan_Black_Shader_AO.png")), "occlusion");
        assert_eq!(classify(&mk("Spartan_Black_Shader_Emissive.png")), "emissive");
        // Material names containing "_metal" must not hijack Diffuse or AO channels.
        assert_eq!(classify(&mk("camo_metal_armor_30_98_Diffuse.jpg")), "albedo_explicit");
        assert_eq!(classify(&mk("camo_metal_armor_30_98_ao.jpg")), "occlusion");
        assert_eq!(classify(&mk("camo_metal_armor_30_98_Metallic.jpg")), "metal");
        assert_eq!(classify(&mk("gun_black_metal_30_05_roughness.jpg")), "rough");
        assert_eq!(classify(&mk("green_metal_armor_30_99_Normal.jpg")), "normal");
        assert_eq!(classify(&mk("UpperArmor_RGH.png")), "rough");
        assert_eq!(classify(&mk("LowerArmor_MTL.png")), "metal");
        assert_eq!(classify(&mk("LowerArmor_EMS.png")), "emissive");
        assert_eq!(classify(&mk("DefaultMaterial_emmission.png")), "emissive");
        assert_eq!(classify(&mk("internal_ground_ao_texture.jpeg")), "ignore");
    }

    #[test]
    fn osgjs_stateset_maps_dragon_textures_to_exact_materials() {
        let doc = serde_json::json!({
            "osg.Node": {
                "Children": [
                    {
                        "osg.Geometry": {
                            "Name": "Dragon_Low Poly Bake_0",
                            "StateSet": null
                        },
                        "osg.StateSet": {
                            "TextureAttributeList": [
                                [{ "osg.Texture": { "File": "textures/5477187ebf9d4b5c92d751d1784264a8/a.png" } }],
                                [{ "osg.Texture": { "File": "textures/f053fe94d94c44cfa09da955adc99890/b.png" } }]
                            ]
                        }
                    },
                    {
                        "osg.Geometry": { "Name": "Eye Right_Material.001_0" },
                        "osg.StateSet": {
                            "TextureAttributeList": [
                                [{ "osg.Texture": { "File": "textures/1f828e827f1b47af95d167e6096e8f6a/c.png" } }]
                            ]
                        }
                    }
                ]
            }
        });
        let mats = vec!["Low Poly Bake".to_string(), "Material.001".to_string()];
        let mut map = std::collections::HashMap::new();
        collect_osg_stateset_bindings(&doc, "", &mats, &mut map);
        assert_eq!(map.get("5477187ebf9d4b5c92d751d1784264a8"), Some(&0));
        assert_eq!(map.get("f053fe94d94c44cfa09da955adc99890"), Some(&0));
        assert_eq!(map.get("1f828e827f1b47af95d167e6096e8f6a"), Some(&1));
    }

    fn strip_doc(indices: &[u32], component_type: u64, shared_buf: bool) -> Value {
        let mut raw = Vec::new();
        for &idx in indices {
            match component_type {
                5123 => raw.extend_from_slice(&(idx as u16).to_le_bytes()),
                _ => raw.extend_from_slice(&idx.to_le_bytes()),
            }
        }
        let uri = format!(
            "data:application/octet-stream;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&raw)
        );
        let mut bvs = vec![serde_json::json!({
            "buffer": 0,
            "byteOffset": 0,
            "byteLength": raw.len(),
            "target": 34963
        })];
        if shared_buf {
            bvs.push(serde_json::json!({
                "buffer": 0,
                "byteOffset": 0,
                "byteLength": raw.len()
            }));
        }
        serde_json::json!({
            "buffers": [{ "byteLength": raw.len(), "uri": uri }],
            "bufferViews": bvs,
            "accessors": [{
                "bufferView": 0,
                "byteOffset": 0,
                "componentType": component_type,
                "count": indices.len(),
                "type": "SCALAR"
            }],
            "meshes": [{
                "primitives": [{
                    "mode": 5,
                    "indices": 0,
                    "attributes": {}
                }]
            }]
        })
    }

    #[test]
    fn converts_strip_winding_and_drops_degenerates_in_place() {
        // Strip: [0, 1, 2, 3] + degenerate bridge [3, 4, 4] + [4, 5, 6]
        let mut doc = strip_doc(&[0, 1, 2, 3, 3, 4, 4, 5, 6], 5125, false);
        let mut logs = Vec::new();
        let converted = convert_strips_to_triangles(&mut doc, Path::new("."), &mut |m| logs.push(m));
        assert_eq!(converted, 1);
        assert_eq!(doc["buffers"].as_array().unwrap().len(), 1);
        assert_eq!(doc["meshes"][0]["primitives"][0]["mode"], 4);
        assert_eq!(doc["accessors"][0]["componentType"], 5123);
        let (_, bytes) = decode_data_uri(doc["buffers"][0]["uri"].as_str().unwrap()).unwrap();
        let out: Vec<u16> = bytes
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        // i=0 (even): (0,1,2)
        // i=1 (odd):  (2,1,3)
        // i=2..5 degenerate: (2,3,3), (3,3,4), (3,4,4), (4,4,5) -> dropped
        // i=6 (even): (4,5,6)
        assert_eq!(out, vec![0, 1, 2, 2, 1, 3, 4, 5, 6]);
    }

    #[test]
    fn material_matching_uses_tokens_and_avoids_glass_stealing_body() {
        let mats = vec![
            "Alien_Glass".to_string(),
            "Alien_M".to_string(),
            "M_Lightning".to_string(),
        ];
        assert_eq!(material_for_texture(&mk("Alien_Albedo.png"), &mats), Some(1));
        assert_eq!(material_for_texture(&mk("Alien_Normal.png"), &mats), Some(1));
        assert_eq!(material_for_texture(&mk("Lightning.png"), &mats), Some(2));

        let azri = vec![
            "AZRI:head_material3".to_string(),
            "AZRI:head_material".to_string(),
            "AZRI:body_material3".to_string(),
        ];
        assert_eq!(material_for_texture(&mk("Azri_Body_Albedo.tga"), &azri), Some(2));
        assert_eq!(material_for_texture(&mk("Azri_Head_Albedo.tga"), &azri), Some(0));
    }

    #[test]
    fn converts_shared_buffer_without_overwriting_and_keeps_u32() {
        let mut doc = strip_doc(&[0, 1, 70000], 5125, true);
        let orig_uri = doc["buffers"][0]["uri"].as_str().unwrap().to_string();
        let converted = convert_strips_to_triangles(&mut doc, Path::new("."), &mut |_| {});
        assert_eq!(converted, 1);
        assert_eq!(doc["buffers"][0]["uri"].as_str().unwrap(), orig_uri);
        assert_eq!(doc["buffers"].as_array().unwrap().len(), 2);
        let ai = doc["meshes"][0]["primitives"][0]["indices"].as_u64().unwrap() as usize;
        assert_eq!(doc["accessors"][ai]["componentType"], 5125);
        assert_eq!(doc["accessors"][ai]["count"], 3);
        assert_eq!(doc["meshes"][0]["primitives"][0]["mode"], 4);
    }

    #[test]
    fn ensure_material_fidelity_resets_dark_gray_base_color_factor_with_texture() {
        let mut mat = serde_json::json!({
            "name": "lp",
            "pbrMetallicRoughness": {
                "baseColorTexture": { "index": 0 },
                "baseColorFactor": [0.157, 0.157, 0.157, 1.0]
            }
        });
        ensure_material_fidelity(&mut mat, None);
        assert_eq!(
            mat["pbrMetallicRoughness"]["baseColorFactor"],
            serde_json::json!([1.0, 1.0, 1.0, 1.0])
        );

        let mut tinted = serde_json::json!({
            "name": "tinted",
            "pbrMetallicRoughness": {
                "baseColorTexture": { "index": 0 },
                "baseColorFactor": [0.8, 0.2, 0.2, 0.5]
            }
        });
        ensure_material_fidelity(&mut tinted, None);
        assert_eq!(
            tinted["pbrMetallicRoughness"]["baseColorFactor"],
            serde_json::json!([0.8, 0.2, 0.2, 0.5])
        );

        let mut zero_alpha = serde_json::json!({
            "name": "CLOAK",
            "pbrMetallicRoughness": {
                "baseColorTexture": { "index": 0 },
                "baseColorFactor": [1.0, 1.0, 1.0, 0.0]
            }
        });
        ensure_material_fidelity(&mut zero_alpha, Some("BLEND"));
        assert_eq!(
            zero_alpha["pbrMetallicRoughness"]["baseColorFactor"],
            serde_json::json!([1.0, 1.0, 1.0, 1.0])
        );
    }

    #[test]
    fn sanitize_animation_timestamps_fixes_duplicates_and_updates_bounds() {
        let raw_bytes: Vec<u8> = [0.0f32, 0.5, 0.5, 0.4, 1.0]
            .into_iter()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        let uri = format!(
            "data:application/octet-stream;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&raw_bytes)
        );
        let mut doc = serde_json::json!({
            "buffers": [{ "byteLength": raw_bytes.len(), "uri": uri }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": raw_bytes.len() }],
            "accessors": [{
                "bufferView": 0,
                "byteOffset": 0,
                "componentType": 5126,
                "count": 5,
                "type": "SCALAR"
            }],
            "animations": [{ "samplers": [{ "input": 0, "output": 0 }] }]
        });
        let fixed = sanitize_animation_timestamps(&mut doc, Path::new("."), &mut |_| {});
        assert_eq!(fixed, 1);
        let new_bi = doc["bufferViews"][doc["accessors"][0]["bufferView"].as_u64().unwrap() as usize]["buffer"].as_u64().unwrap() as usize;
        let (_, bytes) = decode_data_uri(doc["buffers"][new_bi]["uri"].as_str().unwrap()).unwrap();
        let times: Vec<f32> = bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        for i in 1..times.len() {
            assert!(times[i] > times[i - 1], "non-increasing at {i}: {:?}", times);
        }
        assert_eq!(doc["accessors"][0]["min"][0], 0.0);
        assert_eq!(doc["accessors"][0]["max"][0], 1.0);
    }

    #[test]
    fn unpack_glb_and_export_obj_work_without_blender() {
        let dir = std::env::temp_dir().join(format!("fetch3d-nobld-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let pos: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
        let uv: [f32; 6] = [0.0, 0.0, 1.0, 0.0, 0.0, 1.0];
        let idx: [u16; 3] = [0, 1, 2];
        let img_bytes: &[u8] = b"\x89PNG\r\n\x1a\nfake";
        let mut bin = Vec::new();
        for f in pos { bin.extend_from_slice(&f.to_le_bytes()); }
        let uv_off = bin.len();
        for f in uv { bin.extend_from_slice(&f.to_le_bytes()); }
        let idx_off = bin.len();
        for i in idx { bin.extend_from_slice(&i.to_le_bytes()); }
        while bin.len() % 4 != 0 { bin.push(0); }
        let img_off = bin.len();
        bin.extend_from_slice(img_bytes);
        while bin.len() % 4 != 0 { bin.push(0); }

        let gltf_json = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [
                { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
                { "buffer": 0, "byteOffset": uv_off, "byteLength": 24 },
                { "buffer": 0, "byteOffset": idx_off, "byteLength": 6 },
                { "buffer": 0, "byteOffset": img_off, "byteLength": img_bytes.len() }
            ],
            "accessors": [
                { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
                { "bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2" },
                { "bufferView": 2, "componentType": 5123, "count": 3, "type": "SCALAR" }
            ],
            "images": [{ "bufferView": 3, "mimeType": "image/png" }],
            "textures": [{ "source": 0 }],
            "materials": [{ "name": "TestMat", "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
            "meshes": [{ "name": "Tri", "primitives": [{ "attributes": { "POSITION": 0, "TEXCOORD_0": 1 }, "indices": 2, "material": 0 }] }]
        });
        let mut json_bytes = serde_json::to_vec(&gltf_json).unwrap();
        while json_bytes.len() % 4 != 0 { json_bytes.push(b' '); }
        let total = 12 + 8 + json_bytes.len() + 8 + bin.len();
        let mut glb = Vec::with_capacity(total);
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&(total as u32).to_le_bytes());
        glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&json_bytes);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);
        let glb_path = dir.join("model.glb");
        std::fs::write(&glb_path, glb).unwrap();

        let gltf_out = dir.join("model.gltf");
        unpack_glb_to_gltf(&glb_path, &gltf_out, &mut |_| {}).unwrap();
        assert!(dir.join("model.bin").is_file());
        assert!(dir.join("textures").join("gltf_img_00.png").is_file());
        let unpacked: Value = serde_json::from_slice(&std::fs::read(&gltf_out).unwrap()).unwrap();
        assert_eq!(unpacked["images"][0]["uri"], "textures/gltf_img_00.png");

        let obj_out = dir.join("model.obj");
        export_gltf_to_obj(&gltf_out, &obj_out, &mut |_| {}).unwrap();
        let obj_txt = std::fs::read_to_string(&obj_out).unwrap();
        let mtl_txt = std::fs::read_to_string(dir.join("model.mtl")).unwrap();
        assert!(obj_txt.contains("f 1/1 2/2 3/3"));
        assert!(mtl_txt.contains("map_Kd textures/gltf_img_00.png"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pack_glb_deduplicates_images_and_sets_generator() {
        let dir = std::env::temp_dir().join(format!("fetch3d-packglb-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let png = [137u8, 80, 78, 71, 13, 10, 26, 10, 1, 2, 3, 4];
        let uri = format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        );
        let gltf_path = dir.join("model.gltf");
        let glb_path = dir.join("model.glb");
        let doc = serde_json::json!({
            "asset": { "version": "2.0", "generator": "osgconv" },
            "images": [{ "uri": uri }, { "uri": uri }],
            "textures": [{ "source": 0 }, { "source": 1 }]
        });
        std::fs::write(&gltf_path, serde_json::to_string(&doc).unwrap()).unwrap();
        pack_glb(&gltf_path, &glb_path, &mut |_| {}).unwrap();
        let glb = std::fs::read(&glb_path).unwrap();
        let json_len = u32::from_le_bytes([glb[12], glb[13], glb[14], glb[15]]) as usize;
        let parsed: Value = serde_json::from_slice(&glb[20..20 + json_len]).unwrap();
        assert_eq!(parsed["asset"]["generator"], "Fetch3D");
        assert_eq!(parsed["bufferViews"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["images"][0]["bufferView"], parsed["images"][1]["bufferView"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inject_textures_uses_authoritative_bindings_and_guards_self_mapped_uid() {
        let dir = std::env::temp_dir().join(format!("fetch3d-authbind-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join("textures");
        std::fs::create_dir_all(&tex_dir).unwrap();
        let img = image::RgbImage::from_pixel(4, 4, image::Rgb([128, 128, 128]));
        for f in ["a.png", "b.png", "c.png"] {
            img.save(tex_dir.join(f)).unwrap();
        }
        // Authoritative bindings map mismatched filenames (LowerArmor -> LowerBody)
        // and mirror albedo UID onto MetalnessPBR (Mega Wyvern bug), which must be ignored.
        let bindings = serde_json::json!([
            {
                "name": "LowerBody",
                "channels": {
                    "AlbedoPBR": { "uid": "uid_a" },
                    "NormalMap": { "uid": "uid_b" },
                    "MetalnessPBR": { "uid": "uid_a" }
                }
            },
            {
                "name": "UpperBody",
                "channels": {
                    "AlbedoPBR": { "uid": "uid_c" }
                }
            }
        ]);
        std::fs::write(dir.join("material_bindings.json"), serde_json::to_string(&bindings).unwrap()).unwrap();
        let texs = vec![
            TextureFile { name: "a.png".into(), tex_name: "LowerArmor_DIFF.png".into(), tex_uid: "uid_a".into(), url: String::new(), offset: None, path: tex_dir.join("a.png") },
            TextureFile { name: "b.png".into(), tex_name: "LowerArmor_NRM.png".into(), tex_uid: "uid_b".into(), url: String::new(), offset: None, path: tex_dir.join("b.png") },
            TextureFile { name: "c.png".into(), tex_name: "UpperArmor_DIFF.png".into(), tex_uid: "uid_c".into(), url: String::new(), offset: None, path: tex_dir.join("c.png") },
        ];
        let mut gltf = serde_json::json!({
            "materials": [{ "name": "LowerBody" }, { "name": "UpperBody" }],
            "meshes": [{ "primitives": [{ "material": 0 }, { "material": 1 }] }]
        });
        inject_textures(&mut gltf, &dir, &texs, &mut |_| {});
        assert!(gltf["materials"][0]["pbrMetallicRoughness"]["baseColorTexture"].is_object());
        assert!(gltf["materials"][0]["normalTexture"].is_object());
        assert!(gltf["materials"][0]["pbrMetallicRoughness"].get("metallicRoughnessTexture").is_none());
        assert!(gltf["materials"][1]["pbrMetallicRoughness"]["baseColorTexture"].is_object());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sketchfab_bindings_handle_flipy_scalars_same_uid_opacity_and_fallback() {
        let dir = std::env::temp_dir().join(format!("fetch3d-sfperm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join("textures");
        std::fs::create_dir_all(&tex_dir).unwrap();
        // Normal map with G=50 -> flip_y must invert to G=205.
        image::RgbImage::from_pixel(4, 4, image::Rgb([128, 50, 255]))
            .save(tex_dir.join("nrm.png"))
            .unwrap();
        image::RgbImage::from_pixel(4, 4, image::Rgb([100, 100, 100]))
            .save(tex_dir.join("rgh.png"))
            .unwrap();
        image::RgbaImage::from_pixel(4, 4, image::Rgba([200, 150, 100, 128]))
            .save(tex_dir.join("leaf.png"))
            .unwrap();
        image::RgbImage::from_pixel(4, 4, image::Rgb([255, 0, 0]))
            .save(tex_dir.join("em.png"))
            .unwrap();
        image::RgbImage::from_pixel(4, 4, image::Rgb([10, 20, 30]))
            .save(tex_dir.join("unmatched_diff.png"))
            .unwrap();

        let bindings = serde_json::json!([
            {
                "name": "Armor",
                "double_sided": true,
                "channels": {
                    "AlbedoPBR": { "uid": "u_leaf" },
                    "Opacity": { "uid": "u_leaf", "type": "alphaMask" },
                    "NormalMap": { "uid": "u_nrm", "flip_y": true },
                    "RoughnessPBR": { "uid": "u_rgh" },
                    "MetalnessPBR": { "factor": 0.8 },
                    "EmitColor": { "uid": "u_em", "factor": 4.2 }
                }
            },
            {
                "name": "GlassFX",
                "channels": {
                    "AlbedoPBR": { "color": [0.1, 0.2, 0.9] },
                    "MetalnessPBR": { "factor": 0.0 },
                    "GlossinessPBR": { "factor": 0.9 },
                    "Opacity": { "factor": 0.35 }
                }
            }
        ]);
        std::fs::write(dir.join("material_bindings.json"), serde_json::to_string(&bindings).unwrap()).unwrap();
        let texs = vec![
            TextureFile { name: "leaf.png".into(), tex_name: "leaf.png".into(), tex_uid: "u_leaf".into(), url: String::new(), offset: None, path: tex_dir.join("leaf.png") },
            TextureFile { name: "nrm.png".into(), tex_name: "nrm.png".into(), tex_uid: "u_nrm".into(), url: String::new(), offset: None, path: tex_dir.join("nrm.png") },
            TextureFile { name: "rgh.png".into(), tex_name: "rgh.png".into(), tex_uid: "u_rgh".into(), url: String::new(), offset: None, path: tex_dir.join("rgh.png") },
            TextureFile { name: "em.png".into(), tex_name: "em.png".into(), tex_uid: "u_em".into(), url: String::new(), offset: None, path: tex_dir.join("em.png") },
            TextureFile { name: "unmatched_diff.png".into(), tex_name: "ExtraProp_Diffuse.png".into(), tex_uid: "u_extra".into(), url: String::new(), offset: None, path: tex_dir.join("unmatched_diff.png") },
        ];
        let mut gltf = serde_json::json!({
            "materials": [
                { "name": "Armor" },
                { "name": "GlassFX" },
                { "name": "ExtraProp" }
            ],
            "meshes": [{ "primitives": [{ "material": 0 }, { "material": 1 }, { "material": 2 }] }]
        });
        inject_textures(&mut gltf, &dir, &texs, &mut |_| {});

        // Same-UID opacity preserved as MASK + doubleSided.
        assert_eq!(gltf["materials"][0]["alphaMode"], "MASK");
        assert_eq!(gltf["materials"][0]["doubleSided"], true);
        // EmitColor.factor preserved exactly (4.2, not hardcoded 2.0).
        assert_eq!(gltf["materials"][0]["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"], 4.2);
        // DirectX normal green channel flipped (50 -> 205).
        let nrm_flipped = image::open(tex_dir.join("normal-gl-00.png")).unwrap().to_rgb8();
        assert_eq!(nrm_flipped.get_pixel(0, 0)[1], 205);
        // Missing metalness map filled with scalar factor 0.8 -> 204 in B channel.
        let mr = image::open(tex_dir.join("metalrough-00.png")).unwrap().to_rgb8();
        assert_eq!(mr.get_pixel(0, 0)[1], 100);
        assert_eq!(mr.get_pixel(0, 0)[2], 204);
        // Scalar GlassFX material applied.
        assert_eq!(gltf["materials"][1]["alphaMode"], "BLEND");
        assert_eq!(gltf["materials"][1]["pbrMetallicRoughness"]["baseColorFactor"], serde_json::json!([0.1, 0.2, 0.9, 0.35]));
        assert!((gltf["materials"][1]["pbrMetallicRoughness"]["roughnessFactor"].as_f64().unwrap() - 0.1).abs() < 1e-6);
        // Unmatched material still received unclaimed fallback texture!
        assert!(gltf["materials"][2]["pbrMetallicRoughness"]["baseColorTexture"].is_object());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_osgjs_strips_stale_quant_meta_only_for_float32_arrays() {
        let mut doc = serde_json::json!({
            "Children": [
                {
                    "osg.Geometry": {
                        "VertexAttributeList": {
                            "Vertex": { "Array": { "Float32Array": { "File": "model_file.binz", "Size": 4 } } },
                            "TexCoord0": { "Array": { "Float32Array": { "File": "model_file.binz", "Size": 4 } } },
                            "Normal": { "Array": { "Uint32Array": { "File": "model_file.binz", "Size": 4, "Encoding": "varint" } } }
                        },
                        "UserDataContainer": {
                            "Values": [
                                { "Name": "attributes", "Value": "55" },
                                { "Name": "vertex_mode", "Value": "0" },
                                { "Name": "triangle_mode", "Value": "7" },
                                { "Name": "vtx_bbl_x", "Value": "0" },
                                { "Name": "vtx_h_x", "Value": "0" },
                                { "Name": "uv_0_bbl_x", "Value": "0" },
                                { "Name": "uv_0_h_y", "Value": "0" }
                            ]
                        }
                    }
                },
                {
                    "osg.Geometry": {
                        "VertexAttributeList": {
                            "Vertex": { "Array": { "Int32Array": { "File": "model_file.binz", "Size": 10, "Encoding": "varint" } } }
                        },
                        "UserDataContainer": {
                            "Values": [
                                { "Name": "vtx_bbl_x", "Value": "-1.0" },
                                { "Name": "vtx_h_x", "Value": "0.01" }
                            ]
                        }
                    }
                }
            ]
        });
        assert_eq!(sanitize_osgjs_node(&mut doc), 1);
        let kept_float: Vec<&str> = doc["Children"][0]["osg.Geometry"]["UserDataContainer"]["Values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["Name"].as_str().unwrap())
            .collect();
        assert_eq!(kept_float, vec!["attributes", "vertex_mode", "triangle_mode"]);
        let kept_quant = doc["Children"][1]["osg.Geometry"]["UserDataContainer"]["Values"]
            .as_array()
            .unwrap()
            .len();
        assert_eq!(kept_quant, 2);
    }

    #[test]
    fn opacity_map_with_scalar_factor_and_color_is_preserved() {
        let dir = std::env::temp_dir().join(format!("fetch3d-opfac-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join("textures");
        std::fs::create_dir_all(&tex_dir).unwrap();
        image::RgbImage::from_pixel(4, 4, image::Rgb([255, 255, 255]))
            .save(tex_dir.join("op.png"))
            .unwrap();
        let bindings = serde_json::json!([
            {
                "name": "fur",
                "double_sided": true,
                "channels": {
                    "DiffusePBR": { "color": [0.79, 0.66, 0.48], "factor": 1.0 },
                    "Opacity": { "uid": "u_op", "type": "alphaBlend", "factor": 0.04 }
                }
            }
        ]);
        std::fs::write(dir.join("material_bindings.json"), serde_json::to_string(&bindings).unwrap()).unwrap();
        let texs = vec![TextureFile {
            name: "op.png".into(),
            tex_name: "op.png".into(),
            tex_uid: "u_op".into(),
            url: String::new(),
            offset: None,
            path: tex_dir.join("op.png"),
        }];
        let mut gltf = serde_json::json!({
            "materials": [{ "name": "fur", "pbrMetallicRoughness": { "baseColorFactor": [1.0, 1.0, 1.0, 1.0] } }],
            "images": [],
            "textures": []
        });
        inject_textures(&mut gltf, &dir, &texs, &mut |_| {});
        let pbr = &gltf["materials"][0]["pbrMetallicRoughness"];
        assert!(pbr["baseColorTexture"].is_object());
        assert_eq!(pbr["baseColorFactor"], serde_json::json!([0.79, 0.66, 0.48, 0.04]));
        assert_eq!(gltf["materials"][0]["alphaMode"], "BLEND");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn explicit_albedo_resets_colored_legacy_diffuse_placeholder() {
        let dir = std::env::temp_dir().join(format!("fetch3d-legacytint-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join("textures");
        std::fs::create_dir_all(&tex_dir).unwrap();
        image::RgbImage::from_pixel(4, 4, image::Rgb([40, 180, 60]))
            .save(tex_dir.join("leaf_albedo.png"))
            .unwrap();
        let bindings = serde_json::json!([
            {
                "name": "Mat.1",
                "channels": {
                    "AlbedoPBR": { "uid": "u_leaf" }
                }
            }
        ]);
        std::fs::write(dir.join("material_bindings.json"), serde_json::to_string(&bindings).unwrap()).unwrap();
        let texs = vec![TextureFile {
            name: "leaf_albedo.png".into(),
            tex_name: "leaf_albedo.png".into(),
            tex_uid: "u_leaf".into(),
            url: String::new(),
            offset: None,
            path: tex_dir.join("leaf_albedo.png"),
        }];
        let mut gltf = serde_json::json!({
            "materials": [{
                "name": "Mat.1",
                "pbrMetallicRoughness": {
                    "baseColorFactor": [0.666, 0.143, 0.840, 1.0]
                }
            }],
            "images": [],
            "textures": []
        });
        inject_textures(&mut gltf, &dir, &texs, &mut |_| {});
        let pbr = &gltf["materials"][0]["pbrMetallicRoughness"];
        assert!(pbr["baseColorTexture"].is_object());
        assert_eq!(pbr["baseColorFactor"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn alpha_mask_factor_sets_cutoff_not_base_color_alpha_and_stays_mask() {
        let dir = std::env::temp_dir().join(format!("fetch3d-alphamask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let tex_dir = dir.join("textures");
        std::fs::create_dir_all(&tex_dir).unwrap();
        image::RgbImage::from_pixel(4, 4, image::Rgb([120, 120, 120]))
            .save(tex_dir.join("armor.png"))
            .unwrap();
        let bindings = serde_json::json!([
            {
                "name": "Armour_Metal_Clean",
                "channels": {
                    "AlbedoPBR": { "uid": "u_alb" },
                    "Opacity": { "uid": "u_alb", "type": "alphaMask", "factor": 0.442 }
                }
            }
        ]);
        std::fs::write(dir.join("material_bindings.json"), serde_json::to_string(&bindings).unwrap()).unwrap();
        let texs = vec![TextureFile {
            name: "armor.png".into(),
            tex_name: "armor.png".into(),
            tex_uid: "u_alb".into(),
            url: String::new(),
            offset: None,
            path: tex_dir.join("armor.png"),
        }];
        let mut gltf = serde_json::json!({
            "materials": [{
                "name": "Armour_Metal_Clean",
                "pbrMetallicRoughness": { "baseColorFactor": [1.0, 1.0, 1.0, 1.0] }
            }],
            "images": [],
            "textures": []
        });
        inject_textures(&mut gltf, &dir, &texs, &mut |_| {});
        // Re-running ensure_material_fidelity(mat, None) like fixup_gltf does must keep MASK.
        ensure_material_fidelity(&mut gltf["materials"][0], None);
        assert_eq!(gltf["materials"][0]["alphaMode"], "MASK");
        assert_eq!(gltf["materials"][0]["alphaCutoff"], serde_json::json!(0.442));
        assert_eq!(gltf["materials"][0]["pbrMetallicRoughness"]["baseColorFactor"], serde_json::json!([1.0, 1.0, 1.0, 1.0]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
