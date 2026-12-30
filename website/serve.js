const http = require('http');
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

const ROOT = __dirname;
const PORT = Number(process.env.PORT) || 8080;

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.mjs': 'application/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.webp': 'image/webp',
  '.avif': 'image/avif',
  '.jpg': 'image/jpeg',
  '.jpeg': 'image/jpeg',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
  '.woff2': 'font/woff2',
  '.mp4': 'video/mp4',
  '.ico': 'image/x-icon',
};

const COMPRESSIBLE = new Set(['.html', '.css', '.js', '.mjs', '.json', '.svg']);
const gzCache = new Map();
const brCache = new Map();

function resolveFile(reqPath) {
  let clean = decodeURIComponent(reqPath.split('?')[0]);
  if (clean === '/') clean = '/index.html';
  const safe = path.normalize(clean).replace(/^(\.\.[/\\])+/, '');
  let candidate = path.join(ROOT, safe);
  if (fs.existsSync(candidate) && fs.statSync(candidate).isFile()) return candidate;
  if (!path.extname(candidate)) {
    const htmlCandidate = candidate + '.html';
    if (fs.existsSync(htmlCandidate) && fs.statSync(htmlCandidate).isFile()) return htmlCandidate;
  }
  return null;
}

function getCompressed(file, mtimeMs, enc) {
  const cache = enc === 'br' ? brCache : gzCache;
  const hit = cache.get(file);
  if (hit && hit.mtimeMs === mtimeMs) return hit.buf;
  const raw = fs.readFileSync(file);
  const buf = enc === 'br'
    ? zlib.brotliCompressSync(raw, { params: { [zlib.constants.BROTLI_PARAM_QUALITY]: 5 } })
    : zlib.gzipSync(raw, { level: 6 });
  cache.set(file, { mtimeMs, buf });
  return buf;
}

const server = http.createServer((req, res) => {
  const reqUrl = (req.url || '/').split('?')[0];
  if (reqUrl.startsWith('/api/')) {
    res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
    res.end(JSON.stringify({ ok: false, offline: true, messages: [], items: [] }));
    return;
  }

  const file = resolveFile(req.url || '/');
  if (!file) {
    res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
    res.end('Not Found');
    return;
  }

  const ext = path.extname(file).toLowerCase();
  const type = MIME[ext] || 'application/octet-stream';
  const stat = fs.statSync(file);
  const etag = `W/"${stat.size}-${Math.floor(stat.mtimeMs)}-v3"`;
  const isImmutableMedia = new Set(['.woff2', '.webp', '.avif', '.jpg', '.jpeg', '.png', '.mp4', '.svg']).has(ext);
  const cacheControl = isImmutableMedia ? 'public, max-age=31536000, immutable' : 'no-cache';

  if (req.headers['if-none-match'] === etag) {
    res.writeHead(304, { ETag: etag, 'Cache-Control': cacheControl });
    res.end();
    return;
  }

  const range = req.headers.range;
  if (range) {
    const [startStr, endStr] = range.replace(/bytes=/, '').split('-');
    const start = parseInt(startStr, 10) || 0;
    const end = endStr ? parseInt(endStr, 10) : stat.size - 1;
    if (start >= stat.size || end >= stat.size || start > end) {
      res.writeHead(416, { 'Content-Range': `bytes */${stat.size}` });
      res.end();
      return;
    }
    res.writeHead(206, {
      'Content-Range': `bytes ${start}-${end}/${stat.size}`,
      'Accept-Ranges': 'bytes',
      'Content-Length': end - start + 1,
      'Content-Type': type,
      'Cache-Control': cacheControl,
      ETag: etag,
    });
    fs.createReadStream(file, { start, end }).pipe(res);
    return;
  }

  const acceptEnc = String(req.headers['accept-encoding'] || '');
  if (COMPRESSIBLE.has(ext) && (acceptEnc.includes('br') || acceptEnc.includes('gzip'))) {
    const enc = acceptEnc.includes('br') ? 'br' : 'gzip';
    const body = getCompressed(file, stat.mtimeMs, enc);
    res.writeHead(200, {
      'Content-Type': type,
      'Content-Encoding': enc,
      'Content-Length': body.length,
      Vary: 'Accept-Encoding',
      'Cache-Control': cacheControl,
      ETag: etag,
    });
    res.end(body);
    return;
  }

  res.writeHead(200, {
    'Content-Type': type,
    'Content-Length': stat.size,
    'Accept-Ranges': 'bytes',
    'Cache-Control': cacheControl,
    ETag: etag,
  });
  fs.createReadStream(file).pipe(res);
});

server.listen(PORT, '127.0.0.1', () => {
  console.log(`Fetch3D yerelde acik: http://127.0.0.1:${PORT}`);
});
