/**
 * CPU port of the Sketchfab/Fab 8x8 diagonal texture scramble cipher (`pk`/`pv: 1`).
 *
 * Destination pixel (x, y) reads source pixel `pixelInverse(lookup(x, y, offset))`.
 * Grid coordinates are (width / 8, height / 8); both dimensions must be multiples of 8.
 */

const imod = (i, u) => i - Math.trunc(i / u) * u;
const imin = (i, t) => (i < t ? i : t);
const imax = (i, u) => (i < u ? u : i);

export function tri(y, t, f) {
  const x = imin(y, t);
  const n = imax(y, t);
  if (f < x) return (f * (f + 1)) / 2;
  if (f < n) return (x * (x + 1)) / 2 + x * (f - x);
  const r = f - n;
  return (x * (x + 1)) / 2 + x * (n - x) + (x - 1) * r - ((r - 1) * r) / 2;
}

export function cellIndex(y, t, cx, cy) {
  const r = imin(y, t);
  const n = imax(y, t);
  const v = cx + cy;
  const h = imod(v, 2) === 0;
  if (v < r) {
    return h ? tri(y, t, v) + v - cy : tri(y, t, v) + cy;
  }
  if (v < n) {
    let s = t - cy - 1;
    if (y < t) s = r - (y - cx);
    return h ? tri(y, t, v) + s : tri(y, t, v) + r - s - 1;
  }
  const s = t - cy - 1;
  const e = r + n - v - 1;
  return h ? tri(y, t, v) + s : tri(y, t, v) + e - s - 1;
}

export function cellPos(y, t, x) {
  const v = imin(y, t);
  const r = imax(y, t);
  if (x < (v * (v + 1)) / 2) {
    const n = Math.trunc((-1 + Math.trunc(1e-6 + Math.sqrt(8 * x + 1))) / 2);
    const h = x - tri(y, t, n);
    return imod(n, 2) === 0 ? [h, n - h] : [n - h, h];
  }
  if (x < (v * (v + 1)) / 2 + v * (r - v)) {
    x -= (v * (v + 1)) / 2;
    const n = v + Math.trunc(x / v);
    const s = imod(x, v);
    const h = imod(n, 2) === 0;
    const g = n - v + s + 1;
    const e = v - s - 1;
    const bigS = n - s;
    const bigT = s;
    if (y > t) return h ? [g, e] : [bigS, bigT];
    return h ? [bigT, bigS] : [e, g];
  }
  let n = (v * (v - 1)) / 2 - (x - ((v * (v + 1)) / 2 + v * (r - v))) - 1;
  const s = Math.trunc((-1 + Math.trunc(Math.sqrt(8 * n + 1))) / 2);
  n = r + v - s - 2;
  let h = x - tri(y, t, n);
  const g = imod(n, 2) === 0;
  const e = v + r - n - 1;
  if (g) h = e - h - 1;
  const bigS = n + h - y + 1;
  return [n - bigS, bigS];
}

export function pixelForward(vx, vy, w, h) {
  const gw = w / 8;
  const gh = h / 8;
  const x = cellIndex(gw, gh, vx >> 3, vy >> 3);
  const n = imod(x, 4);
  const lx = vx & 7;
  const ly = vy & 7;
  let rx = lx;
  let ry = ly;
  if (n === 1) { rx = 7 - lx; ry = ly; }
  else if (n === 2) { rx = ly; ry = lx; }
  else if (n === 3) { rx = 7 - ly; ry = lx; }
  return x * 64 + rx + ry * 8;
}

export function pixelInverse(i, w, h) {
  const v = w * h;
  if (i < 0) i += v;
  i = imod(i, v);
  const gw = w / 8;
  const gh = h / 8;
  const cell = Math.trunc(i / 64);
  const r = i - cell * 64;
  const s = r >> 3;
  const bigS = r - s * 8;
  const e = imod(cell, 4);
  const [gx, gy] = cellPos(gw, gh, cell);
  let tx = gx * 8;
  let ty = gy * 8;
  if (e === 0) { tx += bigS; ty += s; }
  else if (e === 1) { tx += 7 - bigS; ty += s; }
  else if (e === 2) { tx += s; ty += bigS; }
  else if (e === 3) { tx += s; ty += 7 - bigS; }
  return [tx, ty];
}

export function lookup(x, y, off, w, h) {
  const v = w * h;
  let n = pixelForward(x, y, w, h) + off;
  if (n > v) n -= v;
  if (n < 0) n += v;
  if (n > v) return -1;
  if (n < 0) return -2;
  return n;
}

/**
 * Unscramble an RGBA8 pixel buffer in place.
 * @param {Uint8Array|Uint8ClampedArray} src
 * @param {number} width
 * @param {number} height
 * @param {number} offset   per-image `pk` value (-1 = passthrough)
 * @param {boolean} [flipY] true for bottom-up storage
 */
export function unscrambleRgba(src, width, height, offset, flipY = false) {
  if (width <= 0 || height <= 0) throw new Error('texture has zero dimension');
  if (width % 8 !== 0 || height % 8 !== 0) {
    throw new Error(`texture ${width}x${height} is not a multiple of 8`);
  }
  if (src.length !== width * height * 4) {
    throw new Error(`pixel buffer is ${src.length} bytes, expected ${width * height * 4}`);
  }
  if (offset === -1 || offset === null || offset === undefined) return src;
  const dst = new Uint8Array(src.length);
  for (let py = 0; py < height; py++) {
    const fy = flipY ? height - 1 - py : py;
    for (let px = 0; px < width; px++) {
      const dstOff = (py * width + px) * 4;
      const n = lookup(px, fy, offset, width, height);
      if (n < 0) {
        dst[dstOff] = 255; dst[dstOff + 1] = 0; dst[dstOff + 2] = 0; dst[dstOff + 3] = 255;
        continue;
      }
      const [sx, sy] = pixelInverse(n, width, height);
      if (sx < 0 || sy < 0 || sx >= width || sy >= height) {
        dst[dstOff] = 255; dst[dstOff + 1] = 0; dst[dstOff + 2] = 0; dst[dstOff + 3] = 255;
        continue;
      }
      const srcOff = (sy * width + sx) * 4;
      dst[dstOff] = src[srcOff];
      dst[dstOff + 1] = src[srcOff + 1];
      dst[dstOff + 2] = src[srcOff + 2];
      dst[dstOff + 3] = src[srcOff + 3];
    }
  }
  src.set(dst);
  return src;
}

/**
 * Self-contained browser script source for decoding, unscrambling, flipping
 * DirectX normals, baking opacity, and packing metallicRoughness inside Chrome.
 */
export const BROWSER_TEX_HELPER = `(() => {
  if (window.__FABDOPE_TEX) return;
  const imod = (i, u) => i - Math.trunc(i / u) * u;
  const imin = (i, t) => (i < t ? i : t);
  const imax = (i, u) => (i < u ? u : i);
  const tri = ${tri.toString()};
  const cellIndex = ${cellIndex.toString()};
  const cellPos = ${cellPos.toString()};
  const pixelForward = ${pixelForward.toString()};
  const pixelInverse = ${pixelInverse.toString()};
  const lookup = ${lookup.toString()};
  const unscrambleRgba = ${unscrambleRgba.toString()};

  async function bytesToCanvas(b64, mime) {
    const bin = atob(b64);
    const arr = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) arr[i] = bin.charCodeAt(i);
    const blob = new Blob([arr], { type: mime || 'image/jpeg' });
    const bmp = await createImageBitmap(blob);
    const c = document.createElement('canvas');
    c.width = bmp.width;
    c.height = bmp.height;
    const ctx = c.getContext('2d', { willReadFrequently: true });
    ctx.drawImage(bmp, 0, 0);
    bmp.close();
    return { canvas: c, ctx, width: c.width, height: c.height };
  }

  function resizeCanvas(src, width, height) {
    if (src.width === width && src.height === height) return src;
    const c = document.createElement('canvas');
    c.width = width;
    c.height = height;
    const ctx = c.getContext('2d', { willReadFrequently: true });
    ctx.drawImage(src, 0, 0, width, height);
    return c;
  }

  function canvasToB64(canvas, mime, quality) {
    const url = canvas.toDataURL(mime, quality);
    const comma = url.indexOf(',');
    return { mime, b64: url.slice(comma + 1), width: canvas.width, height: canvas.height };
  }

  function makeCanvasFromRgba(data, width, height) {
    const c = document.createElement('canvas');
    c.width = width;
    c.height = height;
    const ctx = c.getContext('2d', { willReadFrequently: true });
    const imgData = new ImageData(new Uint8ClampedArray(data.buffer, data.byteOffset, data.byteLength), width, height);
    ctx.putImageData(imgData, 0, 0);
    return c;
  }

  function getRgba(canvas, width, height) {
    const c = resizeCanvas(canvas, width, height);
    return c.getContext('2d', { willReadFrequently: true }).getImageData(0, 0, width, height).data;
  }

  window.__FABDOPE_TEX = {
    async unscramble(b64, mime, pk, pv, flipY = false, maxDim = 4096) {
      const { ctx, width, height } = await bytesToCanvas(b64, mime);
      let imgData = null;
      if (pk !== null && pk !== undefined && pv === 1 && width % 8 === 0 && height % 8 === 0) {
        imgData = ctx.getImageData(0, 0, width, height);
        const total = width * height;
        const offset = total > 0 ? -((pk * 64) % total) : pk;
        unscrambleRgba(imgData.data, width, height, offset, flipY);
        ctx.putImageData(imgData, 0, 0);
      }
      // Keep PNG only when real alpha pixels exist; otherwise JPEG q=0.94 cuts GLB size drastically.
      let hasAlpha = false;
      if (mime === 'image/png') {
        const d = (imgData ?? ctx.getImageData(0, 0, width, height)).data;
        const step = Math.max(4, Math.floor(d.length / 4 / 8192) * 4);
        for (let i = 3; i < d.length; i += step) {
          if (d[i] < 250) { hasAlpha = true; break; }
        }
      }
      let outCanvas = ctx.canvas;
      if (maxDim > 0 && (width > maxDim || height > maxDim)) {
        const scale = maxDim / Math.max(width, height);
        outCanvas = resizeCanvas(outCanvas, Math.max(1, Math.round(width * scale)), Math.max(1, Math.round(height * scale)));
      }
      const outMime = hasAlpha ? 'image/png' : 'image/jpeg';
      return canvasToB64(outCanvas, outMime, outMime === 'image/jpeg' ? 0.94 : undefined);
    },
    async isGrayscaleMask(b64, mime) {
      const { ctx, width, height } = await bytesToCanvas(b64, mime);
      const d = ctx.getImageData(0, 0, width, height).data;
      const step = Math.max(4, Math.floor(d.length / 4 / 4096) * 4);
      let total = 0, gray = 0, dark = 0, bright = 0;
      for (let i = 0; i < d.length; i += step) {
        const r = d[i], g = d[i + 1], b = d[i + 2];
        total++;
        if (Math.abs(r - g) <= 12 && Math.abs(g - b) <= 12) gray++;
        if (r < 64) dark++;
        if (r > 192) bright++;
      }
      return total > 0 && gray / total >= 0.95 && dark > 0 && bright > 0;
    },
    async flipNormalGreen(b64, mime) {
      const { ctx, width, height } = await bytesToCanvas(b64, mime);
      const imgData = ctx.getImageData(0, 0, width, height);
      const d = imgData.data;
      for (let i = 1; i < d.length; i += 4) d[i] = 255 - d[i];
      ctx.putImageData(imgData, 0, 0);
      return canvasToB64(ctx.canvas, 'image/jpeg', 0.94);
    },
    async bakeOpacity(baseB64, baseMime, baseColor, opB64, opMime, invert, alphaFactor, width, height) {
      let baseData;
      if (baseB64) {
        const bc = await bytesToCanvas(baseB64, baseMime);
        baseData = new Uint8ClampedArray(getRgba(bc.canvas, width, height));
      } else {
        baseData = new Uint8ClampedArray(width * height * 4);
        const r = Math.round((baseColor?.[0] ?? 1) * 255);
        const g = Math.round((baseColor?.[1] ?? 1) * 255);
        const b = Math.round((baseColor?.[2] ?? 1) * 255);
        for (let i = 0; i < baseData.length; i += 4) { baseData[i] = r; baseData[i+1] = g; baseData[i+2] = b; baseData[i+3] = 255; }
      }
      const oc = await bytesToCanvas(opB64, opMime);
      const opData = getRgba(oc.canvas, width, height);
      const af = Number.isFinite(alphaFactor) ? alphaFactor : 1;
      for (let i = 0; i < baseData.length; i += 4) {
        let a = opData[i];
        if (invert) a = 255 - a;
        baseData[i + 3] = Math.round((baseData[i + 3] * a * af) / 255);
      }
      const c = makeCanvasFromRgba(baseData, width, height);
      return canvasToB64(c, 'image/png');
    },
    async packMetalRough({ roughB64, roughMime, roughFactor = 1, isGloss = false, metalB64, metalMime, metalFactor = 0, width, height }) {
      const rImg = roughB64 ? getRgba((await bytesToCanvas(roughB64, roughMime)).canvas, width, height) : null;
      const mImg = metalB64 ? getRgba((await bytesToCanvas(metalB64, metalMime)).canvas, width, height) : null;
      const out = new Uint8ClampedArray(width * height * 4);
      const rConst = Math.max(0, Math.min(255, Math.round(roughFactor * 255)));
      const mConst = Math.max(0, Math.min(255, Math.round(metalFactor * 255)));
      for (let i = 0; i < out.length; i += 4) {
        let r = rImg ? rImg[i] : rConst;
        if (isGloss && rImg) r = 255 - r;
        if (rImg && roughFactor < 0.999 && !isGloss) r = Math.min(255, Math.round(r * roughFactor));
        let m = mImg ? mImg[i] : mConst;
        if (mImg && metalFactor > 0.001 && metalFactor < 0.999) m = Math.min(255, Math.round(m * metalFactor));
        out[i] = 255;
        out[i + 1] = r;
        out[i + 2] = m;
        out[i + 3] = 255;
      }
      const c = makeCanvasFromRgba(out, width, height);
      return canvasToB64(c, 'image/jpeg', 0.92);
    },
    async probeDims(b64, mime) {
      const { width, height } = await bytesToCanvas(b64, mime);
      return { width, height };
    },
  };
})();`;
