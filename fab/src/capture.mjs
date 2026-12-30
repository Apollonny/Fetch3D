/**
 * Capture driver: real Chrome, real viewer, WebGL2 hook, texture unscrambling,
 * PBR material embedding, and verified GLB output.
 */

import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { dirname } from 'node:path';
import { ChromeSession, Cdp, waitFor } from './cdp.mjs';
import { buildGlb, verifyGlb } from './glb.mjs';
import { buildEmbeddedMaterials, matchPrimitivesToMaterials, unscrambleTexturesInChrome } from './materials.mjs';

const INJECT_PATH = new URL('./capture-inject.js', import.meta.url);

const b64ToBytes = (b64) => Buffer.from(b64, 'base64');

function bytesToFloat32(buf) {
  const out = new Float32Array(Math.floor(buf.length / 4));
  Buffer.from(out.buffer).set(buf.subarray(0, out.length * 4));
  return out;
}

const float32ToB64 = (arr) =>
  Buffer.from(arr.buffer, arr.byteOffset, arr.byteLength).toString('base64');

function isUnitSphere(prim) {
  const pos = prim.attrs?.POSITION;
  if (!pos) return false;
  const arr = bytesToFloat32(b64ToBytes(pos.data));
  const verts = Math.floor(arr.length / 3);
  if (verts < 500) return false;
  let onShell = 0;
  const step = Math.max(1, Math.floor(verts / 500));
  let sampled = 0;
  for (let v = 0; v < verts; v += step) {
    const len = Math.hypot(arr[v * 3], arr[v * 3 + 1], arr[v * 3 + 2]);
    if (Math.abs(len - 1) < 0.02) onShell += 1;
    sampled += 1;
  }
  return sampled > 0 && onShell / sampled > 0.95;
}

/** Inverse-transpose of the upper-left 3x3 of a column-major 4x4 matrix. */
function normalMatrix3(m) {
  const a00 = m[0], a01 = m[4], a02 = m[8];
  const a10 = m[1], a11 = m[5], a12 = m[9];
  const a20 = m[2], a21 = m[6], a22 = m[10];
  const c00 = a11 * a22 - a12 * a21;
  const c01 = -(a10 * a22 - a12 * a20);
  const c02 = a10 * a21 - a11 * a20;
  const c10 = -(a01 * a22 - a02 * a21);
  const c11 = a00 * a22 - a02 * a20;
  const c12 = -(a00 * a21 - a01 * a20);
  const c20 = a01 * a12 - a02 * a11;
  const c21 = -(a00 * a12 - a02 * a10);
  const c22 = a00 * a11 - a01 * a10;
  const det = a00 * c00 + a01 * c01 + a02 * c02;
  if (Math.abs(det) < 1e-12) return { mat: [1, 0, 0, 0, 1, 0, 0, 0, 1], det: 1 };
  const inv = 1 / det;
  // Cofactor matrix divided by det IS already the inverse-transpose.
  return {
    mat: [c00 * inv, c01 * inv, c02 * inv, c10 * inv, c11 * inv, c12 * inv, c20 * inv, c21 * inv, c22 * inv],
    det,
  };
}

function flipIndexWinding(idxObj) {
  if (!idxObj) return idxObj;
  const raw = b64ToBytes(idxObj.data);
  const out = Buffer.from(raw);
  const bpe = idxObj.type === 'u16' ? 2 : idxObj.type === 'u8' ? 1 : 4;
  const count = Math.floor(out.length / bpe);
  for (let i = 0; i + 2 < count; i += 3) {
    const off1 = (i + 1) * bpe;
    const off2 = (i + 2) * bpe;
    for (let k = 0; k < bpe; k++) {
      const tmp = out[off1 + k];
      out[off1 + k] = out[off2 + k];
      out[off2 + k] = tmp;
    }
  }
  return { ...idxObj, data: out.toString('base64') };
}

/**
 * Bakes a column-major 4x4 model matrix into POSITION, NORMAL (via true
 * inverse-transpose 3x3), TANGENT (flipping handedness under mirrors), and
 * index winding (for negative-determinant matrices).
 */
export function bakeMatrix(payload) {
  const m = payload.matrix;
  if (!Array.isArray(m) || m.length !== 16) return payload;
  const { mat: n3, det } = normalMatrix3(m);
  const mirrored = det < 0;

  const attrs = { ...payload.attrs };
  if (attrs.POSITION) {
    const src = bytesToFloat32(b64ToBytes(attrs.POSITION.data));
    const out = new Float32Array(src.length);
    for (let i = 0; i + 2 < src.length; i += 3) {
      const x = src[i], y = src[i + 1], z = src[i + 2];
      out[i] = m[0] * x + m[4] * y + m[8] * z + m[12];
      out[i + 1] = m[1] * x + m[5] * y + m[9] * z + m[13];
      out[i + 2] = m[2] * x + m[6] * y + m[10] * z + m[14];
    }
    attrs.POSITION = { ...attrs.POSITION, data: float32ToB64(out) };
  }
  if (attrs.NORMAL) {
    const src = bytesToFloat32(b64ToBytes(attrs.NORMAL.data));
    const out = new Float32Array(src.length);
    for (let i = 0; i + 2 < src.length; i += 3) {
      const x = src[i], y = src[i + 1], z = src[i + 2];
      const nx = n3[0] * x + n3[1] * y + n3[2] * z;
      const ny = n3[3] * x + n3[4] * y + n3[5] * z;
      const nz = n3[6] * x + n3[7] * y + n3[8] * z;
      const len = Math.hypot(nx, ny, nz) || 1;
      out[i] = nx / len;
      out[i + 1] = ny / len;
      out[i + 2] = nz / len;
    }
    attrs.NORMAL = { ...attrs.NORMAL, data: float32ToB64(out) };
  }
  if (attrs.TANGENT) {
    const src = bytesToFloat32(b64ToBytes(attrs.TANGENT.data));
    const out = new Float32Array(src.length);
    for (let i = 0; i + 3 < src.length; i += 4) {
      const x = src[i], y = src[i + 1], z = src[i + 2], w = src[i + 3];
      const tx = m[0] * x + m[4] * y + m[8] * z;
      const ty = m[1] * x + m[5] * y + m[9] * z;
      const tz = m[2] * x + m[6] * y + m[10] * z;
      const len = Math.hypot(tx, ty, tz) || 1;
      out[i] = tx / len;
      out[i + 1] = ty / len;
      out[i + 2] = tz / len;
      out[i + 3] = mirrored ? -w : w;
    }
    attrs.TANGENT = { ...attrs.TANGENT, data: float32ToB64(out) };
  }
  const indices = mirrored && payload.indices ? flipIndexWinding(payload.indices) : payload.indices;
  return { ...payload, attrs, indices };
}

/**
 * Captures geometry from the live Fab viewer and optionally unscrambles +
 * embeds PBR textures from `downloadedTextures` + `materialBindings` in the
 * same Chrome session.
 */
/** Returns an init script that pins `window.__dope.preloadedFetches.animations` to clip `idx`. */
function clipFilterScript(idx) {
  return `(() => {
    let _dope;
    Object.defineProperty(window, '__dope', {
      configurable: true, enumerable: true,
      get() { return _dope; },
      set(v) {
        _dope = v;
        if (!v || typeof v !== 'object') return;
        let _pre = v.preloadedFetches;
        const filterPre = (pv) => {
          const list = pv?.animations?.results;
          if (Array.isArray(list) && list[${idx}]) {
            pv.animations = { results: [{ ...list[${idx}], isEnabled: true }] };
          }
        };
        if (_pre) filterPre(_pre);
        try {
          Object.defineProperty(v, 'preloadedFetches', {
            configurable: true, enumerable: true,
            get() { return _pre; },
            set(pv) { if (pv) filterPre(pv); _pre = pv; },
          });
        } catch {}
      },
    });
  })();`;
}

/** Captures a single extra clip in a fresh Chrome tab (closing it cleanly after). */
async function captureClipInFreshTab(session, inject, viewerUrl, clipIdx, fallbackJointCount, { timeoutMs = 25_000 } = {}) {
  const resNew = await fetch(`${session.endpoint}/json/new?about:blank`, { method: 'PUT' });
  const target = await resNew.json();
  const ws = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise((resolve, reject) => {
    const t = setTimeout(() => reject(new Error('tab ws timeout')), 15_000);
    ws.addEventListener('open', () => { clearTimeout(t); resolve(); }, { once: true });
    ws.addEventListener('error', (e) => { clearTimeout(t); reject(e); }, { once: true });
  });
  const tabCdp = new Cdp(ws, target.id);
  try {
    await tabCdp.send('Page.enable');
    await tabCdp.send('Runtime.enable');
    await tabCdp.send('Page.addScriptToEvaluateOnNewDocument', { source: `${clipFilterScript(clipIdx)}\n${inject}` });
    await tabCdp.send('Page.navigate', { url: viewerUrl });
    const hasSkinFrames = await waitFor(
      tabCdp,
      'window.__FABDOPE?.stats().boneFrames >= 2',
      { timeout: timeoutMs, interval: 250, label: `clip_${clipIdx}` },
    ).catch(() => false);
    if (!hasSkinFrames) {
      const dbg = await tabCdp.eval('({ url: location.href, title: document.title, hasHook: typeof window.__FABDOPE, st: window.__FABDOPE?.stats() })').catch((e) => ({ evalErr: e.message }));
      return { frames: [], _debug: dbg };
    }
    // Let the clip play forward and step deterministically for full motion coverage.
    const t0 = Date.now();
    let stepCount = 0;
    while (Date.now() - t0 < 4500) {
      const cur = await tabCdp.eval('window.__FABDOPE.stats().boneFrames').catch(() => 0);
      if (cur >= 24) break;
      if (stepCount < 16) {
        await tabCdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'ArrowRight', code: 'ArrowRight', modifiers: 2 }).catch(() => {});
        await tabCdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'ArrowRight', code: 'ArrowRight', modifiers: 2 }).catch(() => {});
        stepCount++;
      }
      await new Promise((r) => setTimeout(r, 240));
    }
    const exp = await tabCdp.eval(`(() => {
      const e = window.__FABDOPE.exportBones(${fallbackJointCount | 0});
      if (e) e._pinned = (window.__dope?.preloadedFetches?.animations?.results || []).map(a => a?.name);
      return e;
    })()`, { timeout: 30_000 }).catch(() => null);
    return exp;
  } finally {
    tabCdp.close();
    // Chrome /json/close uses GET; release the SwiftShader WebGL2 context before opening the next clip.
    await fetch(`${session.endpoint}/json/close/${target.id}`).catch(() => {});
    await new Promise((r) => setTimeout(r, 200));
  }
}

export async function captureToGlb({
  viewerUrl,
  outFile,
  outDir = null,
  headed = false,
  settleMs = 2500,
  timeoutMs = 120_000,
  bake = true,
  keepEnvironment = false,
  zUpToYUp = 'auto',
  downloadedTextures = [],
  materialBindings = [],
  animNames = [],
  animDurations = {},
  maxClips = 8,
  maxTex = 2048,
  sharedSession = null,
  onProgress = () => {},
  log = () => {},
}) {
  const inject = await readFile(INJECT_PATH, 'utf8');
  let lastErr;
  for (let attempt = 1; attempt <= 2; attempt++) {
    const ownsSession = !sharedSession;
    const session = sharedSession?.session ?? new ChromeSession({ headed });
    const started = Date.now();
    try {
      let cdp = sharedSession?.cdp ?? null;
      if (!cdp) {
        onProgress('browser', attempt === 1 ? 15 : 18);
        log(`chrome: ${session.binary}${headed ? ' (headed)' : ' (headless+swiftshader)'}${attempt > 1 ? ` (retry ${attempt}/2)` : ''}`);
        await session.launch();
        cdp = await session.attach();
        await session.addInitScript(inject);
        if (sharedSession) {
          sharedSession.session = session;
          sharedSession.cdp = cdp;
        }
      } else {
        onProgress('browser', 15);
        log(`reusing chrome session (${session.binary})`);
      }
      log(`open: ${viewerUrl}`);
      onProgress('navigate', 30);
      await session.navigate(viewerUrl, { timeout: 45_000 });

      await waitFor(cdp, 'typeof window.__FABDOPE === "object"', {
        timeout: 30_000,
        label: 'capture hook',
      });
      onProgress('capture', 45);
      const drew = await waitFor(cdp, 'window.__FABDOPE.stats().draws > 0', {
        timeout: 45_000,
        label: 'first draw call',
      }).catch(() => false);
      if (!drew) {
        throw new Error(
          'the viewer never drew a frame. Headless WebGL2 may be unavailable — retry with --headed, ' +
            'or the page hit a Cloudflare challenge.',
        );
      }

      const budgetLeft = Math.max(15_000, timeoutMs - (Date.now() - started));
      const tSettle = Date.now();
      const settled = await waitFor(
        cdp,
        `(() => { const s = window.__FABDOPE.stats(); return s.nonEnvPrims > 0 && s.lastNonEnvAgo > ${settleMs}; })()`,
        { timeout: Math.min(budgetLeft, 45_000), label: 'model geometry to settle' },
      ).catch(() => false);

      if (!settled) {
        await waitFor(
          cdp,
          `(() => { const s = window.__FABDOPE.stats(); return s.prims > 0 && s.lastPrimAgo > ${settleMs}; })()`,
          { timeout: 10_000, label: 'scene to settle' },
        ).catch(() => false);
      }

      // If the preview API lists animations, give the skinning shader/bones time to bind before finalizing.
      if (maxClips > 0 && animNames.length > 0) {
        await waitFor(
          cdp,
          '(() => { const s = window.__FABDOPE.stats(); return s.hasSkin && s.jointCount > 0 && s.boneFrames >= 1; })()',
          { timeout: 15_000, interval: 250, label: 'skin and bone frames' },
        ).catch(() => false);
      }

      await cdp.eval('window.__FABDOPE.finalize()');
      const stats = await cdp.eval('window.__FABDOPE.stats()');
      const count = await cdp.eval('window.__FABDOPE.count()');
      log(`scene settled in ${((Date.now() - tSettle) / 1000).toFixed(1)}s (${count} prim(s), ${stats.verts} verts, ${stats.draws} draws)`);
      if (!count) {
        throw new Error(`viewer drew ${stats.draws} calls but exposed no capturable vertex buffers`);
      }

      const tExport = Date.now();
      const primitives = [];
      let droppedEnvironments = 0;
      for (let i = 0; i < count; i++) {
        const prim = await cdp.eval(`window.__FABDOPE.exportPrim(${i})`, { timeout: 30_000 });
        if (!prim || !prim.attrs?.POSITION) continue;
        const verts = b64ToBytes(prim.attrs.POSITION.data).length / 12;
        if (verts < 24) continue;
        if (!keepEnvironment && (prim.isEnv || isUnitSphere(prim))) {
          droppedEnvironments += 1;
          continue;
        }
        primitives.push(bake ? bakeMatrix(prim) : prim);
      }
      log(`exported ${primitives.length} primitive(s) in ${((Date.now() - tExport) / 1000).toFixed(1)}s`);
      if (droppedEnvironments > 0) log(`dropped ${droppedEnvironments} skybox sphere primitive(s)`);
      if (primitives.length === 0) {
        throw new Error(
          `captured ${count} primitive(s) but all were skybox/fullscreen quads (draws=${stats.draws}, skipped=${stats.skipped})`,
        );
      }
      let skin = null;
      let totalBoneFrames = 0;
      if (maxClips > 0 && stats.hasSkin && stats.jointCount > 0) {
        const sampleFrames = async (maxWaitMs, targetFrames) => {
          const t0 = Date.now();
          let stepCount = 0;
          while (Date.now() - t0 < maxWaitMs) {
            const cur = await cdp.eval('window.__FABDOPE.stats().boneFrames').catch(() => 0);
            if (cur >= targetFrames) break;
            // Deterministic Ctrl+ArrowRight frame step so SwiftShader captures smooth motion even at low FPS.
            if (stepCount < targetFrames) {
              await cdp.send('Input.dispatchKeyEvent', { type: 'keyDown', key: 'ArrowRight', code: 'ArrowRight', modifiers: 2 }).catch(() => {});
              await cdp.send('Input.dispatchKeyEvent', { type: 'keyUp', key: 'ArrowRight', code: 'ArrowRight', modifiers: 2 }).catch(() => {});
              stepCount++;
            }
            await new Promise((r) => setTimeout(r, 260));
          }
        };

        log(`detected rigged mesh (${stats.jointCount} bone(s)) — sampling live animation frames...`);
        await sampleFrames(8000, 24);

        const clipSig = (exp) => {
          const fs = exp?.frames;
          if (!Array.isArray(fs) || fs.length === 0) return '';
          return fs.map((f) => `${f.data?.length ?? 0}:${f.data ?? ''}`).join('|');
        };
        const clips = [];
        const baseExport = await cdp.eval('window.__FABDOPE.exportBones()', { timeout: 30_000 });
        const seenSigs = new Set();
        const baseSig = clipSig(baseExport);
        if (baseExport?.frames?.length > 0) {
          if (baseSig) seenSigs.add(baseSig);
          const cName = animNames[0] || 'fab_animation';
          clips.push({
            name: cName,
            durationSec: animDurations[cName] ?? null,
            frames: baseExport.frames.map((f) => ({ t: f.t, mats: bytesToFloat32(b64ToBytes(f.data)) })),
          });
        }

        // Capture additional clips via fresh tabs with preloadedFetches.animations filtered per clip
        // (`window.__dope.loadModel(sameUid)` is a no-op once the scene is loaded).
        if (maxClips > 1 && baseExport?.jointCount > 0) {
          const dopeList = await cdp.eval(`(() => {
            const list = window.__dope?.preloadedFetches?.animations?.results;
            if (!Array.isArray(list)) return null;
            return list.map((a, idx) => ({ idx, name: a?.name || ('clip_' + idx), dur: Number(a?.duration) || 0, enabled: a?.isEnabled !== false }));
          })()`, { timeout: 10_000 }).catch(() => null);

          if (Array.isArray(dopeList) && dopeList.length > 1) {
            // Unload primary tab's WebGL2 context so SwiftShader gives 100% CPU to each clip tab.
            await cdp.send('Page.navigate', { url: 'about:blank' }).catch(() => {});
            await new Promise((r) => setTimeout(r, 500));
            const rest = dopeList.slice(1).filter((a) => a.enabled);
            rest.sort((a, b) => (b.dur > 0 ? 1 : 0) - (a.dur > 0 ? 1 : 0) || a.idx - b.idx);
            const chosen = rest.slice(0, maxClips - 1);
            for (const entry of chosen) {
              log(`capturing clip ${entry.idx + 1}/${dopeList.length}: ${entry.name}...`);
              let nextExp = null;
              for (let attempt = 0; attempt < 2; attempt++) {
                nextExp = await captureClipInFreshTab(session, inject, viewerUrl, entry.idx, baseExport.jointCount, { timeoutMs: 25_000 })
                  .catch((err) => { log(`  clip ${entry.name} error: ${err.message}`); return null; });
                if (nextExp?.frames?.length >= 2) break;
              }
              const sig = clipSig(nextExp);
              const pinned = nextExp?._pinned?.join(',') ?? '?';
              const isPinnedExact = Array.isArray(nextExp?._pinned) && nextExp._pinned.length === 1 && nextExp._pinned[0] === entry.name;
              if (nextExp?.frames?.length >= 2 && (isPinnedExact || (sig && !seenSigs.has(sig)))) {
                if (sig) seenSigs.add(sig);
                log(`  captured ${entry.name} (${nextExp.frames.length} raw frames, pinned=[${pinned}])`);
                clips.push({
                  name: entry.name,
                  durationSec: animDurations[entry.name] ?? null,
                  frames: nextExp.frames.map((f) => ({ t: f.t, mats: bytesToFloat32(b64ToBytes(f.data)) })),
                });
              } else {
                log(`skipped clip ${entry.name} (frames=${nextExp?.frames?.length ?? 0}, pinned=[${pinned}]${nextExp?._debug ? `, debug=${JSON.stringify(nextExp._debug)}` : ''}${sig && seenSigs.has(sig) ? ', duplicate' : ''})`);
              }
            }
          }
        }

        if (clips.length > 0) {
          skin = { jointCount: baseExport.jointCount, clips };
          totalBoneFrames = clips.reduce((s, c) => s + c.frames.length, 0);
          log(`captured skin: ${skin.jointCount} bone(s), ${clips.length} clip(s), ${totalBoneFrames} frame(s)`);
        }
      }

      let materials = [];
      let images = [];
      if (materialBindings.length > 0) {
        let texByUid = new Map();
        if (downloadedTextures.length > 0) {
          onProgress('textures', 70);
          texByUid = await unscrambleTexturesInChrome(cdp, downloadedTextures, { maxTex, log });
        }
        onProgress('materials', 85);
        const tMat = Date.now();
        const embedded = await buildEmbeddedMaterials(cdp, materialBindings, texByUid, {
          outDir: outDir ?? dirname(outFile),
          maxTex,
          log,
        });
        materials = embedded.materials;
        images = embedded.images;
        log(`embedded ${materials.length} material(s), ${images.length} image(s) in ${((Date.now() - tMat) / 1000).toFixed(1)}s`);
        const assigned = matchPrimitivesToMaterials(primitives, materialBindings);
        primitives.forEach((p, idx) => {
          p.materialIndex = assigned[idx];
        });
      } else if (downloadedTextures.length > 0) {
        onProgress('textures', 75);
        await unscrambleTexturesInChrome(cdp, downloadedTextures, { maxTex, log });
      }

      onProgress('write', 95);
      log(`captured ${primitives.length} primitive(s) · ${stats.verts} raw verts · ${stats.draws} draws`);
      const { glb, stats: baked } = buildGlb(
        { primitives },
        { generator: 'fabdope/2.3.0', materials, images, zUpToYUp, skin },
      );
      const check = verifyGlb(glb);
      await mkdir(dirname(outFile), { recursive: true });
      await writeFile(outFile, glb);
      onProgress('done', 100);
      return {
        outFile,
        bytes: glb.length,
        capture: {
          ...stats,
          boneFrames: totalBoneFrames || stats.boneFrames,
          bones: baked.bones,
          animClips: baked.animations,
        },
        meshes: baked.meshes,
        vertices: baked.vertices,
        triangles: baked.triangles,
        materials: baked.materials,
        textures: baked.textures,
        images: baked.images,
        bones: baked.bones,
        animations: baked.animations,
        verified: check,
      };
    } catch (err) {
      lastErr = err;
      if (sharedSession && !ownsSession) {
        try { session.close(); } catch { /* ignore */ }
        sharedSession.session = null;
        sharedSession.cdp = null;
      }
      const transient = /CDP timeout|socket error|did not expose CDP|Target closed|ECONNRESET/i.test(String(err.message));
      if (!transient || attempt === 2) throw err;
      log(`transient capture error, retrying (${err.message})`);
    } finally {
      if (ownsSession) session.close();
    }
  }
}
