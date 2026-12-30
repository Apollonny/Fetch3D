'use strict';

const fs = require('fs');
const path = require('path');
const { readMviewFile, extractTo } = require('./mview');
const { exportGlb } = require('./glb');
const { exportObj } = require('./obj');
const { exportBlend } = require('./blender');

function normalizeFormats(format) {
  const value = String(format || 'both').toLowerCase();
  if (value === 'all') return new Set(['glb', 'obj', 'blend']);
  if (value === 'both') return new Set(['glb', 'obj']);
  if (value === 'glb') return new Set(['glb']);
  if (value === 'obj') return new Set(['obj']);
  if (value === 'blend' || value === 'blender') return new Set(['blend']);
  if (value === 'mview' || value === 'raw') return new Set();
  throw new Error(`bilinmeyen format: ${format} (geçerli: all, both, glb, obj, blend, mview)`);
}

function convertMview(mviewPath, outDir, options = {}) {
  const log = options.log || (() => {});
  const formats = normalizeFormats(options.format);
  const { parsed } = readMviewFile(mviewPath);

  const extractDir = path.join(outDir, 'extracted');
  const extracted = extractTo(parsed, extractDir);
  const sceneEntry = parsed.byName.get('scene.json');
  if (!sceneEntry) throw new Error('scene.json arşivde yok');
  let scene;
  try { scene = JSON.parse(sceneEntry.data.toString('utf8')); } catch (err) {
    throw new Error(`scene.json okunamadı: ${err.message}`);
  }
  const thumb = parsed.byName.get('thumbnail.jpg');
  if (thumb) fs.writeFileSync(path.join(outDir, 'thumbnail.jpg'), thumb.data);

  const result = { glb: null, obj: null, blend: null, extracted: extracted.length };
  const glbPath = path.join(outDir, 'model.glb');
  const needTempGlb = formats.has('blend') && !formats.has('glb');
  if (formats.has('glb') || needTempGlb) {
    log(needTempGlb ? 'Blender için geçici GLB hazırlanıyor...' : 'GLB yazılıyor...');
    const glbInfo = exportGlb(parsed, scene, glbPath, options);
    if (formats.has('glb')) {
      glbInfo.file = 'model.glb';
      result.glb = glbInfo;
    }
  }
  if (formats.has('blend')) {
    log('Blender (.blend) yazılıyor...');
    try {
      result.blend = exportBlend(glbPath, path.join(outDir, 'model.blend'));
      result.blend.file = 'model.blend';
    } finally {
      if (needTempGlb && fs.existsSync(glbPath)) fs.rmSync(glbPath, { force: true });
    }
  }
  if (formats.has('obj')) {
    log('OBJ/MTL ve dokular yazılıyor...');
    result.obj = exportObj(parsed, scene, outDir, { baseName: 'model' });
    result.obj.file = 'model.obj';
  }
  result.scene = {
    title: (scene.metaData && scene.metaData.title) || '',
    author: (scene.metaData && scene.metaData.author) || '',
    tbVersion: (scene.metaData && scene.metaData.tbVersion) || null,
    meshes: (scene.meshes || []).length,
    materials: (scene.materials || []).map((m) => m && m.name).filter(Boolean),
  };
  return result;
}

module.exports = { normalizeFormats, convertMview };
