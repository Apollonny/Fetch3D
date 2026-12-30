'use strict';

const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { exportGlb, BufferBuilder, buildTangents } = require('../src/glb');

function encodeUnit(x, y, z) {
  const rawX = Math.round(((x + 1) / 2) * 32767.4);
  let rawY = Math.round(((y + 1) / 2) * 32767.4);
  if (z < 0) rawY += 32768;
  return [rawX, rawY];
}

function makeTriMesh(verts, indices) {
  const buf = Buffer.alloc(indices.length * 2 + verts.length * 32);
  let p = 0;
  for (const idx of indices) { buf.writeUInt16LE(idx, p); p += 2; }
  const [tx, ty] = encodeUnit(1, 0, 0);
  const [bx, by] = encodeUnit(0, 1, 0);
  const [nx, ny] = encodeUnit(0, 0, 1);
  for (const [x, y, z, u, v] of verts) {
    buf.writeFloatLE(x, p); buf.writeFloatLE(y, p + 4); buf.writeFloatLE(z, p + 8);
    buf.writeFloatLE(u, p + 12); buf.writeFloatLE(v, p + 16);
    buf.writeUInt16LE(tx, p + 20); buf.writeUInt16LE(ty, p + 22);
    buf.writeUInt16LE(bx, p + 24); buf.writeUInt16LE(by, p + 26);
    buf.writeUInt16LE(nx, p + 28); buf.writeUInt16LE(ny, p + 30);
    p += 32;
  }
  return buf;
}

test('BufferBuilder.pushIndices picks u16 vs u32 and respects knownMax', () => {
  const bb = new BufferBuilder();
  const a1 = bb.pushIndices(new Uint32Array([0, 1, 2]), 2);
  const a2 = bb.pushIndices(new Uint32Array([0, 1, 70000]), 70000);
  assert.equal(bb.accessors[a1].componentType, 5123);
  assert.equal(bb.accessors[a2].componentType, 5125);
});

test('BufferBuilder.pushPositions ignores NaN in min/max', () => {
  const bb = new BufferBuilder();
  const a = bb.pushPositions(new Float32Array([0, 1, 2, NaN, -1, 5]));
  assert.deepEqual(bb.accessors[a].min, [0, -1, 2]);
  assert.deepEqual(bb.accessors[a].max, [0, 1, 5]);
});

test('buildTangents outputs unit vector even for degenerate zero normal', () => {
  const out = buildTangents(new Float32Array([0, 0, 0]), new Float32Array([0, 0, 0]), new Float32Array([0, 0, 0]));
  const len = Math.hypot(out[0], out[1], out[2]);
  assert.ok(Math.abs(len - 1) < 1e-6);
  assert.ok(out[3] === 1 || out[3] === -1);
});

test('exportGlb deduplicates identical images, sets Fetch3D generator, and aligns chunks', () => {
  const samePng = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1, 2, 3, 4]);
  const meshBuf = makeTriMesh([[0, 0, 0, 0, 0], [1, 0, 0, 1, 0], [0, 1, 0, 0, 1]], [0, 1, 2]);
  const byName = new Map([
    ['m.dat', { data: meshBuf }],
    ['a.png', { data: samePng }],
    ['b.png', { data: Buffer.from(samePng) }],
  ]);
  const scene = {
    metaData: { title: 'Test' },
    materials: [
      { name: 'm1', albedoTex: 'a.png' },
      { name: 'm2', albedoTex: 'b.png' },
    ],
    meshes: [{
      name: 'tri',
      file: 'm.dat',
      vertexCount: 3,
      indexCount: 3,
      indexTypeSize: 2,
      subMeshes: [{ material: 'm1', firstIndex: 0, indexCount: 3 }],
    }],
  };
  const out = path.join(os.tmpdir(), `fetch3d_glb_test_${process.pid}.glb`);
  try {
    const info = exportGlb({ byName }, scene, out);
    assert.equal(info.images, 1);
    assert.equal(info.textures, 1);
    const glb = fs.readFileSync(out);
    assert.equal(glb.readUInt32LE(0), 0x46546c67);
    assert.equal(glb.readUInt32LE(8), glb.length);
    const jsonLen = glb.readUInt32LE(12);
    assert.equal(jsonLen % 4, 0);
    const doc = JSON.parse(glb.subarray(20, 20 + jsonLen).toString('utf8'));
    assert.equal(doc.asset.generator, 'Fetch3D');
    assert.equal(doc.buffers[0].byteLength % 4, 0);
  } finally {
    fs.rmSync(out, { force: true });
  }
});

test('exportGlb omits empty textures/images/samplers when untextured', () => {
  const meshBuf = makeTriMesh([[0, 0, 0, 0, 0], [1, 0, 0, 1, 0], [0, 1, 0, 0, 1]], [0, 1, 2]);
  const scene = {
    materials: [{ name: 'plain' }],
    meshes: [{ name: 'tri', file: 'm.dat', vertexCount: 3, indexCount: 3, indexTypeSize: 2, subMeshes: [{ material: 'plain', firstIndex: 0, indexCount: 3 }] }],
  };
  const out = path.join(os.tmpdir(), `fetch3d_glb_plain_${process.pid}.glb`);
  try {
    const info = exportGlb({ byName: new Map([['m.dat', { data: meshBuf }]]) }, scene, out);
    assert.equal(info.textures, 0);
    const glb = fs.readFileSync(out);
    const jsonLen = glb.readUInt32LE(12);
    const doc = JSON.parse(glb.subarray(20, 20 + jsonLen).toString('utf8'));
    assert.equal(doc.textures, undefined);
    assert.equal(doc.images, undefined);
    assert.equal(doc.samplers, undefined);
  } finally {
    fs.rmSync(out, { force: true });
  }
});

function makeTrack(props) {
  let total = 0;
  for (const p of props) total += p.length;
  const buf = Buffer.alloc(4 + props.length * 4 + total * 4);
  buf.writeUInt32LE(props.length, 0);
  let off = 4 + props.length * 4;
  for (let i = 0; i < props.length; i++) {
    buf.writeUInt16LE(props[i].length, 4 + i * 4);
    buf.writeUInt8(2, 4 + i * 4 + 2);
    buf.writeUInt8(1, 4 + i * 4 + 3);
    for (const v of props[i]) { buf.writeFloatLE(v, off); off += 4; }
  }
  return buf;
}

test('exportGlb supplies fallback vertexCount to 1-bone rigid accessory with infCount=0', () => {
  const meshBuf = makeTriMesh([[0, 0, 0, 0, 0], [1, 0, 0, 1, 0], [0, 1, 0, 0, 1]], [0, 1, 2]);
  // Rigid 1-bone rig with numVerts=0, numInf=0, bones[0].infCount=0 -> requires fallbackVerts=3.
  const rigBuf = Buffer.alloc(24 + 28);
  rigBuf.writeUInt32LE(1, 0);
  rigBuf.writeUInt32LE(0, 4);
  rigBuf.writeUInt32LE(0, 8);
  rigBuf.writeUInt32LE(1, 12);
  rigBuf.writeUInt32LE(0, 24);      // infCount = 0
  rigBuf.writeUInt32LE(0, 24 + 8);  // objIdx = 0 (bone)
  rigBuf.writeUInt32LE(0, 24 + 20); // matTableIdx = 0
  const matBuf = Buffer.alloc(64);
  [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1].forEach((v, i) => matBuf.writeFloatLE(v, i * 4));
  const boneTrack = makeTrack([[0, 0.5, 1], [0], [0], [0], [0], [0], [1], [1], [1]]);
  const meshTrack = makeTrack([[0], [0], [0], [0], [0], [0], [1], [1], [1]]);
  const scene = {
    materials: [{ name: 'm' }],
    meshes: [{ name: 'hat', file: 'm.dat', vertexCount: 3, indexCount: 3, indexTypeSize: 2, subMeshes: [{ material: 'm', firstIndex: 0, indexCount: 3 }] }],
    AnimData: {
      hasAnimData: true,
      sceneScale: 1,
      meshIDs: [{ partIndex: 1 }],
      skinningRigs: [{ file: 'SkinRig0.dat' }],
      animations: [{
        name: 'Take1',
        originalFPS: 30,
        length: 0.1,
        animatedObjects: [
          { partName: 'HeadBone', parentIndex: 0, skinningRigIndex: -1, modelPartFPS: 30, startTime: 0, endTime: 0.1, file: 't0.dat' },
          { partName: 'hat', parentIndex: 0, skinningRigIndex: 0, modelPartFPS: 30, startTime: 0, endTime: 0.1, file: 't1.dat' },
        ],
      }],
    },
  };
  const byName = new Map([
    ['m.dat', { data: meshBuf }],
    ['SkinRig0.dat', { data: rigBuf }],
    ['MatTable.bin', { data: matBuf }],
    ['t0.dat', { data: boneTrack }],
    ['t1.dat', { data: meshTrack }],
  ]);
  const out = path.join(os.tmpdir(), `fetch3d_glb_rigid_${process.pid}.glb`);
  try {
    const info = exportGlb({ byName }, scene, out);
    assert.equal(info.skins, 1);
    assert.equal(info.animations, 1);
    const glb = fs.readFileSync(out);
    const doc = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.ok(doc.meshes[0].primitives[0].attributes.JOINTS_0 !== undefined);
    assert.ok(doc.meshes[0].primitives[0].attributes.WEIGHTS_0 !== undefined);
  } finally {
    fs.rmSync(out, { force: true });
  }
});

test('exportGlb exports object animations even when scene has no SkinRig', () => {
  const meshBuf = makeTriMesh([[0, 0, 0, 0, 0], [1, 0, 0, 1, 0], [0, 1, 0, 0, 1]], [0, 1, 2]);
  const propTrack = makeTrack([[0, 1, 2, 3], [0], [0], [0], [0, 30, 60, 90], [0], [1], [1], [1]]);
  const scene = {
    materials: [{ name: 'm' }],
    meshes: [{ name: 'spinner', file: 'm.dat', vertexCount: 3, indexCount: 3, indexTypeSize: 2, subMeshes: [{ material: 'm', firstIndex: 0, indexCount: 3 }] }],
    AnimData: {
      hasAnimData: true,
      sceneScale: 1,
      meshIDs: [{ partIndex: 0 }],
      skinningRigs: [],
      animations: [{
        name: 'Spin',
        originalFPS: 30,
        length: 0.2,
        animatedObjects: [
          { partName: 'spinner', parentIndex: 0, skinningRigIndex: -1, modelPartFPS: 30, startTime: 0, endTime: 0.2, file: 't0.dat' },
        ],
      }],
    },
  };
  const byName = new Map([
    ['m.dat', { data: meshBuf }],
    ['t0.dat', { data: propTrack }],
  ]);
  const out = path.join(os.tmpdir(), `fetch3d_glb_objanim_${process.pid}.glb`);
  try {
    const info = exportGlb({ byName }, scene, out);
    assert.equal(info.skins, 0);
    assert.equal(info.animations, 1);
    const glb = fs.readFileSync(out);
    const jsonLen = glb.readUInt32LE(12);
    const doc = JSON.parse(glb.subarray(20, 20 + jsonLen).toString('utf8'));
    assert.equal(doc.skins, undefined);
    assert.equal(doc.animations.length, 1);
    assert.equal(doc.animations[0].channels.length, 2); // translation + rotation
    const binStart = 20 + jsonLen + 8;
    for (const s of doc.animations[0].samplers) {
      const inAcc = doc.accessors[s.input];
      const outAcc = doc.accessors[s.output];
      assert.equal(inAcc.count, outAcc.count);
      const bv = doc.bufferViews[inAcc.bufferView];
      const off = binStart + bv.byteOffset + (inAcc.byteOffset || 0);
      const times = new Float32Array(glb.buffer.slice(glb.byteOffset + off, glb.byteOffset + off + inAcc.count * 4));
      for (let i = 1; i < times.length; i++) assert.ok(times[i] > times[i - 1]);
    }
  } finally {
    fs.rmSync(out, { force: true });
  }
});

test('exportGlb keeps opaque JPEG material OPAQUE when blend:"alpha" has no alphaTex', () => {
  const meshBuf = makeTriMesh([[0, 0, 0, 0, 0], [1, 0, 0, 1, 0], [0, 1, 0, 0, 1]], [0, 1, 2]);
  const fakeJpg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0, 0x10, 0x4a, 0x46, 0x49, 0x46, 0, 1]);
  const scene = {
    materials: [{ name: '01 - Default', blend: 'alpha', alphaTest: 0, albedoTex: 'mat0_c.jpg' }],
    meshes: [{ name: 'loco', file: 'm.dat', vertexCount: 3, indexCount: 3, indexTypeSize: 2, subMeshes: [{ material: '01 - Default', firstIndex: 0, indexCount: 3 }] }],
  };
  const byName = new Map([
    ['m.dat', { data: meshBuf }],
    ['mat0_c.jpg', { data: fakeJpg }],
  ]);
  const out = path.join(os.tmpdir(), `fetch3d_glb_opaque_${process.pid}.glb`);
  try {
    exportGlb({ byName }, scene, out);
    const glb = fs.readFileSync(out);
    const doc = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.equal(doc.materials[0].alphaMode, undefined);
  } finally {
    fs.rmSync(out, { force: true });
  }
});

test('exportGlb maps Marmoset microfiber, aniso, and refractionParams to glTF 2.0 extensions', () => {
  const meshBuf = makeTriMesh([[0, 0, 0, 0, 0], [1, 0, 0, 1, 0], [0, 1, 0, 0, 1]], [0, 1, 2]);
  const scene = {
    materials: [
      { name: 'Cape', microfiber: true, microfiberParams: { fresnelColor: [1.3, 0.2, 0.2, 0.5], fresnelGlossMask: 0.4 } },
      { name: 'Hair', aniso: true, anisoParams: { tangent: [0, 1, 0], strength: 0.85 } },
      { name: 'Glass', refraction: true, refractionParams: { IOR: 1.52, tint: [0.9, 0.95, 1.0] } },
    ],
    meshes: [{
      name: 'm',
      file: 'm.dat',
      vertexCount: 3,
      indexCount: 3,
      indexTypeSize: 2,
      subMeshes: [
        { material: 'Cape', firstIndex: 0, indexCount: 3 },
        { material: 'Hair', firstIndex: 0, indexCount: 3 },
        { material: 'Glass', firstIndex: 0, indexCount: 3 },
      ],
    }],
  };
  const out = path.join(os.tmpdir(), `fetch3d_glb_ext_${process.pid}.glb`);
  try {
    exportGlb({ byName: new Map([['m.dat', { data: meshBuf }]]) }, scene, out);
    const glb = fs.readFileSync(out);
    const doc = JSON.parse(glb.subarray(20, 20 + glb.readUInt32LE(12)).toString('utf8'));
    assert.ok(doc.extensionsUsed.includes('KHR_materials_sheen'));
    assert.ok(doc.extensionsUsed.includes('KHR_materials_anisotropy'));
    assert.ok(doc.extensionsUsed.includes('KHR_materials_ior'));
    assert.ok(doc.materials[0].extensions.KHR_materials_sheen);
    assert.equal(doc.materials[1].extensions.KHR_materials_anisotropy.anisotropyStrength, 0.85);
    assert.ok(Math.abs(doc.materials[1].extensions.KHR_materials_anisotropy.anisotropyRotation - Math.PI / 2) < 1e-6);
    assert.equal(doc.materials[2].extensions.KHR_materials_ior.ior, 1.52);
    assert.equal(doc.materials[2].alphaMode, 'BLEND');
  } finally {
    fs.rmSync(out, { force: true });
  }
});
