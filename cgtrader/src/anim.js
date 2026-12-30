'use strict';

// Marmoset Viewer (.mview) AnimData / MatTable.bin / SkinRig*.dat / Anim*Obj*at parser.
// Layout verified byte-for-byte against HumpbackWhale, NightIsComing, and 2595445_scene.

function finiteOr(v, fallback) {
  return Number.isFinite(v) ? v : fallback;
}

function isValidMat16(m) {
  if (!m || m.length < 16) return false;
  for (let i = 0; i < 16; i++) {
    if (!Number.isFinite(m[i])) return false;
  }
  return true;
}

function mulMat4(a, b) {
  const o = new Float64Array(16);
  for (let c = 0; c < 4; c++) {
    const c4 = c * 4;
    for (let r = 0; r < 4; r++) {
      o[c4 + r] =
        a[r] * b[c4] +
        a[4 + r] * b[c4 + 1] +
        a[8 + r] * b[c4 + 2] +
        a[12 + r] * b[c4 + 3];
    }
  }
  return o;
}

function quatToMat4(q) {
  const [x, y, z, w] = q;
  return [
    1 - 2 * (y * y + z * z), 2 * (x * y + z * w), 2 * (x * z - y * w), 0,
    2 * (x * y - z * w), 1 - 2 * (x * x + z * z), 2 * (y * z + x * w), 0,
    2 * (x * z + y * w), 2 * (y * z - x * w), 1 - 2 * (x * x + y * y), 0,
    0, 0, 0, 1,
  ];
}

function trsToMat4(t, q, s) {
  const R = quatToMat4(q);
  const S = [s[0], 0, 0, 0, 0, s[1], 0, 0, 0, 0, s[2], 0, 0, 0, 0, 1];
  const T = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, t[0], t[1], t[2], 1];
  return mulMat4(T, mulMat4(R, S));
}

function invertMat4(m) {
  const a = [
    [m[0], m[4], m[8], m[12], 1, 0, 0, 0],
    [m[1], m[5], m[9], m[13], 0, 1, 0, 0],
    [m[2], m[6], m[10], m[14], 0, 0, 1, 0],
    [m[3], m[7], m[11], m[15], 0, 0, 0, 1],
  ];
  for (let i = 0; i < 4; i++) {
    let piv = i;
    let best = Math.abs(a[i][i]);
    for (let r = i + 1; r < 4; r++) {
      const val = Math.abs(a[r][i]);
      if (val > best) { best = val; piv = r; }
    }
    if (best < 1e-10) return null;
    if (piv !== i) { const tmp = a[i]; a[i] = a[piv]; a[piv] = tmp; }
    const d = a[i][i];
    for (let c = 0; c < 8; c++) a[i][c] /= d;
    for (let r = 0; r < 4; r++) {
      if (r === i) continue;
      const f = a[r][i];
      if (f === 0) continue;
      for (let c = 0; c < 8; c++) a[r][c] -= f * a[i][c];
    }
  }
  const out = new Float64Array(16);
  for (let c = 0; c < 4; c++) {
    for (let r = 0; r < 4; r++) {
      const v = a[r][4 + c];
      if (!Number.isFinite(v)) return null;
      out[c * 4 + r] = v;
    }
  }
  return out;
}

function mat4ToTRS(m) {
  const tx = m[12], ty = m[13], tz = m[14];
  let sx = Math.hypot(m[0], m[1], m[2]);
  let sy = Math.hypot(m[4], m[5], m[6]);
  let sz = Math.hypot(m[8], m[9], m[10]);
  if (sx < 1e-7 || sy < 1e-7 || sz < 1e-7) return null;
  let r00 = m[0] / sx, r10 = m[1] / sx, r20 = m[2] / sx;
  let r01 = m[4] / sy, r11 = m[5] / sy, r21 = m[6] / sy;
  let r02 = m[8] / sz, r12 = m[9] / sz, r22 = m[10] / sz;
  // Flip X scale if determinant is negative so rotation stays a proper quaternion.
  const det = r00 * (r11 * r22 - r21 * r12) - r01 * (r10 * r22 - r20 * r12) + r02 * (r10 * r21 - r20 * r11);
  if (det < 0) { sx = -sx; r00 = -r00; r10 = -r10; r20 = -r20; }
  const trace = r00 + r11 + r22;
  let qx, qy, qz, qw;
  if (trace > 0) {
    const s = 0.5 / Math.sqrt(trace + 1);
    qw = 0.25 / s;
    qx = (r21 - r12) * s;
    qy = (r02 - r20) * s;
    qz = (r10 - r01) * s;
  } else if (r00 > r11 && r00 > r22) {
    const s = 2 * Math.sqrt(1 + r00 - r11 - r22);
    qw = (r21 - r12) / s;
    qx = 0.25 * s;
    qy = (r01 + r10) / s;
    qz = (r02 + r20) / s;
  } else if (r11 > r22) {
    const s = 2 * Math.sqrt(1 + r11 - r00 - r22);
    qw = (r02 - r20) / s;
    qx = (r01 + r10) / s;
    qy = 0.25 * s;
    qz = (r12 + r21) / s;
  } else {
    const s = 2 * Math.sqrt(1 + r22 - r00 - r11);
    qw = (r10 - r01) / s;
    qx = (r02 + r20) / s;
    qy = (r12 + r21) / s;
    qz = 0.25 * s;
  }
  const len = Math.hypot(qx, qy, qz, qw) || 1;
  return {
    t: [tx, ty, tz],
    q: [qx / len, qy / len, qz / len, qw / len],
    s: [sx, sy, sz],
  };
}

// Strip Marmoset/rig prefixes & trailing 3+ digit instance suffixes (e.g. "bip Head004" -> "head").
function normalizeBoneName(raw) {
  let s = String(raw || '').trim().toLowerCase();
  s = s.replace(/^(mixamorig:|bip\s*\d*\s+|b_|def[-_]|cc_base_|bone[-_]|rig[-_])/i, '');
  s = s.replace(/[\s\-]+/g, '_');
  s = s.replace(/([a-z_])(\d{3,})$/, '$1');
  return s.replace(/^_+|_+$/g, '');
}

// Split a trailing numeric chain token (e.g. "b_Tail_02" -> { base: "b_tail_", num: 2, pad: 2 }).
function parseBoneChain(raw) {
  const s = String(raw || '').trim().toLowerCase().replace(/[\s\-]+/g, '_');
  const m = s.match(/^(.*?)(\d+)$/);
  if (!m) return null;
  const num = Number(m[2]);
  if (!Number.isFinite(num) || (m[2].length >= 3 && num >= 100)) return null;
  return { base: m[1], num, pad: m[2].length };
}

// Reconstruct logical parent-child chains for Marmoset's flattened (parentIndex=0) bone lists.
// Local transforms are recomputed as inv(W_parent) * W_child on every frame, keeping mesh
// deformation mathematically identical while Blender/Unity/Godot receive real bone chains.
function inferBoneParents(objIndices, animObjs) {
  const byNorm = new Map();
  const byRaw = new Map();
  for (const idx of objIndices) {
    const name = (animObjs[idx] && animObjs[idx].partName) || '';
    const raw = name.trim().toLowerCase().replace(/[\s\-]+/g, '_');
    const norm = normalizeBoneName(name);
    if (raw && !byRaw.has(raw)) byRaw.set(raw, idx);
    if (norm && !byNorm.has(norm)) byNorm.set(norm, idx);
  }

  const findAny = (candidates) => {
    for (const c of candidates) {
      if (byNorm.has(c)) return byNorm.get(c);
    }
    return -1;
  };

  const parentOf = new Map();
  const createsCycle = (child, parent) => {
    let cur = parent;
    const seen = new Set([child]);
    while (cur !== undefined && cur >= 0) {
      if (seen.has(cur)) return true;
      seen.add(cur);
      cur = parentOf.get(cur);
    }
    return false;
  };
  const trySet = (child, parent) => {
    if (parent < 0 || parent === child || createsCycle(child, parent)) return false;
    parentOf.set(child, parent);
    return true;
  };

  const humanoidParent = (norm) => {
    const sideMatch = norm.match(/^([lr])_(.+)$/);
    const side = sideMatch ? sideMatch[1] : null;
    const body = sideMatch ? sideMatch[2] : norm;
    const s = (n) => (side ? `${side}_${n}` : n);
    if (body === 'pelvis' || body === 'hips' || body === 'root') return body === 'hips' ? ['root'] : [];
    if (body === 'spine') return ['pelvis', 'hips', 'root'];
    if (body === 'spine1' || body === 'spine_1' || body === 'spine_01') return ['spine', 'pelvis', 'hips'];
    if (body === 'spine2' || body === 'spine_2' || body === 'spine_02') return ['spine1', 'spine_1', 'spine_01', 'spine', 'pelvis'];
    if (body === 'chest' || body === 'upperchest') return ['spine2', 'spine_2', 'spine_02', 'spine1', 'spine_1', 'spine', 'pelvis', 'hips'];
    if (body === 'neck') return ['upperchest', 'chest', 'spine2', 'spine_2', 'spine_02', 'spine1', 'spine_1', 'spine', 'pelvis', 'hips'];
    if (body === 'head' || body === 'head1' || body === 'head_1') return ['neck', 'chest', 'spine2', 'spine1', 'spine', 'hips', 'pelvis'];
    if (body === 'jaw' || body === 'chin' || body.startsWith('eye')) return ['head', 'head3', 'head2', 'head1', 'neck'];
    if (body.startsWith('tongue')) return ['jaw', 'head'];
    if (side) {
      if (body === 'clavicle' || body === 'shoulder') return ['upperchest', 'chest', 'spine2', 'spine1', 'spine_02', 'spine_01', 'spine'];
      if (body === 'upperarm' || body === 'arm') return [s('clavicle'), s('shoulder'), 'upperchest', 'chest', 'spine2', 'spine1', 'spine'];
      if (body === 'forearm' || body === 'lowerarm') return [s('upperarm'), s('arm'), s('clavicle')];
      if (body === 'hand' || body === 'wrist') return [s('forearm'), s('lowerarm'), s('upperarm')];
      if (/^finger\d+$/.test(body)) return [s('hand'), s('wrist')];
      if (body === 'thigh' || body === 'upleg') return ['pelvis', 'hips', 'root'];
      if (body === 'calf' || body === 'shin' || body === 'leg') return [s('thigh'), s('upleg')];
      if (body === 'foot' || body === 'ankle') return [s('calf'), s('shin'), s('leg')];
      if (body.startsWith('toe')) return [s('foot'), s('ankle')];
      if (body.includes('wing')) return ['chest', 'spine2', 'spine1', 'spine', 'hips', 'pelvis', 'root'];
    } else if (body.startsWith('tail')) {
      return ['chest', 'hips', 'pelvis', 'root'];
    }
    return [];
  };

  for (const idx of objIndices) {
    const rawName = (animObjs[idx] && animObjs[idx].partName) || '';
    const norm = normalizeBoneName(rawName);
    const chain = parseBoneChain(rawName);
    if (chain) {
      let matched = false;
      if (chain.num > 0) {
        const prevs = [
          `${chain.base}${String(chain.num - 1).padStart(chain.pad, '0')}`,
          `${chain.base}${chain.num - 1}`,
        ];
        if (chain.num === 1) prevs.push(chain.base.replace(/_+$/, ''));
        for (const pKey of prevs) {
          if (byRaw.has(pKey) && trySet(idx, byRaw.get(pKey))) { matched = true; break; }
        }
      }
      if (!matched && chain.num >= 10) {
        const shortened = `${chain.base}${Math.floor(chain.num / 10)}`;
        if (byRaw.has(shortened) && trySet(idx, byRaw.get(shortened))) matched = true;
      }
      if (matched) continue;
    }
    const cands = humanoidParent(norm);
    if (cands.length > 0) trySet(idx, findAny(cands));
  }
  return parentOf;
}

function readMatTable(buf) {
  if (!buf || buf.length < 64) return [];
  const count = Math.floor(buf.length / 64);
  const mats = new Array(count);
  for (let i = 0; i < count; i++) {
    const m = new Float32Array(16);
    for (let k = 0; k < 16; k++) m[k] = buf.readFloatLE(i * 64 + k * 4);
    mats[i] = m;
  }
  return mats;
}

function readTrack(buf) {
  if (!buf || buf.length < 4) return null;
  const numProps = buf.readUInt32LE(0);
  if (numProps < 9 || 4 + numProps * 4 > buf.length) return null;
  const counts = new Uint32Array(numProps);
  let pos = 4;
  let totalKeys = 0;
  for (let i = 0; i < numProps; i++) {
    counts[i] = buf.readUInt16LE(pos);
    totalKeys += counts[i];
    pos += 4;
  }
  if (pos + totalKeys * 4 > buf.length) return null;
  const props = new Array(Math.min(numProps, 9));
  for (let i = 0; i < numProps; i++) {
    const c = counts[i];
    if (i < 9) {
      const arr = new Float32Array(c);
      for (let k = 0; k < c; k++) {
        arr[k] = buf.readFloatLE(pos);
        pos += 4;
      }
      props[i] = arr;
    } else {
      pos += c * 4;
    }
  }
  return props;
}

function parseSkinRig(buf, fallbackVertCount = 0) {
  if (!buf || buf.length < 24) return null;
  const numBones = buf.readUInt32LE(0);
  const numVerts = buf.readUInt32LE(4);
  const numInf = buf.readUInt32LE(8);
  const meshPartIdx = buf.readUInt32LE(12);
  const expected = 24 + numBones * 28 + numVerts + numInf * 6;
  if (numBones === 0 || buf.length < expected) return null;

  let pos = 24;
  const bones = new Array(numBones);
  for (let b = 0; b < numBones; b++) {
    bones[b] = {
      infCount: buf.readUInt32LE(pos),
      objIdx: buf.readUInt32LE(pos + 8),
      matTableIdx: buf.readUInt32LE(pos + 20),
    };
    pos += 28;
  }

  // Rigid 1-bone attachments (helmets, caps, holsters, backpacks) omit per-vertex arrays:
  // every vertex binds 100% to bone 0.
  if (numVerts === 0 && numInf === 0 && numBones === 1) {
    const vc = bones[0].infCount || fallbackVertCount;
    if (vc <= 0) return null;
    const joints = new Uint16Array(vc * 4);
    const weights = new Float32Array(vc * 4);
    for (let v = 0; v < vc; v++) weights[v * 4] = 1;
    return { numBones, numVerts: vc, meshPartIdx, bones, joints, weights };
  }
  if (numVerts === 0) return null;

  const countsOffset = pos;
  let sumV = 0;
  for (let v = 0; v < numVerts; v++) sumV += buf[countsOffset + v];
  if (sumV !== numInf) return null;

  const biOffset = countsOffset + numVerts;
  const wOffset = biOffset + numInf * 2;

  const joints = new Uint16Array(numVerts * 4);
  const weights = new Float32Array(numVerts * 4);
  let infCursor = 0;

  for (let v = 0; v < numVerts; v++) {
    const c = buf[countsOffset + v];
    const base = v * 4;
    if (c <= 4) {
      let sum = 0;
      for (let k = 0; k < c; k++) {
        const bi = buf.readUInt16LE(biOffset + (infCursor + k) * 2);
        const w = buf.readFloatLE(wOffset + (infCursor + k) * 4);
        joints[base + k] = bi < numBones ? bi : 0;
        weights[base + k] = Number.isFinite(w) && w > 0 ? w : 0;
        sum += weights[base + k];
      }
      if (sum > 0 && Math.abs(sum - 1) > 1e-4) {
        const inv = 1 / sum;
        for (let k = 0; k < c; k++) weights[base + k] *= inv;
      } else if (sum === 0) {
        weights[base] = 1;
      }
    } else {
      // Keep top 4 influences by weight (glTF JOINTS_0/WEIGHTS_0 limit) and re-normalize.
      const list = new Array(c);
      for (let k = 0; k < c; k++) {
        const bi = buf.readUInt16LE(biOffset + (infCursor + k) * 2);
        const w = buf.readFloatLE(wOffset + (infCursor + k) * 4);
        list[k] = { bi: bi < numBones ? bi : 0, w: Number.isFinite(w) && w > 0 ? w : 0 };
      }
      list.sort((a, b) => b.w - a.w);
      let sum = 0;
      for (let k = 0; k < 4; k++) sum += list[k].w;
      const inv = sum > 0 ? 1 / sum : 0;
      for (let k = 0; k < 4; k++) {
        joints[base + k] = list[k].bi;
        weights[base + k] = sum > 0 ? list[k].w * inv : (k === 0 ? 1 : 0);
      }
    }
    infCursor += c;
  }

  return { numBones, numVerts, meshPartIdx, bones, joints, weights };
}

// Verified against 2595445_scene: Marmoset uses R = Rz(rz) * Ry(ry) * Rx(rx) (degrees).
function eulerZYXToQuat(rxDeg, ryDeg, rzDeg) {
  const half = Math.PI / 360;
  const rx = finiteOr(rxDeg, 0) * half;
  const ry = finiteOr(ryDeg, 0) * half;
  const rz = finiteOr(rzDeg, 0) * half;
  const cx = Math.cos(rx), sx = Math.sin(rx);
  const cy = Math.cos(ry), sy = Math.sin(ry);
  const cz = Math.cos(rz), sz = Math.sin(rz);
  const x = sx * cy * cz - cx * sy * sz;
  const y = cx * sy * cz + sx * cy * sz;
  const z = cx * cy * sz - sx * sy * cz;
  const w = cx * cy * cz + sx * sy * sz;
  const len = Math.hypot(x, y, z, w) || 1;
  return [x / len, y / len, z / len, w / len];
}

// Keep adjacent quaternions in the same hemisphere so LINEAR slerp takes the shortest arc.
function ensureQuatContinuity(prev, q) {
  if (!prev) return q;
  const dot = prev[0] * q[0] + prev[1] * q[1] + prev[2] * q[2] + prev[3] * q[3];
  return dot < 0 ? [-q[0], -q[1], -q[2], -q[3]] : q;
}

function propAt(props, idx, frame, fallback) {
  const arr = props && props[idx];
  if (!arr || arr.length === 0) return fallback;
  const v = frame < arr.length ? arr[frame] : arr[arr.length - 1];
  return finiteOr(v, fallback);
}

function propMaxLen(props, indices) {
  let m = 0;
  for (const idx of indices) {
    const arr = props && props[idx];
    if (arr && arr.length > m) m = arr.length;
  }
  return m;
}

function isConstantChannel(props, indices, eps = 1e-5) {
  for (const idx of indices) {
    const arr = props && props[idx];
    if (!arr || arr.length <= 1) continue;
    let mn = Infinity;
    let mx = -Infinity;
    for (let f = 0; f < arr.length; f++) {
      const v = arr[f];
      if (!Number.isFinite(v)) continue;
      if (v < mn) mn = v;
      if (v > mx) mx = v;
      if (mx - mn > eps) return false;
    }
  }
  return true;
}

// Use each animatedObject's own modelPartFPS and startTime/endTime when present
// (e.g. 2595445_scene runs 30 FPS bones inside a 60 FPS container animation).
// Never clamp trailing frames to the same timestamp: glTF 2.0 requires strictly
// increasing animation input times, so drop frames past maxT instead of duplicating.
function buildSampleTimes(count, ao, anim) {
  const animFps = Number(anim && anim.originalFPS) > 0 ? Number(anim.originalFPS) : 30;
  const objFps = Number(ao && ao.modelPartFPS) > 0 ? Number(ao.modelPartFPS) : animFps;
  const start = Number.isFinite(Number(ao && ao.startTime)) && Number(ao.startTime) > 0 ? Number(ao.startTime) : 0;
  const animLen = Number(anim && anim.length) > 0 ? Number(anim.length) : 0;
  const objEnd = Number(ao && ao.endTime) > start ? Number(ao.endTime) : 0;
  const maxT = animLen > 0 ? (objEnd > 0 ? Math.min(objEnd, animLen) : animLen) : objEnd;

  // If the clip already ended at or before startTime, emit no frames rather than overflowing past maxT.
  if (maxT > 0 && maxT <= start) {
    return { times: new Float32Array(0), count: 0, fps: objFps, start, maxT };
  }

  let usable = count;
  if (count > 1 && maxT > start) {
    // Allow tiny sub-millisecond floating-point rounding above maxT (e.g. 98/30 = 3.266667 vs 3.267).
    const maxFrames = Math.floor((maxT - start) * objFps + 1e-4) + 1;
    usable = Math.max(1, Math.min(count, maxFrames));
  }

  const times = new Float32Array(usable);
  for (let f = 0; f < usable; f++) {
    let t = start + f / objFps;
    if (f > 0 && t <= times[f - 1]) {
      t = times[f - 1] + Math.max(1e-5, Math.abs(times[f - 1]) * 1e-6);
    }
    times[f] = t;
  }
  return { times, count: usable, fps: objFps, start, maxT };
}

function findModelRootIndex(partIdx, animObjs) {
  let cur = partIdx;
  const seen = new Set();
  while (Number.isInteger(cur) && cur >= 0 && cur < animObjs.length && !seen.has(cur)) {
    seen.add(cur);
    const ao = animObjs[cur];
    if (ao && ao.sceneObjectType === 'AnimatedModelRootSO') return cur;
    const p = ao && ao.parentIndex;
    if (!Number.isInteger(p) || p === cur || p < 0) break;
    cur = p;
  }
  return -1;
}

function isNonIdentityRoot(props) {
  if (!props) return false;
  const tx = propAt(props, 0, 0, 0), ty = propAt(props, 1, 0, 0), tz = propAt(props, 2, 0, 0);
  const rx = propAt(props, 3, 0, 0), ry = propAt(props, 4, 0, 0), rz = propAt(props, 5, 0, 0);
  const sx = propAt(props, 6, 0, 1), sy = propAt(props, 7, 0, 1), sz = propAt(props, 8, 0, 1);
  if (Math.abs(tx) > 1e-4 || Math.abs(ty) > 1e-4 || Math.abs(tz) > 1e-4) return true;
  if (Math.abs(rx) > 1e-4 || Math.abs(ry) > 1e-4 || Math.abs(rz) > 1e-4) return true;
  if (Math.abs(sx - 1) > 1e-4 || Math.abs(sy - 1) > 1e-4 || Math.abs(sz - 1) > 1e-4) return true;
  return !isConstantChannel(props, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
}

function boundErrorForMatrix(positions, mat, sceneScale, minB, maxB) {
  const mn = [Infinity, Infinity, Infinity];
  const mx = [-Infinity, -Infinity, -Infinity];
  for (let i = 0; i < positions.length; i += 3) {
    const x = positions[i], y = positions[i + 1], z = positions[i + 2];
    const tx = (mat[0] * x + mat[4] * y + mat[8] * z + mat[12]) * sceneScale;
    const ty = (mat[1] * x + mat[5] * y + mat[9] * z + mat[13]) * sceneScale;
    const tz = (mat[2] * x + mat[6] * y + mat[10] * z + mat[14]) * sceneScale;
    if (tx < mn[0]) mn[0] = tx; if (tx > mx[0]) mx[0] = tx;
    if (ty < mn[1]) mn[1] = ty; if (ty > mx[1]) mx[1] = ty;
    if (tz < mn[2]) mn[2] = tz; if (tz > mx[2]) mx[2] = tz;
  }
  let err = 0;
  for (let k = 0; k < 3; k++) {
    err += Math.abs(mn[k] - minB[k]) + Math.abs(mx[k] - maxB[k]);
  }
  return err;
}

// Rigid 1-bone accessories (helmets, caps, backpacks, holsters, sunglasses) are sometimes
// authored in meters while the character skeleton/MatTable is in centimeters. Scaling the
// accessory's own vertices (not the shared bone IBM!) keeps every shared bone's rest matrix
// clean at scale=1.0 across Blender, Unity, Godot, and Unreal.
function shouldScaleAccessoryVertices(rawIbm, boneWorldMat, positions, meshDesc, sceneScale) {
  if (!rawIbm || !(sceneScale > 1e-6) || Math.abs(sceneScale - 1) <= 1e-3) return false;
  const minB = meshDesc && meshDesc.minBound;
  const maxB = meshDesc && meshDesc.maxBound;
  if (!positions || !Array.isArray(minB) || !Array.isArray(maxB) || minB.length < 3 || maxB.length < 3) {
    return false;
  }
  const inv = 1 / sceneScale;
  const scaledPos = new Float32Array(positions.length);
  for (let i = 0; i < positions.length; i++) scaledPos[i] = positions[i] * inv;
  const mat = mulMat4(boneWorldMat, rawIbm);
  const errRaw = boundErrorForMatrix(positions, mat, sceneScale, minB, maxB);
  const errScaled = boundErrorForMatrix(scaledPos, mat, sceneScale, minB, maxB);
  return errScaled + 1e-3 < errRaw;
}

function evalObjWorldAt(objs, getTrack, idx, frame, memo = new Map(), seen = new Set()) {
  if (memo.has(idx)) return memo.get(idx);
  if (!Number.isInteger(idx) || idx < 0 || idx >= objs.length || seen.has(idx)) {
    return [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
  }
  seen.add(idx);
  const ao = objs[idx];
  const p = getTrack(idx);
  const local = trsToMat4(
    [propAt(p, 0, frame, 0), propAt(p, 1, frame, 0), propAt(p, 2, frame, 0)],
    eulerZYXToQuat(propAt(p, 3, frame, 0), propAt(p, 4, frame, 0), propAt(p, 5, frame, 0)),
    [propAt(p, 6, frame, 1), propAt(p, 7, frame, 1), propAt(p, 8, frame, 1)],
  );
  const parent = ao && ao.parentIndex;
  const w = !Number.isInteger(parent) || parent === idx || parent < 0
    ? local
    : mulMat4(evalObjWorldAt(objs, getTrack, parent, frame, memo, seen), local);
  memo.set(idx, w);
  return w;
}

function isConstArr(arr, stride, count, eps = 1e-5) {
  for (let k = 0; k < stride; k++) {
    let mn = Infinity;
    let mx = -Infinity;
    for (let f = 0; f < count; f++) {
      const v = arr[f * stride + k];
      if (v < mn) mn = v;
      if (v > mx) mx = v;
      if (mx - mn > eps) return false;
    }
  }
  return true;
}

function buildSkeletonAndAnimations(
  gltf,
  builder,
  archive,
  animData,
  meshDescs,
  meshRigAssignments,
  matTable,
  sceneScale,
  nonSkinnedAnimMeshes,
) {
  const anim0 = animData.animations[0];
  const animObjs = Array.isArray(anim0.animatedObjects) ? anim0.animatedObjects : [];
  const meshIDs = Array.isArray(animData.meshIDs) ? animData.meshIDs : [];

  const trackCache = new Map();
  const getTrack0 = (idx) => {
    if (trackCache.has(idx)) return trackCache.get(idx);
    const ao = animObjs[idx];
    const entry = ao && ao.file ? archive.get(ao.file) : null;
    const t = entry ? readTrack(entry.data) : null;
    trackCache.set(idx, t);
    return t;
  };

  // Group skinned meshes by (AnimatedModelRootSO, connected component of shared bones)
  // so multi-character scenes (e.g. NightIsComing's 10 soldiers + accessories) each get their
  // own clean Armature while accessories automatically merge into their wearer's skeleton.
  const modelRootByMesh = new Array(meshDescs.length).fill(-1);
  const skinnedMeshes = [];
  for (let mi = 0; mi < meshDescs.length; mi++) {
    const rig = meshRigAssignments[mi];
    if (!rig) continue;
    const partIdx = meshIDs[mi] && Number.isInteger(meshIDs[mi].partIndex) ? meshIDs[mi].partIndex : -1;
    const modelRootIdx = partIdx >= 0 ? findModelRootIndex(partIdx, animObjs) : -1;
    const rootTrack = modelRootIdx >= 0 ? getTrack0(modelRootIdx) : null;
    modelRootByMesh[mi] = modelRootIdx >= 0 && isNonIdentityRoot(rootTrack) ? modelRootIdx : -1;
    skinnedMeshes.push(mi);
  }

  // Union-Find over skinnedMeshes sharing (modelRoot, bone objIdx).
  const uf = new Map();
  const find = (x) => {
    let r = x;
    while (uf.get(r) !== r) r = uf.get(r);
    let c = x;
    while (uf.get(c) !== r) { const n = uf.get(c); uf.set(c, r); c = n; }
    return r;
  };
  const union = (a, b) => {
    const ra = find(a), rb = find(b);
    if (ra !== rb) uf.set(rb, ra);
  };
  const boneOwner = new Map();
  for (const mi of skinnedMeshes) {
    uf.set(mi, mi);
    const rk = modelRootByMesh[mi];
    for (const b of meshRigAssignments[mi].bones) {
      const bk = `${rk}|${b.objIdx}`;
      if (boneOwner.has(bk)) union(mi, boneOwner.get(bk));
      else boneOwner.set(bk, mi);
    }
  }

  const components = new Map(); // repMesh -> { rootKey, meshes: [], boneObjs: Set<number>, allObjs: Set<number> }
  for (const mi of skinnedMeshes) {
    const rep = find(mi);
    if (!components.has(rep)) {
      components.set(rep, { rootKey: modelRootByMesh[mi], meshes: [], boneObjs: new Set(), allObjs: new Set() });
    }
    const comp = components.get(rep);
    comp.meshes.push(mi);
    for (const b of meshRigAssignments[mi].bones) {
      comp.boneObjs.add(b.objIdx);
      let cur = b.objIdx;
      const seen = new Set();
      while (cur >= 0 && cur < animObjs.length && !seen.has(cur)) {
        seen.add(cur);
        comp.allObjs.add(cur);
        const parent = animObjs[cur].parentIndex;
        if (!Number.isInteger(parent) || parent === cur || parent < 0) break;
        cur = parent;
      }
    }
  }

  const worldCache0 = new Map();
  const getWorld0 = (idx) => evalObjWorldAt(animObjs, getTrack0, idx, 0, worldCache0);

  // Detect whether Marmoset flattened bones (all bones share one flat parent like RootNode).
  const isFlatHierarchy = (comp) => {
    const parents = new Set();
    for (const idx of comp.boneObjs) {
      parents.add(animObjs[idx] ? animObjs[idx].parentIndex : -1);
    }
    return parents.size <= 1;
  };

  const makeNode = (idx, overrideTrs) => {
    const ao = animObjs[idx];
    const p = getTrack0(idx);
    const nodeIndex = gltf.nodes.length;
    gltf.nodes.push({
      name: (ao && ao.partName) || `bone_${idx}`,
      translation: overrideTrs ? overrideTrs.t : [propAt(p, 0, 0, 0), propAt(p, 1, 0, 0), propAt(p, 2, 0, 0)],
      rotation: overrideTrs ? overrideTrs.q : eulerZYXToQuat(propAt(p, 3, 0, 0), propAt(p, 4, 0, 0), propAt(p, 5, 0, 0)),
      scale: overrideTrs ? overrideTrs.s : [propAt(p, 6, 0, 1), propAt(p, 7, 0, 1), propAt(p, 8, 0, 1)],
    });
    return nodeIndex;
  };

  const sceneRootNodes = [];
  const compMetaByMesh = new Map(); // mi -> { objToNode, armNodeIdx }
  const animTargets = []; // { objIdx, nodeIndex, reparentedParentObjIdx }

  for (const [, comp] of components.entries()) {
    const sorted = [...comp.allObjs].sort((a, b) => a - b);
    const boneSorted = [...comp.boneObjs].sort((a, b) => a - b);
    const isFlat = isFlatHierarchy(comp) && boneSorted.length > 1;
    // Allow reparenting whenever each shared bone has a single consistent IBM across rigs
    // and each inferred parent has a uniform, well-conditioned world scale.
    const conflictingIbmBones = new Set();
    let uniformIbm = true;
    if (isFlat) {
      const seenIbmByObj = new Map();
      for (const mi of comp.meshes) {
        for (const b of meshRigAssignments[mi].bones) {
          const ibm = matTable[b.matTableIdx];
          if (seenIbmByObj.has(b.objIdx)) {
            const prev = seenIbmByObj.get(b.objIdx);
            for (let k = 0; k < 16; k++) {
              if (Math.abs(prev[k] - ibm[k]) > 1e-2) {
                conflictingIbmBones.add(b.objIdx);
                break;
              }
            }
          } else {
            seenIbmByObj.set(b.objIdx, ibm);
          }
        }
      }
      if (conflictingIbmBones.size > 0) uniformIbm = false;
    }
    const inferred = isFlat && uniformIbm ? inferBoneParents(boneSorted, animObjs) : new Map();

    // Validate frame-0 invertibility and uniform parent scale for every inferred edge.
    const effectiveParent = new Map();
    for (const idx of sorted) {
      if (inferred.has(idx)) {
        const pIdx = inferred.get(idx);
        const pw = getWorld0(pIdx);
        const cw = getWorld0(idx);
        const sx = Math.hypot(pw[0], pw[1], pw[2]);
        const sy = Math.hypot(pw[4], pw[5], pw[6]);
        const sz = Math.hypot(pw[8], pw[9], pw[10]);
        const parentUniform = sx > 1e-5 && Math.abs(sx - sy) <= sx * 1e-3 && Math.abs(sx - sz) <= sx * 1e-3;
        const invP = parentUniform ? invertMat4(pw) : null;
        const rel = invP ? mat4ToTRS(mulMat4(invP, cw)) : null;
        if (rel) effectiveParent.set(idx, pIdx);
        else effectiveParent.set(idx, animObjs[idx].parentIndex);
      } else {
        effectiveParent.set(idx, animObjs[idx].parentIndex);
      }
    }

    const objToNode = new Map();
    const topNodes = [];

    for (const idx of sorted) {
      let overrideTrs = null;
      if (inferred.has(idx) && effectiveParent.get(idx) === inferred.get(idx)) {
        const invP = invertMat4(getWorld0(effectiveParent.get(idx)));
        overrideTrs = invP ? mat4ToTRS(mulMat4(invP, getWorld0(idx))) : null;
      }
      const nodeIndex = makeNode(idx, overrideTrs);
      objToNode.set(idx, nodeIndex);
      const reparented = inferred.has(idx) && effectiveParent.get(idx) === inferred.get(idx) ? effectiveParent.get(idx) : -1;
      animTargets.push({ objIdx: idx, nodeIndex, reparentedParentObjIdx: reparented });
    }
    for (const idx of sorted) {
      const nodeIndex = objToNode.get(idx);
      const pIdx = effectiveParent.get(idx);
      if (pIdx !== idx && objToNode.has(pIdx)) {
        const pNode = gltf.nodes[objToNode.get(pIdx)];
        pNode.children = pNode.children || [];
        pNode.children.push(nodeIndex);
      } else {
        topNodes.push(nodeIndex);
      }
    }

    // Choose the largest/primary mesh name in the component for a clear Armature name.
    let primaryMi = comp.meshes[0];
    for (const mi of comp.meshes) {
      if ((Number(meshDescs[mi].vertexCount) || 0) > (Number(meshDescs[primaryMi].vertexCount) || 0)) primaryMi = mi;
    }
    const primaryName = (comp.rootKey >= 0 && animObjs[comp.rootKey] && animObjs[comp.rootKey].partName)
      || (meshDescs[primaryMi] && meshDescs[primaryMi].name)
      || `char_${primaryMi}`;

    let armChildren = topNodes;
    if (comp.rootKey >= 0) {
      const rootNodeIndex = makeNode(comp.rootKey, null);
      gltf.nodes[rootNodeIndex].children = topNodes;
      armChildren = [rootNodeIndex];
      animTargets.push({ objIdx: comp.rootKey, nodeIndex: rootNodeIndex, reparentedParentObjIdx: -1 });
    }

    const armNodeIdx = gltf.nodes.length;
    gltf.nodes.push({
      name: `Armature_${primaryName}`,
      scale: [sceneScale, sceneScale, sceneScale],
      children: armChildren,
    });
    sceneRootNodes.push(armNodeIdx);
    for (const mi of comp.meshes) compMetaByMesh.set(mi, { objToNode, armNodeIdx });
  }

  const removedRootMeshes = new Set();
  const objNodeTargets = [];
  if (Array.isArray(nonSkinnedAnimMeshes) && nonSkinnedAnimMeshes.length > 0) {
    const objAnimNodeMap = new Map();
    const objRootChildren = [];
    const ensureObjNode = (idx) => {
      if (objAnimNodeMap.has(idx)) return objAnimNodeMap.get(idx);
      const nodeIndex = makeNode(idx, null);
      objAnimNodeMap.set(idx, nodeIndex);
      objNodeTargets.push({ objIdx: idx, nodeIndex, reparentedParentObjIdx: -1 });
      return nodeIndex;
    };
    const objObjSet = new Set();
    for (const { mi, partIdx } of nonSkinnedAnimMeshes) {
      let cur = partIdx;
      const seen = new Set();
      while (Number.isInteger(cur) && cur >= 0 && cur < animObjs.length && !seen.has(cur)) {
        seen.add(cur);
        objObjSet.add(cur);
        const parent = animObjs[cur].parentIndex;
        if (!Number.isInteger(parent) || parent === cur || parent < 0) break;
        cur = parent;
      }
      // Attach the mesh node beneath its animated object transform node (no double root).
      const ao = animObjs[partIdx];
      const p = getTrack0(partIdx);
      const meshNode = gltf.nodes[mi];
      meshNode.translation = [propAt(p, 0, 0, 0), propAt(p, 1, 0, 0), propAt(p, 2, 0, 0)];
      meshNode.rotation = eulerZYXToQuat(propAt(p, 3, 0, 0), propAt(p, 4, 0, 0), propAt(p, 5, 0, 0));
      meshNode.scale = [propAt(p, 6, 0, 1), propAt(p, 7, 0, 1), propAt(p, 8, 0, 1)];
      objAnimNodeMap.set(partIdx, mi);
      objNodeTargets.push({ objIdx: partIdx, nodeIndex: mi, reparentedParentObjIdx: -1 });
      const parent = ao && ao.parentIndex;
      if (Number.isInteger(parent) && parent !== partIdx && parent >= 0 && parent < animObjs.length) {
        const pNodeIdx = ensureObjNode(parent);
        gltf.nodes[pNodeIdx].children = gltf.nodes[pNodeIdx].children || [];
        gltf.nodes[pNodeIdx].children.push(mi);
        removedRootMeshes.add(mi);
      } else {
        objRootChildren.push(mi);
        removedRootMeshes.add(mi);
      }
    }
    for (const idx of [...objObjSet].sort((a, b) => a - b)) {
      if (!objAnimNodeMap.has(idx)) ensureObjNode(idx);
    }
    for (const idx of [...objObjSet].sort((a, b) => a - b)) {
      if (!objAnimNodeMap.has(idx)) continue;
      const nodeIndex = objAnimNodeMap.get(idx);
      const ao = animObjs[idx];
      const parent = ao && ao.parentIndex;
      if (Number.isInteger(parent) && parent !== idx && objAnimNodeMap.has(parent)) {
        const pNode = gltf.nodes[objAnimNodeMap.get(parent)];
        pNode.children = pNode.children || [];
        if (!pNode.children.includes(nodeIndex)) pNode.children.push(nodeIndex);
      } else if (!removedRootMeshes.has(nodeIndex)) {
        objRootChildren.push(nodeIndex);
      }
    }
    if (objRootChildren.length > 0) {
      const objRootIdx = gltf.nodes.length;
      gltf.nodes.push({
        name: 'AnimatedObjects',
        scale: [sceneScale, sceneScale, sceneScale],
        children: objRootChildren,
      });
      sceneRootNodes.push(objRootIdx);
    }
    for (const t of objNodeTargets) animTargets.push(t);
  }

  if (skinnedMeshes.length > 0) {
    gltf.skins = [];
    for (let mi = 0; mi < meshDescs.length; mi++) {
      const rig = meshRigAssignments[mi];
      if (!rig) continue;
      const { objToNode, armNodeIdx } = compMetaByMesh.get(mi);
      const ibmData = new Float32Array(rig.numBones * 16);
      const joints = new Array(rig.numBones);
      for (let b = 0; b < rig.numBones; b++) {
        const bone = rig.bones[b];
        joints[b] = objToNode.get(bone.objIdx);
        let ibm = matTable[bone.matTableIdx];
        ibmData.set(ibm, b * 16);
      }
      const ibmAccessor = builder.pushAccessor(ibmData, 5126, 'MAT4', undefined);
      const skinIdx = gltf.skins.length;
      gltf.skins.push({
        name: `${meshDescs[mi].name || `mesh${mi}`}_skin`,
        joints,
        inverseBindMatrices: ibmAccessor,
        skeleton: armNodeIdx,
      });
      gltf.nodes[mi].skin = skinIdx;
    }
  }

  gltf.animations = [];
  for (let ai = 0; ai < animData.animations.length; ai++) {
    const anim = animData.animations[ai];
    const objs = Array.isArray(anim.animatedObjects) ? anim.animatedObjects : [];
    const animTracks = new Map();
    const getAnimTrack = (idx) => {
      if (animTracks.has(idx)) return animTracks.get(idx);
      const ao = objs[idx];
      const entry = ao && ao.file ? archive.get(ao.file) : null;
      const t = entry ? readTrack(entry.data) : null;
      animTracks.set(idx, t);
      return t;
    };
    const samplers = [];
    const channels = [];
    const timeAccCache = new Map();
    const outAccCache = new Map();

    const getTimeSpec = (rawCount, ao) => {
      const spec = buildSampleTimes(rawCount, ao, anim);
      const key = `${spec.count}|${spec.fps}|${spec.start}|${spec.maxT}`;
      if (timeAccCache.has(key)) return { acc: timeAccCache.get(key), count: spec.count };
      const minT = spec.count > 0 ? spec.times[0] : 0;
      const maxT = spec.count > 0 ? spec.times[spec.count - 1] : 0;
      const acc = builder.pushAccessor(spec.times, 5126, 'SCALAR', undefined, { min: [minT], max: [maxT] });
      timeAccCache.set(key, acc);
      return { acc, count: spec.count };
    };

    for (const { objIdx, nodeIndex, reparentedParentObjIdx } of animTargets) {
      const ao = objs[objIdx];
      if (!ao || !ao.file) continue;
      const p = getAnimTrack(objIdx);
      if (!p) continue;

      if (reparentedParentObjIdx >= 0) {
        const pTrack = getAnimTrack(reparentedParentObjIdx);
        const childCount = propMaxLen(p, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        const parentCount = propMaxLen(pTrack, [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        const rawCount = Math.max(childCount, parentCount);
        const tSpec = getTimeSpec(rawCount, ao);
        const count = tSpec.count;
        if (count <= 1) continue;
        // Pre-load ancestor tracks for world evaluation.
        for (const startIdx of [objIdx, reparentedParentObjIdx]) {
          let cur = startIdx;
          const seen = new Set();
          while (Number.isInteger(cur) && cur >= 0 && cur < objs.length && !seen.has(cur)) {
            seen.add(cur);
            getAnimTrack(cur);
            cur = objs[cur].parentIndex;
          }
        }
        const outT = new Float32Array(count * 3);
        const outR = new Float32Array(count * 4);
        const outS = new Float32Array(count * 3);
        let prevQ = null;
        let ok = true;
        for (let f = 0; f < count; f++) {
          const frameMemo = new Map();
          const wChild = evalObjWorldAt(objs, getAnimTrack, objIdx, f, frameMemo);
          const invParent = invertMat4(evalObjWorldAt(objs, getAnimTrack, reparentedParentObjIdx, f, frameMemo));
          const dec = invParent ? mat4ToTRS(mulMat4(invParent, wChild)) : null;
          if (!dec) { ok = false; break; }
          const q = ensureQuatContinuity(prevQ, dec.q);
          prevQ = q;
          outT[f * 3] = dec.t[0]; outT[f * 3 + 1] = dec.t[1]; outT[f * 3 + 2] = dec.t[2];
          outR[f * 4] = q[0]; outR[f * 4 + 1] = q[1]; outR[f * 4 + 2] = q[2]; outR[f * 4 + 3] = q[3];
          outS[f * 3] = dec.s[0]; outS[f * 3 + 1] = dec.s[1]; outS[f * 3 + 2] = dec.s[2];
        }
        if (ok) {
          if (!isConstArr(outT, 3, count)) {
            const sIdx = samplers.length;
            samplers.push({ input: tSpec.acc, interpolation: 'LINEAR', output: builder.pushAccessor(outT, 5126, 'VEC3', undefined) });
            channels.push({ sampler: sIdx, target: { node: nodeIndex, path: 'translation' } });
          }
          if (!isConstArr(outR, 4, count)) {
            const sIdx = samplers.length;
            samplers.push({ input: tSpec.acc, interpolation: 'LINEAR', output: builder.pushAccessor(outR, 5126, 'VEC4', undefined) });
            channels.push({ sampler: sIdx, target: { node: nodeIndex, path: 'rotation' } });
          }
          if (!isConstArr(outS, 3, count)) {
            const sIdx = samplers.length;
            samplers.push({ input: tSpec.acc, interpolation: 'LINEAR', output: builder.pushAccessor(outS, 5126, 'VEC3', undefined) });
            channels.push({ sampler: sIdx, target: { node: nodeIndex, path: 'scale' } });
          }
          continue;
        }
      }

      const emitSimple = (tag, indices, pathName, fallback, isRot) => {
        const rawCount = propMaxLen(p, indices);
        if (rawCount <= 1 || isConstantChannel(p, indices)) return;
        const spec = getTimeSpec(rawCount, ao);
        if (spec.count <= 1) return;
        const outKey = `${tag}|${objIdx}|${spec.count}`;
        let outAcc = outAccCache.get(outKey);
        if (outAcc === undefined) {
          if (isRot) {
            const out = new Float32Array(spec.count * 4);
            let prev = null;
            for (let f = 0; f < spec.count; f++) {
              const q = ensureQuatContinuity(
                prev,
                eulerZYXToQuat(propAt(p, indices[0], f, 0), propAt(p, indices[1], f, 0), propAt(p, indices[2], f, 0)),
              );
              out[f * 4] = q[0]; out[f * 4 + 1] = q[1]; out[f * 4 + 2] = q[2]; out[f * 4 + 3] = q[3];
              prev = q;
            }
            outAcc = builder.pushAccessor(out, 5126, 'VEC4', undefined);
          } else {
            const out = new Float32Array(spec.count * 3);
            for (let f = 0; f < spec.count; f++) {
              out[f * 3] = propAt(p, indices[0], f, fallback);
              out[f * 3 + 1] = propAt(p, indices[1], f, fallback);
              out[f * 3 + 2] = propAt(p, indices[2], f, fallback);
            }
            outAcc = builder.pushAccessor(out, 5126, 'VEC3', undefined);
          }
          outAccCache.set(outKey, outAcc);
        }
        const sIdx = samplers.length;
        samplers.push({ input: spec.acc, interpolation: 'LINEAR', output: outAcc });
        channels.push({ sampler: sIdx, target: { node: nodeIndex, path: pathName } });
      };
      emitSimple('T', [0, 1, 2], 'translation', 0, false);
      emitSimple('R', [3, 4, 5], 'rotation', 0, true);
      emitSimple('S', [6, 7, 8], 'scale', 1, false);
    }

    if (channels.length > 0) {
      gltf.animations.push({ name: anim.name || `Animation_${ai}`, samplers, channels });
    }
  }
  if (gltf.animations.length === 0) delete gltf.animations;

  return { rootNodes: sceneRootNodes, removedRootMeshes };
}

function normalizeStaticMeshTransform(m, sceneScale) {
  if (!m || m.length < 16 || !(sceneScale > 1e-6)) return null;
  const inv = 1 / sceneScale;
  return [
    m[0] * inv, m[1] * inv, m[2] * inv, 0,
    m[4] * inv, m[5] * inv, m[6] * inv, 0,
    m[8] * inv, m[9] * inv, m[10] * inv, 0,
    m[12], m[13], m[14], 1,
  ];
}

// Some static meshes in animated .mview scenes (e.g. 2595445_scene Base mesh) bake a DCC unit
// factor (like 30.4x) into mesh.transform columns while raw vertices are already meter-sized.
function unitRotationMeshTransform(m) {
  if (!m || m.length < 16) return null;
  const out = new Array(16).fill(0);
  for (let c = 0; c < 3; c++) {
    const i = c * 4;
    const len = Math.hypot(m[i], m[i + 1], m[i + 2]);
    if (len < 1e-7) return null;
    out[i] = m[i] / len;
    out[i + 1] = m[i + 1] / len;
    out[i + 2] = m[i + 2] / len;
  }
  out[12] = m[12];
  out[13] = m[13];
  out[14] = m[14];
  out[15] = 1;
  return out;
}

function applyMatrixToMesh(decoded, m) {
  if (!m) return;
  const pos = decoded.positions;
  for (let i = 0; i < pos.length; i += 3) {
    const x = pos[i], y = pos[i + 1], z = pos[i + 2];
    pos[i] = m[0] * x + m[4] * y + m[8] * z + m[12];
    pos[i + 1] = m[1] * x + m[5] * y + m[9] * z + m[13];
    pos[i + 2] = m[2] * x + m[6] * y + m[10] * z + m[14];
  }
  const applyVec = (arr) => {
    if (!arr) return;
    for (let i = 0; i < arr.length; i += 3) {
      const x = arr[i], y = arr[i + 1], z = arr[i + 2];
      const nx = m[0] * x + m[4] * y + m[8] * z;
      const ny = m[1] * x + m[5] * y + m[9] * z;
      const nz = m[2] * x + m[6] * y + m[10] * z;
      const len = Math.hypot(nx, ny, nz);
      if (len > 1e-7) {
        arr[i] = nx / len; arr[i + 1] = ny / len; arr[i + 2] = nz / len;
      }
    }
  };
  applyVec(decoded.normals);
  applyVec(decoded.tangents);
  applyVec(decoded.bitangents);
}

module.exports = {
  isValidMat16,
  readMatTable,
  readTrack,
  parseSkinRig,
  eulerZYXToQuat,
  ensureQuatContinuity,
  propAt,
  isConstantChannel,
  buildSampleTimes,
  shouldScaleAccessoryVertices,
  evalObjWorldAt,
  invertMat4,
  mat4ToTRS,
  inferBoneParents,
  buildSkeletonAndAnimations,
  normalizeStaticMeshTransform,
  unitRotationMeshTransform,
  applyMatrixToMesh,
};
