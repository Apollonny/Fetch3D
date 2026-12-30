/**
 * Injected into the Fab viewer before any page script runs.
 *
 * Captures geometry directly from WebGL2 buffer uploads and draw calls:
 * - Supports 3-arg and 5-arg WebGL2 `bufferData` / `bufferSubData` + `copyBufferSubData`
 * - Supports `drawArrays` (with `first`), `drawElements`, `drawRangeElements`,
 *   instanced variants, `u8`/`u16`/`u32` indices, and `WEBGL_multi_draw`
 * - Skips unit-length `NORMAL`/`TANGENT` streams when inferring `POSITION`,
 *   so compact real models (including `hasDoptions` previews) are captured cleanly
 * - Compacts indexed submeshes sharing a large VBO so each primitive owns only
 *   its referenced vertices and exact bounding box
 * - Distinguishes `nonEnvPrims` from skybox spheres so the driver never settles early
 */
(() => {
  if (window.__FABDOPE) return;

  const MAX_PRIMS = 4000;
  const MAX_VERTS = 8_000_000;
  const MAX_ATTR_BYTES = 64 * 1024 * 1024;

  const BYTES = { 5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4 };
  const TYPE_KEY = { 5126: 'f32', 5125: 'u32', 5123: 'u16', 5121: 'u8', 5122: 'i16', 5120: 'i8' };
  const GL_MODE = { 0: 0, 1: 1, 2: 2, 3: 3, 4: 4, 5: 5, 6: 6 };

  const state = {
    prims: [],
    geoSeen: new Set(),
    primByGeoKey: new Map(),
    posSeen: new Set(),
    posBufSeen: new WeakSet(),
    verts: 0,
    draws: 0,
    skipped: 0,
    nonEnvPrims: 0,
    hasSkin: false,
    maxJoint: -1,
    bdsU: null,
    bdsMirror: null,
    bdsMirrorW: 0,
    boneFrames: [],
    boneStartAt: 0,
    lastBoneSig: '',
    lastDrawAt: 0,
    lastNewAt: 0,
    lastNonEnvAt: 0,
    firstDrawAt: 0,
    error: null,
    glCount: 0,
  };

  const attrNameByProgram = new WeakMap();
  const bindingsByVao = new WeakMap();
  const bufferBytes = new WeakMap();
  const texDimsByObj = new WeakMap();
  const programUniforms = new WeakMap();
  const programModelMatrix = new WeakMap();
  const programIds = new WeakMap();
  let nextProgramId = 1;
  const idOf = (p) => {
    if (!p) return 0;
    if (!programIds.has(p)) programIds.set(p, nextProgramId++);
    return programIds.get(p);
  };

  const now = () => performance.now();

  function bindingMap(gl) {
    const vao = gl.__fabdopeVao ?? null;
    const key = vao ?? gl;
    let map = bindingsByVao.get(key);
    if (!map) {
      map = new Map();
      bindingsByVao.set(key, map);
    }
    return map;
  }

  function nameTable(program) {
    let table = attrNameByProgram.get(program);
    if (!table) {
      table = new Map();
      attrNameByProgram.set(program, table);
    }
    return table;
  }

  function semanticOf(name) {
    if (!name) return null;
    const n = name.toLowerCase();
    if (/(?:uv|texcoord|tex_coord|vtex)[^0-9]*1\b|uv_?1|texcoord1/.test(n)) return 'TEXCOORD_1';
    if (/uv|texcoord|tex_coord|vtex/.test(n)) return 'TEXCOORD_0';
    if (/normal|norm\b|vnrm/.test(n)) return 'NORMAL';
    if (/tangent/.test(n)) return 'TANGENT';
    if (/joint|bone|skin|weight/.test(n)) return null;
    if (/color|colour|vcol/.test(n)) return 'COLOR_0';
    if (/pos|vert|xyz|position/.test(n)) return 'POSITION';
    return null;
  }

  function toBase64(bytes) {
    let out = '';
    const CHUNK = 0x8000;
    for (let i = 0; i < bytes.length; i += CHUNK) {
      out += String.fromCharCode.apply(null, bytes.subarray(i, i + CHUNK));
    }
    return btoa(out);
  }

  function dataViewOf(shadow) {
    return new DataView(shadow.buffer, shadow.byteOffset, shadow.byteLength);
  }

  /** Slice helper honouring WebGL2's optional (srcOffset, length) arguments. */
  function viewUploadBytes(data, srcOffset, length) {
    if (!data || data.byteLength === undefined) return null;
    const isTyped = ArrayBuffer.isView(data) && !(data instanceof DataView);
    const bpe = isTyped && data.BYTES_PER_ELEMENT ? data.BYTES_PER_ELEMENT : 1;
    const base = data.buffer ?? data;
    const baseOff = data.byteOffset ?? 0;
    const startByte = srcOffset ? srcOffset * bpe : 0;
    const maxBytes = Math.max(0, data.byteLength - startByte);
    const byteLen = length && length > 0 ? Math.min(length * bpe, maxBytes) : maxBytes;
    if (byteLen <= 0) return null;
    return new Uint8Array(base, baseOff + startByte, byteLen);
  }

  function readComponent(dv, type, offset, normalized) {
    let val;
    switch (type) {
      case 5126: val = dv.getFloat32(offset, true); break;
      case 5125: val = dv.getUint32(offset, true); break;
      case 5123: val = dv.getUint16(offset, true); break;
      case 5121: val = dv.getUint8(offset); break;
      case 5122: val = dv.getInt16(offset, true); break;
      case 5120: val = dv.getInt8(offset); break;
      default: return 0;
    }
    if (normalized && type !== 5126) {
      const scale = { 5121: 255, 5123: 65535, 5120: 127, 5122: 32767 }[type] ?? 1;
      val = Math.max(val / scale, -1);
    }
    return val;
  }

  /** Tightly packs one attribute as float32, honouring stride, offset, and `firstVertex`. */
  function sampleAttribute(b, vertexCount, firstVertex = 0) {
    const bytesPer = BYTES[b.type] ?? 4;
    const stride = b.stride > 0 ? b.stride : b.size * bytesPer;
    if (!Number.isFinite(stride) || stride <= 0) return null;
    const shadow = b.buffer ? bufferBytes.get(b.buffer) : null;
    if (!shadow || shadow.length === 0) return null;
    const startOff = b.offset + firstVertex * stride;
    if (startOff < 0 || startOff >= shadow.length) return null;
    const usable = Math.floor((shadow.length - startOff - (b.size - 1) * bytesPer) / stride) + 1;
    const count = Math.max(0, Math.min(vertexCount, usable));
    if (count === 0) return null;
    if (count * b.size * 4 > MAX_ATTR_BYTES) return null;

    const dv = dataViewOf(shadow);
    const out = new Float32Array(count * b.size);
    for (let v = 0; v < count; v++) {
      const base = startOff + v * stride;
      for (let c = 0; c < b.size; c++) {
        out[v * b.size + c] = readComponent(dv, b.type, base + c * bytesPer, b.normalized);
      }
    }
    return out;
  }

  /** Evenly samples up to `maxSamples` vertices across a buffer for reliable heuristics. */
  function probeAttribute(b, maxSamples = 256) {
    const bytesPer = BYTES[b.type] ?? 4;
    const stride = b.stride > 0 ? b.stride : b.size * bytesPer;
    const shadow = b.buffer ? bufferBytes.get(b.buffer) : null;
    if (!shadow || stride <= 0 || shadow.length < b.offset + b.size * bytesPer) return null;
    const total = Math.floor((shadow.length - b.offset - (b.size - 1) * bytesPer) / stride) + 1;
    if (total <= 0) return null;
    const n = Math.min(total, maxSamples);
    const step = Math.max(1, Math.floor(total / n));
    const dv = dataViewOf(shadow);
    const out = new Float32Array(n * b.size);
    for (let i = 0; i < n; i++) {
      const v = Math.min(total - 1, i * step);
      const base = b.offset + v * stride;
      for (let c = 0; c < b.size; c++) {
        out[i * b.size + c] = readComponent(dv, b.type, base + c * bytesPer, b.normalized);
      }
    }
    return out;
  }

  function sampleIndices(b, count) {
    if (!b || !b.buffer) return null;
    const shadow = bufferBytes.get(b.buffer);
    if (!shadow) return null;
    const bytesPer = BYTES[b.type] ?? 4;
    const base = b.offset | 0;
    if (base < 0 || base >= shadow.length) return null;
    const avail = Math.floor((shadow.length - base) / bytesPer);
    const n = Math.max(0, Math.min(count, avail));
    if (n === 0) return null;
    const slice = shadow.slice(base, base + n * bytesPer);
    return { type: TYPE_KEY[b.type] ?? 'u32', bytes: slice, count: n };
  }

  function maxIndexIn(buffer, type, offset, count) {
    const shadow = buffer ? bufferBytes.get(buffer) : null;
    if (!shadow) return 0;
    const bytesPer = BYTES[type] ?? 2;
    const base = offset | 0;
    if (base < 0 || base >= shadow.length) return 0;
    const dv = dataViewOf(shadow);
    const n = Math.min(count, Math.floor((shadow.length - base) / bytesPer));
    let maxIdx = -1;
    for (let i = 0; i < n; i++) {
      let idx = 0;
      if (bytesPer === 1) idx = shadow[base + i];
      else if (bytesPer === 2) idx = dv.getUint16(base + i * 2, true);
      else idx = dv.getUint32(base + i * 4, true);
      if (idx > maxIdx) maxIdx = idx;
    }
    return maxIdx + 1;
  }

  /** Cheap FNV-1a fingerprint of a float array. */
  function fingerprintFloat(arr) {
    let h = 2166136261;
    const step = Math.max(1, Math.floor(arr.length / 256));
    for (let i = 0; i < arr.length; i += step) {
      h ^= Math.round(arr[i] * 1000) | 0;
      h = Math.imul(h, 16777619);
    }
    return `${arr.length}:${(h >>> 0).toString(16)}`;
  }

  function fingerprintBytes(bytes) {
    if (!bytes || !bytes.length) return 'none';
    let h = 2166136261;
    const step = Math.max(1, Math.floor(bytes.length / 256));
    for (let i = 0; i < bytes.length; i += step) {
      h ^= bytes[i];
      h = Math.imul(h, 16777619);
    }
    return `${bytes.length}:${(h >>> 0).toString(16)}`;
  }

  function stripFourth(arr) {
    const verts = Math.floor(arr.length / 4);
    const out = new Float32Array(verts * 3);
    for (let v = 0; v < verts; v++) {
      out[v * 3] = arr[v * 4];
      out[v * 3 + 1] = arr[v * 4 + 1];
      out[v * 3 + 2] = arr[v * 4 + 2];
    }
    return out;
  }

  /** Bounding-box diagonal respecting component stride (3 or 4). */
  function spread(arr, comps = 3) {
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    for (let i = 0; i + 2 < arr.length; i += comps) {
      for (let k = 0; k < 3; k++) {
        const v = arr[i + k];
        if (!Number.isFinite(v)) continue;
        if (v < min[k]) min[k] = v;
        if (v > max[k]) max[k] = v;
      }
    }
    if (!Number.isFinite(min[0]) || !Number.isFinite(max[0])) return 0;
    return Math.hypot(max[0] - min[0], max[1] - min[1], max[2] - min[2]);
  }

  /** True when >=95% of sampled xyz vectors sit on the unit sphere (NORMAL, TANGENT, or skybox). */
  function isUnitLength(arr, comps = 3) {
    let onShell = 0;
    let n = 0;
    for (let i = 0; i + 2 < arr.length; i += comps) {
      const len = Math.hypot(arr[i], arr[i + 1], arr[i + 2]);
      if (!Number.isFinite(len)) return false;
      if (Math.abs(len - 1) < 0.02) onShell += 1;
      n += 1;
    }
    return n >= 16 && onShell / n > 0.95;
  }

  /** Detects Fab's packed `(u0, v0, u1, v1)` 4×f32 UV stream while rejecting skinning weights and flat vertex masks. */
  function isPackedUv4(arr) {
    const verts = Math.floor(arr.length / 4);
    if (verts < 16) return false;
    const step = Math.max(1, Math.floor(verts / 256));
    let inUnit = 0;
    let sumOne = 0;
    let n = 0;
    const uniqueUv0 = new Set();
    for (let v = 0; v < verts; v += step) {
      const i = v * 4;
      const x = arr[i], y = arr[i + 1], z = arr[i + 2], w = arr[i + 3];
      const ok = x >= -0.05 && x <= 1.05 && y >= -0.05 && y <= 1.05
        && z >= -0.05 && z <= 1.05 && w >= -0.05 && w <= 1.05;
      if (ok) inUnit += 1;
      if (Math.abs((x + y + z + w) - 1) < 0.02) sumOne += 1;
      if (uniqueUv0.size < 16 && Number.isFinite(x) && Number.isFinite(y)) {
        uniqueUv0.add(`${x.toFixed(3)},${y.toFixed(3)}`);
      }
      n += 1;
    }
    return n >= 16 && inUnit / n > 0.98 && sumOne / n <= 0.80 && uniqueUv0.size >= 8;
  }

  /** True when sampled vectors have unit magnitude on average (respects exact `comps` stride). */
  function unitVectors(arr, comps = 3) {
    const verts = Math.floor(arr.length / comps);
    const step = Math.max(1, Math.floor(verts / 128));
    let sum = 0;
    let n = 0;
    for (let v = 0; v < verts; v += step) {
      const i = v * comps;
      const len = Math.hypot(arr[i], arr[i + 1], arr[i + 2]);
      if (!Number.isFinite(len)) return false;
      sum += len;
      n += 1;
    }
    if (n === 0) return false;
    const mean = sum / n;
    return mean > 0.85 && mean < 1.15;
  }

  /** True only for real signed tangent vec4 streams (`|xyz|≈1`, `|w|≈1`), never packed UV4. */
  function isTangentVec4(arr) {
    const verts = Math.floor(arr.length / 4);
    if (verts < 1) return false;
    const step = Math.max(1, Math.floor(verts / 128));
    let ok = 0;
    let n = 0;
    for (let v = 0; v < verts; v += step) {
      const i = v * 4;
      const x = arr[i], y = arr[i + 1], z = arr[i + 2], w = arr[i + 3];
      const len3 = Math.hypot(x, y, z);
      if (Number.isFinite(len3) && Number.isFinite(w)
          && Math.abs(len3 - 1) < 0.15
          && Math.abs(Math.abs(w) - 1) < 0.05) {
        ok += 1;
      }
      n += 1;
    }
    return n > 0 && ok / n >= 0.92;
  }

  function saneUV(arr) {
    const pairs = Math.floor(arr.length / 2);
    const step = Math.max(1, Math.floor(pairs / 256));
    let extreme = 0;
    let n = 0;
    for (let p = 0; p < pairs; p += step) {
      const u = arr[p * 2];
      const v = arr[p * 2 + 1];
      if (!Number.isFinite(u) || !Number.isFinite(v)) return false;
      extreme = Math.max(extreme, Math.abs(u), Math.abs(v));
      n += 1;
    }
    return n > 0 && extreme <= 64;
  }

  function pickPosition(entries, named) {
    const explicit = named.get('POSITION');
    if (explicit) return explicit;

    // Prefer non-unit, non-UV streams; fall back to unit streams only if nothing else exists
    // (that lets the skybox sphere still get captured and then explicitly filtered).
    let bestReal = null;
    let bestRealScore = -1;
    let bestFallback = null;
    let bestFallbackExtent = -1;

    for (const [loc, b] of entries) {
      if ((b.size !== 3 && b.size !== 4) || b.type !== 5126 || !b.buffer) continue;
      if (b.divisor && b.divisor > 0) continue;
      const probe = probeAttribute(b, 256);
      if (!probe) continue;
      const extent = spread(probe, b.size);
      if (extent <= 1e-5) continue;

      const isUv4 = b.size === 4 && isPackedUv4(probe);
      // Small real-world-scale meshes (<=1m, w=0) can fit inside [-0.05, 1.05], so only skip
      // UV4-like vec4 on secondary slots; keep loc 0 as a lower-priority candidate over unit normals.
      if (isUv4 && loc !== 0) continue;
      if (isUnitLength(probe, b.size)) {
        if (extent > bestFallbackExtent) {
          bestFallbackExtent = extent;
          bestFallback = b;
        }
        continue;
      }

      // Reject streams dominated by non-finite or absurdly huge floats (e.g. uninitialized
      // heap padding inside a vec4 UV slot like Fab's 1980s Hatchback Car).
      const verts = Math.floor(probe.length / b.size);
      let bad = 0;
      for (let v = 0; v < verts; v++) {
        const i = v * b.size;
        const x = probe[i], y = probe[i + 1], z = probe[i + 2];
        if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)
            || Math.abs(x) > 1e6 || Math.abs(y) > 1e6 || Math.abs(z) > 1e6) {
          bad += 1;
        }
      }
      if (verts >= 8 && bad / verts > 0.05) continue;
      // Strongly favour a clean non-unit slot 0 over any secondary attribute slot, while letting
      // a non-UV4 stream beat a UV4-looking loc 0 if one ever exists.
      const score = (isUv4 ? 0 : 1e13) + (loc === 0 ? 1e12 : 0) + Math.min(extent, 1e9);
      if (score > bestRealScore) {
        bestRealScore = score;
        bestReal = b;
      }
    }
    return bestReal ?? bestFallback;
  }

  /** Remaps indexed geometry so each submesh owns only the vertices it actually references. */
  function compactIndexed(attrs, indicesObj, vertexCount) {
    if (!indicesObj || !indicesObj.bytes || indicesObj.count < 3) return { attrs, indices: indicesObj, count: vertexCount };
    const { type, bytes, count: idxCount } = indicesObj;
    const dv = dataViewOf(bytes);
    const readIdx = (i) => {
      if (type === 'u8') return bytes[i];
      if (type === 'u16') return dv.getUint16(i * 2, true);
      return dv.getUint32(i * 4, true);
    };

    const used = new Int32Array(vertexCount);
    used.fill(-1);
    const remap = [];
    for (let i = 0; i < idxCount; i++) {
      const oldIdx = readIdx(i);
      if (oldIdx >= vertexCount) continue;
      if (used[oldIdx] === -1) {
        used[oldIdx] = remap.length;
        remap.push(oldIdx);
      }
    }

    const newVertCount = remap.length;
    if (newVertCount === 0 || newVertCount >= vertexCount * 0.9) {
      return { attrs, indices: indicesObj, count: vertexCount };
    }

    const newAttrs = {};
    for (const [sem, a] of Object.entries(attrs)) {
      const comps = a.size;
      const dst = a.outType === 'u16' ? new Uint16Array(newVertCount * comps) : new Float32Array(newVertCount * comps);
      const src = a.data;
      for (let nv = 0; nv < newVertCount; nv++) {
        const ov = remap[nv] * comps;
        const dvOff = nv * comps;
        for (let c = 0; c < comps; c++) dst[dvOff + c] = src[ov + c];
      }
      newAttrs[sem] = { ...a, data: dst };
    }

    const outType = newVertCount > 65535 ? 'u32' : 'u16';
    const outBytes = new Uint8Array(idxCount * (outType === 'u32' ? 4 : 2));
    const outDv = dataViewOf(outBytes);
    for (let i = 0; i < idxCount; i++) {
      const oldIdx = readIdx(i);
      const mapped = oldIdx < vertexCount && used[oldIdx] >= 0 ? used[oldIdx] : 0;
      if (outType === 'u32') outDv.setUint32(i * 4, mapped, true);
      else outDv.setUint16(i * 2, mapped, true);
    }
    return {
      attrs: newAttrs,
      indices: { type: outType, bytes: outBytes, count: idxCount },
      count: newVertCount,
    };
  }

  function transpose4(m) {
    return [
      m[0], m[4], m[8], m[12],
      m[1], m[5], m[9], m[13],
      m[2], m[6], m[10], m[14],
      m[3], m[7], m[11], m[15],
    ];
  }

  const patched = new Map();

  function patchPrototype(gl, name) {
    let proto = Object.getPrototypeOf(gl);
    while (proto && proto !== Object.prototype && !Object.prototype.hasOwnProperty.call(proto, name)) {
      proto = Object.getPrototypeOf(proto);
    }
    if (!proto || proto === Object.prototype) return;
    let names = patched.get(proto);
    if (!names) { names = new Set(); patched.set(proto, names); }
    if (names.has(name)) return;
    const original = proto[name];
    if (typeof original !== 'function') return;
    names.add(name);
    proto[name] = function (...args) {
      const result = original.apply(this, args);
      const handler = this['__fd_' + name];
      if (handler) handler(args, result);
      return result;
    };
  }

  function hook(gl) {
    if (gl.__fabdopeHooked) return;
    gl.__fabdopeHooked = true;
    state.glCount += 1;

    gl.__fabdopeVao = null;
    gl.__fabdopeArrayBuffer = null;
    gl.__fabdopeElementBuffer = null;
    gl.__fabdopeCopyRead = null;
    gl.__fabdopeCopyWrite = null;
    gl.__fabdopeActiveTexUnit = 0;
    gl.__fabdopeTexByUnit = new Map();
    gl.__fabdopeBlend = false;
    gl.__fabdopeCull = true;

    const wrap = (obj, name, make) => {
      if (typeof obj[name] !== 'function') return;
      obj['__fd_' + name] = (args, result) => {
        try {
          make(args, result);
        } catch (err) {
          if (!state.error) state.error = `${name}: ${err.message}`;
        }
      };
      patchPrototype(obj, name);
    };

    wrap(gl, 'enable', (args) => {
      if (args[0] === gl.BLEND) gl.__fabdopeBlend = true;
      if (args[0] === gl.CULL_FACE) gl.__fabdopeCull = true;
    });
    wrap(gl, 'disable', (args) => {
      if (args[0] === gl.BLEND) gl.__fabdopeBlend = false;
      if (args[0] === gl.CULL_FACE) gl.__fabdopeCull = false;
    });
    wrap(gl, 'activeTexture', (args) => {
      gl.__fabdopeActiveTexUnit = Math.max(0, (args[0] | 0) - gl.TEXTURE0);
    });
    wrap(gl, 'bindTexture', (args) => {
      if (args[0] === gl.TEXTURE_2D) gl.__fabdopeTexByUnit.set(gl.__fabdopeActiveTexUnit, args[1] ?? null);
    });
    const recordTexDims = (target, w, h) => {
      if (target !== gl.TEXTURE_2D || !(w > 0) || !(h > 0)) return;
      const tex = gl.__fabdopeTexByUnit.get(gl.__fabdopeActiveTexUnit);
      if (tex) texDimsByObj.set(tex, [w | 0, h | 0]);
    };
    wrap(gl, 'texImage2D', (args) => {
      if (args.length >= 9) recordTexDims(args[0], args[3], args[4]);
      else if (args[5] && (args[5].width || args[5].naturalWidth)) recordTexDims(args[0], args[5].width || args[5].naturalWidth, args[5].height || args[5].naturalHeight);
    });
    if (typeof gl.texStorage2D === 'function') {
      wrap(gl, 'texStorage2D', (args) => recordTexDims(args[0], args[3], args[4]));
    }
    if (typeof gl.compressedTexImage2D === 'function') {
      wrap(gl, 'compressedTexImage2D', (args) => recordTexDims(args[0], args[3], args[4]));
    }

    wrap(gl, 'bindVertexArray', (args) => { gl.__fabdopeVao = args[0] ?? null; });
    wrap(gl, 'bindBuffer', (args) => {
      const [target, buffer] = args;
      if (target === gl.ARRAY_BUFFER) gl.__fabdopeArrayBuffer = buffer;
      if (target === gl.ELEMENT_ARRAY_BUFFER) gl.__fabdopeElementBuffer = buffer;
      if (target === gl.COPY_READ_BUFFER) gl.__fabdopeCopyRead = buffer;
      if (target === gl.COPY_WRITE_BUFFER) gl.__fabdopeCopyWrite = buffer;
      if (buffer && !bufferBytes.has(buffer)) bufferBytes.set(buffer, new Uint8Array(0));
    });

    const targetBuffer = (target) => {
      if (target === gl.ELEMENT_ARRAY_BUFFER) return gl.__fabdopeElementBuffer;
      if (target === gl.COPY_READ_BUFFER) return gl.__fabdopeCopyRead;
      if (target === gl.COPY_WRITE_BUFFER) return gl.__fabdopeCopyWrite;
      return gl.__fabdopeArrayBuffer;
    };

    wrap(gl, 'bufferData', (args) => {
      const [target, dataOrSize, , srcOffset, length] = args;
      const buffer = targetBuffer(target);
      if (!buffer) return;
      if (typeof dataOrSize === 'number') {
        bufferBytes.set(buffer, new Uint8Array(dataOrSize));
        state.bigUploads = state.bigUploads || [];
        if (dataOrSize > 50_000 && state.bigUploads.length < 60) state.bigUploads.push({ allocated: dataOrSize });
        return;
      }
      const view = viewUploadBytes(dataOrSize, srcOffset, length);
      if (!view) return;
      state.bigUploads = state.bigUploads || [];
      if (view.byteLength > 50_000 && state.bigUploads.length < 60) {
        state.bigUploads.push({ bytes: view.byteLength });
      }
      if (view.byteLength > 4096 && (state.buffers = state.buffers || []).length < 200) {
        state.buffers.push(buffer);
      }
      const copy = new Uint8Array(view.byteLength);
      copy.set(view);
      bufferBytes.set(buffer, copy);
    });

    wrap(gl, 'bufferSubData', (args) => {
      const [target, offset, data, srcOffset, length] = args;
      const buffer = targetBuffer(target);
      if (!buffer) return;
      const shadow = bufferBytes.get(buffer);
      if (!shadow) return;
      const src = viewUploadBytes(data, srcOffset, length);
      if (!src) return;
      const dstOff = offset | 0;
      const end = Math.min(shadow.length, dstOff + src.length);
      if (end <= dstOff || dstOff < 0) return;
      shadow.set(src.subarray(0, end - dstOff), dstOff);
    });

    if (typeof gl.copyBufferSubData === 'function') {
      wrap(gl, 'copyBufferSubData', (args) => {
        const [readTarget, writeTarget, readOffset, writeOffset, size] = args;
        const srcBuf = targetBuffer(readTarget);
        const dstBuf = targetBuffer(writeTarget);
        if (!srcBuf || !dstBuf || size <= 0) return;
        const src = bufferBytes.get(srcBuf);
        const dst = bufferBytes.get(dstBuf);
        if (!src || !dst) return;
        const n = Math.min(size, src.length - readOffset, dst.length - writeOffset);
        if (n <= 0) return;
        dst.set(src.subarray(readOffset, readOffset + n), writeOffset);
      });
    }

    wrap(gl, 'vertexAttribPointer', (args) => {
      const [index, size, type, normalized, stride, offset] = args;
      state.attrSeen = state.attrSeen || {};
      const sigKey = `${index}:${size}x${type}`;
      state.attrSeen[sigKey] = (state.attrSeen[sigKey] || 0) + 1;
      const map = bindingMap(gl);
      state.lastBindingsMap = map;
      if (!map.__registered) {
        map.__registered = true;
        (state.maps = state.maps || []).push(map);
      }
      map.__el = gl.__fabdopeElementBuffer;

      let set = state.currentSet;
      if (index === 0 || !set || set.map !== map) {
        set = { map, entries: new Map(), el: gl.__fabdopeElementBuffer };
        state.currentSet = set;
        if ((state.sets = state.sets || []).length < 500) state.sets.push(set);
      }
      set.el = gl.__fabdopeElementBuffer ?? set.el;
      const rec = {
        size,
        type,
        normalized: !!normalized,
        stride: stride | 0,
        offset: offset | 0,
        divisor: 0,
        buffer: gl.__fabdopeArrayBuffer,
      };
      set.entries.set(index, rec);
      map.set(index, rec);
    });

    if (typeof gl.vertexAttribDivisor === 'function') {
      wrap(gl, 'vertexAttribDivisor', (args) => {
        const [index, divisor] = args;
        const rec = bindingMap(gl).get(index);
        if (rec) rec.divisor = divisor | 0;
      });
    }

    if (typeof gl.vertexAttribIPointer === 'function') {
      wrap(gl, 'vertexAttribIPointer', (args) => {
        const [index, size, type, stride, offset] = args;
        const map = bindingMap(gl);
        if (!map.__registered) {
          map.__registered = true;
          (state.maps = state.maps || []).push(map);
        }
        const rec = {
          size,
          type,
          normalized: false,
          integer: true,
          stride: stride | 0,
          offset: offset | 0,
          divisor: 0,
          buffer: gl.__fabdopeArrayBuffer,
        };
        if (state.currentSet && state.currentSet.map === map) state.currentSet.entries.set(index, rec);
        map.set(index, rec);
      });
    }

    if (typeof gl.uniform1uiv === 'function') {
      wrap(gl, 'uniform1uiv', (args) => {
        const [location, value, srcOffset, srcLength] = args;
        const prog = gl.__fabdopeProgram;
        if (!prog || !value || !value.subarray) return;
        const nm = programUniforms.get(prog)?.get(location) ?? '';
        if (!nm.includes('BigDataStorageU')) return;
        const off = srcOffset | 0;
        const len = Math.min(9, (srcLength | 0) > 0 ? (srcLength | 0) : 9);
        const arr = Array.from(value.subarray(off, off + len));
        if (arr[0] > 0 && arr[0] <= 4096) state.bdsU = arr;
      });
    }

    if (typeof gl.texSubImage3D === 'function') {
      wrap(gl, 'texSubImage3D', (args) => {
        // TEXTURE_2D_ARRAY=35866, RGBA=6408, FLOAT=5126 holds BigDataStorageT rows:
        // row 0..=skinningBase: skinning mat4x3, bdsU[2]: worldMatrix mat4x3, bdsU[4]: miscInfo vec4 (y=materialId).
        if (args[0] !== 35866 || args[8] !== 6408 || args[9] !== 5126) return;
        const bds = state.bdsU;
        if (!bds || args[5] !== bds[0]) return;
        const yOff = args[3] | 0;
        const h = args[6] | 0;
        if (yOff < 0 || h < 1 || yOff + h > 64) return;
        const data = args[10];
        const srcOff = args[11] | 0;
        if (!data || !data.buffer) return;
        const rowFloats = bds[0] * 4;
        const copyFloats = h * rowFloats;
        const byteOff = data.byteOffset + srcOff * (data.BYTES_PER_ELEMENT || 1);
        if (byteOff + copyFloats * 4 > data.buffer.byteLength) return;
        const view = new Float32Array(data.buffer, byteOff, copyFloats);

        // Mirror rows into a compact CPU snapshot for exact worldMatrix / materialId lookups.
        if (!state.bdsMirror || state.bdsMirrorW !== bds[0]) {
          state.bdsMirrorW = bds[0];
          state.bdsMirror = new Float32Array(64 * rowFloats);
        }
        if ((yOff + h) * rowFloats <= state.bdsMirror.length) {
          state.bdsMirror.set(view, yOff * rowFloats);
        }

        if (yOff !== 0 || !bds[5]) return;
        const boneSlots = Math.min(bds[5] | 0, 512);
        const floatsNeeded = boneSlots * 12;
        if (floatsNeeded > view.length) return;
        const len0 = Math.hypot(view[0], view[1], view[2]);
        // Allow cm->m scaled rigs (e.g. scale 0.01 on Maya/UE exports like Wyvern & Infected Knight).
        if (!Number.isFinite(len0) || len0 < 1e-4 || len0 > 1000) return;
        // Hash only active joint slots (bds[5] often holds 2x jointCount for prev/curr ping-pong buffers).
        const hashJoints = state.maxJoint >= 0
          ? Math.min(boneSlots, state.maxJoint + 1)
          : boneSlots;
        const hashFloats = Math.min(floatsNeeded, hashJoints * 12);
        let bh = 2166136261;
        const hashStep = hashFloats > 4096 ? 4 : 1;
        for (let i = 0; i < hashFloats; i += hashStep) {
          bh ^= Math.round(view[i] * 1000) | 0;
          bh = Math.imul(bh, 16777619);
        }
        const sig = `${hashFloats}:${(bh >>> 0).toString(16)}`;
        if (sig === state.lastBoneSig) return;
        if (state.boneFrames.length >= 240) return;
        state.lastBoneSig = sig;
        const ts = now();
        if (!state.boneStartAt) state.boneStartAt = ts;
        state.boneFrames.push({ t: (ts - state.boneStartAt) / 1000, mats: new Float32Array(view.subarray(0, floatsNeeded)) });
      });
    }

    wrap(gl, 'useProgram', (args) => {
      gl.__fabdopeProgram = args[0];
      const prog = args[0];
      if (prog && !prog.__fabdopeScanned && typeof gl.getActiveAttrib === 'function' && typeof gl.getProgramParameter === 'function') {
        prog.__fabdopeScanned = true;
        try {
          const n = gl.getProgramParameter(prog, gl.ACTIVE_ATTRIBUTES) | 0;
          const tbl = nameTable(prog);
          for (let i = 0; i < n; i++) {
            const info = gl.getActiveAttrib(prog, i);
            if (!info || !info.name) continue;
            const loc = gl.getAttribLocation(prog, info.name);
            if (loc >= 0 && !tbl.has(loc)) tbl.set(loc, info.name);
            if (/joint|bone|skin|weight/i.test(info.name)) state.hasSkin = true;
          }
        } catch {
          /* ignored */
        }
      }
      (state.programs = state.programs || []).push(idOf(prog));
    });

    wrap(gl, 'shaderSource', (args) => {
      const src = String(args[1] ?? '');
      if (!/gl_Position/.test(src)) return;
      const decls = [...src.matchAll(/(?:layout\s*\(\s*location\s*=\s*(\d+)\s*\)\s*)?(?:in|attribute)\s+(?:(?:lowp|mediump|highp)\s+)?(vec2|vec3|vec4|float)\s+([A-Za-z_]\w*)/g)]
        .map((m) => ({ loc: m[1] === undefined ? null : Number(m[1]), type: m[2], name: m[3] }));
      if (decls.length) (state.shaderNames = state.shaderNames || []).push(decls);
    });

    wrap(gl, 'getAttribLocation', (args, result) => {
      const [program, name] = args;
      if (program && result >= 0) nameTable(program).set(result, name);
    });

    wrap(gl, 'getUniformLocation', (args, result) => {
      const [program, name] = args;
      if (program && result) {
        let map = programUniforms.get(program);
        if (!map) { map = new Map(); programUniforms.set(program, map); }
        map.set(result, name);
      }
    });

    if (typeof gl.uniformMatrix4fv === 'function') {
      wrap(gl, 'uniformMatrix4fv', (args) => {
        const [location, transpose, value] = args;
        const program = gl.__fabdopeProgram;
        if (!program || !value || value.length !== 16) return;
        const name = programUniforms.get(program)?.get(location) ?? '';
        if (!/^(u_?)?(model|world|node|transform|mesh)(matrix)?$/i.test(name)) return;
        if (/view|proj|mvp|mv\b/i.test(name)) return;
        const mat = Array.from(value);
        programModelMatrix.set(program, { name, value: transpose ? transpose4(mat) : mat });
      });
    }

    const snapshotInner = (mode, vertexCount, indexInfo, instanceCount, firstVertex = 0) => {
      const program = gl.__fabdopeProgram;
      if (!program) return { ok: false, why: 'no-program' };
      let bindings = bindingMap(gl);
      if (bindings.size === 0 && state.lastBindingsMap && vertexCount >= 24) {
        bindings = state.lastBindingsMap;
      }
      const names = nameTable(program);
      for (const n of names.values()) {
        if (/joint|bone|skin|weight/i.test(String(n))) state.hasSkin = true;
      }
      state.lastVao = gl.__fabdopeVao;
      state.lastBindings = [...bindings.entries()].map(([loc, b]) => ({
        loc, size: b.size, type: b.type, stride: b.stride, offset: b.offset,
        hasBuffer: !!b.buffer, name: names.get(loc) ?? null,
      }));

      const entries = [...bindings.entries()].sort((a, b) => a[0] - b[0]);
      const named = new Map();
      for (const [loc, b] of entries) {
        const sem = semanticOf(names.get(loc));
        if (sem && !named.has(sem)) named.set(sem, b);
      }

      const position = pickPosition(entries, named);
      if (!position) {
        state.skipped += 1;
        state.lastFail = {
          prog: idOf(program),
          slots: [...bindings.values()].map((b) => `${b.size}x${b.type}`),
          named: [...names.values()],
        };
        return { ok: false, why: 'no-position' };
      }

      const posBytes = BYTES[position.type] ?? 4;
      const posStride = position.stride > 0 ? position.stride : position.size * posBytes;
      const shadow = position.buffer ? bufferBytes.get(position.buffer) : null;
      if (!shadow) { state.skipped += 1; return { ok: false, why: 'no-shadow' }; }
      const startOff = position.offset + firstVertex * posStride;
      if (startOff < 0 || startOff >= shadow.length) { state.skipped += 1; return { ok: false, why: 'oob' }; }
      const avail = Math.floor((shadow.length - startOff) / posStride) + 1;
      const rawCount = Math.min(vertexCount > 0 ? vertexCount : avail, avail);
      if (rawCount < 3) { state.skipped += 1; return { ok: false, why: 'tiny' }; }
      if (state.verts + rawCount > MAX_VERTS) { state.error = 'vertex cap reached'; return { ok: false, why: 'vert-cap' }; }

      let rawPos4 = sampleAttribute(position, rawCount, firstVertex);
      if (!rawPos4) { state.skipped += 1; return { ok: false, why: 'no-posdata' }; }
      const indicesRaw = indexInfo ? sampleIndices(indexInfo, indexInfo.count) : null;
      let firstSampleIdx = 0;
      if (indicesRaw && indicesRaw.bytes && indicesRaw.count > 0) {
        const dvIdx = dataViewOf(indicesRaw.bytes);
        const idx0 = indicesRaw.type === 'u8'
          ? indicesRaw.bytes[0]
          : indicesRaw.type === 'u16'
            ? dvIdx.getUint16(0, true)
            : dvIdx.getUint32(0, true);
        if (idx0 >= 0 && idx0 < rawCount) firstSampleIdx = idx0;
      }
      // Capture per-vertex geomId bits from POSITION.w before stripping so finalize() can apply
      // BigDataStorageT worldMatrix and miscInfo.y materialId even when uploaded after frame 0.
      let geomId = null;
      let rawGidArr = null;
      if (position.size === 4) {
        const wAll = new Uint32Array(rawPos4.buffer, rawPos4.byteOffset, rawPos4.length);
        const firstG = wAll[firstSampleIdx * 4 + 3] & 0x7fffffff;
        if (firstG < 4096) geomId = firstG;
        let hasValidGid = false;
        const gids = new Uint16Array(rawCount);
        for (let v = 0; v < rawCount; v++) {
          const g = wAll[v * 4 + 3] & 0x7fffffff;
          if (g < 4096) {
            gids[v] = g;
            if (g !== 0) hasValidGid = true;
          } else {
            gids[v] = 0xffff;
          }
        }
        if (hasValidGid) rawGidArr = gids;
      }
      const lookupBdsMaterialId = (gid) => {
        const bds = state.bdsU;
        if (!bds || !state.bdsMirror || gid === null || gid === undefined || gid >= 4096) return null;
        if (bds[4] === undefined || !(bds[8] > gid)) return null;
        const mOff = (bds[4] + gid) * 4;
        if (mOff + 1 >= state.bdsMirror.length) return null;
        const mid = state.bdsMirror[mOff + 1];
        return Number.isFinite(mid) && mid >= 0 && mid < 1024 ? Math.round(mid) : null;
      };
      const lookupBdsWorldMatrix = (gid) => {
        const bds = state.bdsU;
        // On rigged/skinned previews (bdsU[5] > 0), vertices sit in bind space; applying
        // bdsWorldMatrix scales unskinned accessories by 0.01x or flips characters upside-down.
        if (!bds || !state.bdsMirror || state.hasSkin || bds[5] > 0 || gid === null || gid === undefined || gid >= 4096) return null;
        if (bds[2] === undefined || !(bds[6] > gid)) return null;
        const wOff = (bds[2] + gid * 3) * 4;
        if (wOff + 11 >= state.bdsMirror.length) return null;
        const m = state.bdsMirror;
        const l0 = Math.hypot(m[wOff], m[wOff + 1], m[wOff + 2]);
        const l1 = Math.hypot(m[wOff + 3], m[wOff + 4], m[wOff + 5]);
        const l2 = Math.hypot(m[wOff + 6], m[wOff + 7], m[wOff + 8]);
        const tMax = Math.max(Math.abs(m[wOff + 9]), Math.abs(m[wOff + 10]), Math.abs(m[wOff + 11]));
        if (!(Number.isFinite(l0) && l0 > 1e-4 && l0 < 1e4
            && Number.isFinite(l1) && l1 > 1e-4 && l1 < 1e4
            && Number.isFinite(l2) && l2 > 1e-4 && l2 < 1e4
            && Number.isFinite(tMax) && tMax < 1e6)) {
          return null;
        }
        return [
          m[wOff], m[wOff + 1], m[wOff + 2], 0,
          m[wOff + 3], m[wOff + 4], m[wOff + 5], 0,
          m[wOff + 6], m[wOff + 7], m[wOff + 8], 0,
          m[wOff + 9], m[wOff + 10], m[wOff + 11], 1,
        ];
      };
      let materialId = lookupBdsMaterialId(geomId);
      let bdsWorldMatrix = lookupBdsWorldMatrix(geomId);
      let posData = position.size === 4 ? stripFourth(rawPos4) : rawPos4;
      const mm = programModelMatrix.get(program) ?? null;
      const matSig = mm ? mm.value.map((x) => x.toFixed(3)).join(',') : 'id';
      const geoKey = `${mode}|${fingerprintFloat(posData)}|${indicesRaw ? fingerprintBytes(indicesRaw.bytes) : `f${firstVertex}:c${rawCount}`}|${matSig}`;
      if (state.geoSeen.has(geoKey)) {
        // Later PBR passes carry the real blend/cull/texture bindings that shadow/depth prepasses omit.
        const prev = state.primByGeoKey.get(geoKey);
        if (prev) {
          if (gl.__fabdopeBlend) prev.blend = true;
          if (!gl.__fabdopeCull) prev.doubleSided = true;
          if (prev.materialId === null && materialId !== null) prev.materialId = materialId;
          const nextDims = [];
          const seenD = new Set();
          for (const tex of gl.__fabdopeTexByUnit.values()) {
            const d = tex && texDimsByObj.get(tex);
            if (!d || d[0] < 32 || d[1] < 32) continue;
            const k = `${d[0]}x${d[1]}`;
            if (!seenD.has(k)) { seenD.add(k); nextDims.push(d); }
          }
          if (nextDims.length > prev.texDims.length) prev.texDims = nextDims;
        }
        return { ok: false, why: 'dup' };
      }

      const attrs = {};
      const put = (sem, size, data) => {
        if (attrs[sem]) return;
        attrs[sem] = { data, size };
      };
      put('POSITION', 3, posData);

      const isAllZero2 = (arr) => {
        for (let i = 0; i < arr.length; i++) if (Math.abs(arr[i]) > 1e-6) return false;
        return true;
      };
      let packedUv4Candidate = null;
      let uv0FromVec4Candidate = null;
      let zeroUv2Fallback = null;
      for (const [loc, b] of entries) {
        if (b === position) continue;
        if (loc === 11 || loc === 12) continue;
        if (b.divisor && b.divisor > 0) continue;
        const wanted = semanticOf(names.get(loc));
        if (wanted && attrs[wanted]) continue;
        const data = sampleAttribute(b, rawCount, firstVertex);
        if (!data) continue;
        const comps = b.size;
        const isFloat = b.type === 5126;
        if (comps === 3 && isFloat && unitVectors(data, 3)) {
          put(wanted === 'TANGENT' ? 'NORMAL' : wanted ?? 'NORMAL', 3, data);
          continue;
        }
        if (comps === 4 && isFloat && isTangentVec4(data)) {
          put(wanted === 'COLOR_0' ? 'TANGENT' : wanted ?? 'TANGENT', 4, data);
          continue;
        }
        if (comps === 2 && isFloat && saneUV(data)) {
          if (isAllZero2(data)) {
            if (!zeroUv2Fallback) zeroUv2Fallback = data;
            continue;
          }
          put(!attrs.TEXCOORD_0 ? 'TEXCOORD_0' : (wanted === 'TEXCOORD_1' || !attrs.TEXCOORD_1 ? 'TEXCOORD_1' : 'TEXCOORD_0'), 2, data);
          continue;
        }
        if (comps === 4 && isFloat && loc === 3 && wanted !== 'TEXCOORD_0' && wanted !== 'TEXCOORD_1' && !attrs.COLOR_0) {
          // Fab/Dope binds float32 RGBA vertex colors at attribute slot 3; keep them as COLOR_0
          // instead of letting isPackedUv4() consume them as bogus TEXCOORD_0/TEXCOORD_1 pairs.
          const verts = Math.floor(data.length / 4);
          if (verts >= 3) {
            const step = Math.max(1, Math.floor(verts / 256));
            let inRange = 0;
            let n = 0;
            const uniqRgb = new Set();
            for (let v = 0; v < verts; v += step) {
              const i = v * 4;
              const r = data[i], g = data[i + 1], bl = data[i + 2], a = data[i + 3];
              if (Number.isFinite(r) && Number.isFinite(g) && Number.isFinite(bl) && Number.isFinite(a)
                  && r >= -0.02 && r <= 1.02 && g >= -0.02 && g <= 1.02
                  && bl >= -0.02 && bl <= 1.02 && a >= -0.02 && a <= 1.02) {
                inRange += 1;
                if (uniqRgb.size < 8) uniqRgb.add(`${r.toFixed(2)},${g.toFixed(2)},${bl.toFixed(2)}`);
              }
              n += 1;
            }
            if (n > 0 && inRange / n >= 0.98 && uniqRgb.size >= 2) {
              put('COLOR_0', 4, data);
              continue;
            }
          }
        }
        if (comps === 4 && isFloat && wanted !== 'COLOR_0') {
          if (isPackedUv4(data)) {
            if (!packedUv4Candidate) packedUv4Candidate = data;
            continue;
          }
          if (!uv0FromVec4Candidate && !attrs.TEXCOORD_0) {
            const verts = Math.floor(data.length / 4);
            if (verts >= 16) {
              const step = Math.max(1, Math.floor(verts / 256));
              const uniq = new Set();
              let ok = true;
              for (let v = 0; v < verts; v += step) {
                const u = data[v * 4], w = data[v * 4 + 1];
                if (!Number.isFinite(u) || !Number.isFinite(w) || Math.abs(u) > 64 || Math.abs(w) > 64) { ok = false; break; }
                if (uniq.size < 16) uniq.add(`${u.toFixed(3)},${w.toFixed(3)}`);
              }
              if (ok && uniq.size >= 8) {
                const uv0 = new Float32Array(verts * 2);
                for (let v = 0; v < verts; v++) { uv0[v * 2] = data[v * 4]; uv0[v * 2 + 1] = data[v * 4 + 1]; }
                uv0FromVec4Candidate = uv0;
                continue;
              }
            }
          }
        }
        if (comps === 4 && !isFloat && !attrs.COLOR_0 && !b.integer && (b.type === 5121 || b.type === 5123)) {
          put('COLOR_0', 4, data);
        }
      }
      // Only unpack a 4×f32 UV stream when no explicit non-zero 2-float TEXCOORD_0 was bound.
      if (!attrs.TEXCOORD_0 && packedUv4Candidate) {
        const verts = Math.floor(packedUv4Candidate.length / 4);
        const uv0 = new Float32Array(verts * 2);
        for (let v = 0; v < verts; v++) { uv0[v * 2] = packedUv4Candidate[v * 4]; uv0[v * 2 + 1] = packedUv4Candidate[v * 4 + 1]; }
        put('TEXCOORD_0', 2, uv0);
        if (!attrs.TEXCOORD_1) {
          const uv1 = new Float32Array(verts * 2);
          const uniq1 = new Set();
          for (let v = 0; v < verts; v++) {
            const u = packedUv4Candidate[v * 4 + 2];
            const w = packedUv4Candidate[v * 4 + 3];
            uv1[v * 2] = u;
            uv1[v * 2 + 1] = w;
            if (uniq1.size < 16) uniq1.add(`${u.toFixed(3)},${w.toFixed(3)}`);
          }
          if (uniq1.size >= 8) put('TEXCOORD_1', 2, uv1);
        }
      } else if (!attrs.TEXCOORD_0 && uv0FromVec4Candidate) {
        put('TEXCOORD_0', 2, uv0FromVec4Candidate);
      } else if (!attrs.TEXCOORD_0 && zeroUv2Fallback) {
        put('TEXCOORD_0', 2, zeroUv2Fallback);
      }

      // Capture real GPU skinning attributes (JOINTS_0 = loc 11 uvec4, WEIGHTS_0 = loc 12 vec4).
      const jointBind = bindings.get(11);
      const weightBind = bindings.get(12);
      if (jointBind && weightBind && jointBind.size === 4 && weightBind.size === 4 && jointBind.buffer && weightBind.buffer) {
        const jShadow = bufferBytes.get(jointBind.buffer);
        const wData = sampleAttribute(weightBind, rawCount, firstVertex);
        if (jShadow && wData && wData.length === rawCount * 4) {
          const jBpe = BYTES[jointBind.type] ?? 4;
          const jStride = jointBind.stride > 0 ? jointBind.stride : 4 * jBpe;
          const jDv = dataViewOf(jShadow);
          const jStart = jointBind.offset + firstVertex * jStride;
          if (jStart >= 0 && jStart + (rawCount - 1) * jStride + 4 * jBpe <= jShadow.length) {
            const joints = new Uint16Array(rawCount * 4);
            const weights = new Float32Array(rawCount * 4);
            let maxJ = -1;
            let valid = true;
            for (let v = 0; v < rawCount; v++) {
              const base = jStart + v * jStride;
              let wSum = 0;
              for (let c = 0; c < 4; c++) {
                let ji = 0;
                if (jBpe === 4) ji = jDv.getUint32(base + c * 4, true);
                else if (jBpe === 2) ji = jDv.getUint16(base + c * 2, true);
                else ji = jShadow[base + c];
                if (ji >= 512) { valid = false; break; }
                const w = Math.max(0, wData[v * 4 + c]);
                joints[v * 4 + c] = ji;
                weights[v * 4 + c] = w;
                wSum += w;
                if (w > 1e-4 && ji > maxJ) maxJ = ji;
              }
              if (!valid) break;
              if (wSum > 1e-5) {
                for (let c = 0; c < 4; c++) weights[v * 4 + c] /= wSum;
              } else {
                joints[v * 4] = 0;
                weights[v * 4] = 1;
              }
            }
            if (valid && maxJ >= 0) {
              attrs.JOINTS_0 = { data: joints, size: 4, outType: 'u16' };
              attrs.WEIGHTS_0 = { data: weights, size: 4, outType: 'f32' };
              state.hasSkin = true;
              if (maxJ > state.maxJoint) state.maxJoint = maxJ;
            }
          }
        }
      }

      if (state.prims.length >= MAX_PRIMS) { state.error = 'primitive cap reached'; return { ok: false, why: 'prim-cap' }; }

      if (rawGidArr) attrs.__GID = { data: rawGidArr, size: 1, outType: 'u16' };
      const compacted = compactIndexed(attrs, indicesRaw, rawCount);
      const compactGids = compacted.attrs.__GID?.data ?? null;
      delete compacted.attrs.__GID;
      const isEnv = compacted.count >= 500 && isUnitLength(compacted.attrs.POSITION.data, 3);

      state.geoSeen.add(geoKey);
      state.posSeen.add(fingerprintFloat(posData));
      if (position.buffer) state.posBufSeen.add(position.buffer);
      state.lastNewAt = now();
      if (!isEnv && compacted.count >= 24) {
        state.nonEnvPrims += 1;
        state.lastNonEnvAt = state.lastNewAt;
      }
      state.verts += compacted.count;
      const texDims = [];
      const seenDims = new Set();
      for (const tex of gl.__fabdopeTexByUnit.values()) {
        const d = tex && texDimsByObj.get(tex);
        if (!d || d[0] < 32 || d[1] < 32) continue;
        const k = `${d[0]}x${d[1]}`;
        if (!seenDims.has(k)) { seenDims.add(k); texDims.push(d); }
      }

      const finalMatrix = mm ? mm.value : bdsWorldMatrix;
      const primObj = {
        program: idOf(program),
        mode: GL_MODE[mode] ?? 4,
        instanceCount: instanceCount > 1 ? instanceCount : 1,
        matrix: finalMatrix,
        matrixName: mm ? mm.name : (bdsWorldMatrix ? 'bdsWorld' : null),
        geomId,
        _gids: compactGids,
        _hasExplicitMatrix: !!mm,
        _bdsApplied: !!(bdsWorldMatrix && !mm),
        materialId,
        isEnv,
        blend: !!gl.__fabdopeBlend,
        doubleSided: !gl.__fabdopeCull,
        texDims,
        attrs: compacted.attrs,
        indices: compacted.indices,
      };
      state.primByGeoKey.set(geoKey, primObj);
      state.prims.push(primObj);
      return { ok: true, isEnv, verts: compacted.count };
    };

    const snapshot = (mode, vertexCount, indexInfo, instanceCount, firstVertex = 0) => {
      const rec = { prog: idOf(gl.__fabdopeProgram), mode, verts: vertexCount };
      try {
        const r = snapshotInner(mode, vertexCount, indexInfo, instanceCount, firstVertex);
        rec.ok = r.ok;
        if (r.isEnv) rec.env = true;
        if (r.verts) rec.keptVerts = r.verts;
        if (!r.ok) rec.why = r.why;
      } catch (err) {
        rec.error = String(err.message);
      }
      state.log = state.log || [];
      if (state.log.length < 900) state.log.push(rec);
    };

    wrap(gl, 'drawArrays', (args) => {
      state.draws += 1; state.lastDrawAt = now();
      if (!state.firstDrawAt) state.firstDrawAt = state.lastDrawAt;
      snapshot(args[0], args[2], null, 1, args[1] | 0);
    });

    wrap(gl, 'drawArraysInstanced', (args) => {
      state.draws += 1; state.lastDrawAt = now();
      if (!state.firstDrawAt) state.firstDrawAt = state.lastDrawAt;
      const [mode, first, count, instanceCount] = args;
      snapshot(mode, count, null, instanceCount, first | 0);
    });

    wrap(gl, 'drawRangeElements', (args) => {
      state.draws += 1; state.lastDrawAt = now();
      if (!state.firstDrawAt) state.firstDrawAt = state.lastDrawAt;
      const [mode, , , count, type, offset] = args;
      const vertexCount = maxIndexIn(gl.__fabdopeElementBuffer, type, offset, count);
      snapshot(mode, vertexCount, { buffer: gl.__fabdopeElementBuffer, type, offset: offset | 0, count }, 1);
    });

    wrap(gl, 'drawElementsInstanced', (args) => {
      state.draws += 1; state.lastDrawAt = now();
      if (!state.firstDrawAt) state.firstDrawAt = state.lastDrawAt;
      const [mode, count, type, offset, instanceCount] = args;
      const vertexCount = maxIndexIn(gl.__fabdopeElementBuffer, type, offset, count);
      snapshot(mode, vertexCount, { buffer: gl.__fabdopeElementBuffer, type, offset: offset | 0, count }, instanceCount);
    });

    wrap(gl, 'drawElements', (args) => {
      state.draws += 1; state.lastDrawAt = now();
      if (!state.firstDrawAt) state.firstDrawAt = state.lastDrawAt;
      const [mode, count, type, offset] = args;
      const vertexCount = maxIndexIn(gl.__fabdopeElementBuffer, type, offset, count);
      snapshot(mode, vertexCount, { buffer: gl.__fabdopeElementBuffer, type, offset: offset | 0, count }, 1);
    });

    wrap(gl, 'getExtension', (args, result) => {
      const ext = result;
      if (!ext || !/multi_draw/i.test(String(args[0])) || ext.__fabdopeWrapped) return;
      ext.__fabdopeWrapped = true;
      for (const fn of ['multiDrawArraysWEBGL', 'multiDrawArraysInstancedWEBGL']) {
        if (typeof ext[fn] !== 'function') continue;
        const original = ext[fn].bind(ext);
        ext[fn] = function (mode, firstsList, firstsOff, countsList, countsOff, instanceCountsOrCount, ...rest) {
          const out = original(mode, firstsList, firstsOff, countsList, countsOff, instanceCountsOrCount, ...rest);
          const drawCount = fn.includes('Instanced') ? rest[1] : instanceCountsOrCount;
          for (let i = 0; i < drawCount; i++) {
            const first = firstsList[firstsOff + i] | 0;
            const count = countsList[countsOff + i] | 0;
            const inst = fn.includes('Instanced') ? (instanceCountsOrCount[rest[0] + i] | 0) : 1;
            if (count > 0) {
              const now = performance.now();
              state.draws += 1;
              if (!state.firstDrawAt) state.firstDrawAt = now;
              state.lastDrawAt = now;
              snapshot(mode, count, null, inst || 1, first);
            }
          }
          return out;
        };
      }
      for (const fn of ['multiDrawElementsWEBGL', 'multiDrawElementsInstancedWEBGL']) {
        if (typeof ext[fn] !== 'function') continue;
        const original = ext[fn].bind(ext);
        ext[fn] = function (mode, countsList, countsOff, type, offsetsList, offsetsOff, instanceCountsOrCount, ...rest) {
          const out = original(mode, countsList, countsOff, type, offsetsList, offsetsOff, instanceCountsOrCount, ...rest);
          const drawCount = fn.includes('Instanced') ? rest[1] : instanceCountsOrCount;
          for (let i = 0; i < drawCount; i++) {
            const count = countsList[countsOff + i] | 0;
            const offset = offsetsList[offsetsOff + i] | 0;
            const inst = fn.includes('Instanced') ? (instanceCountsOrCount[rest[0] + i] | 0) : 1;
            if (count > 0) {
              const now = performance.now();
              state.draws += 1;
              if (!state.firstDrawAt) state.firstDrawAt = now;
              state.lastDrawAt = now;
              const vertexCount = maxIndexIn(gl.__fabdopeElementBuffer, type, offset, count);
              snapshot(mode, vertexCount, { buffer: gl.__fabdopeElementBuffer, type, offset, count }, inst || 1);
            }
          }
          return out;
        };
      }
    });
  }

  const patchGetContext = (proto) => {
    if (!proto || !proto.getContext) return;
    const original = proto.getContext;
    proto.getContext = function (type, ...rest) {
      const gl = original.call(this, type, ...rest);
      if (gl && /webgl/i.test(String(type))) {
        try { hook(gl); } catch (err) { if (!state.error) state.error = String(err.message); }
      }
      return gl;
    };
  };
  patchGetContext(HTMLCanvasElement.prototype);
  if (typeof OffscreenCanvas !== 'undefined') patchGetContext(OffscreenCanvas.prototype);

  function pickIndexType(bytes, vertexCount, bytesPer) {
    const dv = dataViewOf(bytes);
    const samples = Math.min(256, Math.floor(bytes.length / bytesPer));
    if (samples < 3) return null;
    for (let i = 0; i < samples; i++) {
      const v = bytesPer === 4 ? dv.getUint32(i * 4, true) : dv.getUint16(i * 2, true);
      if (v >= vertexCount) return null;
    }
    return bytesPer;
  }

  /**
   * Second pass run once the scene is quiet: harvests any buffer binding sets
   * that were populated without an observable draw call.
   */
  function harvestMaps() {
    const harvested = [];
    const sources = [];
    for (const set of state.sets || []) sources.push({ entries: [...set.entries.entries()], el: set.el });
    for (const map of state.maps || []) sources.push({ entries: [...map.entries()], el: map.__el });
    for (const src of sources) {
      const entries = src.entries.filter(([, b]) => b && b.buffer && bufferBytes.has(b.buffer));
      if (entries.length === 0) continue;

      const position = pickPosition(entries, new Map());
      if (!position) continue;
      if (position.buffer && state.posBufSeen.has(position.buffer)) continue;

      const bytesPer = BYTES[position.type] ?? 4;
      const stride = position.stride > 0 ? position.stride : position.size * bytesPer;
      const shadow = bufferBytes.get(position.buffer);
      const count = Math.floor((shadow.length - position.offset - (position.size - 1) * bytesPer) / stride) + 1;
      if (count < 24) continue;
      if (state.verts + count > MAX_VERTS) { state.error = 'vertex cap reached'; break; }

      let posData = sampleAttribute(position, count);
      if (!posData) continue;
      if (position.size === 4) posData = stripFourth(posData);
      const posFp = fingerprintFloat(posData);
      if (state.posSeen.has(posFp)) continue;
      const geoKey = `harvest|${posFp}`;
      if (state.geoSeen.has(geoKey)) continue;

      const attrs = {};
      const put = (sem, size, data) => { if (!attrs[sem]) attrs[sem] = { data, size }; };
      put('POSITION', 3, posData);

      for (const [, b] of entries) {
        if (b === position) continue;
        const data = sampleAttribute(b, count);
        if (!data) continue;
        const isFloat = b.type === 5126;
        if (b.size === 3 && isFloat && unitVectors(data, 3)) { put('NORMAL', 3, data); continue; }
        if (b.size === 4 && isFloat && unitVectors(data, 4)) { put('TANGENT', 4, data); continue; }
        if (b.size === 2 && isFloat && saneUV(data)) { put('TEXCOORD_0', 2, data); continue; }
        if (b.size === 4 && !isFloat && (b.type === 5121 || b.type === 5123)) put('COLOR_0', 4, data);
      }

      let indices = null;
      const el = src.el ? bufferBytes.get(src.el) : null;
      if (el && el.length >= 6) {
        let width = null;
        if (pickIndexType(el, count, 4)) width = 4;
        else if (pickIndexType(el, count, 2)) width = 2;
        if (width) {
          const usable = el.length - (el.length % width);
          indices = { type: width === 4 ? 'u32' : 'u16', bytes: el.slice(0, usable), count: usable / width };
        }
      }

      const isEnv = count >= 500 && isUnitLength(posData, 3);
      state.geoSeen.add(geoKey);
      state.posSeen.add(posFp);
      if (position.buffer) state.posBufSeen.add(position.buffer);
      state.verts += count;
      if (!isEnv) {
        state.nonEnvPrims += 1;
        state.lastNonEnvAt = now();
      }
      harvested.push({
        program: -1,
        mode: 4,
        instanceCount: 1,
        matrix: null,
        matrixName: null,
        isEnv,
        attrs,
        indices,
      });
    }
    state.prims.push(...harvested);
    return harvested.length;
  }

  function applyDeferredBds() {
    const bds = state.bdsU;
    const mirror = state.bdsMirror;
    if (!bds || !mirror || state.hasSkin || bds[5] > 0) return;
    const readMid = (gid) => {
      if (gid === null || gid === undefined || gid >= 4096) return null;
      if (bds[4] === undefined || !(bds[8] > gid)) return null;
      const mOff = (bds[4] + gid) * 4;
      if (mOff + 1 >= mirror.length) return null;
      const mid = mirror[mOff + 1];
      return Number.isFinite(mid) && mid >= 0 && mid < 1024 ? Math.round(mid) : null;
    };
    const readMat = (gid) => {
      if (gid === null || gid === undefined || gid >= 4096) return null;
      if (bds[2] === undefined || !(bds[6] > gid)) return null;
      const wOff = (bds[2] + gid * 3) * 4;
      if (wOff + 11 >= mirror.length) return null;
      const l0 = Math.hypot(mirror[wOff], mirror[wOff + 1], mirror[wOff + 2]);
      const l1 = Math.hypot(mirror[wOff + 3], mirror[wOff + 4], mirror[wOff + 5]);
      const l2 = Math.hypot(mirror[wOff + 6], mirror[wOff + 7], mirror[wOff + 8]);
      const tMax = Math.max(Math.abs(mirror[wOff + 9]), Math.abs(mirror[wOff + 10]), Math.abs(mirror[wOff + 11]));
      if (!(Number.isFinite(l0) && l0 > 1e-4 && l0 < 1e4
          && Number.isFinite(l1) && l1 > 1e-4 && l1 < 1e4
          && Number.isFinite(l2) && l2 > 1e-4 && l2 < 1e4
          && Number.isFinite(tMax) && tMax < 1e6)) {
        return null;
      }
      return [
        mirror[wOff], mirror[wOff + 1], mirror[wOff + 2], 0,
        mirror[wOff + 3], mirror[wOff + 4], mirror[wOff + 5], 0,
        mirror[wOff + 6], mirror[wOff + 7], mirror[wOff + 8], 0,
        mirror[wOff + 9], mirror[wOff + 10], mirror[wOff + 11], 1,
      ];
    };
    for (const p of state.prims) {
      if (p.materialId === null && p.geomId !== null) {
        p.materialId = readMid(p.geomId);
      }
      if (p._hasExplicitMatrix || p._bdsApplied) continue;
      const gids = p._gids;
      const pos = p.attrs?.POSITION?.data;
      if (!gids || !pos || !pos.length) {
        const wm = readMat(p.geomId);
        if (wm) {
          p.matrix = wm;
          p.matrixName = 'bdsWorld';
          p._bdsApplied = true;
        }
        continue;
      }
      // Per-vertex transform for batched doptions primitives containing multiple sub-part geomIds.
      const uniq = new Set();
      for (let i = 0; i < gids.length; i++) if (gids[i] < 4096) uniq.add(gids[i]);
      if (uniq.size <= 1) {
        const onlyG = uniq.size === 1 ? [...uniq][0] : p.geomId;
        if (p.materialId === null) p.materialId = readMid(onlyG);
        const wm = readMat(onlyG);
        if (wm) {
          p.matrix = wm;
          p.matrixName = 'bdsWorld';
          p._bdsApplied = true;
        }
        continue;
      }
      const nrm = p.attrs?.NORMAL?.data ?? null;
      const tan = p.attrs?.TANGENT?.data ?? null;
      const matCache = new Map();
      const verts = Math.min(gids.length, Math.floor(pos.length / 3));
      let any = false;
      for (let v = 0; v < verts; v++) {
        const g = gids[v];
        if (g >= 4096) continue;
        let m = matCache.get(g);
        if (m === undefined) { m = readMat(g); matCache.set(g, m); }
        if (!m) continue;
        const px = pos[v * 3], py = pos[v * 3 + 1], pz = pos[v * 3 + 2];
        pos[v * 3] = m[0] * px + m[4] * py + m[8] * pz + m[12];
        pos[v * 3 + 1] = m[1] * px + m[5] * py + m[9] * pz + m[13];
        pos[v * 3 + 2] = m[2] * px + m[6] * py + m[10] * pz + m[14];
        if (nrm && v * 3 + 2 < nrm.length) {
          const nx = nrm[v * 3], ny = nrm[v * 3 + 1], nz = nrm[v * 3 + 2];
          const ox = m[0] * nx + m[4] * ny + m[8] * nz;
          const oy = m[1] * nx + m[5] * ny + m[9] * nz;
          const oz = m[2] * nx + m[6] * ny + m[10] * nz;
          const len = Math.hypot(ox, oy, oz) || 1;
          nrm[v * 3] = ox / len; nrm[v * 3 + 1] = oy / len; nrm[v * 3 + 2] = oz / len;
        }
        if (tan && v * 4 + 3 < tan.length) {
          const tx = tan[v * 4], ty = tan[v * 4 + 1], tz = tan[v * 4 + 2];
          const ox = m[0] * tx + m[4] * ty + m[8] * tz;
          const oy = m[1] * tx + m[5] * ty + m[9] * tz;
          const oz = m[2] * tx + m[6] * ty + m[10] * tz;
          const len = Math.hypot(ox, oy, oz) || 1;
          tan[v * 4] = ox / len; tan[v * 4 + 1] = oy / len; tan[v * 4 + 2] = oz / len;
        }
        any = true;
      }
      if (any) {
        p.matrix = null;
        p.matrixName = 'bdsWorldPerVertex';
        p._bdsApplied = true;
      }
    }
    // Split multi-material batched doptions triangle primitives so every triangle carries
    // its exact BigDataStorageT miscInfo.y materialId (stateSetID).
    const splitPrims = [];
    for (const p of state.prims) {
      const gids = p._gids;
      const idx = p.indices;
      if (p.mode !== 4 || !gids || !idx || !idx.bytes || idx.count < 3) {
        delete p._gids;
        splitPrims.push(p);
        continue;
      }
      const dv = dataViewOf(idx.bytes);
      const readI = (k) => (idx.type === 'u8' ? idx.bytes[k] : idx.type === 'u16' ? dv.getUint16(k * 2, true) : dv.getUint32(k * 4, true));
      const groups = new Map();
      const midCache = new Map();
      const getMid = (g) => {
        let m = midCache.get(g);
        if (m === undefined) { m = readMid(g); midCache.set(g, m); }
        return m;
      };
      for (let t = 0; t + 2 < idx.count; t += 3) {
        const i0 = readI(t), i1 = readI(t + 1), i2 = readI(t + 2);
        const g = i0 < gids.length ? gids[i0] : p.geomId;
        const m = getMid(g);
        const key = m !== null ? m : -1;
        let arr = groups.get(key);
        if (!arr) { arr = []; groups.set(key, arr); }
        arr.push(i0, i1, i2);
      }
      delete p._gids;
      if (groups.size <= 1) {
        const onlyKey = groups.size === 1 ? [...groups.keys()][0] : -1;
        if (onlyKey >= 0) p.materialId = onlyKey;
        splitPrims.push(p);
        continue;
      }
      const vertCount = Math.floor((p.attrs?.POSITION?.data?.length ?? 0) / 3);
      for (const [midKey, triList] of groups.entries()) {
        if (triList.length < 3) continue;
        const iType = vertCount > 65535 ? 'u32' : 'u16';
        const bpe = iType === 'u32' ? 4 : 2;
        const bytes = new Uint8Array(triList.length * bpe);
        const outDv = dataViewOf(bytes);
        for (let k = 0; k < triList.length; k++) {
          if (iType === 'u32') outDv.setUint32(k * 4, triList[k], true);
          else outDv.setUint16(k * 2, triList[k], true);
        }
        const comp = compactIndexed(p.attrs, { type: iType, bytes, count: triList.length }, vertCount);
        splitPrims.push({
          ...p,
          materialId: midKey >= 0 ? midKey : p.materialId,
          attrs: comp.attrs,
          indices: comp.indices,
        });
      }
    }
    state.prims = splitPrims;
  }

  function dedupUnskinnedPrepass() {
    // Drop unskinned shadow/depth-prepass duplicates of skinned primitives (e.g. Fab doptions
    // rigs that emit both an unskinned pass and a skinned pass of the same mesh geometry).
    const skinnedPrims = state.prims.filter((p) => p.attrs?.JOINTS_0 && p.attrs?.WEIGHTS_0 && p.attrs?.POSITION?.data?.length);
    if (skinnedPrims.length === 0 || skinnedPrims.length >= state.prims.length) return;
    const bboxOf = (p) => {
      const pos = p.attrs?.POSITION?.data;
      if (!pos || pos.length < 3) return null;
      const mn = [Infinity, Infinity, Infinity];
      const mx = [-Infinity, -Infinity, -Infinity];
      for (let i = 0; i + 2 < pos.length; i += 3) {
        const x = pos[i], y = pos[i + 1], z = pos[i + 2];
        if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) continue;
        if (x < mn[0]) mn[0] = x; if (x > mx[0]) mx[0] = x;
        if (y < mn[1]) mn[1] = y; if (y > mx[1]) mx[1] = y;
        if (z < mn[2]) mn[2] = z; if (z > mx[2]) mx[2] = z;
      }
      return Number.isFinite(mn[0]) ? { mn, mx, verts: Math.floor(pos.length / 3) } : null;
    };
    const sameBox = (a, b) => {
      const span = Math.max(
        a.mx[0] - a.mn[0], a.mx[1] - a.mn[1], a.mx[2] - a.mn[2],
        b.mx[0] - b.mn[0], b.mx[1] - b.mn[1], b.mx[2] - b.mn[2],
        1e-3,
      );
      const tol = span * 0.01;
      for (let k = 0; k < 3; k++) {
        if (Math.abs(a.mn[k] - b.mn[k]) > tol || Math.abs(a.mx[k] - b.mx[k]) > tol) return false;
      }
      return true;
    };
    const sBoxes = skinnedPrims.map(bboxOf).filter(Boolean);
    const isContainedInSkinned = (u) => {
      for (const s of sBoxes) {
        if (sameBox(u, s) && Math.abs(u.verts - s.verts) <= 4) return true;
      }
      // Merged unskinned prepass matching the union of 2+ skinned submeshes (same verts & bbox).
      const union = { mn: [Infinity, Infinity, Infinity], mx: [-Infinity, -Infinity, -Infinity], verts: 0 };
      for (const s of sBoxes) {
        const tol = Math.max(u.mx[0] - u.mn[0], u.mx[1] - u.mn[1], u.mx[2] - u.mn[2], 1e-3) * 0.01;
        if (s.mn[0] >= u.mn[0] - tol && s.mx[0] <= u.mx[0] + tol
            && s.mn[1] >= u.mn[1] - tol && s.mx[1] <= u.mx[1] + tol
            && s.mn[2] >= u.mn[2] - tol && s.mx[2] <= u.mx[2] + tol) {
          for (let k = 0; k < 3; k++) {
            union.mn[k] = Math.min(union.mn[k], s.mn[k]);
            union.mx[k] = Math.max(union.mx[k], s.mx[k]);
          }
          union.verts += s.verts;
        }
      }
      return union.verts > 0 && sameBox(u, union) && Math.abs(u.verts - union.verts) <= 4;
    };
    state.prims = state.prims.filter((p) => {
      if (p.attrs?.JOINTS_0 && p.attrs?.WEIGHTS_0) return true;
      const u = bboxOf(p);
      if (!u) return true;
      return !isContainedInSkinned(u);
    });
  }

  window.__FABDOPE = {
    version: 2,
    finalize: () => { harvestMaps(); applyDeferredBds(); dedupUnskinnedPrepass(); },
    stats: () => ({
      glContexts: state.glCount,
      draws: state.draws,
      prims: state.prims.length,
      nonEnvPrims: state.nonEnvPrims,
      hasSkin: state.hasSkin,
      jointCount: state.maxJoint >= 0 ? state.maxJoint + 1 : 0,
      boneFrames: state.boneFrames.length,
      skipped: state.skipped,
      verts: state.verts,
      lastDrawAgo: state.lastDrawAt ? now() - state.lastDrawAt : null,
      lastPrimAgo: state.lastNewAt ? now() - state.lastNewAt : null,
      lastNonEnvAgo: state.lastNonEnvAt ? now() - state.lastNonEnvAt : null,
      error: state.error,
    }),
    resetBones: () => {
      state.boneFrames = [];
      state.boneStartAt = 0;
      state.lastBoneSig = '';
      return true;
    },
    exportBones: (fallbackJointCount = 0) => {
      const jointCount = state.maxJoint >= 0 ? state.maxJoint + 1 : (fallbackJointCount | 0);
      if (!jointCount || state.boneFrames.length === 0) return null;
      return {
        bdsU: state.bdsU,
        jointCount,
        frames: state.boneFrames.map((f) => {
          const slice = f.mats.subarray(0, Math.min(f.mats.length, jointCount * 12));
          return {
            t: +f.t.toFixed(4),
            data: toBase64(new Uint8Array(slice.buffer, slice.byteOffset, slice.byteLength)),
          };
        }),
      };
    },
    count: () => state.prims.length,
    debug: () => ({
      programs: state.programs || [],
      lastBindings: state.lastBindings || [],
      log: state.log || [],
      lastFail: state.lastFail || null,
      attrSeen: state.attrSeen || {},
      bigUploads: state.bigUploads || [],
      maps: (state.maps || []).map((m) => ({
        slots: [...m.values()].map((b) => `${b.size}x${b.type}/${b.stride}`),
        shadows: [...m.values()].map((b) => (b.buffer ? (bufferBytes.get(b.buffer) || { length: -1 }).length : -1)),
      })),
      shaderNames: state.shaderNames || [],
    }),
    meta: () => state.prims.map((p) => ({
      mode: p.mode,
      instanceCount: p.instanceCount,
      isEnv: !!p.isEnv,
      attrs: Object.keys(p.attrs),
      verts: p.attrs.POSITION ? p.attrs.POSITION.data.length / p.attrs.POSITION.size : 0,
      indexed: !!p.indices,
      matrixName: p.matrixName,
    })),
    exportPrim: (i) => {
      const p = state.prims[i];
      if (!p) return null;
      const attrs = {};
      for (const [sem, a] of Object.entries(p.attrs)) {
        attrs[sem] = {
          type: a.outType ?? 'f32',
          size: a.size,
          data: toBase64(new Uint8Array(a.data.buffer, a.data.byteOffset, a.data.byteLength)),
        };
      }
      return {
        mode: p.mode,
        instanceCount: p.instanceCount,
        matrix: p.matrix,
        geomId: p.geomId ?? null,
        materialId: p.materialId ?? null,
        isEnv: !!p.isEnv,
        blend: p.blend,
        doubleSided: p.doubleSided,
        texDims: p.texDims || [],
        attrs,
        indices: p.indices
          ? { type: p.indices.type, data: toBase64(p.indices.bytes) }
          : null,
      };
    },
  };
})();
