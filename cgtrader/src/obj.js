'use strict';

const fs = require('fs');
const path = require('path');
const { decodeMesh } = require('./mesh');

function sanitizeName(value) {
  return String(value || '')
    .split('')
    .map((ch) => (/[A-Za-z0-9._-]/.test(ch) ? ch : '_'))
    .join('');
}

class BufferedWriter {
  constructor(filePath) {
    this.fd = fs.openSync(filePath, 'w');
    this.parts = [];
    this.size = 0;
    this.bytes = 0;
  }

  write(text) {
    this.parts.push(text);
    this.size += text.length;
    if (this.size >= 1024 * 1024) this.flush();
  }

  flush() {
    if (!this.parts.length) return;
    const buf = Buffer.from(this.parts.join(''), 'utf8');
    fs.writeSync(this.fd, buf);
    this.bytes += buf.length;
    this.parts = [];
    this.size = 0;
  }

  close() {
    this.flush();
    fs.closeSync(this.fd);
  }
}

function exportObj(parsed, scene, outDir, options = {}) {
  const archive = parsed.byName;
  const baseName = options.baseName || 'model';
  const texDir = path.join(outDir, 'textures');
  fs.mkdirSync(texDir, { recursive: true });
  const objPath = path.join(outDir, `${baseName}.obj`);
  const mtlPath = path.join(outDir, `${baseName}.mtl`);

  const copied = new Map();
  let textureCount = 0;

  function copyTexture(name) {
    if (!name) return null;
    if (copied.has(name)) return copied.get(name);
    const entry = archive.get(name);
    if (!entry) { copied.set(name, null); return null; }
    let fileName = sanitizeName(path.basename(name));
    if (!fileName) fileName = 'texture.bin';
    let rel = `textures/${fileName}`;
    let clash = 1;
    while (fs.existsSync(path.join(outDir, rel)) && !copied.has(name)) {
      const existing = fs.readFileSync(path.join(outDir, rel));
      if (existing.equals(entry.data)) break;
      rel = `textures/${clash}_${fileName}`;
      clash += 1;
    }
    const target = path.join(outDir, rel);
    if (!fs.existsSync(target)) {
      fs.writeFileSync(target, entry.data);
    }
    textureCount += 1;
    copied.set(name, rel);
    return rel;
  }

  const materials = Array.isArray(scene.materials) ? scene.materials : [];
  const materialByName = new Map();
  const mtl = [];
  const writtenMaterials = new Set();
  function ensureMaterial(material) {
    if (!material) return;
    const mtlName = sanitizeName(material.name) || 'material';
    if (writtenMaterials.has(mtlName)) return;
    writtenMaterials.add(mtlName);
    mtl.push(`newmtl ${mtlName}`);
    mtl.push('Kd 1.0 1.0 1.0');
    if (material.blend === 'alpha' || material.blend === 'add') mtl.push('d 0.999');
    const albedo = copyTexture(material.albedoTex);
    if (albedo) mtl.push(`map_Kd ${albedo}`);
    const alpha = copyTexture(material.alphaTex);
    if (alpha) mtl.push(`map_d ${alpha}`);
    const normal = copyTexture(material.normalTex);
    if (normal) { mtl.push(`map_Bump ${normal}`); mtl.push(`bump ${normal}`); }
    const refl = copyTexture(material.reflectivityTex);
    if (refl) mtl.push(`map_Ks ${refl}`);
    const gloss = copyTexture(material.glossTex);
    if (gloss) mtl.push(`map_Ns ${gloss}`);
    mtl.push('');
  }
  for (const m of materials) {
    if (!m || !m.name) continue;
    materialByName.set(m.name, m);
    ensureMaterial(m);
  }

  const writer = new BufferedWriter(objPath);
  try {
  writer.write(`mtllib ${baseName}.mtl\n`);
  let vertexBase = 1, texBase = 1, normalBase = 1;
  let vertexTotal = 0, triangleTotal = 0, meshTotal = 0;

  const meshDescs = Array.isArray(scene.meshes) ? scene.meshes : [];
  for (const meshDesc of meshDescs) {
    const entry = archive.get(meshDesc.file);
    if (!entry) throw new Error(`mesh dosyası arşivde yok: ${meshDesc.file}`);
    const decoded = decodeMesh(entry.data, meshDesc);
    writer.write(`\no ${sanitizeName(meshDesc.name) || 'mesh'}\n`);

    // Marmoset .mview vertices/normals are already in world space; do not re-apply meshDesc.transform.
    const p = decoded.positions;
    for (let i = 0; i < p.length; i += 3) {
      writer.write(`v ${p[i]} ${p[i + 1]} ${p[i + 2]}\n`);
    }
    const uv = decoded.texcoords;
    const hasUv = uv.length >= (p.length / 3) * 2;
    if (hasUv) {
      for (let i = 0; i < uv.length; i += 2) writer.write(`vt ${uv[i]} ${uv[i + 1]}\n`);
    }
    const n = decoded.normals;
    const hasNormal = n.length >= p.length;
    if (hasNormal) {
      for (let i = 0; i < n.length; i += 3) {
        writer.write(`vn ${n[i]} ${n[i + 1]} ${n[i + 2]}\n`);
      }
    }

    const subMeshes = Array.isArray(meshDesc.subMeshes) ? meshDesc.subMeshes : [];
    for (const sub of subMeshes) {
      writer.write(`usemtl ${sanitizeName(sub.material) || 'material'}\n`);
      ensureMaterial(materialByName.get(sub.material));
      const first = Number(sub.firstIndex) || 0;
      const count = Number(sub.indexCount) || 0;
      const end = Math.min(first + count, decoded.indices.length);
      for (let i = first; i + 2 < end; i += 3) {
        const ia = decoded.indices[i];
        const ib = decoded.indices[i + 1];
        const ic = decoded.indices[i + 2];
        const fmt = (idx) => {
          const v = idx + vertexBase;
          if (hasUv && hasNormal) return `${v}/${idx + texBase}/${idx + normalBase}`;
          if (hasUv) return `${v}/${idx + texBase}`;
          if (hasNormal) return `${v}//${idx + normalBase}`;
          return `${v}`;
        };
        writer.write(`f ${fmt(ia)} ${fmt(ib)} ${fmt(ic)}\n`);
        triangleTotal += 1;
      }
    }
    vertexBase += p.length / 3;
    if (hasUv) texBase += uv.length / 2;
    if (hasNormal) normalBase += n.length / 3;
    vertexTotal += p.length / 3;
    meshTotal += 1;
  }
  } finally {
    writer.close();
  }
  fs.writeFileSync(mtlPath, mtl.join('\n'));
  return {
    bytes: writer.bytes,
    meshes: meshTotal,
    vertices: vertexTotal,
    triangles: triangleTotal,
    materials: writtenMaterials.size,
    textures: textureCount,
  };
}

module.exports = { exportObj, sanitizeName };
