/**
 * Build glTF PBR material definitions from Fab's Sketchfab-format
 * `/i/previews/{uid}/options` (`options.materials`) + `/textures` payload.
 *
 * Mirrors Fetch3D's permanent material-binding rules:
 * - AlbedoPBR -> DiffusePBR -> DiffuseColor for baseColor (+ scalar color tint)
 * - NormalMap with DirectX flipY detection -> OpenGL green-channel invert
 * - RoughnessPBR / GlossinessPBR (1 - gloss) + MetalnessPBR -> packed MR map
 * - AOPBR -> occlusionTexture
 * - EmitColor -> emissiveTexture + emissiveFactor
 * - Opacity / AlphaMask -> baked alpha channel + MASK/BLEND alphaMode
 * - cullFace === 'DISABLE' -> doubleSided
 */

import { spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import { readFile, writeFile, mkdir, unlink } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { extname, join } from 'node:path';
import { BROWSER_TEX_HELPER } from './unscramble.mjs';

const NATIVE_TEX_BIN = (() => {
  const env = process.env.FETCH3D_BIN;
  return env && existsSync(env) ? env : null;
})();

/** Runs a batch of texture jobs in Fetch3D's native parallel Rust worker (`--fab-tex-batch`). */
function runNativeTexBatch(jobs, timeoutMs = 120_000) {
  if (!NATIVE_TEX_BIN || !jobs.length) return Promise.resolve(null);
  return new Promise((resolve) => {
    let stdout = '';
    let settled = false;
    const finish = (val) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      resolve(val);
    };
    let child;
    try {
      child = spawn(NATIVE_TEX_BIN, ['--fab-tex-batch'], {
        stdio: ['pipe', 'pipe', 'ignore'],
        windowsHide: true,
      });
    } catch {
      return finish(null);
    }
    const timer = setTimeout(() => {
      try { child.kill(); } catch {}
      finish(null);
    }, timeoutMs);
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (chunk) => { stdout += chunk; });
    child.on('error', () => finish(null));
    child.on('close', (code) => {
      if (code !== 0) return finish(null);
      try {
        const parsed = JSON.parse(stdout);
        finish(Array.isArray(parsed) && parsed.length === jobs.length ? parsed : null);
      } catch {
        finish(null);
      }
    });
    try {
      child.stdin.end(JSON.stringify(jobs));
    } catch {
      finish(null);
    }
  });
}

async function runNativeTexOne(job, timeoutMs = 60_000) {
  const out = await runNativeTexBatch([job], timeoutMs);
  return out?.[0]?.ok ? out[0] : null;
}

const mimeOfPath = (p) => {
  const e = extname(p).toLowerCase();
  if (e === '.png') return 'image/png';
  if (e === '.webp') return 'image/webp';
  return 'image/jpeg';
};

const clamp01 = (v, fallback = 1) =>
  Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : fallback;

const color3 = (arr, fallback = [1, 1, 1]) =>
  Array.isArray(arr) && arr.length >= 3
    ? [clamp01(arr[0], 1), clamp01(arr[1], 1), clamp01(arr[2], 1)]
    : fallback;

function channelOf(chMap, name) {
  const ch = chMap?.[name];
  if (!ch || typeof ch !== 'object' || ch.enable === false) return null;
  return ch;
}

function textureUidOf(ch) {
  const uid = ch?.texture?.uid;
  return typeof uid === 'string' && uid.length > 0 ? uid : null;
}

const texCoordOf = (ch) => {
  const unit = ch?.texture?.texCoordUnit;
  return Number.isInteger(unit) && unit >= 0 && unit <= 3 ? unit : 0;
};

/**
 * Normalizes `options.materials` into an array of deterministic binding records
 * (also saved as `material_bindings.json` alongside the output).
 */
export function extractMaterialBindings(optionsJson) {
  const mats = optionsJson?.materials;
  if (!mats || typeof mats !== 'object') return [];
  const entries = Object.values(mats)
    .filter((m) => m && typeof m === 'object' && m.channels)
    .sort((a, b) => (a.stateSetID ?? 9999) - (b.stateSetID ?? 9999));

  return entries.map((m) => {
    const ch = m.channels;
    const pick = (...names) => {
      for (const n of names) {
        const c = channelOf(ch, n);
        if (c) return { name: n, ch: c, uid: textureUidOf(c) };
      }
      return null;
    };
    const albedo = pick('AlbedoPBR', 'DiffusePBR', 'DiffuseColor');
    const normal = pick('NormalMap');
    const rough = pick('RoughnessPBR');
    const gloss = pick('GlossinessPBR');
    const metal = pick('MetalnessPBR');
    const ao = pick('AOPBR');
    const emit = pick('EmitColor');
    const opacity = pick('Opacity', 'AlphaMask');
    const spec = pick('SpecularPBR', 'SpecularColor');
    const clearCoat = channelOf(ch, 'ClearCoat');
    const clearCoatRough = channelOf(ch, 'ClearCoatRoughness');
    const sheen = channelOf(ch, 'Sheen');
    const sheenRough = channelOf(ch, 'SheenRoughness');
    const aniso = channelOf(ch, 'Anisotropy');

    let alphaMode = 'OPAQUE';
    let alphaCutoff = null;
    let alphaFactor = 1;
    let opacityInvert = false;
    let transmissionFactor = 0;
    if (opacity?.ch) {
      opacityInvert = !!opacity.ch.invert;
      const rawFactor = clamp01(opacity.ch.factor, 1);
      if (opacity.ch.type === 'refraction') {
        // Fab refraction: invert=true with factor=0 means fully transmissive glass/liquid.
        transmissionFactor = clamp01(opacityInvert ? 1 - rawFactor : rawFactor, 0.95);
        alphaFactor = 1;
      } else {
        alphaFactor = rawFactor;
        if (opacity.uid) {
          if (opacity.name === 'AlphaMask' || opacity.ch.type === 'alphaMask') {
            alphaMode = 'MASK';
            alphaCutoff = 0.5;
          } else {
            alphaMode = 'BLEND';
          }
        } else if (opacity.ch.type === 'alphaBlend' && alphaFactor < 0.999) {
          alphaMode = 'BLEND';
        }
      }
    }
    const rawEmitFactor = emit && Number.isFinite(emit.ch.factor) && emit.ch.factor > 0 ? emit.ch.factor : 0;
    const emissiveStrength = rawEmitFactor > 1.01 ? +Math.min(rawEmitFactor, 100).toFixed(4) : 1;

    // Avoid self-mapping an albedo UID into non-albedo channels.
    const albedoUid = albedo?.uid ?? null;
    const nonAlbedo = (rec) => (rec?.uid && rec.uid !== albedoUid ? rec.uid : null);

    return {
      id: m.id ?? null,
      name: m.name ?? 'material',
      stateSetID: m.stateSetID ?? null,
      doubleSided: m.cullFace === 'DISABLE',
      shadeless: !!m.shadeless,
      baseColorTex: albedoUid,
      baseColorTexCoord: texCoordOf(albedo?.ch),
      baseColorFactor: albedo?.ch?.color
        ? [...color3(albedo.ch.color), alphaFactor]
        : [1, 1, 1, alphaFactor],
      normalTex: nonAlbedo(normal),
      normalTexCoord: texCoordOf(normal?.ch),
      normalFlipY: !!normal?.ch?.flipY,
      normalScale: clamp01(normal?.ch?.factor, 1),
      roughnessTex: nonAlbedo(rough),
      roughnessTexCoord: texCoordOf(rough?.ch ?? gloss?.ch),
      roughnessFactor: rough ? clamp01(rough.ch.factor, 1) : null,
      glossinessTex: nonAlbedo(gloss),
      glossinessFactor: gloss ? clamp01(gloss.ch.factor, 0.5) : null,
      metallicTex: nonAlbedo(metal),
      metallicFactor: metal ? clamp01(metal.ch.factor, 0) : 0,
      aoTex: nonAlbedo(ao),
      aoTexCoord: texCoordOf(ao?.ch),
      aoStrength: ao ? clamp01(ao.ch.factor, 1) : 1,
      emissiveTex: emit?.uid ?? null,
      emissiveTexCoord: texCoordOf(emit?.ch),
      emissiveFactor: emit && (emit.ch.factor ?? 0) > 0 && (emit.ch.color || emit.uid)
        ? color3(emit.ch.color, [1, 1, 1]).map((c) => +(c * clamp01(emit.ch.factor, 1)).toFixed(4))
        : [0, 0, 0],
      opacityTex: opacity?.uid ?? null,
      opacityInvert,
      transmissionFactor,
      alphaMode,
      alphaCutoff,
      emissiveStrength,
      ior: opacity?.ch?.ior && Number.isFinite(opacity.ch.ior) && opacity.ch.ior > 1.01 ? opacity.ch.ior : null,
      clearCoatFactor: clearCoat ? clamp01(clearCoat.factor, 1) : 0,
      clearCoatRoughness: clearCoatRough ? clamp01(clearCoatRough.factor, 0.04) : 0.04,
      sheenColor: sheen ? color3(sheen.colorFactor, [1, 1, 1]) : null,
      sheenRoughness: sheenRough ? clamp01(sheenRough.factor, 0.5) : 0.5,
      anisoStrength: aniso ? clamp01(aniso.factor, 0) : 0,
      anisoRotation: aniso && Number.isFinite(aniso.direction) ? aniso.direction : 0,
      specularTex: nonAlbedo(spec),
    };
  });
}

/**
 * Unscrambles downloaded textures in-place using an active CDP page (Chrome's
 * native image decoder + canvas). Returns a Map<texUid, { path, mime, bytes, width, height }>.
 */
export async function unscrambleTexturesInChrome(cdp, downloadedSets, { maxTex = 2048, log = () => {} } = {}) {
  const byUid = new Map();
  let unscrambled = 0;
  let processed = 0;
  const activeSets = downloadedSets.filter((s) => s.localPath);
  const total = activeSets.length;
  const t0 = Date.now();
  if (total > 0) log(`processing ${total} texture(s)...`);

  // Identify textures requiring decode/unscramble/PNG->JPEG/downscale.
  const needsWork = [];
  for (const set of activeSets) {
    const mime = mimeOfPath(set.localPath);
    const hasCipher = set.pk !== null && set.pk !== undefined && set.pv === 1;
    const width = set.width ?? 0;
    const height = set.height ?? 0;
    const work = hasCipher || mime === 'image/png' || (maxTex > 0 && Math.max(width, height) > maxTex);
    needsWork.push({ set, mime, hasCipher, work });
  }

  // Fast path: run all heavy texture jobs in parallel via Fetch3D's native Rust worker.
  const nativeIndices = [];
  const nativeJobs = [];
  const tmpPrefix = join(tmpdir(), `fetch3d_fabtex_${process.pid}_${Date.now()}`);
  needsWork.forEach((item, idx) => {
    if (!item.work) return;
    const ext = extname(item.set.localPath);
    const outBase = item.hasCipher
      ? item.set.localPath.slice(0, item.set.localPath.length - ext.length)
      : `${tmpPrefix}_${idx}`;
    nativeIndices.push(idx);
    nativeJobs.push({
      op: 'unscramble',
      path: item.set.localPath,
      outBase,
      pk: item.hasCipher ? item.set.pk : -1,
      pv: item.hasCipher ? item.set.pv : 0,
      maxTex,
    });
  });

  const nativeResults = NATIVE_TEX_BIN && nativeJobs.length > 0
    ? await runNativeTexBatch(nativeJobs)
    : null;
  const nativeMap = new Map();
  if (nativeResults) {
    let okCount = 0;
    nativeIndices.forEach((idx, j) => {
      if (nativeResults[j]?.ok) {
        nativeMap.set(idx, nativeResults[j]);
        okCount += 1;
      }
    });
    if (okCount > 0) {
      log(`native processed ${okCount}/${nativeJobs.length} texture(s) in ${((Date.now() - t0) / 1000).toFixed(1)}s`);
    }
  }

  let cdpReady = false;
  for (let idx = 0; idx < needsWork.length; idx++) {
    const { set, mime, hasCipher, work } = needsWork[idx];
    let finalBytes;
    let finalMime = mime;
    let width = set.width ?? 0;
    let height = set.height ?? 0;
    const nRes = nativeMap.get(idx);

    if (nRes) {
      finalBytes = await readFile(nRes.outPath);
      finalMime = nRes.mime;
      width = nRes.width;
      height = nRes.height;
      if (hasCipher) {
        if (nRes.outPath !== set.localPath) await unlink(set.localPath).catch(() => {});
        set.localPath = nRes.outPath;
        unscrambled += 1;
      } else {
        await unlink(nRes.outPath).catch(() => {});
      }
    } else if (work) {
      // Safe fallback to Chrome canvas decode when native helper is absent or declined a file.
      if (!cdpReady) {
        await cdp.eval(BROWSER_TEX_HELPER);
        cdpReady = true;
      }
      const raw = await readFile(set.localPath);
      const b64 = raw.toString('base64');
      const res = await cdp.eval(
        `window.__FABDOPE_TEX.unscramble(${JSON.stringify(b64)}, ${JSON.stringify(mime)}, ${JSON.stringify(hasCipher ? set.pk : -1)}, ${JSON.stringify(hasCipher ? set.pv : 0)}, false, ${JSON.stringify(maxTex)})`,
        { timeout: 60_000 },
      );
      finalBytes = Buffer.from(res.b64, 'base64');
      finalMime = res.mime;
      width = res.width;
      height = res.height;
      if (hasCipher) {
        let outPath = set.localPath;
        const ext = extname(outPath).toLowerCase();
        if (finalMime === 'image/jpeg' && ext !== '.jpg' && ext !== '.jpeg') {
          outPath = outPath.slice(0, outPath.length - ext.length) + '.jpg';
        } else if (finalMime === 'image/png' && ext !== '.png') {
          outPath = outPath.slice(0, outPath.length - ext.length) + '.png';
        }
        await writeFile(outPath, finalBytes);
        if (outPath !== set.localPath) await unlink(set.localPath).catch(() => {});
        set.localPath = outPath;
        unscrambled += 1;
      }
    } else {
      finalBytes = await readFile(set.localPath);
    }

    processed += 1;
    if (!nativeResults && total > 8 && (processed % 10 === 0 || processed === total)) {
      log(`textures ${processed}/${total} (${((Date.now() - t0) / 1000).toFixed(1)}s)`);
    }

    const entry = {
      uid: set.uid,
      name: set.name,
      path: set.localPath,
      mime: finalMime,
      bytes: finalBytes,
      width,
      height,
    };
    if (set.uid) byUid.set(set.uid, entry);
  }

  if (unscrambled > 0) log(`unscrambled ${unscrambled} texture(s) in ${((Date.now() - t0) / 1000).toFixed(1)}s`);
  return byUid;
}

/**
 * Matches captured primitives to `options.materials` bindings using WebGL2
 * render state (`blend`, `doubleSided`) and sampled texture dimensions,
 * falling back to `stateSetID` order when scores tie.
 */
export function matchPrimitivesToMaterials(primitives, bindings) {
  if (!bindings.length) return primitives.map(() => 0);
  if (bindings.length === 1) return primitives.map(() => 0);

  const scorePair = (prim, bind, pIdx, bIdx) => {
    let s = 0;
    const bindBlend = bind.alphaMode === 'BLEND';
    if (typeof prim.blend === 'boolean') s += prim.blend === bindBlend ? 4 : -2;
    if (typeof prim.doubleSided === 'boolean') s += prim.doubleSided === bind.doubleSided ? 2 : -1;
    const primHasTex = Array.isArray(prim.texDims) && prim.texDims.length > 0;
    const bindHasTex = !!(bind.baseColorTex || bind.normalTex || bind.roughnessTex || bind.glossinessTex || bind.metallicTex || bind.aoTex || bind.emissiveTex || bind.opacityTex || bind._expectedDims?.length);
    if (primHasTex && bindHasTex) {
      s += 4;
      if (bind._expectedDims?.length) {
        const hit = prim.texDims.some(([w, h]) => bind._expectedDims.some(([ew, eh]) => ew === w && eh === h));
        if (hit) s += 6;
      }
    } else if (!primHasTex && !bindHasTex) {
      s += 5;
    } else if (primHasTex !== bindHasTex) {
      s -= 4;
    }
    if (pIdx === bIdx) s += 1;
    return s;
  };

  // Optimal bipartite assignment for small material counts; greedy otherwise.
  const n = primitives.length;
  const m = bindings.length;
  if (n === m && n <= 8) {
    let bestScore = -Infinity;
    let bestPerm = null;
    const used = new Array(m).fill(false);
    const cur = new Array(n);
    const dfs = (i, acc) => {
      if (i === n) {
        if (acc > bestScore) { bestScore = acc; bestPerm = [...cur]; }
        return;
      }
      for (let j = 0; j < m; j++) {
        if (used[j]) continue;
        used[j] = true;
        cur[i] = j;
        dfs(i + 1, acc + scorePair(primitives[i], bindings[j], i, j));
        used[j] = false;
      }
    };
    dfs(0, 0);
    if (bestPerm) return bestPerm;
  }

  return primitives.map((prim, pIdx) => {
    let bestIdx = Math.min(pIdx, m - 1);
    let bestScore = -Infinity;
    for (let bIdx = 0; bIdx < m; bIdx++) {
      const sc = scorePair(prim, bindings[bIdx], pIdx, bIdx);
      if (sc > bestScore) { bestScore = sc; bestIdx = bIdx; }
    }
    return bestIdx;
  });
}

/**
 * Converts binding records + unscrambled textures into glTF materials +
 * embedded image buffers using Chrome canvas for DirectX normal flip,
 * metallicRoughness packing, and opacity baking.
 */
export async function buildEmbeddedMaterials(cdp, bindings, texByUid, { outDir = null, maxTex = 2048, log = () => {} } = {}) {
  await cdp.eval(BROWSER_TEX_HELPER);
  const derivedDir = outDir ? join(outDir, 'textures', '_derived') : null;
  if (derivedDir) await mkdir(derivedDir, { recursive: true });

  const images = [];
  const imageIndexByKey = new Map();
  const pushImage = (key, bytes, mime, name) => {
    if (imageIndexByKey.has(key)) return imageIndexByKey.get(key);
    const idx = images.length;
    images.push({ bytes, mimeType: mime, name });
    imageIndexByKey.set(key, idx);
    return idx;
  };

  const materials = [];
  const texList = [...texByUid.values()];

  const usedUids = new Set();
  for (const b of bindings) {
    for (const u of [b.baseColorTex, b.normalTex, b.roughnessTex, b.glossinessTex, b.metallicTex, b.aoTex, b.emissiveTex, b.opacityTex, b.specularTex]) {
      if (u) usedUids.add(u);
    }
  }

  const GENERIC_MAT_TOKENS = new Set(['mat', 'material', 'lambert', 'phong', 'blinn', 'default', 'standard', 'pbr', 'mi', 'm', 'mesh', 'obj', 'model', 'skin', 'tex', 'texture']);
  const matTokensOf = (name) => String(name ?? '')
    .toLowerCase()
    .split(/[^a-z0-9]+/)
    .filter((tok) => tok.length >= 3 && !GENERIC_MAT_TOKENS.has(tok) && !/^\d+$/.test(tok));

  const findTex = (uid, fallbackRegex = null, matName = '') => {
    if (uid && texByUid.has(uid)) return texByUid.get(uid);
    if (!fallbackRegex) return null;
    const candidates = texList.filter((t) => !/internal_ground_ao/i.test(t.name) && fallbackRegex.test(t.name));
    if (!candidates.length) return null;
    if (bindings.length <= 1) return candidates[0];
    // Multi-material UID-less fallback: only claim a texture sharing a non-generic material token.
    const tokens = matTokensOf(matName);
    if (!tokens.length) return null;
    return candidates.find((t) => {
      if (usedUids.has(t.uid)) return false;
      const lower = String(t.name ?? '').toLowerCase();
      return tokens.some((tok) => lower.includes(tok));
    }) ?? null;
  };

  for (let i = 0; i < bindings.length; i++) {
    const b = bindings[i];
    const pbr = {
      baseColorFactor: b.baseColorFactor,
      metallicFactor: b.metallicFactor ?? 0,
      roughnessFactor: b.roughnessTex || b.glossinessTex
        ? 1
        : b.roughnessFactor !== null
          ? b.roughnessFactor
          : b.glossinessFactor !== null
            ? +(1 - b.glossinessFactor).toFixed(4)
            : 0.9,
    };

    const mat = {
      name: b.name || `material_${i}`,
      pbrMetallicRoughness: pbr,
      ...(b.doubleSided ? { doubleSided: true } : {}),
    };

    // Base color (+ optional opacity bake)
    let baseTex = findTex(b.baseColorTex, /albedo|base.?color|diffuse|color/i, b.name);
    if (!baseTex && !b.opacityTex && !b.normalTex) {
      // Unclaimed texture fallback when options.materials leaves baseColor unbound (e.g. Ghost).
      // Skip generic blob.* filenames (often unnamed normal maps) and keep explicit solid colors.
      const candidate = texList.find((t) => t.uid && !usedUids.has(t.uid) && !/^blob\./i.test(t.name) && !/ground|shadow|normal|rough|metal|ao|opacity|alpha/i.test(t.name));
      if (candidate) {
        baseTex = candidate;
        usedUids.add(candidate.uid);
      }
    }
    let opTex = b.opacityTex ? texByUid.get(b.opacityTex) : null;
    let opFromFallback = false;
    if (!opTex) {
      const explicitOp = findTex(null, /(^|[_.-])(opacity|alpha|opac)([_.-]|$)/i, b.name);
      if (explicitOp) {
        opTex = explicitOp;
        opFromFallback = true;
      } else {
        const maskCandidate = findTex(
          null,
          /(^|[_.-])mask([_.-]|$)/i,
          b.name,
        );
        if (maskCandidate && !/internal_ground_ao|normal|rough|smooth|metal|ao|orm|albedo|diffuse|color|emiss/i.test(maskCandidate.name)) {
          const nMask = maskCandidate.path
            ? await runNativeTexOne({ op: 'is_grayscale_mask', path: maskCandidate.path }, 30_000)
            : null;
          const isMask = nMask
            ? !!nMask.isMask
            : await cdp.eval(
                `window.__FABDOPE_TEX.isGrayscaleMask(${JSON.stringify(maskCandidate.bytes.toString('base64'))}, ${JSON.stringify(maskCandidate.mime)})`,
                { timeout: 30_000 },
              );
          if (isMask) {
            opTex = maskCandidate;
            opFromFallback = true;
          }
        }
      }
    }
    if (opTex && opFromFallback && opTex.uid) usedUids.add(opTex.uid);
    if (opTex && (!baseTex || opTex.uid !== baseTex.uid)) {
      const dimsSrc = baseTex ?? opTex;
      const dims = dimsSrc.width > 0 && dimsSrc.height > 0
        ? { width: dimsSrc.width, height: dimsSrc.height }
        : await cdp.eval(
            `window.__FABDOPE_TEX.probeDims(${JSON.stringify(dimsSrc.bytes.toString('base64'))}, ${JSON.stringify(dimsSrc.mime)})`,
            { timeout: 30_000 },
          );
      const scale = maxTex > 0 && Math.max(dims.width, dims.height) > maxTex ? maxTex / Math.max(dims.width, dims.height) : 1;
      const w = Math.max(1, Math.round(dims.width * scale));
      const h = Math.max(1, Math.round(dims.height * scale));
      const opOutPath = derivedDir ? join(derivedDir, `base_opacity_${i}.png`) : join(tmpdir(), `fetch3d_op_${process.pid}_${i}.png`);
      const nOp = opTex.path && (!baseTex || baseTex.path)
        ? await runNativeTexOne({
            op: 'bake_opacity',
            basePath: baseTex?.path ?? null,
            baseColor: b.baseColorFactor,
            opPath: opTex.path,
            outPath: opOutPath,
            invert: !!b.opacityInvert,
            alphaFactor: b.baseColorFactor[3] ?? 1,
            width: w,
            height: h,
          })
        : null;
      let buf;
      if (nOp) {
        buf = await readFile(nOp.outPath);
        if (!derivedDir) await unlink(nOp.outPath).catch(() => {});
      } else {
        const packed = await cdp.eval(
          `window.__FABDOPE_TEX.bakeOpacity(${baseTex ? JSON.stringify(baseTex.bytes.toString('base64')) : 'null'}, ${baseTex ? JSON.stringify(baseTex.mime) : 'null'}, ${JSON.stringify(b.baseColorFactor)}, ${JSON.stringify(opTex.bytes.toString('base64'))}, ${JSON.stringify(opTex.mime)}, ${JSON.stringify(!!b.opacityInvert)}, ${JSON.stringify(b.baseColorFactor[3] ?? 1)}, ${w}, ${h})`,
          { timeout: 60_000 },
        );
        buf = Buffer.from(packed.b64, 'base64');
        if (derivedDir) await writeFile(opOutPath, buf);
      }
      const imgIdx = pushImage(`op:${baseTex?.uid ?? 'none'}:${opTex.uid}:${b.opacityInvert}:${b.baseColorFactor.join(',')}`, buf, 'image/png', `${mat.name}_baseOpacity`);
      pbr.baseColorTexture = { index: imgIdx, texCoord: b.baseColorTexCoord ?? 0 };
      pbr.baseColorFactor = [1, 1, 1, 1];
      mat.alphaMode = (b.alphaMode === 'MASK' || (opFromFallback && b.alphaMode === 'OPAQUE')) ? 'MASK' : 'BLEND';
      if (mat.alphaMode === 'MASK') mat.alphaCutoff = b.alphaCutoff ?? 0.5;
    } else if (baseTex) {
      const imgIdx = pushImage(`tex:${baseTex.uid}`, baseTex.bytes, baseTex.mime, baseTex.name);
      pbr.baseColorTexture = { index: imgIdx, texCoord: b.baseColorTexCoord ?? 0 };
      // Guard against invisible meshes when options carried an unused alphaBlend/alpha=0 factor.
      if (opTex && opTex.uid === baseTex.uid) {
        mat.alphaMode = b.alphaMode === 'MASK' ? 'MASK' : 'BLEND';
        if (mat.alphaMode === 'MASK') mat.alphaCutoff = b.alphaCutoff ?? 0.5;
      } else {
        const a = b.alphaMode === 'BLEND' && !opTex ? (b.baseColorFactor[3] <= 0.001 ? 1 : b.baseColorFactor[3]) : 1;
        pbr.baseColorFactor = [b.baseColorFactor[0], b.baseColorFactor[1], b.baseColorFactor[2], a];
        if (a < 0.999) mat.alphaMode = 'BLEND';
      }
    }

    // Record expected texture dimensions for WebGL2 draw-call matching.
    b._expectedDims = [baseTex, texByUid.get(b.normalTex), texByUid.get(b.roughnessTex), texByUid.get(b.aoTex)]
      .filter((t) => t && t.width > 0 && t.height > 0)
      .map((t) => [t.width, t.height]);

    // Normal map (flip green channel when DirectX flipY is flagged)
    const normTex = findTex(b.normalTex, /normal|_nrm|_norm/i, b.name);
    if (normTex) {
      let bytes = normTex.bytes;
      let mime = normTex.mime;
      let key = `tex:${normTex.uid}`;
      if (b.normalFlipY) {
        const normOutPath = derivedDir ? join(derivedDir, `normal_gl_${i}.jpg`) : join(tmpdir(), `fetch3d_norm_${process.pid}_${i}.jpg`);
        const nFlip = normTex.path
          ? await runNativeTexOne({ op: 'flip_normal', path: normTex.path, outPath: normOutPath })
          : null;
        if (nFlip) {
          bytes = await readFile(nFlip.outPath);
          mime = nFlip.mime;
          if (!derivedDir) await unlink(nFlip.outPath).catch(() => {});
        } else {
          const flipped = await cdp.eval(
            `window.__FABDOPE_TEX.flipNormalGreen(${JSON.stringify(bytes.toString('base64'))}, ${JSON.stringify(mime)})`,
            { timeout: 60_000 },
          );
          bytes = Buffer.from(flipped.b64, 'base64');
          mime = flipped.mime;
          if (derivedDir) await writeFile(normOutPath, bytes);
        }
        key = `normgl:${normTex.uid}`;
      }
      const imgIdx = pushImage(key, bytes, mime, normTex.name);
      mat.normalTexture = { index: imgIdx, texCoord: b.normalTexCoord ?? 0, scale: b.normalScale ?? 1 };
    }

    // Metallic-Roughness packed map (G = roughness, B = metallic)
    const roughTex = findTex(b.roughnessTex, /rough|_rgh/i, b.name);
    const glossTex = !roughTex ? findTex(b.glossinessTex, /gloss/i, b.name) : null;
    const metalTex = findTex(b.metallicTex, /metal|_mtl/i, b.name);
    if (roughTex || glossTex || metalTex) {
      const ref = roughTex ?? glossTex ?? metalTex;
      const dims = ref.width > 0 && ref.height > 0
        ? { width: ref.width, height: ref.height }
        : await cdp.eval(
            `window.__FABDOPE_TEX.probeDims(${JSON.stringify(ref.bytes.toString('base64'))}, ${JSON.stringify(ref.mime)})`,
            { timeout: 30_000 },
          );
      const scale = maxTex > 0 && Math.max(dims.width, dims.height) > maxTex ? maxTex / Math.max(dims.width, dims.height) : 1;
      const w = Math.max(1, Math.round(dims.width * scale));
      const h = Math.max(1, Math.round(dims.height * scale));
      const rf = roughTex ? (b.roughnessFactor ?? 1) : (glossTex ? 1 : (b.roughnessFactor ?? (b.glossinessFactor !== null ? 1 - b.glossinessFactor : 0.9)));
      const mf = b.metallicFactor ?? 0;
      const mrOutPath = derivedDir ? join(derivedDir, `metalrough_${i}.jpg`) : join(tmpdir(), `fetch3d_mr_${process.pid}_${i}.jpg`);
      const rgSrc = roughTex ?? glossTex;
      const nMr = (!rgSrc || rgSrc.path) && (!metalTex || metalTex.path)
        ? await runNativeTexOne({
            op: 'pack_mr',
            roughPath: rgSrc?.path ?? null,
            roughFactor: rf,
            isGloss: !roughTex && !!glossTex,
            metalPath: metalTex?.path ?? null,
            metalFactor: mf,
            outPath: mrOutPath,
            width: w,
            height: h,
          })
        : null;
      let buf;
      if (nMr) {
        buf = await readFile(nMr.outPath);
        if (!derivedDir) await unlink(nMr.outPath).catch(() => {});
      } else {
        const packed = await cdp.eval(
          `window.__FABDOPE_TEX.packMetalRough(${JSON.stringify({
            roughB64: rgSrc?.bytes.toString('base64') ?? null,
            roughMime: rgSrc?.mime ?? null,
            roughFactor: rf,
            isGloss: !roughTex && !!glossTex,
            metalB64: metalTex?.bytes.toString('base64') ?? null,
            metalMime: metalTex?.mime ?? null,
            metalFactor: mf,
            width: w,
            height: h,
          })})`,
          { timeout: 60_000 },
        );
        buf = Buffer.from(packed.b64, 'base64');
        if (derivedDir) await writeFile(mrOutPath, buf);
      }
      const key = `mr:${roughTex?.uid ?? ''}:${glossTex?.uid ?? ''}:${metalTex?.uid ?? ''}:${rf}:${mf}`;
      const imgIdx = pushImage(key, buf, 'image/jpeg', `${mat.name}_metalRough`);
      pbr.metallicRoughnessTexture = { index: imgIdx, texCoord: b.roughnessTexCoord ?? 0 };
      pbr.metallicFactor = 1;
      pbr.roughnessFactor = 1;
    }

    // AO map
    const aoTex = findTex(b.aoTex, /(^|[_.-])ao([_.-]|$)|ambient|occlusion/i, b.name);
    if (aoTex) {
      const imgIdx = pushImage(`tex:${aoTex.uid}`, aoTex.bytes, aoTex.mime, aoTex.name);
      mat.occlusionTexture = { index: imgIdx, texCoord: b.aoTexCoord ?? 0, strength: b.aoStrength ?? 1 };
    }

    // Emissive map (reusing albedo as emissiveTexture is valid and common in Fab/Sketchfab).
    const emTex = findTex(b.emissiveTex, /emiss|emit|_ems/i, b.name);
    if (emTex) {
      const imgIdx = pushImage(`tex:${emTex.uid}`, emTex.bytes, emTex.mime, emTex.name);
      mat.emissiveTexture = { index: imgIdx, texCoord: b.emissiveTexCoord ?? 0 };
      const ef = b.emissiveFactor;
      mat.emissiveFactor = ef[0] + ef[1] + ef[2] > 0.001 ? ef : [1, 1, 1];
    } else if (!b.emissiveTex && b.emissiveFactor[0] + b.emissiveFactor[1] + b.emissiveFactor[2] > 0.001) {
      // Only apply flat emissiveFactor when no emissive texture was declared; never wash a mesh white if its texture is missing.
      mat.emissiveFactor = b.emissiveFactor;
    }

    // Standard glTF PBR extensions (ClearCoat, Sheen, IOR).
    const extensions = {};
    if (b.clearCoatFactor > 0.001) {
      extensions.KHR_materials_clearcoat = {
        clearcoatFactor: b.clearCoatFactor,
        clearcoatRoughnessFactor: b.clearCoatRoughness ?? 0.04,
      };
    }
    if (b.sheenColor) {
      extensions.KHR_materials_sheen = {
        sheenColorFactor: b.sheenColor,
        sheenRoughnessFactor: b.sheenRoughness ?? 0.5,
      };
    }
    if (b.transmissionFactor > 0.01) {
      extensions.KHR_materials_transmission = { transmissionFactor: b.transmissionFactor };
    }
    if ((mat.alphaMode === 'BLEND' || b.transmissionFactor > 0.01) && b.ior && b.ior > 1.01) {
      extensions.KHR_materials_ior = { ior: b.ior };
    }
    if (b.emissiveStrength > 1.01 && mat.emissiveFactor) {
      extensions.KHR_materials_emissive_strength = { emissiveStrength: b.emissiveStrength };
    }
    if (b.anisoStrength > 0.001) {
      extensions.KHR_materials_anisotropy = {
        anisotropyStrength: b.anisoStrength,
        anisotropyRotation: b.anisoRotation ?? 0,
      };
    }
    if (Object.keys(extensions).length > 0) mat.extensions = extensions;

    materials.push(mat);
  }

  log(`prepared ${materials.length} PBR material(s), ${images.length} embedded image(s)`);
  return { materials, images };
}
