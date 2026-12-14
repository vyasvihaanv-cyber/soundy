'use strict';

// Streams an uploaded .zip to a temp file, extracts audio into a staging folder
// inside the library (ignored by the scanner because of the dot prefix), then
// publishes it as a soundboard folder. A failed extraction never touches the
// real library.

const fs = require('fs');
const fsp = fs.promises;
const path = require('path');
const os = require('os');
const { pipeline } = require('stream/promises');
const { Transform } = require('stream');
const yauzl = require('yauzl');
const { AUDIO_EXT } = require('./library');

const MAX_IMPORT_BYTES = 1024 * 1024 * 1024; // 1 GB

function sanitizeBoardName(name) {
  let base = String(name || '')
    .replace(/\.zip$/i, '')
    .replace(/[<>:"/\\|?*\x00-\x1f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/[. ]+$/, '');
  if (!base) base = 'Imported board';
  return base.slice(0, 60);
}

function safeSegments(name) {
  const normalized = String(name || '').replace(/\\/g, '/').replace(/^\/+/, '');
  const segments = normalized.split('/').filter((s) => s && s !== '.');
  if (!segments.length) return null;
  for (const segment of segments) {
    if (segment === '..' || /^[a-zA-Z]:$/.test(segment)) return null;
  }
  return segments.map((s) => s.replace(/[<>:"|?*\x00-\x1f]/g, '_'));
}

async function saveUpload(req, dest) {
  let bytes = 0;
  const meter = new Transform({
    transform(chunk, encoding, callback) {
      bytes += chunk.length;
      callback(null, chunk);
    },
  });
  await pipeline(req, meter, fs.createWriteStream(dest));
  if (bytes > MAX_IMPORT_BYTES) {
    const err = new Error('Zip is larger than the 1 GB limit');
    err.code = 'TOO_LARGE';
    throw err;
  }
  return bytes;
}

function openZip(file) {
  return new Promise((resolve, reject) => {
    yauzl.open(file, { lazyEntries: false, autoClose: false }, (err, zip) => {
      if (err) reject(err);
      else resolve(zip);
    });
  });
}

function collectEntries(zip) {
  return new Promise((resolve, reject) => {
    const entries = [];
    zip.on('entry', (entry) => entries.push(entry));
    zip.on('error', reject);
    zip.on('end', () => resolve(entries));
  });
}

function isAudioFile(segments) {
  const base = segments[segments.length - 1];
  return AUDIO_EXT.has(path.extname(base).toLowerCase());
}

async function extractAudio(zip, tempDir) {
  const entries = await collectEntries(zip);
  const audio = [];

  for (const entry of entries) {
    if (/\/$/.test(entry.fileName)) continue;
    const segments = safeSegments(entry.fileName);
    if (!segments) continue;
    if (segments[0] === '__MACOSX') continue;
    if (segments[segments.length - 1].startsWith('.')) continue;
    if (!isAudioFile(segments)) continue;
    audio.push({ entry, segments });
  }

  if (!audio.length) {
    throw new Error('No audio files found in this zip');
  }

  // A zip that wraps everything in one folder ("Act1/...") should not produce
  // board/Act1/... — strip the shared wrapper so the zip name becomes the board.
  const roots = new Set(audio.map((a) => a.segments[0]));
  const canStrip = roots.size === 1 && audio.every((a) => a.segments.length > 1);

  let imported = 0;
  let skipped = 0;
  const written = [];

  for (const { entry, segments } of audio) {
    const rel = canStrip ? segments.slice(1) : segments;
    if (!rel.length) {
      skipped += 1;
      continue;
    }
    const outPath = path.join(tempDir, ...rel);
    const check = path.relative(tempDir, outPath);
    if (check.startsWith('..') || path.isAbsolute(check)) {
      skipped += 1;
      continue;
    }
    try {
      await fsp.mkdir(path.dirname(outPath), { recursive: true });
      const stream = await new Promise((resolve, reject) => {
        zip.openReadStream(entry, (err, s) => (err ? reject(err) : resolve(s)));
      });
      await pipeline(stream, fs.createWriteStream(outPath));
      imported += 1;
      written.push(rel.join('/'));
    } catch {
      skipped += 1;
    }
  }

  return { imported, skipped, written };
}

async function listFiles(root, rel = '', out = []) {
  const entries = await fsp.readdir(path.join(root, rel), { withFileTypes: true });
  for (const entry of entries) {
    const child = rel ? `${rel}/${entry.name}` : entry.name;
    if (entry.isDirectory()) await listFiles(root, child, out);
    else out.push(child);
  }
  return out;
}

async function publish(tempDir, targetDir) {
  if (!fs.existsSync(targetDir)) {
    await fsp.rename(tempDir, targetDir);
    return;
  }
  const files = await listFiles(tempDir);
  for (const rel of files) {
    const from = path.join(tempDir, ...rel.split('/'));
    const to = path.join(targetDir, ...rel.split('/'));
    await fsp.mkdir(path.dirname(to), { recursive: true });
    await fsp.rm(to, { force: true });
    try {
      await fsp.rename(from, to);
    } catch (err) {
      if (err.code !== 'EXDEV') throw err;
      await fsp.copyFile(from, to);
      await fsp.rm(from, { force: true });
    }
  }
  await fsp.rm(tempDir, { recursive: true, force: true });
}

async function importZip({ uploadPath, libraryDir, board }) {
  const tempDir = path.join(libraryDir, `.import-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`);
  const targetDir = path.join(libraryDir, board);
  let zip = null;

  try {
    await fsp.mkdir(tempDir, { recursive: true });
    zip = await openZip(uploadPath);
    const result = await extractAudio(zip, tempDir);

    if (!result.imported) {
      throw new Error('Could not extract any audio from this zip');
    }

    await publish(tempDir, targetDir);
    return { board, imported: result.imported, skipped: result.skipped };
  } finally {
    try {
      zip?.close();
    } catch {
      /* ignore */
    }
    await fsp.rm(tempDir, { recursive: true, force: true }).catch(() => {});
  }
}

function tempZipPath() {
  return path.join(
    os.tmpdir(),
    `soundy-import-${Date.now()}-${Math.random().toString(36).slice(2, 8)}.zip`
  );
}

module.exports = {
  MAX_IMPORT_BYTES,
  sanitizeBoardName,
  saveUpload,
  importZip,
  tempZipPath,
};
