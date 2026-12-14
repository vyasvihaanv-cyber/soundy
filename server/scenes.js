'use strict';

// Scenes are a hand-made, ordered list. They are stored next to the library so a
// copied library folder keeps its scenes. The store only keeps sound ids, so a
// sound may appear in several scenes and a missing file simply drops out of the
// pads until it is restored.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');

const MAX_NAME = 60;
const TRACK_ID = /^[a-f0-9]{12}$/;

function cleanName(value) {
  return String(value == null ? '' : value)
    .replace(/[\u0000-\u001f]/g, ' ')
    .replace(/\s+/g, ' ')
    .trim()
    .replace(/^\.+/, '')
    .slice(0, MAX_NAME)
    .trim();
}

function newId() {
  return crypto.randomBytes(5).toString('hex');
}

function cleanTracks(value) {
  if (!Array.isArray(value)) return [];
  const out = [];
  const seen = new Set();
  for (const id of value) {
    if (typeof id !== 'string' || !TRACK_ID.test(id) || seen.has(id)) continue;
    seen.add(id);
    out.push(id);
  }
  return out;
}

class SceneStore {
  constructor(libraryDir) {
    this.dir = path.join(libraryDir, '.soundy');
    this.file = path.join(this.dir, 'scenes.json');
    this.scenes = [];
  }

  load() {
    let raw;
    try {
      raw = JSON.parse(fs.readFileSync(this.file, 'utf8'));
    } catch {
      this.scenes = [];
      return this.scenes;
    }
    this.scenes = this.parse(Array.isArray(raw) ? raw : raw && raw.scenes);
    return this.scenes;
  }

  parse(input) {
    const scenes = [];
    const names = new Set();
    const ids = new Set();
    for (const item of Array.isArray(input) ? input : []) {
      if (!item || typeof item !== 'object') continue;
      const name = cleanName(item.name);
      if (!name) continue;
      const key = name.toLowerCase();
      if (names.has(key)) continue;
      let id = typeof item.id === 'string' && /^[a-z0-9]{6,32}$/i.test(item.id) ? item.id : newId();
      if (ids.has(id)) id = newId();
      names.add(key);
      ids.add(id);
      scenes.push({ id, name, tracks: cleanTracks(item.tracks) });
    }
    return scenes;
  }

  save() {
    fs.mkdirSync(this.dir, { recursive: true });
    const tmp = `${this.file}.tmp`;
    fs.writeFileSync(tmp, `${JSON.stringify({ version: 1, scenes: this.scenes }, null, 2)}\n`, 'utf8');
    fs.renameSync(tmp, this.file);
  }

  list() {
    return this.scenes;
  }

  get(id) {
    return this.scenes.find((scene) => scene.id === id) || null;
  }

  findByName(name) {
    const key = String(name || '').trim().toLowerCase();
    return this.scenes.find((scene) => scene.name.toLowerCase() === key) || null;
  }

  // Replaces the whole ordered list. The desktop is the only editor, so sending
  // the complete list keeps ordering and renames simple.
  replace(input) {
    this.scenes = this.parse(input);
    this.save();
    return this.scenes;
  }

  // Adds sounds from an import: same-named scenes grow, new names append at the
  // end. Returns one entry per input with the scene it landed in.
  addImported(entries) {
    const results = [];
    for (const entry of Array.isArray(entries) ? entries : []) {
      const name = cleanName(entry && entry.name);
      if (!name) {
        results.push(null);
        continue;
      }
      const trackIds = cleanTracks(entry.trackIds);
      let scene = this.findByName(name);
      const created = !scene;
      if (!scene) {
        scene = { id: newId(), name, tracks: [] };
        this.scenes.push(scene);
      }
      const have = new Set(scene.tracks);
      let added = 0;
      for (const id of trackIds) {
        if (have.has(id)) continue;
        have.add(id);
        scene.tracks.push(id);
        added += 1;
      }
      results.push({ id: scene.id, name: scene.name, created, added });
    }
    if (results.some(Boolean)) this.save();
    return results;
  }
}

module.exports = { SceneStore };
