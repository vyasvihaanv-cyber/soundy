'use strict';

// Streams an uploaded .zip to a temp file, extracts audio into staging folders
// inside the library (ignored by the scanner because of the dot prefix), then
// publishes each scene. A failed extraction never touches the real library.
//
// Scenes come from folders on import: every top-level folder in the zip becomes
// a scene, and audio at the root becomes one scene named after the zip. Scenes
// are a hand-made list otherwise; rescans never add scenes by themselves.

const fs = require('fs');
const fsp = fs.promises;
const path = require('path');
const os = require('os');
const { pipeline } = require('stream/promises');
const { Transform } = require('stream');
const yauzl = require('yauzl');
const { AUDIO_EXT } = require('./library');

const MAX_IMPORT_BYTES = 1024 * 1024 * 1024; // 1 GB
const WINDOWS_RESERVED = /^(con|prn|aux|nul|com[1-9]|lpt[1-9])$/i;

function sanitizeSceneName(name) {
  let base = String(name || '')
    .replace(/\.zip$/i, '')
    .replace(/[<>:"/\\|?*\x00-\x1f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/^\.+/, '')
    .replace(/[. ]+$/, '');
  if (!base) base = 'Imported scenes';
  if (WINDOWS_RESERVED.test(base)) base += ' scene';
  return base.slice(0, 60);
}

function safeSegment(name) {
  let segment = String(name || '')
    .replace(/[<>:"/\\|?*\x00-\x1f]/g, '_')
    .replace(/^\.+/, '')
    .replace(/[. ]+$/, '');
  if (!segment) segment = '_';
  if (WINDOWS_RESERVED.test(segment)) segment = `_${segment}`;
  return segment;
}

function safeSegments(name) {
  const normalized = String(name || '').replace(/\\/g, '/').replace(/^\/+/, '');
  const segments = normalized.split('/').filter((s) => s && s !== '.');
  if (!segments.length) return null;
  for (const segment of segments) {
    if (segment === '..' || /^[a-zA-Z]:$/.test(segment)) return null;
  }
  return segments.map(safeSegment);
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

// A single wrapper folder is stripped when it looks like a container: named
// after the zip, a generic name like "Audio", or holding several scene folders.
// Any other top-level folder is a scene in its own right.
const GENERIC_WRAPPER = /^(audio|sounds?|soundboard|soundboards|scenes?|cues?|import|upload|files?|media|content)$/i;

function stripWrapper(audio, fallbackScene) {
  const roots = new Set(audio.map((a) => a.segments[0]));
  if (roots.size !== 1) return false;
  if (audio.some((a) => a.segments.length === 1)) return false;
  const only = [...roots][0];
  const namedLikeZip = sanitizeSceneName(only).toLowerCase() === fallbackScene.toLowerCase();
  const generic = GENERIC_WRAPPER.test(only.replace(/[._-]+/g, ' ').trim());
  if (namedLikeZip || generic) return true;
  const children = new Set(
    audio.filter((a) => a.segments.length > 2).map((a) => a.segments[1].toLowerCase())
  );
  return children.size >= 2;
}

async function extractAudio(zip, tempDir, fallbackScene) {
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

  const canStrip = stripWrapper(audio, fallbackScene);
  const plans = [];
  const sceneNames = new Map();
  let skipped = 0;

  // Windows treats folder names case-insensitively; keep one scene per name.
  const sceneFor = (raw) => {
    const key = raw.toLowerCase();
    let name = sceneNames.get(key);
    if (!name) {
      name = raw;
      sceneNames.set(key, name);
    }
    return name;
  };

  for (const item of audio) {
    const rel = canStrip ? item.segments.slice(1) : item.segments;
    if (!rel.length) {
      skipped += 1;
      continue;
    }
    const scene = sceneFor(rel.length > 1 ? sanitizeSceneName(rel[0]) : fallbackScene);
    const rest = rel.length > 1 ? rel.slice(1) : rel;
    plans.push({ entry: item.entry, scene, rest });
  }

  let imported = 0;
  const scenes = new Map();

  for (const { entry, scene, rest } of plans) {
    const outPath = path.join(tempDir, scene, ...rest);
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
      let summary = scenes.get(scene);
      if (!summary) {
        summary = { name: scene, imported: 0, files: [] };
        scenes.set(scene, summary);
      }
      summary.imported += 1;
      summary.files.push([scene, ...rest].join('/'));
    } catch {
      skipped += 1;
    }
  }

  return { imported, skipped, scenes: [...scenes.values()] };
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

async function publish(fromDir, targetDir) {
  if (!fs.existsSync(targetDir)) {
    await fsp.rename(fromDir, targetDir);
    return;
  }
  const files = await listFiles(fromDir);
  for (const rel of files) {
    const from = path.join(fromDir, ...rel.split('/'));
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
  await fsp.rm(fromDir, { recursive: true, force: true });
}

async function importZip({ uploadPath, libraryDir, name }) {
  const fallbackScene = sanitizeSceneName(name);
  const tempDir = path.join(libraryDir, `.import-${Date.now()}-${Math.random().toString(36).slice(2, 8)}`);
  let zip = null;

  try {
    await fsp.mkdir(tempDir, { recursive: true });
    zip = await openZip(uploadPath);
    const result = await extractAudio(zip, tempDir, fallbackScene);

    if (!result.imported) {
      throw new Error('Could not extract any audio from this zip');
    }

    const scenes = [];
    for (const scene of result.scenes) {
      await publish(path.join(tempDir, scene.name), path.join(libraryDir, scene.name));
      scenes.push({ name: scene.name, imported: scene.imported, files: scene.files });
    }

    return {
      scenes,
      imported: result.imported,
      skipped: result.skipped,
    };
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
  sanitizeSceneName,
  saveUpload,
  importZip,
  tempZipPath,
};
