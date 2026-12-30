'use strict';

const fs = require('fs');
const path = require('path');

const MAX_ENTRY_BYTES = 512 * 1024 * 1024;
const MAX_NAME_LEN = 512;

// Marmoset .mview archive: repeated [name\0][mime\0][u32 flags][u32 size][u32 rawSize][data].
// Bit 0 of flags marks an LZW-style compressed entry. The decoder below is the
// same 12-bit dictionary scheme used by Marmoset Toolbag and mview-rs.
function decompress(input, compressedSize, uncompressedSize) {
  if (uncompressedSize <= 0 || uncompressedSize > MAX_ENTRY_BYTES) {
    throw new Error(`şişirilmiş boyut sınır dışı (${uncompressedSize})`);
  }
  if (compressedSize < 2 || compressedSize > input.length) {
    throw new Error('sıkıştırılmış blok kesik');
  }
  const out = Buffer.alloc(uncompressedSize);
  let pos = 0;
  const next = () => {
    if (pos >= compressedSize) throw new Error('sıkıştırılmış akış beklenmedik şekilde bitti');
    return input[pos++];
  };
  out[0] = next();
  let sequence = 256;
  let index = 1;
  let counter = 1;
  let prevStart = 0;
  let prevLen = 1;
  const seqStart = new Uint32Array(4096);
  const seqLen = new Uint32Array(4096);
  seqLen.fill(1);
  let prevHigh = next();

  for (;;) {
    const packedPos = 1 + counter + Math.floor(counter / 2);
    if (packedPos >= compressedSize) break;
    let code;
    if (counter % 2 === 0) {
      const low = next();
      const high = next();
      prevHigh = high;
      code = ((high & 15) << 8) | low;
    } else {
      const low = prevHigh;
      const high = next();
      code = (high << 4) | (low >> 4);
    }

    let start;
    let length;
    // Record where the current sequence is written in `out`, so the next
    // dictionary entry (prev + firstByte(curr)) reads contiguous bytes.
    const outPos = index;
    if (code < sequence) {
      if (code < 256) {
        if (index >= uncompressedSize) throw new Error('LZW çıktısı taşma');
        out[index++] = code;
        length = 1;
      } else {
        start = seqStart[code];
        length = seqLen[code];
        if (index + length > uncompressedSize) throw new Error('LZW çıktısı taşma');
        out.copy(out, index, start, start + length);
        index += length;
      }
    } else if (code === sequence) {
      if (index + prevLen + 1 > uncompressedSize) throw new Error('LZW çıktısı taşma');
      out.copy(out, index, prevStart, prevStart + prevLen);
      index += prevLen;
      out[index++] = out[prevStart];
      length = prevLen + 1;
    } else {
      break;
    }

    seqStart[sequence] = prevStart;
    seqLen[sequence] = prevLen + 1;
    prevStart = outPos;
    prevLen = length;
    sequence += 1;
    if (sequence >= 4096) sequence = 256;
    counter += 1;
  }
  return out;
}

function parseArchive(buffer) {
  if (!Buffer.isBuffer(buffer) || buffer.length < 16) {
    throw new Error('.mview dosyası geçersiz veya boş');
  }
  let pos = 0;
  const entries = [];
  const byName = new Map();

  const readCString = () => {
    const end = buffer.indexOf(0, pos);
    if (end === -1) throw new Error('başlıkta sonlandırılmamış metin');
    if (end - pos > MAX_NAME_LEN) throw new Error('başlık adı çok uzun');
    const value = buffer.toString('utf8', pos, end);
    pos = end + 1;
    return value;
  };

  while (pos < buffer.length) {
    // Archive may be padded with zero bytes at the tail.
    if (buffer[pos] === 0 && pos + 1 === buffer.length) break;
    if (pos + 2 > buffer.length) break;
    const name = readCString();
    const mime = readCString();
    if (name === '' && mime === '') break;
    if (pos + 12 > buffer.length) throw new Error(`başlık kesik: ${name || '(boş)'}`);
    const flags = buffer.readUInt32LE(pos);
    const size = buffer.readUInt32LE(pos + 4);
    const rawSize = buffer.readUInt32LE(pos + 8);
    pos += 12;
    if (size > buffer.length - pos) throw new Error(`girdi boyutu dosyayı aşıyor: ${name}`);
    if (size > MAX_ENTRY_BYTES || rawSize > MAX_ENTRY_BYTES) {
      throw new Error(`girdi boyutu sınır dışı: ${name}`);
    }
    const compressed = (flags & 1) !== 0;
    let data;
    if (compressed) {
      data = decompress(buffer.subarray(pos, pos + size), size, rawSize);
    } else {
      data = Buffer.from(buffer.subarray(pos, pos + size));
    }
    pos += size;
    const entry = { name, mime, flags, compressed, size, rawSize: rawSize || data.length, data };
    entries.push(entry);
    if (!byName.has(name)) byName.set(name, entry);
  }

  if (entries.length === 0) throw new Error('.mview içinde girdi bulunamadı');
  return { entries, byName };
}

function safeRelativeName(name) {
  const parts = String(name || '')
    .replace(/\\/g, '/')
    .split('/')
    .filter((part) => part !== '' && part !== '.' && part !== '..')
    .map((part) => part.replace(/[<>:"|?*\x00-\x1f]/g, '_'));
  return parts.length ? parts.join(path.sep) : 'unnamed.bin';
}

function uniqueRelativeName(rel, used) {
  let candidate = rel;
  let key = candidate.toLowerCase();
  if (!used.has(key)) {
    used.add(key);
    return candidate;
  }
  const dir = path.dirname(rel);
  const ext = path.extname(rel);
  const base = path.basename(rel, ext);
  for (let i = 2; ; i++) {
    const file = `${base}_${i}${ext}`;
    candidate = dir === '.' ? file : path.join(dir, file);
    key = candidate.toLowerCase();
    if (!used.has(key)) {
      used.add(key);
      return candidate;
    }
  }
}

function extractTo(parsed, outDir) {
  fs.mkdirSync(outDir, { recursive: true });
  const used = new Set();
  const written = [];
  for (const entry of parsed.entries) {
    const rel = uniqueRelativeName(safeRelativeName(entry.name), used);
    const target = path.join(outDir, rel);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, entry.data);
    written.push(path.relative(outDir, target));
  }
  return written;
}

function readMviewFile(filePath) {
  const buffer = fs.readFileSync(filePath);
  const parsed = parseArchive(buffer);
  return { buffer, parsed };
}

module.exports = { decompress, parseArchive, extractTo, readMviewFile, safeRelativeName };
