#!/usr/bin/env node
/**
 * fabdope — pull 3D models out of the Fab viewer with unscrambled PBR textures
 * embedded into a verified GLB.
 */

import { existsSync } from 'node:fs';
import { mkdir } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import {
  FabChallenge,
  FabNoPreview,
  previewAnimations,
  previewManifest,
  previewOptions,
  previewTextures,
  resolveTargets,
  search,
} from './fab.mjs';
import {
  downloadTexturesParallel,
  fetchFile,
  safeName,
  textureSets,
  writeJson,
} from './download.mjs';
import { captureToGlb } from './capture.mjs';
import { extractMaterialBindings } from './materials.mjs';

const args = process.argv.slice(2);
const cmd = args[0];

  const BOOLEAN_FLAGS = new Set([
  'json',
  'json-events',
  'headed',
  'no-textures',
  'no-anims',
  'no-bake',
  'no-zup-fix',
  'force-zup-fix',
  'keep-env',
  'help',
]);

function flag(name, fallback = false) {
  const eq = args.find((a) => a.startsWith(`--${name}=`));
  if (eq !== undefined) return eq.slice(name.length + 3);
  const i = args.indexOf(`--${name}`);
  if (i === -1) return fallback;
  if (BOOLEAN_FLAGS.has(name)) return true;
  const next = args[i + 1];
  if (next === undefined || next.startsWith('--')) return true;
  return next;
}

function num(name, fallback) {
  const v = flag(name, null);
  if (v === null || v === true) return fallback;
  const n = Number(v);
  return Number.isFinite(n) ? n : fallback;
}

export function parsePositionals(argv) {
  const out = [];
  for (let i = 1; i < argv.length; i++) {
    const a = argv[i];
    if (a.startsWith('--')) {
      const name = a.slice(2).split('=')[0];
      if (!a.includes('=') && !BOOLEAN_FLAGS.has(name) && i + 1 < argv.length && !argv[i + 1].startsWith('--')) {
        i += 1;
      }
      continue;
    }
    out.push(a);
  }
  return out;
}

const say = (...a) => console.log(...a);
const jsonEventsMode = args.includes('--json-events');
const emitEvent = (payload) => {
  if (jsonEventsMode) process.stdout.write(`${JSON.stringify(payload)}\n`);
};
const logLine = (msg) => {
  if (jsonEventsMode) emitEvent({ event: 'log', message: String(msg) });
  else say(msg);
};

function usage() {
  say(`fabdope — Fab 3D viewer ripper (with PBR unscrambling + GLB embedding)

  search <query> [--limit N] [--cursor C] [--json]
      anonymous listing search

  info <listing-url|uuid|dope-url>
      listing + preview uids + license info

  files <ref> --out DIR [--no-textures] [--max-tex 4096]
      raw preview payload (model_file.binz / file.binz) + texture sets + MANIFEST.json

  rip <ref> --out DIR [--headed] [--no-textures] [--max-tex 2048] [--no-zup-fix]
              [--settle 2500] [--timeout 120000] [--no-bake] [--keep-env] [--json-events]
      capture geometry, unscramble PBR textures, embed materials, write <name>.glb

Exit codes: 0 ok · 1 failure · 2 usage · 3 Cloudflare challenge · 4 no 3D preview
`);
}

async function cmdSearch() {
  const q = parsePositionals(args)[0] ?? '';
  const asJson = flag('json') === true;
  const limit = num('limit', 10);
  const { listings, cursor } = await search({
    q,
    count: limit,
    cursor: flag('cursor', null),
  });
  if (asJson) {
    say(JSON.stringify({ cursor, listings }, null, 2));
    return;
  }
  if (listings.length === 0) {
    say('no results');
    return;
  }
  for (const l of listings) {
    say(`${l.uid}  ${l.title}`);
    say(`  ${l.listingType ?? '-'} · ${l.seller ?? '-'} · ${l.formats.join(',') || 'formats?'}`);
  }
  if (cursor) say(`\nnext page: --cursor ${cursor}`);
}

function printListing(l) {
  say(`${l.title}`);
  say(`  uid       ${l.uid}`);
  say(`  type      ${l.listingType ?? '-'}`);
  say(`  seller    ${l.seller ?? '-'}`);
  say(`  free      ${l.isFree ? 'yes' : 'no'}  ${l.licenses.map((x) => `${x.slug ?? '?'}@${x.price ?? '?'}`).join(' ')}`);
  say(`  formats   ${l.formats.join(', ') || '-'}`);
  say(`  previews  ${l.previews.length}`);
  for (const p of l.previews) say(`    ${p.previewUid}  ${p.status ?? '-'}  ${p.viewerUrl}`);
}

async function cmdInfo() {
  const ref = parsePositionals(args)[0];
  if (!ref) throw new Error('need a listing url, uuid or dope url');
  const { listing: detail, targets } = await resolveTargets(ref);
  if (detail.previews || detail.licenses) {
    printListing(detail);
    return;
  }
  say(`${detail.title ?? '(preview)'}  listing ${detail.uid ?? '-'}`);
  for (const t of targets) say(`  ${t.previewUid}  ${t.viewerUrl}`);
}

async function cmdFiles() {
  const ref = parsePositionals(args)[0];
  const outRoot = resolve(String(flag('out', './fabdope-out')));
  if (!ref) throw new Error('need a reference');
  const { listing: detail, targets } = await resolveTargets(ref);
  const wantTextures = flag('no-textures') !== true;
  const maxTex = num('max-tex', 4096);

  for (const target of targets) {
    const manifest = await previewManifest(target.previewUid);
    const name = safeName(detail.title ?? target.name ?? target.previewUid, 'preview');
    const dir = join(outRoot, `${name}_${target.previewUid.slice(0, 8)}`);
    const dirExisted = existsSync(dir);
    await mkdir(dir, { recursive: true });
    emitEvent({ event: 'dir', dir, created: !dirExisted });

    const file = manifest.files?.[0] ?? null;
    const writes = [];
    if (file?.modelFileUrl) {
      writes.push(await fetchFile(file.modelFileUrl, join(dir, 'model_file.binz'), { overwrite: true }));
    }
    if (file?.bufferFileUrl) {
      writes.push(await fetchFile(file.bufferFileUrl, join(dir, 'file.binz'), { overwrite: true }));
    }

    let textures = [];
    if (wantTextures) {
      const texJson = await previewTextures(target.previewUid);
      textures = textureSets(texJson, { maxRes: maxTex });
      const dl = await downloadTexturesParallel(textures, join(dir, 'textures'), { concurrency: 4, overwrite: true });
      for (const w of dl) writes.push({ path: w.path, bytes: w.bytes });
    }

    await writeJson(join(dir, 'MANIFEST.json'), {
      rippedAt: new Date().toISOString(),
      listing: { uid: detail.uid, title: detail.title, seller: detail.seller, url: detail.url, licenses: detail.licenses },
      preview: { uid: target.previewUid, viewerUrl: target.viewerUrl, ext: manifest.ext ?? null },
      protected: file?.p ?? null,
      files: writes,
      textures: textures.map((t) => ({ name: t.name, uid: t.uid, url: t.url, width: t.width, height: t.height, pk: t.pk, pv: t.pv })),
    });

    say(`${dir}`);
    for (const w of writes) say(`  ${w.bytes.toString().padStart(10)}  ${w.path}`);
  }
}

async function cmdRip() {
  const ref = parsePositionals(args)[0];
  const outRoot = resolve(String(flag('out', './fabdope-out')));
  if (!ref) throw new Error('need a reference');
  const { listing: detail, targets } = await resolveTargets(ref);
  const wantTextures = flag('no-textures') !== true;
  const maxTex = num('max-tex', 2048);
  const zUpToYUp = flag('no-zup-fix') === true
    ? false
    : flag('force-zup-fix') === true
      ? true
      : 'auto';
  const results = [];
  const failures = [];
  const sharedSession = targets.length > 1 ? { session: null, cdp: null } : null;
  const maxClips = flag('no-anims') === true ? 0 : Math.max(1, num('max-clips', 24));

  try {
  for (const target of targets) {
    const name = safeName(detail.title ?? target.name ?? target.previewUid, 'model');
    const dir = join(outRoot, `${name}_${target.previewUid.slice(0, 8)}`);
    const dirExisted = existsSync(dir);
    await mkdir(dir, { recursive: true });
    emitEvent({ event: 'dir', dir, created: !dirExisted });
    logLine(`\n[v] ${name} · preview ${target.previewUid}`);

    const [manifest, optionsJson, animsJson] = await Promise.all([
      previewManifest(target.previewUid).catch(() => ({})),
      previewOptions(target.previewUid).catch(() => null),
      previewAnimations(target.previewUid).catch(() => ({ results: [] })),
    ]);
    const pipeline = manifest.hasDoptions ? 'doptions' : 'standard';
    const animList = Array.isArray(animsJson?.results) ? animsJson.results : [];
    const animCount = animList.length;
    const animNames = animList.map((a) => a?.name).filter((n) => typeof n === 'string' && n.trim().length > 0);
    // Probe real clip durations from Fab's animation .bin.gz tails (falls back to integer API duration).
    const animDurations = {};
    if (maxClips > 0 && animList.length > 0) {
      await Promise.all(animList.slice(0, maxClips).map(async (a) => {
        const name = typeof a?.name === 'string' && a.name.trim() ? a.name : null;
        if (!name) return;
        const apiDur = Number(a?.duration);
        let dur = Number.isFinite(apiDur) && apiDur > 0 ? apiDur : null;
        if (typeof a?.url === 'string' && a.url.startsWith('http')) {
          try {
            const resp = await fetch(a.url, { signal: AbortSignal.timeout(8000) });
            if (resp.ok) {
              const buf = Buffer.from(await resp.arrayBuffer());
              if (buf.length >= 16) {
                const tail = buf.readFloatLE(buf.length - 4);
                const nearApi = !Number.isFinite(apiDur) || apiDur < 0 || Math.abs(tail - apiDur) <= 1.0;
                if (Number.isFinite(tail) && tail > 0.02 && tail <= 120 && nearApi) {
                  dur = tail;
                }
              }
            }
          } catch {}
        }
        if (dur !== null) animDurations[name] = dur;
      }));
    }
    const materialBindings = optionsJson ? extractMaterialBindings(optionsJson) : [];
    emitEvent({
      event: 'meta',
      uid: detail.uid ?? null,
      previewUid: target.previewUid,
      title: detail.title ?? name,
      seller: detail.seller ?? null,
      thumbnailUrl: detail.thumbnailUrl ?? null,
      pipeline,
      materials: materialBindings.length,
      animations: animCount,
    });
    logLine(`    pipeline ${pipeline} · ext ${manifest.ext ?? '?'} · mats ${materialBindings.length} · anims ${animCount}`);
    if (animCount > 0) {
      logLine(`    preview lists ${animCount} animation(s) — capturing live GPU bone frames when rigged`);
    }

    if (materialBindings.length > 0) {
      await writeJson(join(dir, 'material_bindings.json'), materialBindings);
    }

    let textures = [];
    if (wantTextures) {
      try {
        emitEvent({ event: 'progress', stage: 'download-textures', percent: 5 });
        const texJson = await previewTextures(target.previewUid);
        textures = textureSets(texJson, { maxRes: maxTex });
        if (textures.length > 0) {
          await downloadTexturesParallel(textures, join(dir, 'textures'), { concurrency: 4, overwrite: true });
          logLine(`    downloaded ${textures.length} texture set(s) (max ${maxTex}px)`);
        }
      } catch (err) {
        logLine(`    textures failed: ${err.message}`);
      }
    }

    const res = await captureToGlb({
      viewerUrl: target.viewerUrl,
      outFile: join(dir, `${name}.glb`),
      outDir: dir,
      headed: flag('headed') === true,
      settleMs: num('settle', 2500),
      timeoutMs: num('timeout', 120_000),
      bake: flag('no-bake') !== true,
      keepEnvironment: flag('keep-env') === true,
      zUpToYUp,
      downloadedTextures: textures,
      materialBindings,
      animNames,
      animDurations,
      maxClips,
      maxTex,
      sharedSession,
      onProgress: (stage, percent) => emitEvent({ event: 'progress', stage, percent }),
      log: (m) => logLine(`    ${m}`),
    }).catch((err) => {
      failures.push({ previewUid: target.previewUid, title: name, pipeline, reason: err.message });
      logLine(`    failed: ${err.message}`);
      emitEvent({ event: 'error', code: 'CAPTURE_FAILED', previewUid: target.previewUid, message: err.message });
      return null;
    });
    if (!res) continue;
    logLine(`    glb ${(res.bytes / (1024 * 1024)).toFixed(2)} MB · ${res.meshes} meshes · ${res.vertices} verts · ${res.triangles} tris · ${res.materials} mats · ${res.textures} tex${res.bones ? ` · ${res.bones} bones · ${res.animations} anim(s)` : ''}`);

    const manifestPath = join(dir, 'MANIFEST.json');
    await writeJson(manifestPath, {
      rippedAt: new Date().toISOString(),
      listing: { uid: detail.uid, title: detail.title, seller: detail.seller, url: detail.url, thumbnailUrl: detail.thumbnailUrl ?? null, licenses: detail.licenses },
      preview: { uid: target.previewUid, viewerUrl: target.viewerUrl, pipeline, ext: manifest.ext ?? null, animations: animCount },
      glb: {
        file: `${name}.glb`,
        bytes: res.bytes,
        meshes: res.meshes,
        vertices: res.vertices,
        triangles: res.triangles,
        materials: res.materials,
        textures: res.textures,
        images: res.images,
      },
      capture: res.capture,
      textures: textures.map((t) => ({ name: t.name, uid: t.uid, url: t.url, width: t.width, height: t.height, pk: t.pk, pv: t.pv })),
    });
    emitEvent({
      event: 'done',
      dir,
      glb: res.outFile,
      manifest: manifestPath,
      stats: {
        bytes: res.bytes,
        meshes: res.meshes,
        vertices: res.vertices,
        triangles: res.triangles,
        materials: res.materials,
        textures: res.textures,
        hasSkin: !!res.capture?.hasSkin,
        bones: res.bones ?? 0,
        animations: res.animations ?? animCount,
      },
    });
    results.push(res);
  }
  } finally {
    if (sharedSession?.session) sharedSession.session.close();
  }

  if (!jsonEventsMode) {
    say(`\ndone: ${results.length} model(s) in ${outRoot}`);
    if (failures.length) {
      say(`failed: ${failures.length}`);
      for (const f of failures) say(`  ${f.title} (${f.pipeline}): ${f.reason}`);
    }
  }
  if (failures.length) process.exitCode = 1;
}

async function main() {
  if (!cmd || cmd === 'help' || cmd === '--help' || cmd === '-h') {
    usage();
    return;
  }
  if (cmd === 'search') return cmdSearch();
  if (cmd === 'info') return cmdInfo();
  if (cmd === 'files') return cmdFiles();
  if (cmd === 'rip') return cmdRip();
  usage();
  process.exitCode = 2;
}

main().catch((err) => {
  if (err instanceof FabChallenge) {
    emitEvent({ event: 'error', code: 'FAB_CHALLENGE', message: err.message });
    if (!jsonEventsMode) {
      console.error(`blocked: ${err.message}`);
      console.error('Fab is challenging this IP. Wait a few minutes, or retry with a browser session cookie.');
    }
    process.exitCode = 3;
  } else if (err instanceof FabNoPreview) {
    emitEvent({ event: 'error', code: 'NO_PREVIEW', message: err.message });
    if (!jsonEventsMode) console.error(`no preview: ${err.message}`);
    process.exitCode = 4;
  } else {
    emitEvent({ event: 'error', code: 'ERROR', message: err.message });
    if (!jsonEventsMode) console.error(`error: ${err.message}`);
    process.exitCode = 1;
  }
});
