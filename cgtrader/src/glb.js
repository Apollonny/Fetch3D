'use strict';

const fs = require('fs');
const crypto = require('crypto');
const { mimeForName, decodeRGBA, convertSpecGlossToMetalRough, mergeAlpha, classifyAlpha, extractSubTexture } = require('./images');
const { decodeMesh } = require('./mesh');
const {
  isValidMat16,
  readMatTable,
  parseSkinRig,
  shouldScaleAccessoryVertices,
  evalObjWorldAt,
  isConstantChannel,
  buildSkeletonAndAnimations,
  normalizeStaticMeshTransform,
  unitRotationMeshTransform,
  applyMatrixToMesh,
  readTrack,
} = require('./anim');

const GLB_MAGIC = 0x46546c67;
const CHUNK_JSON = 0x4e4f534a;
const CHUNK_BIN = 0x004e4942;

class BufferBuilder {
  constructor() {
    this.chunks = [];
    this.byteLength = 0;
    this.bufferViews = [];
    this.accessors = [];
  }

  align4() {
    const pad = (4 - (this.byteLength % 4)) % 4;
    if (pad) {
      this.chunks.push(Buffer.alloc(pad));
      this.byteLength += pad;
    }
  }

  pushView(bytes, target) {
    this.align4();
    const offset = this.byteLength;
    const buf = Buffer.isBuffer(bytes) ? bytes : Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    this.chunks.push(buf);
    this.byteLength += buf.length;
    const view = { buffer: 0, byteOffset: offset, byteLength: buf.length };
    if (target) view.target = target;
    const index = this.bufferViews.length;
    this.bufferViews.push(view);
    return index;
  }

  pushAccessor(typedArray, componentType, type, target, minMax) {
    const bytes = Buffer.from(typedArray.buffer, typedArray.byteOffset, typedArray.byteLength);
    const view = this.pushView(bytes, target);
    const count = typedArray.length / ({ SCALAR: 1, VEC2: 2, VEC3: 3, VEC4: 4, MAT4: 16 }[type]);
    const accessor = { bufferView: view, byteOffset: 0, componentType, count, type };
    if (minMax) {
      accessor.min = minMax.min;
      accessor.max = minMax.max;
    }
    const index = this.accessors.length;
    this.accessors.push(accessor);
    return index;
  }

  pushPositions(positions) {
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    for (let i = 0; i < positions.length; i += 3) {
      for (let k = 0; k < 3; k++) {
        const v = positions[i + k];
        if (!Number.isFinite(v)) continue;
        if (v < min[k]) min[k] = v;
        if (v > max[k]) max[k] = v;
      }
    }
    if (!Number.isFinite(min[0])) { min.fill(0); max.fill(0); }
    return this.pushAccessor(positions, 5126, 'VEC3', 34962, { min, max });
  }

  pushIndices(indices, knownMax) {
    let maxIndex = knownMax;
    if (maxIndex === undefined) {
      maxIndex = 0;
      for (let i = 0; i < indices.length; i++) {
        if (indices[i] > maxIndex) maxIndex = indices[i];
      }
    }
    const arr = maxIndex <= 65535 ? new Uint16Array(indices) : (indices instanceof Uint32Array ? indices : new Uint32Array(indices));
    return this.pushAccessor(arr, maxIndex <= 65535 ? 5123 : 5125, 'SCALAR', 34963, null);
  }
}

function buildTangents(normals, tangents, bitangents) {
  const count = normals.length / 3;
  const out = new Float32Array(count * 4);
  for (let i = 0; i < count; i++) {
    const i3 = i * 3;
    const i4 = i * 4;
    const nx = normals[i3], ny = normals[i3 + 1], nz = normals[i3 + 2];
    const tx = tangents[i3], ty = tangents[i3 + 1], tz = tangents[i3 + 2];
    const bx = bitangents[i3], by = bitangents[i3 + 1], bz = bitangents[i3 + 2];
    // Gram-Schmidt orthogonalize T against N so glTF TANGENT stays valid.
    const dotNT = nx * tx + ny * ty + nz * tz;
    let ox = tx - nx * dotNT;
    let oy = ty - ny * dotNT;
    let oz = tz - nz * dotNT;
    let len = Math.hypot(ox, oy, oz);
    if (len < 1e-6) {
      // Degenerate tangent or normal: pick a guaranteed unit vector orthogonal to N.
      if (Math.abs(nx) < 0.9) { ox = 0; oy = -nz; oz = ny; }
      else { ox = -nz; oy = 0; oz = nx; }
      len = Math.hypot(ox, oy, oz);
      if (len < 1e-6) { ox = 1; oy = 0; oz = 0; len = 1; }
    }
    ox /= len; oy /= len; oz /= len;
    const cx = ny * oz - nz * oy;
    const cy = nz * ox - nx * oz;
    const cz = nx * oy - ny * ox;
    const w = (cx * bx + cy * by + cz * bz) < 0 ? -1 : 1;
    out[i4] = ox;
    out[i4 + 1] = oy;
    out[i4 + 2] = oz;
    out[i4 + 3] = w;
  }
  return out;
}

function imageBytes(archive, name) {
  const entry = archive.get(name);
  if (!entry) return null;
  return entry.data;
}

function exportGlb(parsed, scene, outPath, options = {}) {
  const archive = parsed.byName;
  const builder = new BufferBuilder();
  const gltf = {
    asset: { version: '2.0', generator: 'Fetch3D' },
    scene: 0,
    scenes: [],
    nodes: [],
    meshes: [],
    materials: [],
    textures: [],
    images: [],
    samplers: [{ magFilter: 9729, minFilter: 9987, wrapS: 10497, wrapT: 10497 }],
    accessors: [],
    bufferViews: [],
    buffers: [{ byteLength: 0 }],
  };

  const imageCache = new Map();
  const textureCache = new Map();
  const decodedCache = new WeakMap();
  const decodeCached = (buf) => {
    if (decodedCache.has(buf)) return decodedCache.get(buf);
    const img = decodeRGBA(buf);
    decodedCache.set(buf, img);
    return img;
  };
  const extensionsUsed = new Set();

  const meshDescs = Array.isArray(scene.meshes) ? scene.meshes : [];
  const doubleSidedMaterials = new Set();
  const materialHasUv2 = new Set();
  for (const meshDesc of meshDescs) {
    const hasUv2 = (Number(meshDesc && meshDesc.secondaryTexCoord) || 0) > 0;
    const isDouble = meshDesc && (meshDesc.cullBackFaces === 0 || meshDesc.cullBackFaces === false);
    for (const sub of (Array.isArray(meshDesc.subMeshes) ? meshDesc.subMeshes : [])) {
      if (!sub || !sub.material) continue;
      if (isDouble) doubleSidedMaterials.add(sub.material);
      if (hasUv2) materialHasUv2.add(sub.material);
    }
  }

  function contentHash(bytes) {
    return crypto.createHash('sha1').update(bytes).digest('hex');
  }

  function addImage(name, bytes, mime) {
    const key = contentHash(bytes);
    if (imageCache.has(key)) return imageCache.get(key);
    const view = builder.pushView(bytes, undefined);
    const imageIndex = gltf.images.length;
    gltf.images.push({ name, mimeType: mime, bufferView: view });
    imageCache.set(key, imageIndex);
    return imageIndex;
  }

  function addTexture(name, bytes, mime) {
    const key = contentHash(bytes);
    if (textureCache.has(key)) return textureCache.get(key);
    const imageIndex = addImage(name, bytes, mime);
    const textureIndex = gltf.textures.length;
    gltf.textures.push({ name, sampler: 0, source: imageIndex });
    textureCache.set(key, textureIndex);
    return textureIndex;
  }

  function addRawTexture(name) {
    const bytes = imageBytes(archive, name);
    if (!bytes) return null;
    return addTexture(name, bytes, mimeForName(name, bytes));
  }

  function stem(name) {
    return String(name || 'texture').replace(/\.[^.]+$/, '');
  }

  function buildMaterial(material) {
    const pbr = { metallicFactor: 1, roughnessFactor: 1 };
    let alphaMode;
    let alphaCutoff;

    const isRefractive = Boolean(material.refraction);
    const albedoBytes = imageBytes(archive, material.albedoTex);
    const alphaBytes = material.alphaTex ? imageBytes(archive, material.alphaTex) : null;
    const reflBytes = material.reflectivityTex ? imageBytes(archive, material.reflectivityTex) : null;
    const glossBytes = material.glossTex ? imageBytes(archive, material.glossTex) : null;

    if (!isRefractive && (reflBytes || glossBytes)) {
      const sg = convertSpecGlossToMetalRough(albedoBytes, reflBytes, glossBytes, alphaBytes, decodeCached);
      if (sg) {
        if (sg.baseColorPng) {
          const suffix = alphaBytes ? '_basecolor_rgba.png' : '_basecolor.png';
          const baseTex = addTexture(`${stem(material.albedoTex)}_${stem(material.reflectivityTex)}${suffix}`, sg.baseColorPng, 'image/png');
          pbr.baseColorTexture = { index: baseTex };
        }
        const mrTex = addTexture(`${stem(material.reflectivityTex || 'r')}_${stem(material.glossTex || 'g')}_metalrough.png`, sg.metallicRoughnessPng, 'image/png');
        pbr.metallicRoughnessTexture = { index: mrTex };
        if (sg.allZeroMetal) pbr.metallicFactor = 0;
      }
    }
    if (albedoBytes && !isRefractive && !pbr.baseColorTexture) {
      let baseTex = null;
      if (alphaBytes) {
        const merged = mergeAlpha(albedoBytes, alphaBytes, decodeCached);
        if (merged) baseTex = addTexture(`${stem(material.albedoTex)}_${stem(material.alphaTex)}_rgba.png`, merged.png, 'image/png');
      }
      if (baseTex === null) baseTex = addRawTexture(material.albedoTex);
      if (baseTex !== null) pbr.baseColorTexture = { index: baseTex };
    }

    const def = { name: material.name, pbrMetallicRoughness: pbr };

    const normalBytes = material.normalTex ? imageBytes(archive, material.normalTex) : null;
    if (normalBytes) {
      const normalTex = addRawTexture(material.normalTex);
      if (normalTex !== null) def.normalTexture = { index: normalTex };
    }

    // Refractive/cornea shells (e.g. Eyegluss_M, CorneaRTX) and additive layers without an alpha map
    // would otherwise render as opaque/milky shells over eyes/geometry in glTF.
    if (isRefractive) {
      alphaMode = 'BLEND';
      const rp = material.refractionParams || {};
      const tint = Array.isArray(rp.tint) && rp.tint.length >= 3
        ? rp.tint.map((v) => Math.max(0, Math.min(1, Number(v) || 1)))
        : [1, 1, 1];
      pbr.baseColorFactor = [tint[0], tint[1], tint[2], 0.08];
      pbr.metallicFactor = 0;
      pbr.roughnessFactor = 0.05;
      const ior = Number(rp.IOR);
      if (Number.isFinite(ior) && ior > 0 && Math.abs(ior - 1.5) > 1e-4) {
        def.extensions = def.extensions || {};
        def.extensions.KHR_materials_ior = { ior };
        extensionsUsed.add('KHR_materials_ior');
      } else if (Number.isFinite(ior) && ior > 0) {
        def.extensions = def.extensions || {};
        def.extensions.KHR_materials_ior = { ior: 1.5 };
        extensionsUsed.add('KHR_materials_ior');
      }
    } else if (material.blend === 'add' && !alphaBytes) {
      alphaMode = 'BLEND';
      pbr.baseColorFactor = [1, 1, 1, 0.1];
    } else if (material.blend === 'alpha' || material.blend === 'add') {
      if (material.blend === 'alpha' && !alphaBytes) {
        // Marmoset sometimes leaves blend:"alpha" enabled on fully opaque JPEG materials (e.g. EMD_SD70ACe).
        const nameHintsAlpha = /glass|transpar|transluc|window|visor|cornea/i.test(material.name || '');
        const isPng = albedoBytes && albedoBytes.length >= 8 && albedoBytes[0] === 0x89 && albedoBytes[1] === 0x50;
        if (nameHintsAlpha || Number(material.emissiveIntensity) > 1 || (Number.isFinite(Number(material.alpha)) && Number(material.alpha) < 0.999)) {
          alphaMode = 'BLEND';
        } else if (isPng) {
          const decodedImg = decodeCached(albedoBytes);
          let hasTransp = false;
          if (decodedImg && decodedImg.data) {
            const d = decodedImg.data;
            const total = decodedImg.width * decodedImg.height;
            const step = total > 262144 ? 16 : 1;
            for (let i = 0; i < total; i += step) {
              if (d[i * 4 + 3] < 250) { hasTransp = true; break; }
            }
          }
          if (hasTransp) alphaMode = 'BLEND';
        }
      } else {
        const detected = (material.blend === 'alpha' && alphaBytes && !(Number(material.emissiveIntensity) > 1))
          ? classifyAlpha(alphaBytes, decodeCached)
          : 'BLEND';
        alphaMode = detected || 'BLEND';
      }
      if (alphaMode === 'MASK') alphaCutoff = 0.5;
    } else if (Number(material.alphaTest) > 0) {
      alphaMode = 'MASK';
      alphaCutoff = Number(material.alphaTest);
    }
    if (alphaMode) def.alphaMode = alphaMode;
    if (alphaCutoff !== undefined) def.alphaCutoff = alphaCutoff;

    // Extract AO and emissive sub-textures from packed extrasTex (or extrasTexA fallback) using OpenGL bottom-up scaleBias.
    const extrasName = material.extrasTex && imageBytes(archive, material.extrasTex)
      ? material.extrasTex
      : (material.extrasTexA && imageBytes(archive, material.extrasTexA) ? material.extrasTexA : null);
    const extrasBytes = extrasName ? imageBytes(archive, extrasName) : null;
    const aoRange = material.extrasTexCoordRanges && material.extrasTexCoordRanges.aoTex;
    if (extrasBytes && aoRange && Array.isArray(aoRange.scaleBias)) {
      const cropped = extractSubTexture(extrasBytes, aoRange.scaleBias, decodeCached, true);
      if (cropped) {
        const aoTexIndex = addTexture(`${stem(extrasName)}_ao.png`, cropped.png, 'image/png');
        const aoInfo = { index: aoTexIndex };
        if (material.aoSecondaryUV && materialHasUv2.has(material.name)) aoInfo.texCoord = 1;
        def.occlusionTexture = aoInfo;
      }
    }

    if (Number(material.emissiveIntensity) > 0) {
      const intensity = Number(material.emissiveIntensity);
      const emRange = material.extrasTexCoordRanges && material.extrasTexCoordRanges.emissiveTex;
      const directEmBytes = material.emissiveTex ? imageBytes(archive, material.emissiveTex) : null;
      let emTexIndex = null;
      if (directEmBytes) {
        emTexIndex = addRawTexture(material.emissiveTex);
      } else if (extrasBytes && emRange && Array.isArray(emRange.scaleBias)) {
        const cropped = extractSubTexture(extrasBytes, emRange.scaleBias, decodeCached, false);
        if (cropped) {
          emTexIndex = addTexture(`${stem(extrasName)}_emissive.png`, cropped.png, 'image/png');
        }
      }
      if (emTexIndex !== null) {
        const emInfo = { index: emTexIndex };
        if (material.emissiveSecondaryUV && materialHasUv2.has(material.name)) emInfo.texCoord = 1;
        def.emissiveTexture = emInfo;
        const ec = Array.isArray(material.emissiveColor) && material.emissiveColor.length >= 3
          ? material.emissiveColor.map((v) => Math.max(0, Math.min(1, Number(v) || 0)))
          : [1, 1, 1];
        if (intensity > 1) {
          def.emissiveFactor = ec;
          def.extensions = def.extensions || {};
          def.extensions.KHR_materials_emissive_strength = { emissiveStrength: intensity };
          extensionsUsed.add('KHR_materials_emissive_strength');
        } else {
          def.emissiveFactor = [ec[0] * intensity, ec[1] * intensity, ec[2] * intensity];
        }
      }
    }
    if (material.microfiber) {
      const mp = material.microfiberParams || {};
      const rawFc = Array.isArray(mp.fresnelColor) && mp.fresnelColor.length >= 3 ? mp.fresnelColor : [1, 1, 1];
      const maxC = Math.max(1, Number(rawFc[0]) || 0, Number(rawFc[1]) || 0, Number(rawFc[2]) || 0);
      const sheenColor = [0, 1, 2].map((k) => Math.max(0, Math.min(1, (Number(rawFc[k]) || 0) / maxC)));
      const glossMask = Number.isFinite(Number(mp.fresnelGlossMask)) ? Number(mp.fresnelGlossMask) : 0.5;
      def.extensions = def.extensions || {};
      def.extensions.KHR_materials_sheen = {
        sheenColorFactor: sheenColor,
        sheenRoughnessFactor: Math.max(0.1, Math.min(1, 1 - glossMask * 0.5)),
      };
      extensionsUsed.add('KHR_materials_sheen');
    }
    if (material.aniso) {
      const ap = material.anisoParams || {};
      const strength = Math.max(0, Math.min(1, Number.isFinite(Number(ap.strength)) ? Number(ap.strength) : 0.5));
      const tan = Array.isArray(ap.tangent) && ap.tangent.length >= 2 ? ap.tangent : [1, 0];
      const rotation = Math.atan2(Number(tan[1]) || 0, Number(tan[0]) || 0);
      def.extensions = def.extensions || {};
      def.extensions.KHR_materials_anisotropy = {
        anisotropyStrength: strength,
        ...(Math.abs(rotation) > 1e-6 ? { anisotropyRotation: rotation } : {}),
      };
      extensionsUsed.add('KHR_materials_anisotropy');
    }
    def.doubleSided = !isRefractive && (alphaMode === 'BLEND' || alphaMode === 'MASK' || doubleSidedMaterials.has(material.name));
    def.extras = {
      marmoset: {
        blend: material.blend,
        alphaTest: material.alphaTest,
        ggxSpecular: material.ggxSpecular,
        useSkin: Boolean(material.useSkin),
        microfiber: Boolean(material.microfiber),
        aniso: Boolean(material.aniso),
        ...(material.skinParams ? { skinParams: material.skinParams } : {}),
        ...(material.refractionParams ? { refractionParams: material.refractionParams } : {}),
        albedoTex: material.albedoTex,
        normalTex: material.normalTex,
        reflectivityTex: material.reflectivityTex,
        glossTex: material.glossTex,
        extrasTex: extrasName || material.extrasTex,
      },
    };
    return def;
  }

  const materialIndexByName = new Map();
  const materialByName = new Map();
  const materials = Array.isArray(scene.materials) ? scene.materials : [];
  for (const material of materials) {
    if (!material || !material.name) continue;
    if (!materialIndexByName.has(material.name)) {
      materialIndexByName.set(material.name, gltf.materials.length);
      materialByName.set(material.name, material);
      gltf.materials.push(buildMaterial(material));
    }
  }

  const animData = scene.AnimData && scene.AnimData.hasAnimData && Array.isArray(scene.AnimData.animations) && scene.AnimData.animations.length > 0
    ? scene.AnimData
    : null;
  const matTable = animData && archive.get('MatTable.bin') ? readMatTable(archive.get('MatTable.bin').data) : [];
  const anim0 = animData ? animData.animations[0] : null;
  const animObjs = anim0 && Array.isArray(anim0.animatedObjects) ? anim0.animatedObjects : [];
  const meshIDs = animData && Array.isArray(animData.meshIDs) ? animData.meshIDs : [];
  const sceneScale = animData && Number(animData.sceneScale) > 1e-6 ? Number(animData.sceneScale) : 1;

  // Map each rig index and mesh part index to its mesh vertex count so rigid 1-bone
  // accessories with infCount=0 & numVerts=0 still receive a valid fallback bind.
  const vertCountByRig = new Map();
  const vertCountByPart = new Map();
  if (animData) {
    for (let mi = 0; mi < meshDescs.length; mi++) {
      const vc = Number(meshDescs[mi].vertexCount) || 0;
      const partIdx = meshIDs[mi] && Number.isInteger(meshIDs[mi].partIndex) ? meshIDs[mi].partIndex : -1;
      if (partIdx >= 0) {
        if (!vertCountByPart.has(partIdx)) vertCountByPart.set(partIdx, vc);
        const ao = animObjs[partIdx];
        if (ao && Number.isInteger(ao.skinningRigIndex) && ao.skinningRigIndex >= 0 && !vertCountByRig.has(ao.skinningRigIndex)) {
          vertCountByRig.set(ao.skinningRigIndex, vc);
        }
      }
    }
  }

  // Parse all SkinRig*.dat entries once and track every animatedObject index needed for joints.
  const skinRigs = [];
  const rigByMeshPart = new Map();
  if (animData && Array.isArray(animData.skinningRigs) && matTable.length > 0) {
    for (let r = 0; r < animData.skinningRigs.length; r++) {
      const desc = animData.skinningRigs[r];
      const entry = desc && desc.file ? archive.get(desc.file) : null;
      let fallbackVerts = vertCountByRig.get(r) || 0;
      if (!fallbackVerts && entry && entry.data.length >= 16) {
        fallbackVerts = vertCountByPart.get(entry.data.readUInt32LE(12)) || 0;
      }
      const rig = entry ? parseSkinRig(entry.data, fallbackVerts) : null;
      skinRigs.push(rig);
      if (rig) rigByMeshPart.set(rig.meshPartIdx, rig);
    }
  }

  function rigForMeshIndex(mi) {
    if (!animData || skinRigs.length === 0) return null;
    const partIdx = meshIDs[mi] && Number.isInteger(meshIDs[mi].partIndex) ? meshIDs[mi].partIndex : -1;
    const ao = partIdx >= 0 ? animObjs[partIdx] : null;
    if (ao && Number.isInteger(ao.skinningRigIndex) && ao.skinningRigIndex >= 0 && skinRigs[ao.skinningRigIndex]) {
      return skinRigs[ao.skinningRigIndex];
    }
    if (partIdx >= 0 && rigByMeshPart.has(partIdx)) return rigByMeshPart.get(partIdx);
    if (ao && Number.isInteger(ao.parentIndex) && rigByMeshPart.has(ao.parentIndex)) return rigByMeshPart.get(ao.parentIndex);
    return null;
  }

  function applyStaticTransformIfBetter(decoded, meshDesc, candidates) {
    const minB = meshDesc.minBound;
    const maxB = meshDesc.maxBound;
    if (!Array.isArray(minB) || !Array.isArray(maxB) || minB.length < 3 || maxB.length < 3) return;
    const pos = decoded.positions;
    const rMin = [Infinity, Infinity, Infinity], rMax = [-Infinity, -Infinity, -Infinity];
    for (let i = 0; i < pos.length; i += 3) {
      const x = pos[i], y = pos[i + 1], z = pos[i + 2];
      if (x < rMin[0]) rMin[0] = x; if (x > rMax[0]) rMax[0] = x;
      if (y < rMin[1]) rMin[1] = y; if (y > rMax[1]) rMax[1] = y;
      if (z < rMin[2]) rMin[2] = z; if (z > rMax[2]) rMax[2] = z;
    }
    let bestErr = 0;
    for (let k = 0; k < 3; k++) bestErr += Math.abs(rMin[k] - minB[k]) + Math.abs(rMax[k] - maxB[k]);
    let bestM = null;
    for (const m of candidates) {
      if (!m) continue;
      const tMin = [Infinity, Infinity, Infinity], tMax = [-Infinity, -Infinity, -Infinity];
      for (let i = 0; i < pos.length; i += 3) {
        const x = pos[i], y = pos[i + 1], z = pos[i + 2];
        const tx = m[0] * x + m[4] * y + m[8] * z + m[12];
        const ty = m[1] * x + m[5] * y + m[9] * z + m[13];
        const tz = m[2] * x + m[6] * y + m[10] * z + m[14];
        if (tx < tMin[0]) tMin[0] = tx; if (tx > tMax[0]) tMax[0] = tx;
        if (ty < tMin[1]) tMin[1] = ty; if (ty > tMax[1]) tMax[1] = ty;
        if (tz < tMin[2]) tMin[2] = tz; if (tz > tMax[2]) tMax[2] = tz;
      }
      let err = 0;
      for (let k = 0; k < 3; k++) err += Math.abs(tMin[k] - minB[k]) + Math.abs(tMax[k] - maxB[k]);
      if (err + 1e-4 < bestErr) {
        bestErr = err;
        bestM = m;
      }
    }
    if (bestM) applyMatrixToMesh(decoded, bestM);
  }

  const meshRigAssignments = new Array(meshDescs.length).fill(null);
  const track0Cache = new Map();
  const getTrack0 = (idx) => {
    if (track0Cache.has(idx)) return track0Cache.get(idx);
    const ao = animObjs[idx];
    const te = ao && ao.file ? archive.get(ao.file) : null;
    const t = te ? readTrack(te.data) : null;
    track0Cache.set(idx, t);
    return t;
  };
  const world0Memo = new Map();
  let hasAnyRig = false;
  for (let mi = 0; mi < meshDescs.length; mi++) {
    const rig = rigForMeshIndex(mi);
    if (rig && rig.numVerts === Number(meshDescs[mi].vertexCount)) {
      const validBones = rig.bones.every(
        (b) => b.objIdx < animObjs.length && b.matTableIdx < matTable.length && isValidMat16(matTable[b.matTableIdx]),
      );
      if (validBones) {
        meshRigAssignments[mi] = rig;
        hasAnyRig = true;
      }
    }
  }

  // Detect non-skinned meshes that carry their own (or ancestor) varying transform tracks
  // so object-only animated .mview scenes export full glTF animations even without SkinRig*.dat.
  const nonSkinnedAnimMeshes = [];
  const nonSkinnedAnimSet = new Set();
  if (animData && anim0) {
    const varyingCache = new Map();
    const isVaryingObj = (idx) => {
      if (varyingCache.has(idx)) return varyingCache.get(idx);
      const ao = animObjs[idx];
      const entry = ao && ao.file ? archive.get(ao.file) : null;
      const p = entry ? readTrack(entry.data) : null;
      const v = Boolean(p && !isConstantChannel(p, [0, 1, 2, 3, 4, 5, 6, 7, 8]));
      varyingCache.set(idx, v);
      return v;
    };
    for (let mi = 0; mi < meshDescs.length; mi++) {
      if (meshRigAssignments[mi]) continue;
      const partIdx = meshIDs[mi] && Number.isInteger(meshIDs[mi].partIndex) ? meshIDs[mi].partIndex : -1;
      if (partIdx < 0 || partIdx >= animObjs.length) continue;
      let cur = partIdx;
      const seen = new Set();
      let varies = false;
      while (Number.isInteger(cur) && cur >= 0 && cur < animObjs.length && !seen.has(cur)) {
        seen.add(cur);
        if (isVaryingObj(cur)) { varies = true; break; }
        const par = animObjs[cur].parentIndex;
        if (!Number.isInteger(par) || par === cur || par < 0) break;
        cur = par;
      }
      if (varies) {
        nonSkinnedAnimMeshes.push({ mi, partIdx });
        nonSkinnedAnimSet.add(mi);
      }
    }
  }

  let vertexTotal = 0;
  let triangleTotal = 0;
  let primitiveTotal = 0;
  for (let mi = 0; mi < meshDescs.length; mi++) {
    const meshDesc = meshDescs[mi];
    const entry = archive.get(meshDesc.file);
    if (!entry) throw new Error(`mesh dosyası arşivde yok: ${meshDesc.file}`);
    const decoded = decodeMesh(entry.data, meshDesc);
    const rig = meshRigAssignments[mi];
    // For meter-space 1-bone rigid accessories attached to a cm skeleton, scale the accessory's
    // own vertices by 1/sceneScale so the shared bone's IBM stays at scale=1.0.
    if (rig && rig.numBones === 1 && animData) {
      const b0 = rig.bones[0];
      const boneWorld0 = evalObjWorldAt(animObjs, getTrack0, b0.objIdx, 0, world0Memo);
      if (shouldScaleAccessoryVertices(matTable[b0.matTableIdx], boneWorld0, decoded.positions, meshDesc, sceneScale)) {
        const inv = 1 / sceneScale;
        for (let i = 0; i < decoded.positions.length; i++) decoded.positions[i] *= inv;
      }
    }

    // Static meshes in animated .mview archives (e.g. NightIsComing walls/props) store
    // normalized rotation*sceneScale + world translation in meshDesc.transform.
    if (animData && !rig && !nonSkinnedAnimSet.has(mi)) {
      applyStaticTransformIfBetter(decoded, meshDesc, [
        normalizeStaticMeshTransform(meshDesc.transform, sceneScale),
        unitRotationMeshTransform(meshDesc.transform),
      ]);
    }

    const positionAccessor = builder.pushPositions(decoded.positions);
    const normalAccessor = builder.pushAccessor(decoded.normals, 5126, 'VEC3', 34962);
    const uvAccessor = builder.pushAccessor(decoded.texcoords, 5126, 'VEC2', 34962);
    const jointsAccessor = rig ? builder.pushAccessor(rig.joints, 5123, 'VEC4', 34962) : null;
    const weightsAccessor = rig ? builder.pushAccessor(rig.weights, 5126, 'VEC4', 34962) : null;
    let tangentAccessor = null;
    const needsTangents = (Array.isArray(meshDesc.subMeshes) ? meshDesc.subMeshes : []).some((sub) => {
      const matIdx = materialIndexByName.get(sub.material);
      return matIdx !== undefined && Boolean(gltf.materials[matIdx].normalTexture);
    });
    if (needsTangents && decoded.tangents && decoded.bitangents) {
      tangentAccessor = builder.pushAccessor(
        buildTangents(decoded.normals, decoded.tangents, decoded.bitangents),
        5126, 'VEC4', 34962,
      );
    }
    const uv2Accessor = decoded.secondaryUv
      ? builder.pushAccessor(decoded.secondaryUv, 5126, 'VEC2', 34962) : null;
    // Marmoset .mview does not multiply albedo by vertex color unless the material
    // explicitly opts into vertex colors; emitting raw COLOR_0 turns meshes black
    // when DCC tools leave ID/mask/zero data in vertex colors (e.g. Motocross Plastics).
    const usesVertexColor = (Array.isArray(meshDesc.subMeshes) ? meshDesc.subMeshes : []).some((sub) => {
      const mat = materialByName.get(sub.material);
      return Boolean(mat && (mat.useVertexColor || mat.vertexColorAlbedo));
    });
    let hasUsableColor = false;
    if (usesVertexColor && decoded.colors) {
      for (let i = 0; i < decoded.colors.length; i++) {
        if ((i & 3) !== 3 && decoded.colors[i] > 0) { hasUsableColor = true; break; }
      }
    }
    const colorAccessor = hasUsableColor
      ? builder.pushAccessor(decoded.colors, 5126, 'VEC4', 34962) : null;

    const primitives = [];
    const subMeshes = Array.isArray(meshDesc.subMeshes) ? meshDesc.subMeshes : [];
    for (const sub of subMeshes) {
      const first = Number(sub.firstIndex) || 0;
      const count = Number(sub.indexCount) || 0;
      const end = first + count;
      if (first < 0 || count <= 0 || end > decoded.indices.length) {
        throw new Error(`${meshDesc.name}: alt mesh indeks aralığı geçersiz`);
      }
      const idx = decoded.indices.subarray(first, end);
      let maxIndex = 0;
      for (let i = 0; i < idx.length; i++) {
        const iv = idx[i];
        if (iv >= meshDesc.vertexCount) {
          throw new Error(`${meshDesc.name}: indeks köşe sayısını aşıyor (${iv} >= ${meshDesc.vertexCount})`);
        }
        if (iv > maxIndex) maxIndex = iv;
      }
      const attributes = {
        POSITION: positionAccessor,
        NORMAL: normalAccessor,
        TEXCOORD_0: uvAccessor,
      };
      if (tangentAccessor !== null) attributes.TANGENT = tangentAccessor;
      if (uv2Accessor !== null) attributes.TEXCOORD_1 = uv2Accessor;
      if (colorAccessor !== null) attributes.COLOR_0 = colorAccessor;
      if (jointsAccessor !== null && weightsAccessor !== null) {
        attributes.JOINTS_0 = jointsAccessor;
        attributes.WEIGHTS_0 = weightsAccessor;
      }
      const primitive = {
        attributes,
        indices: builder.pushIndices(idx, maxIndex),
        mode: 4,
      };
      if (materialIndexByName.has(sub.material)) {
        primitive.material = materialIndexByName.get(sub.material);
      }
      primitives.push(primitive);
      triangleTotal += Math.floor(count / 3);
      primitiveTotal += 1;
    }

    const meshIndex = gltf.meshes.length;
    gltf.meshes.push({ name: meshDesc.name || `mesh${meshIndex}`, primitives });
    const node = { name: meshDesc.name || `mesh${meshIndex}`, mesh: meshIndex };
    // Marmoset .mview mesh vertex positions/normals are already baked in world space;
    // re-applying meshDesc.transform double-transforms the model (e.g. shrinks characters, rotates planes).
    gltf.nodes.push(node);
    vertexTotal += decoded.positions.length / 3;
  }

  if (gltf.meshes.length === 0) throw new Error('sahnede dönüştürülebilir mesh yok');

  let rootNodes = gltf.nodes.map((_, i) => i);

  // Build per-character skeleton hierarchies, glTF skins, and object/bone animation clips
  // whenever either SkinRig*.dat OR independent non-skinned animated objects exist.
  if (animData && anim0 && (hasAnyRig || nonSkinnedAnimMeshes.length > 0)) {
    const built = buildSkeletonAndAnimations(
      gltf, builder, archive, animData, meshDescs,
      meshRigAssignments, matTable, sceneScale, nonSkinnedAnimMeshes,
    );
    if (built.removedRootMeshes.size > 0) {
      rootNodes = rootNodes.filter((idx) => !built.removedRootMeshes.has(idx));
    }
    rootNodes.push(...built.rootNodes);
  }

  gltf.scenes.push({ name: (scene.metaData && scene.metaData.title) || 'scene', nodes: rootNodes });
  gltf.accessors = builder.accessors;
  gltf.bufferViews = builder.bufferViews;
  builder.align4();
  const binLength = builder.byteLength;
  if (gltf.textures.length === 0) {
    delete gltf.textures;
    delete gltf.images;
    delete gltf.samplers;
  }
  gltf.buffers[0].byteLength = binLength;
  if (extensionsUsed.size > 0) gltf.extensionsUsed = [...extensionsUsed];
  gltf.extras = { marmoset: { title: scene.metaData && scene.metaData.title, author: scene.metaData && scene.metaData.author } };

  let jsonBuf = Buffer.from(JSON.stringify(gltf), 'utf8');
  const jsonPad = (4 - (jsonBuf.length % 4)) % 4;
  if (jsonPad) jsonBuf = Buffer.concat([jsonBuf, Buffer.alloc(jsonPad, 0x20)]);
  const binPad = (4 - (binLength % 4)) % 4;
  const paddedBinLen = binLength + binPad;

  const total = 12 + 8 + jsonBuf.length + 8 + paddedBinLen;
  if (total > 0xffffffff) {
    throw new Error(`GLB 2.0 4 GB sınırını aşıyor (${total} bayt)`);
  }
  const head = Buffer.alloc(12);
  head.writeUInt32LE(GLB_MAGIC, 0);
  head.writeUInt32LE(2, 4);
  head.writeUInt32LE(total, 8);
  const jsonHead = Buffer.alloc(8);
  jsonHead.writeUInt32LE(jsonBuf.length, 0);
  jsonHead.writeUInt32LE(CHUNK_JSON, 4);
  const binHead = Buffer.alloc(8);
  binHead.writeUInt32LE(paddedBinLen, 0);
  binHead.writeUInt32LE(CHUNK_BIN, 4);

  // Stream chunks directly to disk so large models don't double peak RAM via Buffer.concat.
  const fd = fs.openSync(outPath, 'w');
  try {
    fs.writeSync(fd, head);
    fs.writeSync(fd, jsonHead);
    fs.writeSync(fd, jsonBuf);
    fs.writeSync(fd, binHead);
    for (const chunk of builder.chunks) fs.writeSync(fd, chunk);
    if (binPad) fs.writeSync(fd, Buffer.alloc(binPad));
  } finally {
    fs.closeSync(fd);
  }
  return {
    bytes: total,
    meshes: gltf.meshes.length,
    primitives: primitiveTotal,
    vertices: vertexTotal,
    triangles: triangleTotal,
    materials: gltf.materials.length,
    textures: gltf.textures ? gltf.textures.length : 0,
    images: gltf.images ? gltf.images.length : 0,
    skins: gltf.skins ? gltf.skins.length : 0,
    animations: gltf.animations ? gltf.animations.length : 0,
  };
}

module.exports = { exportGlb, BufferBuilder, buildTangents };
