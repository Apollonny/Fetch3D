//! Sketchfab `.binz` decryption.
//!
//! Current Sketchfab models serve their osgjs scene + geometry encrypted:
//! every file in the model bundle (`file.binz`, `model_file.binz`,
//! `model_file_wireframe.binz`) is XOR-wrapped by a WASM module whose key is
//! derived from a static string baked into the viewer JS plus the per-model
//! `p[0].b` value from the embed config. After unwrapping, the payload is
//! plain gzip. This module extracts the WASM + static key from the live
//! viewer bundles and drives the same protocol the web worker uses, via a
//! small Node harness (Node is the only WASM host we rely on).

use crate::net;
use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use ureq::Agent;

pub const FALLBACK_STATIC_KEY: &str = "77d92dd656ac3fdde472d5ba59747f42ac0ce217";

/// WASM worker harness, adapted from the public sketchfab_downloader tool
/// (mysty0/sketchfab_downloader, decrypt.js / download.js `decryptBinz`).
/// Args: wasmPath binzPath diterB staticKey outputPath
const HARNESS_JS: &str = r##"
const fs = require('fs');
const zlib = require('zlib');
const [wasmPath, binzPath, diterB, staticKey, outputPath] = process.argv.slice(2);

function parseWasmDataSize(wasmBytes) {
    let m = 65536, d = 8;
    while (d < wasmBytes.length) {
        const v = () => wasmBytes[d++];
        const w = () => { let t = d, n = 0, e = 128; while (128 & e) { e = wasmBytes[d]; n |= (127 & e) << (7 * (d - t)); d++; } return n; };
        let y = w(), I = w(), h = d + I;
        if (y < 0 || y > 11 || I <= 0 || h > wasmBytes.length) break;
        if (6 === y) { w(); v(); v(); w(); let _ = w(); v(); m = _; }
        if (11 === y) { for (let Z = w(), A = 0; A !== Z && d < h; A++) { v(); w(); w(); w(); let U = w(); d += U; } }
        d = h;
    }
    return m;
}

async function initWasm(wasmBytes) {
    const r = new Uint8Array(wasmBytes);
    const m = parseWasmDataSize(r);
    const u = 536870912;
    const g = 262144 + ((m + 65535) >> 16 << 16);
    let currentBreak = m;
    const memory = new WebAssembly.Memory({ initial: g >> 16, maximum: u >> 16, shared: false });
    let uint8View = new Uint8Array(memory.buffer);
    let uint32View = new Uint32Array(memory.buffer);
    const refreshViews = () => { uint8View = new Uint8Array(memory.buffer); uint32View = new Uint32Array(memory.buffer); };
    const env = {
        sbrk(increment) {
            const old = currentBreak;
            const newBreak = old + increment;
            const overflow = newBreak - memory.buffer.byteLength;
            if (overflow > 0) { memory.grow((overflow + 65535) >> 16); refreshViews(); }
            currentBreak = newBreak;
            return old | 0;
        },
        time(t) { const r = Date.now() / 1000 | 0; if (t) uint32View[t >> 2] = r; return r; },
        gettimeofday(t) { const n = Date.now(); uint32View[t >> 2] = n / 1000 | 0; uint32View[(t + 4) >> 2] = n % 1000 * 1000 | 0; },
        abort() { throw new Error('WASM abort'); },
        memory
    };
    env.__lock = env.__unlock = env.setjmp = env.__cxa_atexit = function() {};
    const result = await WebAssembly.instantiate(r, { env });
    const ex = result.instance.exports;
    if (ex.__wasm_call_ctors) ex.__wasm_call_ctors();
    return { a: ex, H: () => { refreshViews(); return uint8View; }, memory };
}

async function decrypt() {
    const wasmBytes = fs.readFileSync(wasmPath);
    const encryptedData = fs.readFileSync(binzPath);
    const wasm = await initWasm(wasmBytes);
    const a = wasm.a;
    const allocInput = a['heSBnb29kYnllCk5ldmVyIGdvbm5hIHRl'];
    const reset = a['mV2ZXIgZ29ubmEgbGV0IHlvdSBkb3duCk5l'];
    const rickRolled = a['Umlja1JvbGxlZDRV'];
    const allocDiterB = a['dmVyIGdvbm5hIHJ1biBhcm91bmQgYW5kI'];
    const process_ = a['GRlc2VydCB5b3UKTmV2ZXIgZ29ubmEgbW'];
    const advance = a['FrZSB5b3UgY3J5Ck5ldmVyIGdvbm5hIHN'];
    const getInfo = a['bGwgYSBsaWUgYW5kIGh1cnQgeW91Cg'];
    const getStart = a['TmV2ZXIgZ29ubmEgZ2l2ZSB5b3UgdXAKT'];
    if (!allocInput || !rickRolled || !process_) throw new Error('WASM exports changed');

    const keyHex = (staticKey || '77d92dd656ac3fdde472d5ba59747f42ac0ce217').slice(0, 40).toLowerCase();
    const seed = 1314 + Math.floor(9999 * Math.random());
    const collected = [];
    let running = seed;
    for (let i = 0; i < 10; i++) {
        const G = parseInt(keyHex.slice(4 * i, 4 * i + 4), 16);
        running ^= G;
        collected.push(G ^ seed);
        collected.push(running);
    }
    let xorAll = collected[19];
    for (let t = 0; t < 10; t++) xorAll ^= collected[2 * t];
    const keyArray = new Array(10);
    for (let t = 0; t < 10; t++) keyArray[t] = collected[2 * t] ^ xorAll;
    const keyOffset = rickRolled(seed, 40);
    let mem = wasm.H();
    for (let t = 0; t < 10; t++) {
        let hex = keyArray[t].toString(16);
        hex = '0'.repeat(4 - hex.length) + hex;
        for (let n = 0; n < hex.length; n++) mem[keyOffset + n + 4 * t] = hex.charCodeAt(n);
    }

    const diterBBytes = Buffer.from(diterB.replace(/\\n/g, '').replace(/\n/g, ''), 'base64');
    reset();
    const diterBOffset = allocDiterB(diterBBytes.length);
    mem = wasm.H();
    for (let i = 0; i < diterBBytes.length; i++) mem[diterBOffset + i] = diterBBytes[i];
    process_(0);

    const chunks = [];
    const CHUNK_SIZE = 10240;
    for (let offset = 0; offset < encryptedData.length; offset += CHUNK_SIZE) {
        const chunkLen = Math.min(CHUNK_SIZE, encryptedData.length - offset);
        const chunkOffset = allocInput(chunkLen);
        mem = wasm.H();
        for (let i = 0; i < chunkLen; i++) mem[chunkOffset + i] = encryptedData[offset + i];
        let hasMore = process_(1);
        while (hasMore) {
            mem = wasm.H();
            const s = getStart();
            chunks.push(Buffer.from(mem.subarray(s, s + getInfo()).slice(0)));
            advance();
            hasMore = process_(0);
        }
    }
    if (!chunks.length) throw new Error('No output produced');
    let result = Buffer.concat(chunks);
    if (result[0] === 0x1f && result[1] === 0x8b) result = zlib.gunzipSync(result);
    fs.writeFileSync(outputPath, result);
}

decrypt().catch(e => { console.error('DECRYPT_ERROR: ' + e.message); process.exit(1); });
"##;

pub fn fetch_embed_html(agent: &Agent, uid: &str) -> Result<String, String> {
    let url = format!("https://sketchfab.com/models/{uid}/embed");
    let reply = net::get(agent, &url, &[("Accept", "text/html,application/xhtml+xml")])?;
    if !reply.ok() {
        return Err(format!("embed page returned HTTP {}", reply.status));
    }
    Ok(reply.text())
}

/// Pull the decrypt WASM (base64 inside a JS bundle string) and the static
/// key out of the live viewer bundles referenced by the embed page.
pub fn extract_wasm_and_key(
    agent: &Agent,
    embed_html: &str,
    log: &mut dyn FnMut(String),
) -> Result<(Vec<u8>, String), String> {
    // Reuse cached decrypt WASM + static key for 24h to skip scanning 27 JS bundles every download.
    let cache_dir = crate::config::app_data_dir().join("decrypt_cache");
    let wasm_cache = cache_dir.join("decrypt.wasm");
    let key_cache = cache_dir.join("static_key.txt");
    let cache_fresh = std::fs::metadata(&wasm_cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .map(|age| age.as_secs() < 86_400)
        .unwrap_or(false);
    if cache_fresh {
        if let (Ok(wasm), Ok(key)) = (std::fs::read(&wasm_cache), std::fs::read_to_string(&key_cache)) {
            let key = key.trim().to_string();
            if wasm.len() > 4 && &wasm[0..4] == b"\0asm" && key.len() == 40 && key.chars().all(|c| c.is_ascii_hexdigit()) {
                log(format!("Using cached decrypt WASM ({} bytes)", wasm.len()));
                return Ok((wasm, key));
            }
        }
    }

    let bundle_re =
        Regex::new(r#"https://static\.sketchfab\.com/static/builds/web/dist/[^"&]+\.js"#)
            .map_err(|e| e.to_string())?;
    let mut bundles: Vec<String> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for caps in bundle_re.captures_iter(embed_html) {
        let url = caps[0].to_string();
        if seen.insert(url.clone()) {
            bundles.push(url);
        }
    }
    if bundles.is_empty() {
        return Err("embed page references no viewer JS bundles".into());
    }
    log(format!(
        "Scanning {} viewer bundle(s) for the decrypt module...",
        bundles.len()
    ));

    let key_re1 = Regex::new(
        r#"exports\s*\.\s*k\s*:\s*\(\)\s*=>\s*\w+\}\s*;\s*const\s+\w+\s*=\s*"([0-9a-f]{40})\\n""#,
    )
    .map_err(|e| e.to_string())?;
    let key_re2 =
        Regex::new(r#"\{k:\s*\(\)\s*=>\s*\w+\}[^;]*;\s*const\s+\w+\s*=\s*"([0-9a-f]{40})"#)
            .map_err(|e| e.to_string())?;
    // Current bundles export the key as a plain module string:
    // `t.exports="e55b0c9b...98f7\n"` — any 40-hex exported string ending in \n.
    let key_re3 = Regex::new(r#"exports\s*=\s*"([0-9a-f]{40})\\n""#).map_err(|e| e.to_string())?;

    let mut wasm: Option<Vec<u8>> = None;
    let mut static_key: Option<String> = None;

    for url in &bundles {
        let reply = match net::get(agent, url, &[("Accept", "*/*")]) {
            Ok(r) if r.ok() => r,
            _ => continue,
        };
        let js = reply.text();

        if static_key.is_none() {
            if let Some(caps) = key_re1
                .captures(&js)
                .or_else(|| key_re2.captures(&js))
                .or_else(|| key_re3.captures(&js))
            {
                static_key = Some(caps[1].to_string());
            }
        }

        if wasm.is_none() {
            if let Some(bytes) = extract_wasm_from_bundle(&js) {
                log(format!(
                    "Decrypt WASM found in {} ({} bytes)",
                    url.rsplit('/').next().unwrap_or(url),
                    bytes.len()
                ));
                wasm = Some(bytes);
            }
        }

        if wasm.is_some() && static_key.is_some() {
            break;
        }
    }

    let wasm = wasm.ok_or("no decrypt WASM module found in any viewer bundle")?;
    let static_key = static_key.unwrap_or_else(|| {
        log("Static key not found in bundles; using the known fallback key".into());
        FALLBACK_STATIC_KEY.to_string()
    });
    let _ = crate::net::write_atomic(&wasm_cache, &wasm);
    let _ = crate::net::write_atomic(&key_cache, static_key.as_bytes());
    Ok((wasm, static_key))
}

fn extract_wasm_from_bundle(js: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    let bytes = js.as_bytes();
    for (idx, _) in js.match_indices("AGFzbQ") {
        let Some(q) = js[..idx].rfind('"') else { continue };
        let start = q + 1;
        let mut end = idx;
        while end < bytes.len() {
            if bytes[end] == b'"' {
                let mut bs = 0usize;
                let mut p = end;
                while p > 0 && bytes[p - 1] == b'\\' {
                    bs += 1;
                    p -= 1;
                }
                if bs % 2 == 0 {
                    break;
                }
            }
            end += 1;
        }
        let cleaned: String = js[start..end].replace("\\n", "").replace('\\', "");
        if let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(cleaned.as_bytes()) {
            if decoded.len() > 4 && &decoded[0..4] == b"\0asm" {
                return Some(decoded);
            }
        }
    }
    None
}

/// Decrypt one `.binz` file with the Node harness. The harness and WASM are
/// staged under `stage_dir` (the model workdir) and removed by the caller.
pub fn decrypt_file(
    wasm_path: &Path,
    harness_path: &Path,
    binz_path: &Path,
    diter_b: &str,
    static_key: &str,
    output_path: &Path,
    log: &mut dyn FnMut(String),
) -> Result<(), String> {
    let node = crate::config::find_node().ok_or(
        "node.exe not found (expected bundled node\\node.exe or on PATH) — required for .binz decryption",
    )?;
    let mut cmd = Command::new(&node);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let output = cmd
        .arg(harness_path)
        .arg(wasm_path)
        .arg(binz_path)
        .arg(diter_b)
        .arg(static_key)
        .arg(output_path)
        .current_dir(
            harness_path
                .parent()
                .unwrap_or_else(|| Path::new(".")),
        )
        .output()
        .map_err(|e| format!("cannot run node {}: {e}", node.display()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let tail: String = stderr.trim().chars().rev().take(400).collect::<String>().chars().rev().collect();
        return Err(format!(
            "node decryptor failed for {} (exit {}){}",
            binz_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            output.status.code().unwrap_or(-1),
            if tail.is_empty() { String::new() } else { format!(": {tail}") }
        ));
    }
    if !output_path.is_file() {
        return Err(format!(
            "decryptor produced no output for {}",
            binz_path.display()
        ));
    }
    log(format!(
        "Decrypted {} -> {}",
        binz_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        output_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    Ok(())
}

pub fn stage_harness(stage_dir: &Path, wasm: &[u8]) -> Result<(PathBuf, PathBuf), String> {
    let harness = stage_dir.join("fetch3d_decrypt.js");
    let wasm_path = stage_dir.join("fetch3d_decrypt.wasm");
    std::fs::write(&harness, HARNESS_JS)
        .map_err(|e| format!("cannot write {}: {e}", harness.display()))?;
    std::fs::write(&wasm_path, wasm)
        .map_err(|e| format!("cannot write {}: {e}", wasm_path.display()))?;
    Ok((wasm_path, harness))
}
