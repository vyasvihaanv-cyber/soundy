'use strict';

const fs = require('fs');
const fsp = fs.promises;
const path = require('path');
const crypto = require('crypto');
const chokidar = require('chokidar');

const AUDIO_EXT = new Set([
  '.wav', '.wave', '.mp3', '.ogg', '.oga', '.opus',
  '.flac', '.m4a', '.aac', '.webm',
]);

async function walkDir(root, relDir, out, depth) {
  if (depth > 10) return;
  let entries;
  try {
    entries = await fsp.readdir(path.join(root, relDir), { withFileTypes: true });
  } catch {
    return;
  }
  for (const entry of entries) {
    if (entry.name.startsWith('.')) continue;
    const rel = relDir ? path.join(relDir, entry.name) : entry.name;
    if (entry.isDirectory()) {
      await walkDir(root, rel, out, depth + 1);
    } else if (entry.isFile() && AUDIO_EXT.has(path.extname(entry.name).toLowerCase())) {
      out.push(rel.split(path.sep).join('/'));
    }
  }
}

class Library {
  constructor(dir) {
    this.dir = dir;
    this.files = [];
    this.watcher = null;
    this.timer = null;
  }

  async scan() {
    const rels = [];
    await walkDir(this.dir, '', rels, 0);
    const files = [];
    for (const rel of rels) {
      const abs = path.join(this.dir, rel);
      let stat;
      try {
        stat = await fsp.stat(abs);
      } catch {
        continue;
      }
      const ext = path.extname(rel).toLowerCase();
      const name = path.basename(rel, ext);
      const folder = path.posix.dirname(rel);
      const id = crypto.createHash('sha1').update(rel).digest('hex').slice(0, 12);
      files.push({
        id,
        rel,
        name,
        folder: folder === '.' ? '' : folder,
        board: folder === '.' ? '' : folder.split('/')[0],
        ext: ext.slice(1),
        bytes: stat.size,
        modified: stat.mtimeMs,
        url: `/api/audio/${id}`,
      });
    }
    files.sort((a, b) =>
      a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })
    );
    this.files = files;
    return files;
  }

  find(id) {
    return this.files.find((f) => f.id === id);
  }

  absPath(file) {
    return path.join(this.dir, file.rel);
  }

  watch(onChange) {
    this.watcher = chokidar.watch(this.dir, {
      ignoreInitial: true,
      depth: 10,
      awaitWriteFinish: { stabilityThreshold: 400, pollInterval: 100 },
      ignored: /(^|[\\/])\../,
    });
    const kick = () => {
      clearTimeout(this.timer);
      this.timer = setTimeout(async () => {
        try {
          await this.scan();
          onChange(this.files);
        } catch (err) {
          console.error('[library] rescan failed:', err);
        }
      }, 400);
    };
    this.watcher
      .on('add', kick)
      .on('change', kick)
      .on('unlink', kick)
      .on('addDir', kick)
      .on('unlinkDir', kick)
      .on('error', (err) => console.error('[library] watcher:', err));
  }

  async close() {
    clearTimeout(this.timer);
    if (this.watcher) await this.watcher.close();
  }
}

module.exports = { Library, AUDIO_EXT };
