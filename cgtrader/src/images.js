'use strict';

const { spawnSync } = require('child_process');
const zlib = require('zlib');
const jpeg = require('jpeg-js');
const { PNG } = require('pngjs');

const PNG_SIG = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
// Node 22.2+ provides native C++ zlib.crc32; keep a tiny fallback table for older runtimes.
const CRC_TABLE = (() => {
  if (typeof zlib.crc32 === 'function') return null;
  const t = new Uint32Array(256);
  for (let i = 0; i < 256; i++) {
    let c = i;
    for (let k = 0; k < 8; k++) c = (c & 1) ? (0xedb88320 ^ (c >>> 1)) : (c >>> 1);
    t[i] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  if (CRC_TABLE === null) return zlib.crc32(buf) >>> 0;
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const len = data.length;
  const out = Buffer.allocUnsafe(len + 12);
  out.writeUInt32BE(len, 0);
  out.write(type, 4, 4, 'ascii');
  if (len > 0) data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + len)), 8 + len);
  return out;
}

// Fast native C++ PNG encoder (colorType: 0=Gray, 2=RGB, 6=RGBA; filter byte 0, zlib level 1).
function encodePngFast(width, height, pixels, channels, colorType) {
  const rowBytes = width * channels;
  const raw = Buffer.allocUnsafe((rowBytes + 1) * height);
  const src = Buffer.isBuffer(pixels) ? pixels : Buffer.from(pixels.buffer, pixels.byteOffset, pixels.byteLength);
  for (let y = 0; y < height; y++) {
    const dstOff = y * (rowBytes + 1);
    raw[dstOff] = 0;
    src.copy(raw, dstOff + 1, y * rowBytes, y * rowBytes + rowBytes);
  }
  const ihdr = Buffer.allocUnsafe(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = colorType;
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  const idat = zlib.deflateSync(raw, { level: 1 });
  return Buffer.concat([PNG_SIG, pngChunk('IHDR', ihdr), pngChunk('IDAT', idat), pngChunk('IEND', Buffer.alloc(0))]);
}

function sniffImage(buffer) {
  if (!buffer || buffer.length < 8) return null;
  if (buffer[0] === 0xff && buffer[1] === 0xd8) return 'jpeg';
  if (buffer[0] === 0x89 && buffer[1] === 0x50 && buffer[2] === 0x4e && buffer[3] === 0x47) return 'png';
  return null;
}

function mimeForName(name, buffer) {
  const fmt = sniffImage(buffer);
  if (fmt === 'jpeg') return 'image/jpeg';
  if (fmt === 'png') return 'image/png';
  const ext = String(name || '').toLowerCase().split('.').pop();
  if (ext === 'jpg' || ext === 'jpeg') return 'image/jpeg';
  if (ext === 'png') return 'image/png';
  return 'application/octet-stream';
}

function decodeJpegNative(buffer) {
  const exe = process.env.FETCH3D_EXE;
  if (!exe) return null;
  try {
    const res = spawnSync(exe, ['--decode-jpeg'], {
      input: buffer,
      maxBuffer: 256 * 1024 * 1024,
      windowsHide: true,
    });
    if (res.status !== 0 || !res.stdout || res.stdout.length < 8) return null;
    const width = res.stdout.readUInt32LE(0);
    const height = res.stdout.readUInt32LE(4);
    const expected = width * height * 4;
    if (width <= 0 || height <= 0 || res.stdout.length < 8 + expected) return null;
    return {
      width,
      height,
      data: new Uint8Array(res.stdout.buffer, res.stdout.byteOffset + 8, expected),
    };
  } catch (_) {
    return null;
  }
}

function decodeRGBA(buffer) {
  const fmt = sniffImage(buffer);
  try {
    if (fmt === 'jpeg') {
      const native = decodeJpegNative(buffer);
      if (native) return native;
      const img = jpeg.decode(buffer, { useTArray: true, formatAsRGBA: true, maxMemoryUsageInMB: 1024 });
      return { width: img.width, height: img.height, data: Buffer.from(img.data.buffer, img.data.byteOffset, img.data.length) };
    }
    if (fmt === 'png') {
      const png = PNG.sync.read(buffer);
      return { width: png.width, height: png.height, data: png.data };
    }
  } catch {
    return null;
  }
  return null;
}

function toLuma(rgba) {
  const n = rgba.width * rgba.height;
  const out = new Uint8Array(n);
  const d = rgba.data;
  for (let i = 0; i < n; i++) {
    const r = d[i * 4];
    const g = d[i * 4 + 1];
    const b = d[i * 4 + 2];
    out[i] = Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b);
  }
  return out;
}

function resizeNearest(src, sw, sh, dw, dh) {
  if (sw === dw && sh === dh) return src;
  const out = new Uint8Array(dw * dh);
  for (let y = 0; y < dh; y++) {
    const sy = Math.min(sh - 1, Math.floor((y * sh) / dh));
    for (let x = 0; x < dw; x++) {
      const sx = Math.min(sw - 1, Math.floor((x * sw) / dw));
      out[y * dw + x] = src[sy * sw + sx];
    }
  }
  return out;
}

function encodePngRGBA(width, height, rgba) {
  return encodePngFast(width, height, rgba, 4, 6);
}

function encodePngRGB(width, height, rgb) {
  return encodePngFast(width, height, rgb, 3, 2);
}

function encodePngGray(width, height, gray) {
  return encodePngFast(width, height, gray, 1, 0);
}

// Precompute sRGB <-> linear lookup tables for fast per-pixel PBR conversion.
const SRGB_TO_LINEAR = new Float32Array(256);
for (let i = 0; i < 256; i++) {
  const c = i / 255;
  SRGB_TO_LINEAR[i] = c <= 0.04045 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4);
}
const LINEAR_TO_SRGB = new Uint8Array(4096);
for (let i = 0; i < 4096; i++) {
  const v = i / 4095;
  const s = v <= 0.0031308 ? v * 12.92 : 1.055 * Math.pow(v, 1 / 2.4) - 0.055;
  LINEAR_TO_SRGB[i] = Math.max(0, Math.min(255, Math.round(s * 255)));
}
const DIELECTRIC_SPECULAR = 0.04;
// Largest sRGB byte whose linear value is strictly below 0.04 (58 -> 0.0423 >= 0.04, 57 -> 0.0409, 56 -> 0.0395).
const DIELECTRIC_SRGB_MAX = 56;
const EPSILON = 1e-6;

function linearToSrgbByte(c) {
  if (c <= 0) return 0;
  if (c >= 1) return 255;
  return LINEAR_TO_SRGB[(c * 4095 + 0.5) | 0];
}

function perceivedBrightness(r, g, b) {
  return Math.sqrt(0.299 * r * r + 0.587 * g * g + 0.114 * b * b);
}

// Khronos KHR_materials_pbrSpecularGlossiness -> pbrMetallicRoughness solver.
function solveMetallic(diffuse, specular, oneMinusSpecularStrength) {
  if (specular < DIELECTRIC_SPECULAR) return 0;
  const a = DIELECTRIC_SPECULAR;
  const b = diffuse * oneMinusSpecularStrength / (1 - DIELECTRIC_SPECULAR) + specular - 2 * DIELECTRIC_SPECULAR;
  const c = DIELECTRIC_SPECULAR - specular;
  const D = Math.max(b * b - 4 * a * c, 0);
  const m = (-b + Math.sqrt(D)) / (2 * a);
  return m < 0 ? 0 : m > 1 ? 1 : m;
}

// Convert Marmoset spec/gloss textures (albedoTex, reflectivityTex, glossTex, optional alphaTex)
// into glTF metallic-roughness baseColor (sRGB RGBA) and metallicRoughness (linear G=rough, B=metal).
// Pure dielectric reflectivity maps skip re-encoding albedoTex so the original JPEG is kept.
// Returns { width, height, baseColorPng, metallicRoughnessPng, allZeroMetal }.
function convertSpecGlossToMetalRough(albedoBuffer, reflectivityBuffer, glossBuffer, alphaBuffer, decodeFn = decodeRGBA) {
  const refl = reflectivityBuffer ? decodeFn(reflectivityBuffer) : null;
  const gloss = glossBuffer ? decodeFn(glossBuffer) : null;
  if (!refl && !gloss) return null;

  // Fast check: is reflectivity strictly dielectric everywhere (metallic === 0)?
  let reflAllDielectric = true;
  if (refl) {
    const rd = refl.data;
    const rn = refl.width * refl.height * 4;
    for (let i = 0; i < rn; i += 4) {
      if (rd[i] > DIELECTRIC_SRGB_MAX || rd[i + 1] > DIELECTRIC_SRGB_MAX || rd[i + 2] > DIELECTRIC_SRGB_MAX) {
        reflAllDielectric = false;
        break;
      }
    }
  }

  // Only decode albedo when metallic conversion actually needs to remap baseColor.
  const albedo = (!reflAllDielectric && albedoBuffer && refl) ? decodeFn(albedoBuffer) : null;
  const alpha = (albedo && alphaBuffer) ? decodeFn(alphaBuffer) : null;

  const imgs = [albedo, refl, gloss, alpha].filter(Boolean);
  const w = Math.max(...imgs.map((x) => x.width));
  const h = Math.max(...imgs.map((x) => x.height));
  const albData = albedo ? (albedo.width === w && albedo.height === h ? albedo.data : resizeRGBA(albedo.data, albedo.width, albedo.height, w, h)) : null;
  const reflData = refl ? (refl.width === w && refl.height === h ? refl.data : resizeRGBA(refl.data, refl.width, refl.height, w, h)) : null;
  const glossLuma = gloss ? (gloss.width === w && gloss.height === h ? toLuma(gloss) : resizeNearest(toLuma(gloss), gloss.width, gloss.height, w, h)) : null;
  const alphaLuma = alpha ? (alpha.width === w && alpha.height === h ? toLuma(alpha) : resizeNearest(toLuma(alpha), alpha.width, alpha.height, w, h)) : null;

  const needBaseOut = Boolean(albData && reflData);
  const baseOut = needBaseOut ? new Uint8Array(w * h * 4) : null;
  // glTF metallicRoughness only reads G (roughness) and B (metallic); RGB saves 25% over RGBA.
  const mrOut = new Uint8Array(w * h * 3);
  const count = w * h;
  let maxMetalByte = 0;

  if (reflAllDielectric) {
    for (let i = 0; i < count; i++) {
      const i3 = i * 3;
      mrOut[i3] = 0;
      mrOut[i3 + 1] = glossLuma ? 255 - glossLuma[i] : 255;
      mrOut[i3 + 2] = 0;
    }
  } else {
    for (let i = 0; i < count; i++) {
      const i4 = i * 4;
      const i3 = i * 3;
      const rough = glossLuma ? 255 - glossLuma[i] : 255;
      let metal = 0;

      if (reflData) {
        const sr = SRGB_TO_LINEAR[reflData[i4]];
        const sg = SRGB_TO_LINEAR[reflData[i4 + 1]];
        const sb = SRGB_TO_LINEAR[reflData[i4 + 2]];
        const specStrength = Math.max(sr, sg, sb);
        const oneMinusSpec = 1 - specStrength;
        const specBright = perceivedBrightness(sr, sg, sb);

        if (albData) {
          const dr = SRGB_TO_LINEAR[albData[i4]];
          const dg = SRGB_TO_LINEAR[albData[i4 + 1]];
          const db = SRGB_TO_LINEAR[albData[i4 + 2]];
          const diffBright = perceivedBrightness(dr, dg, db);
          metal = solveMetallic(diffBright, specBright, oneMinusSpec);

          const invDiff = 1 / Math.max(1 - metal, EPSILON);
          const bcFromDiffR = dr * (oneMinusSpec / (1 - DIELECTRIC_SPECULAR)) * invDiff;
          const bcFromDiffG = dg * (oneMinusSpec / (1 - DIELECTRIC_SPECULAR)) * invDiff;
          const bcFromDiffB = db * (oneMinusSpec / (1 - DIELECTRIC_SPECULAR)) * invDiff;

          const invMetal = 1 / Math.max(metal, EPSILON);
          const bcFromSpecR = (sr - DIELECTRIC_SPECULAR * (1 - metal)) * invMetal;
          const bcFromSpecG = (sg - DIELECTRIC_SPECULAR * (1 - metal)) * invMetal;
          const bcFromSpecB = (sb - DIELECTRIC_SPECULAR * (1 - metal)) * invMetal;

          const t = metal * metal;
          baseOut[i4] = linearToSrgbByte(bcFromDiffR * (1 - t) + bcFromSpecR * t);
          baseOut[i4 + 1] = linearToSrgbByte(bcFromDiffG * (1 - t) + bcFromSpecG * t);
          baseOut[i4 + 2] = linearToSrgbByte(bcFromDiffB * (1 - t) + bcFromSpecB * t);
          baseOut[i4 + 3] = alphaLuma ? alphaLuma[i] : albData[i4 + 3];
        } else {
          metal = solveMetallic(0, specBright, oneMinusSpec);
        }
      }

      const metalByte = Math.round(metal * 255);
      if (metalByte > maxMetalByte) maxMetalByte = metalByte;
      mrOut[i3] = 0;
      mrOut[i3 + 1] = rough;
      mrOut[i3 + 2] = metalByte;
    }
  }

  return {
    width: w,
    height: h,
    baseColorPng: baseOut ? encodePngRGBA(w, h, baseOut) : null,
    metallicRoughnessPng: encodePngRGB(w, h, mrOut),
    allZeroMetal: maxMetalByte === 0,
  };
}

function resizeRGBA(src, sw, sh, dw, dh) {
  if (sw === dw && sh === dh) return src;
  const out = new Uint8Array(dw * dh * 4);
  for (let y = 0; y < dh; y++) {
    const sy = Math.min(sh - 1, Math.floor((y * sh) / dh));
    for (let x = 0; x < dw; x++) {
      const sx = Math.min(sw - 1, Math.floor((x * sw) / dw));
      const si = (sy * sw + sx) * 4;
      const di = (y * dw + x) * 4;
      out[di] = src[si];
      out[di + 1] = src[si + 1];
      out[di + 2] = src[si + 2];
      out[di + 3] = src[si + 3];
    }
  }
  return out;
}

function mergeAlpha(albedoBuffer, alphaBuffer, decodeFn = decodeRGBA) {
  const albedo = decodeFn(albedoBuffer);
  const alpha = decodeFn(alphaBuffer);
  if (!albedo || !alpha) return null;
  const w = Math.max(albedo.width, alpha.width);
  const h = Math.max(albedo.height, alpha.height);
  const out = (albedo.width !== w || albedo.height !== h)
    ? resizeRGBA(albedo.data, albedo.width, albedo.height, w, h)
    : new Uint8Array(albedo.data);
  let alphaLuma = toLuma(alpha);
  if (alpha.width !== w || alpha.height !== h) {
    alphaLuma = resizeNearest(alphaLuma, alpha.width, alpha.height, w, h);
  }
  for (let i = 0; i < w * h; i++) out[i * 4 + 3] = alphaLuma[i];
  return { width: w, height: h, png: encodePngRGBA(w, h, out) };
}

function classifyAlpha(alphaBuffer, decodeFn = decodeRGBA) {
  const img = alphaBuffer ? decodeFn(alphaBuffer) : null;
  if (!img) return null;
  const d = img.data;
  const total = img.width * img.height;
  if (total === 0) return null;
  let mid = 0;
  // Step lightly on huge 4K maps for speed while keeping distribution accurate.
  const step = total > 262144 ? 16 : 1;
  let sampled = 0;
  for (let i = 0; i < total; i += step) {
    const a = d[i * 4];
    if (a > 13 && a < 252) mid++;
    sampled++;
  }
  return (mid / sampled) < 0.02 ? 'MASK' : 'BLEND';
}

function nextPow2(n) {
  let p = 1;
  while (p < n) p <<= 1;
  return p;
}

function resizeGrayBilinear(src, sw, sh, dw, dh) {
  if (sw === dw && sh === dh) return src;
  const out = new Uint8Array(dw * dh);
  const xr = sw / dw, yr = sh / dh;
  for (let y = 0; y < dh; y++) {
    const sy = Math.min(sh - 1, Math.floor((y + 0.5) * yr));
    const row = sy * sw;
    const drow = y * dw;
    for (let x = 0; x < dw; x++) {
      out[drow + x] = src[row + Math.min(sw - 1, Math.floor((x + 0.5) * xr))];
    }
  }
  return out;
}

// Crop a sub-texture out of Marmoset's packed extrasTex atlas using
// scaleBias = [scaleU, scaleV, biasU, biasV] in OpenGL bottom-left UV space.
// Set grayscale=true for AO maps (glTF only reads the R channel).
function extractSubTexture(buffer, scaleBias, decodeFn = decodeRGBA, grayscale = false) {
  const img = decodeFn(buffer);
  if (!img) return null;
  const w = img.width, h = img.height;
  let x0 = 0, y0 = 0, cw = w, ch = h;
  if (Array.isArray(scaleBias) && scaleBias.length >= 4 && w > 4 && h > 4) {
    const sb = scaleBias.map(Number);
    if (sb.every(Number.isFinite)) {
      const [su, sv, bu, bv] = sb;
      x0 = Math.max(0, Math.min(w - 1, Math.round(bu * w)));
      // Marmoset stores biasV from the bottom (OpenGL UV origin), so flip to top-down row index.
      y0 = Math.max(0, Math.min(h - 1, Math.round((1 - bv - sv) * h)));
      cw = Math.max(1, Math.min(w - x0, Math.round(su * w)));
      ch = Math.max(1, Math.min(h - y0, Math.round(sv * h)));
    }
  }
  // Padding-cropped atlas tiles (e.g. 0.96875 -> 1984/992/3968) stay power-of-two when snapped back.
  const pw = nextPow2(cw), ph = nextPow2(ch);
  const snapPot = (cw >= pw * 0.9 && ch >= ph * 0.9) && (cw !== pw || ch !== ph);
  if (grayscale) {
    let gray = new Uint8Array(cw * ch);
    const d = img.data;
    for (let y = 0; y < ch; y++) {
      let srcOff = ((y0 + y) * w + x0) * 4;
      let dstOff = y * cw;
      for (let x = 0; x < cw; x++, srcOff += 4, dstOff++) gray[dstOff] = d[srcOff];
    }
    if (snapPot) {
      gray = resizeGrayBilinear(gray, cw, ch, pw, ph);
      return { width: pw, height: ph, png: encodePngGray(pw, ph, gray) };
    }
    return { width: cw, height: ch, png: encodePngGray(cw, ch, gray) };
  }
  if (x0 === 0 && y0 === 0 && cw === w && ch === h) {
    return { width: w, height: h, png: encodePngRGBA(w, h, img.data) };
  }
  let out = new Uint8Array(cw * ch * 4);
  for (let y = 0; y < ch; y++) {
    const srcOff = ((y0 + y) * w + x0) * 4;
    out.set(img.data.subarray(srcOff, srcOff + cw * 4), y * cw * 4);
  }
  if (snapPot) {
    out = resizeRGBA(out, cw, ch, pw, ph);
    return { width: pw, height: ph, png: encodePngRGBA(pw, ph, out) };
  }
  return { width: cw, height: ch, png: encodePngRGBA(cw, ch, out) };
}

module.exports = { sniffImage, mimeForName, decodeRGBA, toLuma, resizeNearest, encodePngRGBA, encodePngRGB, encodePngGray, convertSpecGlossToMetalRough, mergeAlpha, classifyAlpha, extractSubTexture };
