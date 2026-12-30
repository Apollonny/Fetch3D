'use strict';

// Marmoset "mset" mesh payload, as referenced by scene.json entries:
//   [indices][wire indices][per-vertex: pos f32x3, uv f32x2, (uv2 f32x2), tangent 2xu16, bitangent 2xu16, normal 2xu16, (rgba u8x4)]
// UV V is flipped to match glTF/OBJ convention.
function unpackUnitVector(rawX, rawY) {
  let y = rawY;
  const zNegative = y >= 32768;
  if (zNegative) y -= 32768;
  const x = (rawX / 32767.4) * 2.0 - 1.0;
  const ny = (y / 32767.4) * 2.0 - 1.0;
  const zSq = Math.max(0, 1.0 - (x * x + ny * ny));
  let z = Math.sqrt(zSq);
  if (zNegative) z = -z;
  return normalize3([x, ny, z]);
}

function decodeMesh(bytes, desc) {
  const indexCount = Number(desc.indexCount) || 0;
  const indexTypeSize = Number(desc.indexTypeSize) || 2;
  const wireCount = Number(desc.wireCount) || 0;
  const vertexCount = Number(desc.vertexCount) || 0;
  if (indexTypeSize !== 2 && indexTypeSize !== 4) {
    throw new Error(`desteklenmeyen indeks boyutu: ${indexTypeSize}`);
  }
  const hasSecondaryUv = (Number(desc.secondaryTexCoord) || 0) > 0;
  const hasVertexColor = (Number(desc.vertexColor) || 0) > 0;

  const stride = 32 + (hasSecondaryUv ? 8 : 0) + (hasVertexColor ? 4 : 0);
  const indexBytes = indexCount * indexTypeSize;
  const wireBytes = wireCount * indexTypeSize;
  const needed = indexBytes + wireBytes + vertexCount * stride;
  if (bytes.length < needed) {
    throw new Error(`${desc.file}: mesh verisi kısa (${bytes.length} < ${needed})`);
  }

  let pos = 0;
  const indices = new Uint32Array(indexCount);
  if (indexTypeSize === 2) {
    for (let i = 0; i < indexCount; i++, pos += 2) indices[i] = bytes.readUInt16LE(pos);
  } else {
    for (let i = 0; i < indexCount; i++, pos += 4) indices[i] = bytes.readUInt32LE(pos);
  }
  pos += wireBytes;

  const positions = new Float32Array(vertexCount * 3);
  const normals = new Float32Array(vertexCount * 3);
  const tangents = new Float32Array(vertexCount * 3);
  const bitangents = new Float32Array(vertexCount * 3);
  const texcoords = new Float32Array(vertexCount * 2);
  const secondaryUv = hasSecondaryUv ? new Float32Array(vertexCount * 2) : null;
  const colors = hasVertexColor ? new Float32Array(vertexCount * 4) : null;

  for (let i = 0; i < vertexCount; i++) {
    const p = pos;
    const x = bytes.readFloatLE(p);
    const y = bytes.readFloatLE(p + 4);
    const z = bytes.readFloatLE(p + 8);
    const u = bytes.readFloatLE(p + 12);
    const v = -bytes.readFloatLE(p + 16);
    positions[i * 3] = x; positions[i * 3 + 1] = y; positions[i * 3 + 2] = z;
    texcoords[i * 2] = u; texcoords[i * 2 + 1] = v;

    let o = p + 20;
    if (hasSecondaryUv) {
      secondaryUv[i * 2] = bytes.readFloatLE(o);
      secondaryUv[i * 2 + 1] = -bytes.readFloatLE(o + 4);
      o += 8;
    }
    const t = unpackUnitVector(bytes.readUInt16LE(o), bytes.readUInt16LE(o + 2));
    const bt = unpackUnitVector(bytes.readUInt16LE(o + 4), bytes.readUInt16LE(o + 6));
    const n = unpackUnitVector(bytes.readUInt16LE(o + 8), bytes.readUInt16LE(o + 10));
    o += 12;
    tangents[i * 3] = t[0]; tangents[i * 3 + 1] = t[1]; tangents[i * 3 + 2] = t[2];
    bitangents[i * 3] = bt[0]; bitangents[i * 3 + 1] = bt[1]; bitangents[i * 3 + 2] = bt[2];
    normals[i * 3] = n[0]; normals[i * 3 + 1] = n[1]; normals[i * 3 + 2] = n[2];

    if (hasVertexColor) {
      colors[i * 4] = bytes[o] / 255;
      colors[i * 4 + 1] = bytes[o + 1] / 255;
      colors[i * 4 + 2] = bytes[o + 2] / 255;
      colors[i * 4 + 3] = bytes[o + 3] / 255;
      o += 4;
    }
    pos = p + stride;
  }

  return { positions, normals, tangents, bitangents, texcoords, secondaryUv, colors, indices };
}

function normalize3(v) {
  const len = Math.hypot(v[0], v[1], v[2]);
  if (len <= 1e-7) return v;
  return [v[0] / len, v[1] / len, v[2] / len];
}

module.exports = { decodeMesh, unpackUnitVector, normalize3 };
