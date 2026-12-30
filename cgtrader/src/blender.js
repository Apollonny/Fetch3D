'use strict';

const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');

const EXPORT_SCRIPT = path.join(__dirname, 'export_blend.py');

function findBlender() {
  if (process.env.BLENDER_PATH && fs.existsSync(process.env.BLENDER_PATH)) {
    return process.env.BLENDER_PATH;
  }
  const onPath = spawnSync(process.platform === 'win32' ? 'where' : 'which', ['blender'], {
    encoding: 'utf8',
    windowsHide: true,
  });
  if (onPath.status === 0 && onPath.stdout) {
    const first = onPath.stdout.split(/\r?\n/).map((s) => s.trim()).find((s) => s && fs.existsSync(s));
    if (first) return first;
  }
  if (process.platform === 'win32') {
    const base = 'C:\\Program Files\\Blender Foundation';
    if (fs.existsSync(base)) {
      const dirs = fs.readdirSync(base)
        .filter((d) => /^Blender\b/i.test(d))
        .sort()
        .reverse();
      for (const dir of dirs) {
        const exe = path.join(base, dir, 'blender.exe');
        if (fs.existsSync(exe)) return exe;
      }
    }
  } else if (process.platform === 'darwin') {
    const mac = '/Applications/Blender.app/Contents/MacOS/Blender';
    if (fs.existsSync(mac)) return mac;
  }
  return null;
}

function exportBlend(glbPath, blendPath) {
  const blender = findBlender();
  if (!blender) {
    throw new Error('Blender bulunamadı. Blender kurulu olmalı veya BLENDER_PATH ayarlanmalı.');
  }
  const res = spawnSync(
    blender,
    ['--background', '--factory-startup', '--python', EXPORT_SCRIPT, '--python-exit-code', '1', '--', glbPath, blendPath],
    { encoding: 'utf8', windowsHide: true, timeout: 300000 },
  );
  if (res.error) throw new Error(`Blender çalıştırılamadı: ${res.error.message}`);
  if (res.status !== 0 || !fs.existsSync(blendPath)) {
    const detail = (res.stderr || res.stdout || '').trim().split(/\r?\n/).slice(-5).join(' | ');
    throw new Error(`Blender .blend dönüştürme hatası (kod ${res.status})${detail ? `: ${detail}` : ''}`);
  }
  const stat = fs.statSync(blendPath);
  return {
    bytes: stat.size,
    blender: path.basename(path.dirname(blender)),
  };
}

module.exports = { findBlender, exportBlend };
