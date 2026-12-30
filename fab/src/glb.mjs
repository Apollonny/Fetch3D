/**
 * glTF 2.0 / GLB writer with embedded PBR images, textures, samplers,
 * content-hash image deduplication, derived normals, and bounds verification.
 */

import { createHash } from 'node:crypto';

const COMP = {
  f32: { componentType: 5126, bytes: 4, set: Float32Array },
  u32: { componentType: 5125, bytes: 4, set: Uint32Array },
  u16: { componentType: 5123, bytes: 2, set: Uint16Array },
  u8: { componentType: 5121, bytes: 1, set: Uint8Array },
  i16: { componentType: 5122, bytes: 2, set: Int16Array },
  i8: { componentType: 5120, bytes: 1, set: Int8Array },
};

const TYPE_OF_SIZE = { 1: 'SCALAR', 2: 'VEC2', 3: 'VEC3', 4: 'VEC4' };

const GLB_MAGIC = 0x46546c67; // 'glTF'
const CHUNK_JSON = 0x4e4f534a;
const CHUNK_BIN = 0x004e4942;

function decodeTyped(attr) {
  const c = COMP[attr.type];
  if (!c) throw new Error(`unsupported component type: ${attr.type}`);
  const buf = Buffer.from(attr.data, 'base64');
  const count = Math.floor(buf.length / c.bytes);
  if (count === 0) throw new Error('empty attribute buffer');
  const out = new c.set(count);
  Buffer.from(out.buffer, out.byteOffset, count * c.bytes).set(
    buf.subarray(0, count * c.bytes),
  );
  return { array: out, ...c, count };
}

const pad4 = (n) => (n + 3) & ~3;

/**
 * Decomposes a column-major 4x3 affine matrix (`[c0, c1, c2, t]`, 12 floats)
 * into glTF TRS (`translation`, `rotation` quaternion xyzw, `scale`).
 */
export function decomposeMat43(f, off = 0) {
  const c0x = f[off], c0y = f[off + 1], c0z = f[off + 2];
  const c1x = f[off + 3], c1y = f[off + 4], c1z = f[off + 5];
  const c2x = f[off + 6], c2y = f[off + 7], c2z = f[off + 8];
  const tx = f[off + 9], ty = f[off + 10], tz = f[off + 11];

  const sx = Math.hypot(c0x, c0y, c0z) || 1;
  const sy = Math.hypot(c1x, c1y, c1z) || 1;
  const sz = Math.hypot(c2x, c2y, c2z) || 1;

  const r00 = c0x / sx, r10 = c0y / sx, r20 = c0z / sx;
  const r01 = c1x / sy, r11 = c1y / sy, r21 = c1z / sy;
  const r02 = c2x / sz, r12 = c2y / sz, r22 = c2z / sz;
  let fsx = sx, fr00 = r00, fr10 = r10, fr20 = r20;
  const det = fr00 * (r11 * r22 - r12 * r21) - r01 * (fr10 * r22 - r12 * fr20) + r02 * (fr10 * r21 - r11 * fr20);
  if (det < 0) {
    fsx = -fsx;
    fr00 = -fr00;
    fr10 = -fr10;
    fr20 = -fr20;
  }

  const trace = fr00 + r11 + r22;
  let qx, qy, qz, qw;
  if (trace > 0) {
    const s = 0.5 / Math.sqrt(trace + 1);
    qw = 0.25 / s;
    qx = (r21 - r12) * s;
    qy = (r02 - fr20) * s;
    qz = (fr10 - r01) * s;
  } else if (fr00 > r11 && fr00 > r22) {
    const s = 2 * Math.sqrt(1 + fr00 - r11 - r22);
    qw = (r21 - r12) / s;
    qx = 0.25 * s;
    qy = (r01 + fr10) / s;
    qz = (r02 + fr20) / s;
  } else if (r11 > r22) {
    const s = 2 * Math.sqrt(1 + r11 - fr00 - r22);
    qw = (r02 - fr20) / s;
    qx = (r01 + fr10) / s;
    qy = 0.25 * s;
    qz = (r12 + r21) / s;
  } else {
    const s = 2 * Math.sqrt(1 + r22 - fr00 - r11);
    qw = (fr10 - r01) / s;
    qx = (r02 + fr20) / s;
    qy = (r12 + r21) / s;
    qz = 0.25 * s;
  }
  const qlen = Math.hypot(qx, qy, qz, qw) || 1;
  return {
    t: [tx, ty, tz],
    r: [qx / qlen, qy / qlen, qz / qlen, qw / qlen],
    s: [fsx, sy, sz],
  };
}

/** Area-weighted vertex normals from position + index data. */
function deriveNormals(pos, vertexCount, prim) {
  const out = new Float32Array(vertexCount * 3);
  const idxAccessor = prim.indices;
  let indices = null;
  if (idxAccessor) {
    const raw = Buffer.from(idxAccessor.data, 'base64');
    const bpe = idxAccessor.type === 'u16' ? 2 : idxAccessor.type === 'u8' ? 1 : 4;
    const count = Math.floor(raw.length / bpe);
    indices = new Uint32Array(count);
    for (let i = 0; i < count; i++) {
      indices[i] = bpe === 2 ? raw.readUInt16LE(i * 2) : bpe === 1 ? raw[i] : raw.readUInt32LE(i * 4);
    }
  }
  const tri = indices ?? Uint32Array.from({ length: vertexCount }, (_, i) => i);
  for (let t = 0; t + 2 < tri.length; t += 3) {
    const a = tri[t];
    const b = tri[t + 1];
    const c = tri[t + 2];
    if (a >= vertexCount || b >= vertexCount || c >= vertexCount) continue;
    const ax = pos[a * 3], ay = pos[a * 3 + 1], az = pos[a * 3 + 2];
    const bx = pos[b * 3], by = pos[b * 3 + 1], bz = pos[b * 3 + 2];
    const cx = pos[c * 3], cy = pos[c * 3 + 1], cz = pos[c * 3 + 2];
    const e1x = bx - ax, e1y = by - ay, e1z = bz - az;
    const e2x = cx - ax, e2y = cy - ay, e2z = cz - az;
    const nx = e1y * e2z - e1z * e2y;
    const ny = e1z * e2x - e1x * e2z;
    const nz = e1x * e2y - e1y * e2x;
    for (const v of [a, b, c]) {
      out[v * 3] += nx;
      out[v * 3 + 1] += ny;
      out[v * 3 + 2] += nz;
    }
  }
  let any = false;
  for (let i = 0; i < out.length; i += 3) {
    const len = Math.hypot(out[i], out[i + 1], out[i + 2]);
    if (len > 1e-9) {
      out[i] /= len;
      out[i + 1] /= len;
      out[i + 2] /= len;
      any = true;
    } else {
      out[i + 1] = 1;
    }
  }
  return any ? out : null;
}

/**
 * @param {object} capture  { primitives }
 * @param {object} [opts]
 * @param {string} [opts.generator]
 * @param {Array<object>} [opts.materials]  glTF material objects referencing `opts.images`
 * @param {Array<{bytes:Buffer, mimeType:string, name?:string}>} [opts.images]
 * @returns {{ glb: Buffer, json: object, stats: object }}
 */
export function buildGlb(capture, opts = {}) {
  const primitives = Array.isArray(capture.primitives) ? capture.primitives : [];
  if (primitives.length === 0) throw new Error('capture contained no drawable primitives');

  const bin = [];
  let binLength = 0;
  const bufferViews = [];
  const accessors = [];
  const gltfMeshes = [];
  const nodes = [];
  let totalVerts = 0;
  let totalTris = 0;

  const pushView = (bytes, target) => {
    const offset = binLength;
    bin.push(bytes);
    binLength += bytes.length;
    const viewPad = pad4(binLength) - binLength;
    if (viewPad > 0) {
      bin.push(Buffer.alloc(viewPad));
      binLength += viewPad;
    }
    bufferViews.push({
      buffer: 0,
      byteOffset: offset,
      byteLength: bytes.length,
      ...(target ? { target } : {}),
    });
    return bufferViews.length - 1;
  };

  // Optional embedded images + textures (deduplicated by SHA-256).
  const gltfImages = [];
  const gltfTextures = [];
  const gltfSamplers = [];
  const imgHashToTexIdx = new Map();
  const rawImgRemap = new Map();

  if (Array.isArray(opts.images) && opts.images.length > 0) {
    gltfSamplers.push({
      magFilter: 9729, // LINEAR
      minFilter: 9987, // LINEAR_MIPMAP_LINEAR
      wrapS: 10497, // REPEAT
      wrapT: 10497, // REPEAT
    });
    opts.images.forEach((img, rawIdx) => {
      const hash = createHash('sha256').update(img.bytes).digest('hex');
      if (imgHashToTexIdx.has(hash)) {
        rawImgRemap.set(rawIdx, imgHashToTexIdx.get(hash));
        return;
      }
      const view = pushView(img.bytes, undefined);
      const imageIdx = gltfImages.length;
      gltfImages.push({
        bufferView: view,
        mimeType: img.mimeType || 'image/jpeg',
        ...(img.name ? { name: img.name } : {}),
      });
      const texIdx = gltfTextures.length;
      gltfTextures.push({ sampler: 0, source: imageIdx });
      imgHashToTexIdx.set(hash, texIdx);
      rawImgRemap.set(rawIdx, texIdx);
    });
  }

  const remapTexRef = (ref) => {
    if (!ref || typeof ref !== 'object' || ref.index === undefined) return ref;
    const mapped = rawImgRemap.get(ref.index);
    return mapped === undefined ? ref : { ...ref, index: mapped };
  };

  // Authoritative materials from options.materials, or per-primitive fallback materials.
  const materials = [];
  const hasExternalMaterials = Array.isArray(opts.materials) && opts.materials.length > 0;
  if (hasExternalMaterials) {
    for (const m of opts.materials) {
      const cloned = structuredClone(m);
      if (cloned.pbrMetallicRoughness) {
        if (cloned.pbrMetallicRoughness.baseColorTexture) {
          cloned.pbrMetallicRoughness.baseColorTexture = remapTexRef(cloned.pbrMetallicRoughness.baseColorTexture);
        }
        if (cloned.pbrMetallicRoughness.metallicRoughnessTexture) {
          cloned.pbrMetallicRoughness.metallicRoughnessTexture = remapTexRef(cloned.pbrMetallicRoughness.metallicRoughnessTexture);
        }
      }
      if (cloned.normalTexture) cloned.normalTexture = remapTexRef(cloned.normalTexture);
      if (cloned.occlusionTexture) cloned.occlusionTexture = remapTexRef(cloned.occlusionTexture);
      if (cloned.emissiveTexture) cloned.emissiveTexture = remapTexRef(cloned.emissiveTexture);
      materials.push(cloned);
    }
  }

  const materialKeyMap = new Map();
  const skinPosedSamples = [];
  const resolveMaterialIndex = (prim) => {
    if (hasExternalMaterials) {
      if (Number.isInteger(prim.materialIndex) && prim.materialIndex >= 0 && prim.materialIndex < materials.length) {
        return prim.materialIndex;
      }
      return 0;
    }
    const m = prim.material ?? {};
    const key = JSON.stringify(m);
    if (materialKeyMap.has(key)) return materialKeyMap.get(key);
    const idx = materials.length;
    materials.push({
      name: m.name ?? 'captured',
      pbrMetallicRoughness: {
        baseColorFactor: m.baseColor ?? [0.8, 0.8, 0.8, 1],
        metallicFactor: m.metallic ?? 0,
        roughnessFactor: m.roughness ?? 0.9,
      },
      ...(m.doubleSided ? { doubleSided: true } : {}),
    });
    materialKeyMap.set(key, idx);
    return idx;
  };

  const matUvList = new Map();
  for (const prim of primitives) {
    const attributes = {};
    const decodedAttrs = new Map();
    const uvStats = {};
    let vertexCount = Infinity;

    let badPosVerts = null;
    for (const [name, attr] of Object.entries(prim.attrs ?? {})) {
      const decoded = decodeTyped(attr);
      // WebGL/Fab textures use bottom-left UV origin; glTF 2.0 uses top-left (v = 1 - v).
      if (opts.flipUvV !== false && (name === 'TEXCOORD_0' || name === 'TEXCOORD_1') && attr.size === 2 && attr.type === 'f32') {
        const arr = decoded.array;
        for (let i = 1; i < arr.length; i += 2) {
          arr[i] = 1 - arr[i];
        }
      }
      if (name.startsWith('TEXCOORD_') && attr.size === 2 && attr.type === 'f32') {
        const arr = decoded.array;
        const pairs = Math.floor(arr.length / 2);
        const step = Math.max(1, Math.floor(pairs / 256));
        let minU = Infinity, maxU = -Infinity, minV = Infinity, maxV = -Infinity;
        let corners = 0, sampled = 0;
        const uniq = new Set();
        for (let p = 0; p < pairs; p += step) {
          const u = arr[p * 2], v = arr[p * 2 + 1];
          if (!Number.isFinite(u) || !Number.isFinite(v)) continue;
          if (u < minU) minU = u; if (u > maxU) maxU = u;
          if (v < minV) minV = v; if (v > maxV) maxV = v;
          if ((u <= 0.001 || u >= 0.999) && (v <= 0.001 || v >= 0.999)) corners += 1;
          if (uniq.size < 16) uniq.add(`${u.toFixed(3)},${v.toFixed(3)}`);
          sampled += 1;
        }
        uvStats[name] = {
          du: Number.isFinite(minU) ? maxU - minU : 0,
          dv: Number.isFinite(minV) ? maxV - minV : 0,
          uniq: uniq.size,
          cornerFrac: sampled > 0 ? corners / sampled : 1,
        };
      }
      let posMin = null;
      let posMax = null;
      if (name === 'POSITION' && attr.size === 3) {
        const a = decoded.array;
        const min = [Infinity, Infinity, Infinity];
        const max = [-Infinity, -Infinity, -Infinity];
        for (let i = 0; i + 2 < a.length; i += 3) {
          const x = a[i], y = a[i + 1], z = a[i + 2];
          if (!Number.isFinite(x) || !Number.isFinite(y) || !Number.isFinite(z)) {
            if (!badPosVerts) badPosVerts = new Set();
            badPosVerts.add(Math.floor(i / 3));
            continue;
          }
          if (x < min[0]) min[0] = x; if (x > max[0]) max[0] = x;
          if (y < min[1]) min[1] = y; if (y > max[1]) max[1] = y;
          if (z < min[2]) min[2] = z; if (z > max[2]) max[2] = z;
        }
        posMin = min.map((v) => (Number.isFinite(v) ? v : 0));
        posMax = max.map((v) => (Number.isFinite(v) ? v : 0));
        if (badPosVerts) {
          const cx = (posMin[0] + posMax[0]) * 0.5;
          const cy = (posMin[1] + posMax[1]) * 0.5;
          const cz = (posMin[2] + posMax[2]) * 0.5;
          for (const vIdx of badPosVerts) {
            const o = vIdx * 3;
            a[o] = cx; a[o + 1] = cy; a[o + 2] = cz;
          }
        }
      }
      decodedAttrs.set(name, decoded);
      const size = attr.size;
      const type = TYPE_OF_SIZE[size];
      if (!type) continue;
      vertexCount = Math.min(vertexCount, Math.floor(decoded.count / size));

      const view = pushView(
        Buffer.from(decoded.array.buffer, decoded.array.byteOffset, decoded.array.byteLength),
        34962, // ARRAY_BUFFER
      );
      const accessor = {
        bufferView: view,
        componentType: decoded.componentType,
        count: Math.floor(decoded.count / size),
        type,
      };
      if (posMin && posMax) {
        accessor.min = posMin;
        accessor.max = posMax;
      }
      accessors.push(accessor);
      attributes[name] = accessors.length - 1;
    }

    if (!('POSITION' in attributes) || vertexCount < 1) continue;

    let indices = null;
    if (prim.indices) {
      let decoded = decodeTyped(prim.indices);
      if (badPosVerts && (prim.mode ?? 4) === 4) {
        const src = decoded.array;
        const kept = [];
        for (let i = 0; i + 2 < src.length; i += 3) {
          const a = src[i], b = src[i + 1], c = src[i + 2];
          if (badPosVerts.has(a) || badPosVerts.has(b) || badPosVerts.has(c)) continue;
          kept.push(a, b, c);
        }
        const Ctor = src.constructor;
        decoded = { ...decoded, array: Ctor.from(kept), count: kept.length };
      }
      const view = pushView(
        Buffer.from(decoded.array.buffer, decoded.array.byteOffset, decoded.array.byteLength),
        34963, // ELEMENT_ARRAY_BUFFER
      );
      accessors.push({
        bufferView: view,
        componentType: decoded.componentType,
        count: decoded.count,
        type: 'SCALAR',
      });
      indices = accessors.length - 1;
      totalTris += Math.floor(decoded.count / 3);
    } else {
      totalTris += Math.floor(vertexCount / 3);
    }

    if (!('NORMAL' in attributes) && (prim.mode ?? 4) === 4) {
      const pos = decodedAttrs.get('POSITION')?.array;
      if (pos) {
        const normals = deriveNormals(pos, vertexCount, prim);
        if (normals) {
          const view = pushView(
            Buffer.from(normals.buffer, normals.byteOffset, normals.byteLength),
            34962,
          );
          accessors.push({
            bufferView: view,
            componentType: 5126,
            count: vertexCount,
            type: 'VEC3',
          });
          attributes.NORMAL = accessors.length - 1;
        }
      }
    }

    const matIdx = resolveMaterialIndex(prim);
    const out = {
      attributes,
      mode: prim.mode ?? 4,
      material: matIdx,
    };
    if (!matUvList.has(matIdx)) matUvList.set(matIdx, []);
    matUvList.get(matIdx).push(uvStats);
    if (indices !== null) out.indices = indices;
    totalVerts += vertexCount;
    if (decodedAttrs.has('POSITION') && decodedAttrs.has('JOINTS_0') && decodedAttrs.has('WEIGHTS_0')) {
      skinPosedSamples.push({
        pos: decodedAttrs.get('POSITION').array,
        jnt: decodedAttrs.get('JOINTS_0').array,
        wgt: decodedAttrs.get('WEIGHTS_0').array,
        count: vertexCount,
      });
    }
    if (prim.instanceCount > 1) {
      out.extras = { instanceCount: prim.instanceCount };
    }
    gltfMeshes.push({ primitives: [out], ...(prim.name ? { name: prim.name } : {}) });
  }

  if (gltfMeshes.length === 0) throw new Error('no primitive had POSITION data');

  // Clamp texCoord > 0 back to 0 when any primitive using the material lacks TEXCOORD_N
  // or carries a collapsed/corner-pinned secondary stream while TEXCOORD_0 is valid.
  const clampBadTexCoord = (ref, statsList) => {
    if (!ref || !(ref.texCoord > 0)) return;
    const key = `TEXCOORD_${ref.texCoord}`;
    const bad = statsList.some((st) => {
      const s = st[key];
      if (!s) return true;
      const uv0 = st.TEXCOORD_0;
      const uv0Valid = !!uv0 && uv0.du >= 0.1 && uv0.dv >= 0.1 && uv0.uniq >= 8 && uv0.cornerFrac < 0.9;
      return uv0Valid && (s.du < 0.05 || s.dv < 0.05 || s.uniq < 8 || s.cornerFrac >= 0.9);
    });
    if (bad) ref.texCoord = 0;
  };
  for (const [mi, statsList] of matUvList.entries()) {
    const mat = materials[mi];
    if (!mat) continue;
    clampBadTexCoord(mat.pbrMetallicRoughness?.baseColorTexture, statsList);
    clampBadTexCoord(mat.pbrMetallicRoughness?.metallicRoughnessTexture, statsList);
    clampBadTexCoord(mat.normalTexture, statsList);
    clampBadTexCoord(mat.occlusionTexture, statsList);
    clampBadTexCoord(mat.emissiveTexture, statsList);
  }

  const hasSkinMesh = gltfMeshes.some((m) => m.primitives[0]?.attributes?.JOINTS_0 !== undefined && m.primitives[0]?.attributes?.WEIGHTS_0 !== undefined);
  const rawClips = Array.isArray(opts.skin?.clips) && opts.skin.clips.length > 0
    ? opts.skin.clips.filter((c) => Array.isArray(c.frames) && c.frames.length > 0)
    : Array.isArray(opts.skin?.frames) && opts.skin.frames.length > 0
      ? [{ name: 'fab_animation', frames: opts.skin.frames }]
      : [];
  let skinPayload = hasSkinMesh && opts.skin?.jointCount > 0 && rawClips.length > 0
    ? { jointCount: opts.skin.jointCount, frames: rawClips[0].frames, clips: rawClips }
    : null;
  // Drop degenerate un-animated dummy rigs where every bone shares the exact same transform
  // (e.g. t=[0,0,0], s=[0.01,0.01,0.01]) across every frame so meshes keep their full rest pose.
  if (skinPayload && skinPayload.jointCount > 1) {
    const f0 = skinPayload.frames[0].mats;
    const sigs = new Set();
    for (let j = 0; j < skinPayload.jointCount; j++) {
      if ((j + 1) * 12 > f0.length) break;
      const trs = decomposeMat43(f0, j * 12);
      const fmt = (v) => (Math.abs(v) < 5e-4 ? 0 : v).toFixed(3);
      sigs.add(`${trs.t.map(fmt).join(',')}|${trs.s.map(fmt).join(',')}`);
      if (sigs.size > 1) break;
    }
    if (sigs.size <= 1) {
      let movedAcrossFrames = false;
      for (const clip of skinPayload.clips) {
        if (clip.frames.length < 2) continue;
        const a = clip.frames[0].mats;
        for (let fi = 1; fi < clip.frames.length && !movedAcrossFrames; fi++) {
          const b = clip.frames[fi].mats;
          const n = Math.min(a.length, b.length, skinPayload.jointCount * 12);
          for (let k = 0; k < n; k++) {
            if (Math.abs(a[k] - b[k]) > 1e-4) { movedAcrossFrames = true; break; }
          }
        }
        if (movedAcrossFrames) break;
      }
      if (!movedAcrossFrames) skinPayload = null;
    }
  }

  const gltfSkins = [];
  const gltfAnimations = [];
  const meshNodeIndices = [];

  gltfMeshes.forEach((mesh, i) => {
    const isSkinned = !!skinPayload
      && mesh.primitives[0]?.attributes?.JOINTS_0 !== undefined
      && mesh.primitives[0]?.attributes?.WEIGHTS_0 !== undefined;
    nodes.push({
      mesh: i,
      name: mesh.name ?? `mesh_${i}`,
      ...(isSkinned ? { skin: 0 } : {}),
    });
    meshNodeIndices.push(nodes.length - 1);
  });

  // Fab/Sketchfab's viewer is commonly Z-up while some assets (and BigDataStorageT skinning matrices)
  // are already Y-up or -Z-up. Check frame-0 posed bounds so characters stand upright on Y=0.
  let posedDiag = 0;
  let poseBounds = null;
  if (skinPayload && skinPosedSamples.length > 0) {
    const f0 = skinPayload.frames[0].mats;
    const jointCount = skinPayload.jointCount;
    const pMin = [Infinity, Infinity, Infinity];
    const pMax = [-Infinity, -Infinity, -Infinity];
    for (const s of skinPosedSamples) {
      const step = Math.max(1, Math.floor(s.count / 2000));
      for (let v = 0; v < s.count; v += step) {
        const vx = s.pos[v * 3], vy = s.pos[v * 3 + 1], vz = s.pos[v * 3 + 2];
        let ox = 0, oy = 0, oz = 0, ws = 0;
        for (let k = 0; k < 4; k++) {
          const w = s.wgt[v * 4 + k];
          if (!(w > 1e-5)) continue;
          const j = s.jnt[v * 4 + k];
          if (j >= jointCount) continue;
          const o = j * 12;
          if (o + 12 > f0.length) continue;
          const tx = f0[o] * vx + f0[o + 3] * vy + f0[o + 6] * vz + f0[o + 9];
          const ty = f0[o + 1] * vx + f0[o + 4] * vy + f0[o + 7] * vz + f0[o + 10];
          const tz = f0[o + 2] * vx + f0[o + 5] * vy + f0[o + 8] * vz + f0[o + 11];
          ox += tx * w; oy += ty * w; oz += tz * w; ws += w;
        }
        if (ws > 1e-5) {
          ox /= ws; oy /= ws; oz /= ws;
        } else {
          ox = vx; oy = vy; oz = vz;
        }
        if (Number.isFinite(ox) && Number.isFinite(oy) && Number.isFinite(oz)) {
          if (ox < pMin[0]) pMin[0] = ox; if (ox > pMax[0]) pMax[0] = ox;
          if (oy < pMin[1]) pMin[1] = oy; if (oy > pMax[1]) pMax[1] = oy;
          if (oz < pMin[2]) pMin[2] = oz; if (oz > pMax[2]) pMax[2] = oz;
        }
      }
    }
    if (Number.isFinite(pMin[1]) && Number.isFinite(pMin[2])) {
      poseBounds = { min: pMin, max: pMax };
      posedDiag = Math.hypot(pMax[0] - pMin[0], pMax[1] - pMin[1], pMax[2] - pMin[2]);
    }
  }

  let skelRootIdx = null;
  if (skinPayload) {
    const jointCount = skinPayload.jointCount;
    const f0 = skinPayload.frames[0].mats;
    const jointIndices = [];
    const padW = Math.max(2, String(jointCount - 1).length);
    for (let j = 0; j < jointCount; j++) {
      const trs = (j + 1) * 12 <= f0.length
        ? decomposeMat43(f0, j * 12)
        : { t: [0, 0, 0], r: [0, 0, 0, 1], s: [1, 1, 1] };
      const bName = opts.skin?.jointNames?.[j] || `bone_${String(j).padStart(padW, '0')}`;
      nodes.push({
        name: bName,
        translation: trs.t,
        rotation: trs.r,
        scale: trs.s,
      });
      jointIndices.push(nodes.length - 1);
    }
    skelRootIdx = nodes.length;
    nodes.push({ name: 'fab_skeleton', children: jointIndices });

    // BigDataStorageT holds full skinning matrices S_j(t) = W_j(t) * B_j^-1,
    // so identity inverseBindMatrices reproduce the exact GPU deformation.
    const ibms = new Float32Array(jointCount * 16);
    for (let j = 0; j < jointCount; j++) {
      ibms[j * 16] = 1; ibms[j * 16 + 5] = 1; ibms[j * 16 + 10] = 1; ibms[j * 16 + 15] = 1;
    }
    const ibmView = pushView(Buffer.from(ibms.buffer, ibms.byteOffset, ibms.byteLength), undefined);
    accessors.push({ bufferView: ibmView, componentType: 5126, count: jointCount, type: 'MAT4' });
    gltfSkins.push({
      name: 'fab_skin',
      joints: jointIndices,
      skeleton: skelRootIdx,
      inverseBindMatrices: accessors.length - 1,
    });

    const varies = (arr, comps) => {
      for (let i = comps; i < arr.length; i++) {
        if (Math.abs(arr[i] - arr[i % comps]) > 1e-4) return true;
      }
      return false;
    };

    const matsEqual = (a, b) => {
      if (!a || !b) return false;
      const n = Math.min(a.length, b.length, jointCount * 12);
      for (let i = 0; i < n; i++) {
        if (Math.abs(a[i] - b[i]) > 1e-4) return false;
      }
      return true;
    };

    for (const clip of skinPayload.clips) {
      // Drop consecutive duplicate poses caused by ping-pong GPU bone buffers.
      const frames = [];
      for (const fr of clip.frames) {
        if (frames.length > 0 && matsEqual(frames[frames.length - 1].mats, fr.mats)) continue;
        frames.push(fr);
      }
      if (frames.length < 2) continue;

      // On flat sibling-joint captures, large per-frame jumps tear limbs under LINEAR interpolation.
      let maxTransJump = 0;
      for (let k = 1; k < frames.length; k++) {
        const a = frames[k - 1].mats;
        const b = frames[k].mats;
        for (let j = 0; j < jointCount; j++) {
          const o = j * 12;
          if (!a || !b || o + 12 > a.length || o + 12 > b.length) continue;
          const d = Math.hypot(b[o + 9] - a[o + 9], b[o + 10] - a[o + 10], b[o + 11] - a[o + 11]);
          if (d > maxTransJump) maxTransJump = d;
        }
      }
      const interp = posedDiag > 1e-4 && maxTransJump > 0.08 * posedDiag ? 'STEP' : 'LINEAR';

      const t0 = frames[0].t ?? 0;
      const wallSpan = (frames[frames.length - 1].t ?? t0) - t0;
      const targetDur = Number.isFinite(clip.durationSec) && clip.durationSec > 0.02 ? clip.durationSec : null;
      const timeScale = targetDur !== null && wallSpan > 1e-4 ? targetDur / wallSpan : 1;
      const times = new Float32Array(frames.length);
      for (let k = 0; k < frames.length; k++) {
        const rawT = ((frames[k].t ?? t0) - t0) * timeScale;
        times[k] = k === 0 ? 0 : Math.max(times[k - 1] + 1e-4, rawT);
      }
      const timeView = pushView(Buffer.from(times.buffer, times.byteOffset, times.byteLength), undefined);
      accessors.push({
        bufferView: timeView,
        componentType: 5126,
        count: frames.length,
        type: 'SCALAR',
        min: [times[0]],
        max: [times[times.length - 1]],
      });
      const timeAcc = accessors.length - 1;

      const samplers = [];
      const channels = [];
      for (let j = 0; j < jointCount; j++) {
        const ts = new Float32Array(frames.length * 3);
        const rs = new Float32Array(frames.length * 4);
        const ss = new Float32Array(frames.length * 3);
        let pq = null;
        for (let k = 0; k < frames.length; k++) {
          const fm = frames[k].mats;
          const trs = fm && fm.length >= (j + 1) * 12 ? decomposeMat43(fm, j * 12) : decomposeMat43(f0, j * 12);
          ts[k * 3] = trs.t[0]; ts[k * 3 + 1] = trs.t[1]; ts[k * 3 + 2] = trs.t[2];
          let [qx, qy, qz, qw] = trs.r;
          if (pq && qx * pq[0] + qy * pq[1] + qz * pq[2] + qw * pq[3] < 0) {
            qx = -qx; qy = -qy; qz = -qz; qw = -qw;
          }
          pq = [qx, qy, qz, qw];
          rs[k * 4] = qx; rs[k * 4 + 1] = qy; rs[k * 4 + 2] = qz; rs[k * 4 + 3] = qw;
          ss[k * 3] = trs.s[0]; ss[k * 3 + 1] = trs.s[1]; ss[k * 3 + 2] = trs.s[2];
        }
        for (const [path, data, type, comps] of [['translation', ts, 'VEC3', 3], ['rotation', rs, 'VEC4', 4], ['scale', ss, 'VEC3', 3]]) {
          if (!varies(data, comps)) continue;
          const v = pushView(Buffer.from(data.buffer, data.byteOffset, data.byteLength), undefined);
          accessors.push({ bufferView: v, componentType: 5126, count: frames.length, type });
          const si = samplers.length;
          samplers.push({ input: timeAcc, interpolation: interp, output: accessors.length - 1 });
          channels.push({ sampler: si, target: { node: jointIndices[j], path } });
        }
      }
      if (channels.length > 0) {
        gltfAnimations.push({ name: clip.name || `fab_animation_${gltfAnimations.length}`, samplers, channels });
      }
    }
  }

  const zUpMode = opts.zUpToYUp ?? 'auto';
  let orient;
  if (zUpMode === true) orient = 'z+';
  else if (zUpMode === false) orient = 'y';
  else if (poseBounds) {
    orient = detectSceneOrientation([{ primitives: [{ attributes: { POSITION: 0 } }] }], [poseBounds], true);
  } else {
    orient = detectSceneOrientation(gltfMeshes, accessors, false);
  }
  let sceneNodes = skelRootIdx !== null ? [...meshNodeIndices, skelRootIdx] : meshNodeIndices;
  if (orient === 'z+' || orient === 'z-') {
    const rootIdx = nodes.length;
    const rx = orient === 'z-' ? Math.SQRT1_2 : -Math.SQRT1_2;
    nodes.push({
      name: 'fab_root',
      rotation: [rx, 0, 0, Math.SQRT1_2],
      children: sceneNodes,
    });
    sceneNodes = [rootIdx];
  }

  const extSet = new Set();
  for (const m of materials) {
    for (const k of Object.keys(m.extensions ?? {})) extSet.add(k);
  }
  const extensionsUsed = [...extSet];

  const json = {
    asset: { version: '2.0', generator: opts.generator ?? 'fabdope/2.3.0' },
    scene: 0,
    scenes: [{ nodes: sceneNodes }],
    nodes,
    meshes: gltfMeshes,
    ...(gltfSkins.length ? { skins: gltfSkins } : {}),
    ...(gltfAnimations.length ? { animations: gltfAnimations } : {}),
    ...(materials.length ? { materials } : {}),
    ...(extensionsUsed.length ? { extensionsUsed } : {}),
    ...(gltfSamplers.length ? { samplers: gltfSamplers } : {}),
    ...(gltfImages.length ? { images: gltfImages } : {}),
    ...(gltfTextures.length ? { textures: gltfTextures } : {}),
    bufferViews,
    accessors,
    buffers: [{ byteLength: binLength }],
  };

  const binBuffer = Buffer.concat(bin, binLength);
  const jsonText = JSON.stringify(json);
  const jsonPad = pad4(Buffer.byteLength(jsonText)) - Buffer.byteLength(jsonText);
  const jsonChunk = Buffer.from(jsonText + ' '.repeat(jsonPad), 'utf8');
  const binPad = pad4(binBuffer.length) - binBuffer.length;
  const binChunk = Buffer.concat([binBuffer, Buffer.alloc(binPad)]);

  const total = 12 + 8 + jsonChunk.length + 8 + binChunk.length;
  const header = Buffer.alloc(12);
  header.writeUInt32LE(GLB_MAGIC, 0);
  header.writeUInt32LE(2, 4);
  header.writeUInt32LE(total, 8);

  const jsonHeader = Buffer.alloc(8);
  jsonHeader.writeUInt32LE(jsonChunk.length, 0);
  jsonHeader.writeUInt32LE(CHUNK_JSON, 4);

  const binHeader = Buffer.alloc(8);
  binHeader.writeUInt32LE(binChunk.length, 0);
  binHeader.writeUInt32LE(CHUNK_BIN, 4);

  return {
    glb: Buffer.concat([header, jsonHeader, jsonChunk, binHeader, binChunk]),
    json,
    stats: {
      meshes: gltfMeshes.length,
      vertices: totalVerts,
      triangles: totalTris,
      materials: materials.length,
      textures: gltfTextures.length,
      images: gltfImages.length,
      bones: gltfSkins[0]?.joints?.length ?? 0,
      animations: gltfAnimations.length,
    },
  };
}

/**
 * Heuristic scene orientation detector returning:
 * - `'y'`  when the scene is already Y-up (no root rotation),
 * - `'z+'` when +Z is up (`fab_root` rotates -90 deg X),
 * - `'z-'` when -Z is up (`fab_root` rotates +90 deg X; skinned `poseBounds` only).
 */
export function detectSceneOrientation(gltfMeshes, accessors, allowNegZ = false) {
  const min = [Infinity, Infinity, Infinity];
  const max = [-Infinity, -Infinity, -Infinity];
  let flatZPlane = false;
  let flatYPlane = false;

  let hasBounds = false;
  for (const m of gltfMeshes) {
    const posIdx = m.primitives?.[0]?.attributes?.POSITION;
    const acc = posIdx !== undefined ? accessors[posIdx] : null;
    if (!acc?.min || !acc?.max) continue;
    hasBounds = true;
    const sx = acc.max[0] - acc.min[0];
    const sy = acc.max[1] - acc.min[1];
    const sz = acc.max[2] - acc.min[2];
    if (sz < 0.01 * Math.max(sx, sy) && sx > 0 && sy > 0.1 * sx) flatZPlane = true;
    if (sy < 0.01 * Math.max(sx, sz) && sx > 0 && sz > 0.1 * sx) flatYPlane = true;
    for (let k = 0; k < 3; k++) {
      min[k] = Math.min(min[k], acc.min[k]);
      max[k] = Math.max(max[k], acc.max[k]);
    }
  }

  if (!hasBounds) return 'y';
  if (flatZPlane && !flatYPlane) {
    return allowNegZ && max[2] <= 0.05 * Math.max(1e-4, max[2] - min[2]) && min[2] < 0 ? 'z-' : 'z+';
  }
  if (flatYPlane && !flatZPlane) return 'y';

  const sy = max[1] - min[1];
  const sz = max[2] - min[2];
  if (sy > 1e-4 && sz > 1e-4) {
    const yBottom = Math.abs(min[1]) <= 0.10 * sy;
    const zBottom = Math.abs(min[2]) <= 0.10 * sz;
    const zTop = allowNegZ && Math.abs(max[2]) <= 0.10 * sz && min[2] < -0.15 * sz;
    if (yBottom && !zBottom && !zTop && Math.abs(min[2]) > 0.15 * sz) return 'y';
    if (zBottom && !yBottom && Math.abs(min[1]) > 0.15 * sy) return 'z+';
    if (zTop && !yBottom && Math.abs(min[1]) > 0.15 * sy) return 'z-';
    // Neither base sits on 0: prefer the dominant vertical span.
    if (sy > sz * 1.25) return 'y';
    if (sz > sy * 1.25) return allowNegZ && (min[2] + max[2]) < 0 ? 'z-' : 'z+';
  }
  // Fab's dope viewer defaults to +Z-up when bounds are symmetric/centered (e.g. barrels, crates).
  return 'z+';
}

export function detectSceneIsZUp(gltfMeshes, accessors) {
  return detectSceneOrientation(gltfMeshes, accessors) !== 'y';
}

/** Validates GLB header, chunk layout, bufferView bounds, and image/material indices. */
export function verifyGlb(buf) {
  if (buf.length < 20) throw new Error('glb too short');
  if (buf.readUInt32LE(0) !== GLB_MAGIC) throw new Error('bad glb magic');
  const version = buf.readUInt32LE(4);
  if (version !== 2) throw new Error(`unexpected glb version ${version}`);
  const declared = buf.readUInt32LE(8);
  if (declared !== buf.length) throw new Error(`length mismatch: header ${declared}, file ${buf.length}`);
  const jsonLen = buf.readUInt32LE(12);
  if (buf.readUInt32LE(16) !== CHUNK_JSON) throw new Error('first chunk is not JSON');
  const json = JSON.parse(buf.subarray(20, 20 + jsonLen).toString('utf8'));
  const binOff = 20 + jsonLen;
  if (binOff + 8 > buf.length || buf.readUInt32LE(binOff + 4) !== CHUNK_BIN) {
    throw new Error('missing BIN chunk');
  }
  const binLen = buf.readUInt32LE(binOff);
  for (const bv of json.bufferViews ?? []) {
    if ((bv.byteOffset ?? 0) + bv.byteLength > binLen) {
      throw new Error(`bufferView out of bounds: ${bv.byteOffset}+${bv.byteLength} > ${binLen}`);
    }
  }
  for (const acc of json.accessors ?? []) {
    if (acc.bufferView >= (json.bufferViews?.length ?? 0)) {
      throw new Error(`accessor references missing bufferView ${acc.bufferView}`);
    }
  }
  for (const tex of json.textures ?? []) {
    if (tex.source >= (json.images?.length ?? 0)) {
      throw new Error(`texture references missing image ${tex.source}`);
    }
  }
  return {
    version,
    byteLength: buf.length,
    meshes: json.meshes?.length ?? 0,
    accessors: json.accessors?.length ?? 0,
    materials: json.materials?.length ?? 0,
    textures: json.textures?.length ?? 0,
    images: json.images?.length ?? 0,
  };
}
