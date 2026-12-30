/**
 * Fab public read client.
 *
 * Every route here is the same one the anonymous dope viewer uses:
 *   /i/listings/search      listing index (anonymous JSON)
 *   /i/listings/{uid}       detail, carries medias[] -> preview uid
 *   /i/previews/{uid}       preview manifest: binz urls + protection blob
 *   /i/previews/{uid}/textures  texture sets used by the preview
 * No cookie, no auth header, nothing borrowed from a browser profile.
 */

const ORIGIN = 'https://www.fab.com';
const UA =
  'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 ' +
  '(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36';

export class FabChallenge extends Error {
  constructor(url, status) {
    super(`FAB_CHALLENGE: ${status} from ${url} (Cloudflare challenge, retry later)`);
    this.name = 'FabChallenge';
    this.status = status;
  }
}

export class FabError extends Error {
  constructor(message, { status, url } = {}) {
    super(message);
    this.name = 'FabError';
    this.status = status;
    this.url = url;
  }
}

export class FabNoPreview extends Error {
  constructor(uid, url) {
    super(`NO_PREVIEW: listing ${uid} has no 3D preview media`);
    this.name = 'FabNoPreview';
    this.code = 'NO_PREVIEW';
    this.url = url;
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** JSON GET with timeout and one retry on 429/5xx. 403 is a challenge, not a retry case. */
async function getJson(url, { attempts = 2, timeoutMs = 30_000 } = {}) {
  let lastErr;
  for (let i = 0; i < attempts; i++) {
    let res;
    try {
      res = await fetch(url, {
        headers: { 'User-Agent': UA, Accept: 'application/json' },
        redirect: 'follow',
        signal: AbortSignal.timeout(timeoutMs),
      });
    } catch (err) {
      lastErr = new FabError(`network: ${err.message}`, { url });
      await sleep(400 * (i + 1));
      continue;
    }
    if (res.status === 403) throw new FabChallenge(url, 403);
    if (res.status === 404) throw new FabError(`not found: ${url}`, { status: 404, url });
    if (!res.ok) {
      lastErr = new FabError(`HTTP ${res.status}: ${url}`, { status: res.status, url });
      await sleep(500 * (i + 1));
      continue;
    }
    const text = await res.text();
    try {
      return JSON.parse(text);
    } catch {
      lastErr = new FabError(`non-JSON body from ${url}`, { url });
    }
  }
  throw lastErr ?? new FabError(`failed: ${url}`, { url });
}

const UUID_RE = /[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}/i;

/**
 * Accepts a full fab.com url, a bare uuid, or a pasted dope link.
 * Returns { kind: 'listing'|'preview', uid }.
 */
export function parseRef(input) {
  const raw = String(input ?? '').trim();
  if (!raw) throw new FabError('empty reference');
  const uidMatch = raw.match(UUID_RE);
  if (!uidMatch) throw new FabError(`no uuid in reference: ${raw}`);
  const uid = uidMatch[0].toLowerCase();
  if (/\/dope\//i.test(raw)) return { kind: 'preview', uid };
  if (/\/listings\//i.test(raw)) return { kind: 'listing', uid };
  // bare uuid: listings are the far more common thing to paste
  return { kind: 'listing', uid, bare: true };
}

export function searchUrl({ q, count = 24, cursor, currency = 'USD' }) {
  const u = new URL('/i/listings/search', ORIGIN);
  if (q) u.searchParams.set('q', q);
  u.searchParams.set('count', String(Math.min(Math.max(count, 1), 24)));
  u.searchParams.set('currency', currency);
  if (cursor) u.searchParams.set('cursor', cursor);
  return u.toString();
}

export async function search(opts) {
  const want = Math.min(Math.max(opts.count ?? 10, 1), 24);
  let cursor = opts.cursor ?? null;
  const listings = [];
  const data = await getJson(searchUrl({ ...opts, count: want, cursor }));
  const results = Array.isArray(data.results) ? data.results : [];
  for (const r of results) {
    listings.push({
      uid: r.uid,
      title: r.title ?? '(untitled)',
      listingType: r.listingType ?? null,
      seller: r.user?.sellerName ?? null,
      formats: (r.assetFormats ?? []).map((f) => f.assetFormatType?.code).filter(Boolean),
      url: `${ORIGIN}/listings/${r.uid}`,
    });
    if (listings.length >= want) break;
  }
  cursor = data.cursors?.next ?? null;
  return { cursor, listings };
}

export async function listing(uid, { currency = 'USD' } = {}) {
  const data = await getJson(`${ORIGIN}/i/listings/${uid}?currency=${currency}`);
  const previewMedia = (data.medias ?? []).filter((m) => m.type === 'model');
  const licenses = (data.licenses ?? []).map((l) => ({
    slug: l.slug ?? l.licenseSlug ?? null,
    price: l.price ?? l.effectivePrice ?? null,
  }));
  const thumbs = Array.isArray(data.thumbnails) ? data.thumbnails : [];
  const bestThumb = thumbs
    .flatMap((t) => (Array.isArray(t.images) ? t.images : t.mediaUrl ? [{ url: t.mediaUrl, width: t.width ?? 0 }] : []))
    .reduce((b, img) => ((img.width ?? 0) > (b?.width ?? -1) ? img : b), null);
  return {
    uid: data.uid,
    title: data.title ?? '(untitled)',
    listingType: data.listingType ?? null,
    seller: data.user?.sellerName ?? null,
    url: `${ORIGIN}/listings/${data.uid}`,
    thumbnailUrl: bestThumb?.url ?? null,
    description: (data.description ?? '').slice(0, 4000),
    licenses,
    isFree: licenses.some((l) => Number(l.price) === 0),
    previews: previewMedia.map((m) => ({
      previewUid: m.previewUid,
      name: m.name ?? null,
      viewerUrl: m.mediaUrl ?? `${ORIGIN}/dope/${m.previewUid}`,
      status: m.processingStatus ?? null,
    })),
    formats: (data.assetFormats ?? [])
      .map((f) => f.assetFormatType?.code)
      .filter(Boolean),
  };
}

export async function previewManifest(previewUid) {
  return getJson(`${ORIGIN}/i/previews/${previewUid}`);
}

export async function previewTextures(previewUid) {
  return getJson(`${ORIGIN}/i/previews/${previewUid}/textures`);
}

export async function previewOptions(previewUid) {
  return getJson(`${ORIGIN}/i/previews/${previewUid}/options`);
}

export async function previewAnimations(previewUid) {
  return getJson(`${ORIGIN}/i/previews/${previewUid}/animations`);
}

/**
 * Resolve any reference down to the list of previews worth ripping.
 * A listing can carry several model previews; each becomes its own target.
 */
export async function resolveTargets(ref) {
  const parsed = parseRef(ref);
  if (parsed.kind === 'preview') {
    const manifest = await previewManifest(parsed.uid);
    return {
      listing: { uid: manifest.listingId ?? null, title: manifest.name ?? '(preview)' },
      targets: [{ previewUid: parsed.uid, name: manifest.name ?? null, viewerUrl: `${ORIGIN}/dope/${parsed.uid}` }],
    };
  }
  const detail = await listing(parsed.uid);
  if (detail.previews.length === 0) {
    throw new FabNoPreview(parsed.uid, detail.url);
  }
  return { listing: detail, targets: detail.previews };
}

export { ORIGIN, UA };
