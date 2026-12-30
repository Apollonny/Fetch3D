'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const {
  isValidMat16,
  readTrack,
  parseSkinRig,
  eulerZYXToQuat,
  ensureQuatContinuity,
  isConstantChannel,
  buildSampleTimes,
  shouldScaleAccessoryVertices,
  invertMat4,
  mat4ToTRS,
  inferBoneParents,
  unitRotationMeshTransform,
} = require('../src/anim');

function makeRigidRig(vertCount, objIdx, matIdx) {
  const buf = Buffer.alloc(24 + 28);
  buf.writeUInt32LE(1, 0);
  buf.writeUInt32LE(0, 4);
  buf.writeUInt32LE(0, 8);
  buf.writeUInt32LE(69, 12);
  buf.writeUInt32LE(vertCount, 24);
  buf.writeUInt32LE(objIdx, 24 + 8);
  buf.writeUInt32LE(matIdx, 24 + 20);
  return buf;
}

function makeMultiRig(numBones, vertCounts, pairs) {
  const numVerts = vertCounts.length;
  const numInf = pairs.length;
  const buf = Buffer.alloc(24 + numBones * 28 + numVerts + numInf * 6);
  buf.writeUInt32LE(numBones, 0);
  buf.writeUInt32LE(numVerts, 4);
  buf.writeUInt32LE(numInf, 8);
  buf.writeUInt32LE(10, 12);
  for (let b = 0; b < numBones; b++) {
    buf.writeUInt32LE(b + 1, 24 + b * 28 + 8);
    buf.writeUInt32LE(b, 24 + b * 28 + 20);
  }
  const cOff = 24 + numBones * 28;
  for (let v = 0; v < numVerts; v++) buf[cOff + v] = vertCounts[v];
  const biOff = cOff + numVerts;
  const wOff = biOff + numInf * 2;
  for (let i = 0; i < numInf; i++) {
    buf.writeUInt16LE(pairs[i][0], biOff + i * 2);
    buf.writeFloatLE(pairs[i][1], wOff + i * 4);
  }
  return buf;
}

test('parseSkinRig handles 1-bone rigid accessory', () => {
  const rig = parseSkinRig(makeRigidRig(3, 36, 133));
  assert.equal(rig.numBones, 1);
  assert.equal(rig.numVerts, 3);
  assert.deepEqual([...rig.joints], [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
  assert.deepEqual([...rig.weights], [1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0]);
});

test('parseSkinRig keeps top 4 influences and normalizes', () => {
  const rig = parseSkinRig(makeMultiRig(5, [5], [[0, 0.05], [1, 0.4], [2, 0.2], [3, 0.25], [4, 0.1]]));
  assert.deepEqual([...rig.joints], [1, 3, 2, 4]);
  const sum = rig.weights[0] + rig.weights[1] + rig.weights[2] + rig.weights[3];
  assert.ok(Math.abs(sum - 1) < 1e-6);
  assert.ok(Math.abs(rig.weights[0] - 0.4 / 0.95) < 1e-5);
});

test('parseSkinRig rejects truncated buffer', () => {
  assert.equal(parseSkinRig(Buffer.alloc(12)), null);
});

test('eulerZYXToQuat matches Rz * Ry * Rx', () => {
  const q = eulerZYXToQuat(37, -52, 114);
  const [qx, qy, qz, qw] = q;
  const v = [1, 2, 3];
  const tx = 2 * (qy * v[2] - qz * v[1]);
  const ty = 2 * (qz * v[0] - qx * v[2]);
  const tz = 2 * (qx * v[1] - qy * v[0]);
  const rqv = [v[0] + qw * tx + (qy * tz - qz * ty), v[1] + qw * ty + (qz * tx - qx * tz), v[2] + qw * tz + (qx * ty - qy * tx)];
  const d = Math.PI / 180;
  const [cx, sx, cy, sy, cz, sz] = [Math.cos(37 * d), Math.sin(37 * d), Math.cos(-52 * d), Math.sin(-52 * d), Math.cos(114 * d), Math.sin(114 * d)];
  const rxv = [v[0], cx * v[1] - sx * v[2], sx * v[1] + cx * v[2]];
  const ryv = [cy * rxv[0] + sy * rxv[2], rxv[1], -sy * rxv[0] + cy * rxv[2]];
  const rzv = [cz * ryv[0] - sz * ryv[1], sz * ryv[0] + cz * ryv[1], ryv[2]];
  for (let i = 0; i < 3; i++) assert.ok(Math.abs(rqv[i] - rzv[i]) < 1e-6);
});

test('ensureQuatContinuity flips opposite hemisphere', () => {
  const q = ensureQuatContinuity([0, 0, 0, 1], [0, 0, 0.1, -0.99]);
  assert.ok(q[3] > 0);
  assert.equal(q[2], -0.1);
});

test('isConstantChannel detects constant vs varying tracks', () => {
  const props = [
    new Float32Array([1, 1, 1, 1]),
    new Float32Array([2, 2, 2.000001, 2]),
    new Float32Array([0, 0, 0, 0]),
    new Float32Array([0, 0.5, 1, 0]),
  ];
  assert.equal(isConstantChannel(props, [0, 1, 2]), true);
  assert.equal(isConstantChannel(props, [0, 1, 3]), false);
});

test('buildSampleTimes respects modelPartFPS over animation originalFPS', () => {
  const { times, fps } = buildSampleTimes(
    99,
    { modelPartFPS: 30, startTime: 0, endTime: 3.267 },
    { originalFPS: 60, length: 10 },
  );
  assert.equal(fps, 30);
  assert.equal(times.length, 99);
  assert.ok(Math.abs(times[0] - 0) < 1e-6);
  assert.ok(Math.abs(times[98] - 3.2666667) < 1e-4);
});

test('buildSampleTimes drops overflow frames instead of emitting duplicate timestamps', () => {
  const { times, count } = buildSampleTimes(
    120,
    { modelPartFPS: 30, startTime: 0, endTime: 2.0 },
    { originalFPS: 30, length: 2.0 },
  );
  assert.equal(count, 61);
  assert.equal(times.length, 61);
  for (let i = 1; i < times.length; i++) {
    assert.ok(times[i] > times[i - 1], `non-increasing at ${i}: ${times[i - 1]} >= ${times[i]}`);
  }
  assert.ok(times[times.length - 1] <= 2.0001);
});

test('buildSampleTimes emits zero frames when start >= maxT', () => {
  const res = buildSampleTimes(
    10,
    { modelPartFPS: 30, startTime: 3.0, endTime: 5.0 },
    { originalFPS: 30, length: 2.0 },
  );
  assert.equal(res.count, 0);
  assert.equal(res.times.length, 0);

  const eq = buildSampleTimes(
    10,
    { modelPartFPS: 30, startTime: 2.0, endTime: 2.0 },
    { originalFPS: 30, length: 2.0 },
  );
  assert.equal(eq.count, 0);
  assert.equal(eq.times.length, 0);
});

test('readTrack handles NaN-safe finite fallback and >9 props', () => {
  const buf = Buffer.alloc(4 + 10 * 4 + 9 * 4);
  buf.writeUInt32LE(10, 0);
  for (let i = 0; i < 9; i++) {
    buf.writeUInt16LE(1, 4 + i * 4);
    buf.writeFloatLE(i + 1, 4 + 40 + i * 4);
  }
  buf.writeUInt16LE(0, 4 + 9 * 4);
  const p = readTrack(buf);
  assert.equal(p.length, 9);
  assert.equal(p[0][0], 1);
  assert.equal(p[8][0], 9);
});

test('isValidMat16 rejects NaN and short arrays', () => {
  const id = new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1]);
  assert.equal(isValidMat16(id), true);
  id[5] = NaN;
  assert.equal(isValidMat16(id), false);
  assert.equal(isValidMat16([1, 2, 3]), false);
});

test('shouldScaleAccessoryVertices detects meter accessory on cm skeleton', () => {
  const sc = 0.01;
  const boneWorld = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 170, 0, 1];
  const rawIbm = new Float32Array([1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 10, 0, 1]);
  const pos = new Float32Array([-0.1, -0.1, -0.1, 0.1, 0.1, 0.1]);
  const meshDesc = { minBound: [-0.1, 1.7, -0.1], maxBound: [0.1, 1.9, 0.1] };
  assert.equal(shouldScaleAccessoryVertices(rawIbm, boneWorld, pos, meshDesc, sc), true);
  // Already cm-sized accessory must stay untouched.
  const cmPos = new Float32Array([-10, -10, -10, 10, 10, 10]);
  assert.equal(shouldScaleAccessoryVertices(rawIbm, boneWorld, cmPos, meshDesc, sc), false);
});

test('unitRotationMeshTransform strips baked scale while keeping translation', () => {
  const m = [-0.32, 0, 0, 0, 0, 0, 0.32, 0, 0, -0.32, 0, 0, 1.2, 2.3, 3.4, 1];
  const u = unitRotationMeshTransform(m);
  assert.ok(Math.abs(Math.hypot(u[0], u[1], u[2]) - 1) < 1e-6);
  assert.equal(u[0], -1);
  assert.deepEqual(u.slice(12, 16), [1.2, 2.3, 3.4, 1]);
});

test('invertMat4 and mat4ToTRS round-trip TRS matrix exactly', () => {
  const q = eulerZYXToQuat(25, -40, 60);
  const [x, y, z, w] = q;
  const m = [
    2 * (1 - 2 * (y * y + z * z)), 2 * 2 * (x * y + z * w), 2 * 2 * (x * z - y * w), 0,
    2 * 2 * (x * y - z * w), 2 * (1 - 2 * (x * x + z * z)), 2 * 2 * (y * z + x * w), 0,
    2 * 2 * (x * z + y * w), 2 * 2 * (y * z - x * w), 2 * (1 - 2 * (x * x + y * y)), 0,
    3, -4, 5, 1,
  ];
  const inv = invertMat4(m);
  assert.ok(inv);
  const dec = mat4ToTRS(m);
  assert.ok(Math.abs(dec.t[0] - 3) < 1e-6);
  assert.ok(Math.abs(dec.s[0] - 2) < 1e-5);
  const dot = Math.abs(dec.q[0] * q[0] + dec.q[1] * q[1] + dec.q[2] * q[2] + dec.q[3] * q[3]);
  assert.ok(dot > 0.999999);
});

test('inferBoneParents reconstructs humanoid and numbered chains without cycles', () => {
  const animObjs = [
    { partName: 'RootNode' },
    { partName: 'bip Pelvis004' },
    { partName: 'bip Spine004' },
    { partName: 'bip Head004' },
    { partName: 'bip R Thigh004' },
    { partName: 'bip R Calf004' },
    { partName: 'b_Tail_00' },
    { partName: 'b_Tail_01' },
    { partName: 'b_Tail_02' },
    { partName: 'bip R Finger1' },
    { partName: 'bip R Finger11' },
  ];
  const p = inferBoneParents([1, 2, 3, 4, 5, 6, 7, 8, 9, 10], animObjs);
  assert.equal(p.get(2), 1);  // Spine -> Pelvis
  assert.equal(p.get(3), 2);  // Head -> Spine
  assert.equal(p.get(4), 1);  // R Thigh -> Pelvis
  assert.equal(p.get(5), 4);  // R Calf -> R Thigh
  assert.equal(p.get(7), 6);  // Tail_01 -> Tail_00
  assert.equal(p.get(8), 7);  // Tail_02 -> Tail_01
  assert.equal(p.get(10), 9); // Finger11 -> Finger1
});
