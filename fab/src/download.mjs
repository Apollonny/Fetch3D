/**
 * File side: fetch preview payloads and texture sets with timeouts,
 * bounded concurrency, clean extensions, and cleanup of partial files.
 */

import { createWriteStream } from 'node:fs';
import { mkdir, rename, stat, unlink, writeFile } from 'node:fs/promises';
import { dirname, extname, join } from 'node:path';
import { Readable } from 'node:stream';
import { pipeline } from 'node:stream/promises';
import { UA } from './fab.mjs';

const DEFAULT_MAX_BYTES = 512 * 1024 * 1024;
const DEFAULT_TIMEOUT_MS = 60_000;

export function safeName(input, fallback = 'asset') {
  const cleaned = String(input ?? '')
    .replace(/[^\w\-. ]+/g, '_')
    .replace(/\s+/g, ' ')
    .trim()
    .slice(0, 80);
  return cleaned || fallback;
}

async function sizeOf(path) {
  try {
    return (await stat(path)).size;
  } catch {
    return -1;
  }
}

/**
 * @returns {Promise<{ path: string, bytes: number, skipped?: boolean }>}
 */
export async function fetchFile(
  url,
  destPath,
  { maxBytes = DEFAULT_MAX_BYTES, overwrite = false, timeoutMs = DEFAULT_TIMEOUT_MS } = {},
) {
  const existing = await sizeOf(destPath);
  if (existing >= 0 && !overwrite) {
    return { path: destPath, bytes: existing, skipped: true };
  }
  await mkdir(dirname(destPath), { recursive: true });

  let res;
  let lastErr;
  for (let attempt = 0; attempt < 2; attempt++) {
    try {
      res = await fetch(url, {
        headers: { 'User-Agent': UA, Accept: '*/*', Referer: 'https://www.fab.com/' },
        redirect: 'follow',
        signal: AbortSignal.timeout(timeoutMs),
      });
      if (res.ok || (res.status !== 429 && res.status < 500)) break;
      lastErr = new Error(`HTTP ${res.status} for ${url}`);
    } catch (err) {
      lastErr = err;
    }
    await new Promise((r) => setTimeout(r, 400 * (attempt + 1)));
  }
  if (!res) throw lastErr ?? new Error(`download failed for ${url}`);
  if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
  const declared = Number(res.headers.get('content-length') ?? 0);
  if (declared > maxBytes) {
    throw new Error(`refusing ${url}: ${declared} bytes exceeds cap ${maxBytes}`);
  }

  const tmp = `${destPath}.part`;
  let written = 0;
  const sink = createWriteStream(tmp);
  const body = Readable.fromWeb(res.body);
  body.on('data', (chunk) => {
    written += chunk.length;
    if (written > maxBytes) body.destroy(new Error(`download exceeded cap ${maxBytes} bytes`));
  });
  try {
    await pipeline(body, sink);
  } catch (err) {
    await unlink(tmp).catch(() => {});
    throw err;
  }
  await rename(tmp, destPath);
  return { path: destPath, bytes: written };
}

/**
 * Flattens the preview texture payload into downloadable sets, preserving
 * Sketchfab-style `pk`/`pv` scramble metadata and honoring `maxRes`.
 */
export function textureSets(texturesJson, { maxRes = 4096 } = {}) {
  const results = Array.isArray(texturesJson?.results) ? texturesJson.results : [];
  return results.map((entry, index) => {
    const images = Array.isArray(entry.images) ? entry.images : [];
    // Never fall down to tiny <=128px placeholder thumbnails when an asset only ships 4K maps.
    const real = images.filter((img) => Math.max(img.width ?? 0, img.height ?? 0) > 128);
    const src = real.length > 0 ? real : images;
    const within = src.filter((img) => Math.max(img.width ?? 0, img.height ?? 0) <= maxRes);
    const pool = within.length > 0 ? within : src;
    const best = pool.reduce(
      (b, img) => ((img.width ?? 0) * (img.height ?? 0) > (b.width ?? 0) * (b.height ?? 0) ? img : b),
      pool[0] ?? null,
    );
    return {
      index,
      uid: entry.uid ?? null,
      name: entry.name ?? `texture_${index}`,
      options: entry.options ?? null,
      url: best?.url ?? null,
      width: best?.width ?? null,
      height: best?.height ?? null,
      pk: best?.pk ?? null,
      pv: best?.pv ?? null,
      all: images.map((img) => ({
        url: img.url,
        width: img.width,
        height: img.height,
        pk: img.pk ?? null,
        pv: img.pv ?? null,
      })),
    };
  });
}

/** Runs async downloads with bounded worker concurrency. */
export async function downloadTexturesParallel(sets, texDir, { concurrency = 4, overwrite = true } = {}) {
  const out = [];
  let cursor = 0;
  const worker = async () => {
    while (cursor < sets.length) {
      const idx = cursor++;
      const set = sets[idx];
      if (!set.url) continue;
      const dest = textureDest(texDir, set);
      try {
        const written = await fetchFile(set.url, dest, { overwrite });
        set.localPath = dest;
        out[idx] = { ...written, set };
      } catch {
        // Keep the rest of the texture set even if one map times out on large 100+ texture assets.
      }
    }
  };
  const count = Math.min(Math.max(1, concurrency), Math.max(1, sets.length));
  await Promise.all(Array.from({ length: count }, worker));
  return out.filter(Boolean);
}

export async function writeJson(path, value) {
  await mkdir(dirname(path), { recursive: true });
  await writeFile(path, JSON.stringify(value, null, 2), 'utf8');
}

const KNOWN_IMG_EXT = new Set(['.jpg', '.jpeg', '.png', '.webp', '.tga', '.bmp', '.dds']);

export function textureDest(dir, set) {
  const urlExt = set.url ? (set.url.split('?')[0].match(/\.(\w{2,5})$/)?.[1]?.toLowerCase() ?? 'img') : 'img';
  let base = safeName(set.name, 'texture');
  // Strip any existing image extension from the asset name so we never emit `.jpg.jpeg`.
  const existingExt = extname(base).toLowerCase();
  if (KNOWN_IMG_EXT.has(existingExt)) {
    base = base.slice(0, -existingExt.length);
  }
  return join(dir, `${String(set.index).padStart(2, '0')}_${base}.${urlExt}`);
}
