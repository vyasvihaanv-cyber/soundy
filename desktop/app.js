import { AudioEngine } from './audio.js';

const $ = (sel) => document.querySelector(sel);
const clamp = (v, min, max) => Math.min(max, Math.max(min, v));
const ALL_SOUNDS = '__all__';
const fmt = (seconds) => {
  const s = Math.max(0, Number(seconds) || 0);
  if (s > 0 && s < 10) return `${s.toFixed(1)}s`;
  const m = Math.floor(s / 60);
  const sec = Math.floor(s % 60);
  return `${m}:${String(sec).padStart(2, '0')}`;
};

function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (value === null || value === undefined || value === false) continue;
    if (key === 'class') el.className = value;
    else if (key === 'text') el.textContent = value;
    else if (key === 'style') el.setAttribute('style', value);
    else if (key.startsWith('on') && typeof value === 'function') {
      el.addEventListener(key.slice(2).toLowerCase(), value);
    } else el.setAttribute(key, value === true ? '' : value);
  }
  for (const child of children) {
    if (child === null || child === undefined || child === false) continue;
    el.append(child.nodeType ? child : document.createTextNode(String(child)));
  }
  return el;
}

const engine = new AudioEngine();

const S = {
  library: [],
  trackIndex: new Map(),
  scenes: [],
  sceneId: ALL_SOUNDS,
  hadSavedScene: false,
  master: 0.8,
  mixers: 0,
  connected: false,
  decodeGen: 0,
  libSig: '',
  libInitialized: false,
  sceneSig: '',
  scenesLoaded: false,
  importing: false,
};

const padEls = new Map();
const npEls = new Map();
let ws = null;
let wsRetry = 0;
let sendTimer = null;
let toastTimer = null;
let lastSceneSig = null;
let pairUrlCache = '';

// ---- Boot ---------------------------------------------------------------

async function init() {
  try {
    S.master = clamp(Number(localStorage.getItem('soundy.master') ?? 0.8), 0, 1);
    const savedScene = localStorage.getItem('soundy.sceneId');
    if (savedScene) {
      S.sceneId = savedScene;
      S.hadSavedScene = true;
    }
  } catch {
    S.master = 0.8;
  }
  engine.setMaster(S.master);
  paintMaster();

  bindUI();
  connectWS();
  engine.onChange = () => requestState();

  await Promise.all([loadLibrary(), loadInfo()]);
  renderScenes();
  renderPads();

  setInterval(tick, 200);
  setInterval(() => sendState(), 1000);
}

async function loadInfo() {
  try {
    const info = await (await fetch('/api/info')).json();
    const pathEl = $('#libraryPath');
    if (pathEl) {
      pathEl.textContent = info.libraryDir || '';
      pathEl.title = info.libraryDir || '';
    }
  } catch {
    /* ignore */
  }
}

// ---- Networking ---------------------------------------------------------

function connectWS() {
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  let sock;
  try {
    sock = new WebSocket(`${proto}://${location.host}/ws?role=desktop`);
  } catch {
    setTimeout(connectWS, 1500);
    return;
  }
  ws = sock;

  sock.onopen = () => {
    wsRetry = 0;
    S.connected = true;
    paintLink();
    sendState();
  };
  sock.onclose = () => {
    if (ws !== sock) return;
    ws = null;
    S.connected = false;
    paintLink();
    setTimeout(connectWS, Math.min(5000, 800 + wsRetry++ * 600));
  };
  sock.onerror = () => sock.close();
  sock.onmessage = (event) => {
    let msg;
    try {
      msg = JSON.parse(event.data);
    } catch {
      return;
    }
    handleServer(msg);
  };
}

function paintLink() {
  const dot = $('#linkDot');
  const label = $('#mixerCount');
  dot.classList.toggle('on', S.connected);
  dot.classList.toggle('warn', !S.connected);
  const n = S.mixers;
  label.textContent = !S.connected
    ? 'remote offline'
    : n === 0
      ? 'no mixers'
      : n === 1
        ? '1 mixer'
        : `${n} mixers`;
  const pairMixers = $('#pairMixers');
  if (pairMixers) {
    pairMixers.textContent = n ? `${n} connected` : 'No phones connected yet';
  }
}

function handleServer(msg) {
  if (msg.type === 'command' && msg.payload) {
    handleCommand(msg.payload);
  } else if (msg.type === 'clients') {
    S.mixers = Number(msg.mixers) || 0;
    paintLink();
  } else if (msg.type === 'library' && Array.isArray(msg.payload)) {
    setLibrary(msg.payload);
  } else if (msg.type === 'scenes' && Array.isArray(msg.payload)) {
    setScenes(msg.payload);
  }
}

function handleCommand(cmd) {
  switch (cmd.action) {
    case 'gain':
      engine.setGain(cmd.iid, cmd.value);
      break;
    case 'mute':
      engine.setMuted(cmd.iid, !!cmd.value);
      break;
    case 'stop':
      engine.stop(cmd.iid, 0.08);
      break;
    case 'master':
      setMaster(cmd.value);
      break;
    default:
      break;
  }
}

function requestState() {
  if (sendTimer) return;
  sendTimer = setTimeout(() => {
    sendTimer = null;
    sendState();
  }, 60);
}

function sendState() {
  if (!ws || ws.readyState !== 1) return;
  ws.send(JSON.stringify({ type: 'state', payload: buildState() }));
}

function buildState() {
  const index = S.sceneId === ALL_SOUNDS ? -1 : S.scenes.findIndex((scene) => scene.id === S.sceneId);
  const next = nextSceneTarget();
  return {
    master: S.master,
    tracks: engine.list().map((inst) => ({
      iid: inst.iid,
      trackId: inst.trackId,
      name: inst.name,
      scene: inst.scene || null,
      gain: inst.gain,
      muted: inst.muted,
      loop: !!inst.loop,
      duration: inst.duration || 0,
      pos: engine.position(inst.iid),
    })),
    scene: {
      key: S.sceneId === ALL_SOUNDS ? null : S.sceneId,
      label: activeSceneLabel(),
      index: index >= 0 ? index + 1 : 0,
      total: S.scenes.length,
    },
    nextScene: next
      ? { label: next.name, index: S.scenes.findIndex((scene) => scene.id === next.id) + 1 }
      : null,
    libraryCount: S.library.length,
    sentAt: Date.now(),
  };
}

// ---- Library ------------------------------------------------------------

async function loadLibrary() {
  try {
    const data = await (await fetch('/api/library')).json();
    setLibrary(Array.isArray(data.tracks) ? data.tracks : []);
    setScenes(Array.isArray(data.scenes) ? data.scenes : []);
  } catch (err) {
    toast(`Could not load library: ${err.message}`, 'error');
  }
}

function setLibrary(tracks) {
  const prev = new Map(S.library.map((t) => [t.id, t.modified]));
  S.library = tracks;
  S.trackIndex = new Map(tracks.map((t) => [t.id, t]));
  const sig = tracks.map((t) => `${t.id}:${t.modified}`).join('|');
  if (sig === S.libSig && S.libInitialized) return;

  for (const track of tracks) {
    if (prev.has(track.id) && prev.get(track.id) !== track.modified) {
      engine.buffers.delete(track.id);
    }
  }

  S.libSig = sig;
  S.libInitialized = true;
  ensureScene();
  renderScenes();
  renderPads();
  decodeLibrary(tracks);
}

async function decodeLibrary(tracks) {
  const gen = ++S.decodeGen;
  const todo = tracks.filter((t) => !engine.hasBuffer(t.id));
  let done = tracks.length - todo.length;
  setLoadStatus(done, tracks.length);

  const queue = todo.slice();
  const worker = async () => {
    while (queue.length && gen === S.decodeGen) {
      const track = queue.shift();
      try {
        await engine.load(track.id, track.url);
        updatePadMeta(track.id, true);
      } catch (err) {
        updatePadMeta(track.id, false);
        console.warn('Could not decode', track.rel, err);
      }
      done += 1;
      if (gen === S.decodeGen) setLoadStatus(done, tracks.length);
    }
  };

  await Promise.all([worker(), worker(), worker()]);
}

function setLoadStatus(done, total) {
  const el = $('#loadStatus');
  if (!total) {
    el.textContent = 'No sounds yet';
    el.className = 'load-status';
  } else if (done < total) {
    el.textContent = `Loading ${done}/${total}…`;
    el.className = 'load-status busy';
  } else {
    el.textContent = `${total} sounds ready`;
    el.className = 'load-status ok';
  }
}

function updatePadMeta(trackId, ok) {
  const pad = padEls.get(trackId);
  if (!pad) return;
  if (ok) {
    pad.classList.add('ready');
    pad.classList.remove('error');
    const dur = pad.querySelector('.pad-dur');
    if (dur) dur.textContent = fmt(engine.duration(trackId));
  } else {
    pad.classList.add('error');
    pad.classList.remove('ready');
    const dur = pad.querySelector('.pad-dur');
    if (dur) dur.textContent = '⚠';
    pad.title = 'This file could not be decoded (unsupported codec?)';
  }
}

// ---- Scenes -------------------------------------------------------------

function newSceneId() {
  if (globalThis.crypto && typeof crypto.randomUUID === 'function') {
    return crypto.randomUUID().replace(/-/g, '').slice(0, 10);
  }
  const bytes = new Uint8Array(5);
  crypto.getRandomValues(bytes);
  return [...bytes].map((b) => b.toString(16).padStart(2, '0')).join('');
}

function scenesSignature(scenes) {
  return scenes.map((s) => `${s.id}:${s.name}:${s.tracks.join(',')}`).join('|');
}

function setScenes(list) {
  const scenes = list.filter((scene) => scene && scene.id && scene.name);
  const sig = scenesSignature(scenes);
  if (sig === S.sceneSig && S.scenesLoaded) return;
  S.sceneSig = sig;
  S.scenes = scenes;
  S.scenesLoaded = true;
  ensureScene();
  renderScenes();
  renderPads();
  requestState();
}

function sceneById(id) {
  return S.scenes.find((scene) => scene.id === id) || null;
}

function activeScene() {
  return S.sceneId === ALL_SOUNDS ? null : sceneById(S.sceneId);
}

function activeSceneLabel() {
  return activeScene()?.name || 'All sounds';
}

function sceneTracks(scene) {
  if (!scene) return S.library;
  const out = [];
  for (const id of scene.tracks) {
    const track = S.trackIndex.get(id);
    if (track) out.push(track);
  }
  return out;
}

function ensureScene() {
  if (!S.scenesLoaded) return;
  if (!S.scenes.length) {
    S.sceneId = ALL_SOUNDS;
    return;
  }
  if (S.sceneId !== ALL_SOUNDS && !sceneById(S.sceneId)) {
    S.sceneId = S.scenes[0].id;
    persistScene();
    return;
  }
  // First run with scenes: open on the top of the list, ready for Next.
  if (S.sceneId === ALL_SOUNDS && !S.hadSavedScene) {
    S.sceneId = S.scenes[0].id;
    persistScene();
  }
}

function persistScene() {
  S.hadSavedScene = true;
  try {
    localStorage.setItem('soundy.sceneId', S.sceneId);
  } catch {
    /* ignore */
  }
}

function nextSceneTarget() {
  if (!S.scenes.length) return null;
  if (S.sceneId === ALL_SOUNDS) return S.scenes[0];
  const index = S.scenes.findIndex((scene) => scene.id === S.sceneId);
  if (index < 0) return S.scenes[0];
  return S.scenes[index + 1] || null;
}

function previousSceneTarget() {
  if (!S.scenes.length) return null;
  if (S.sceneId === ALL_SOUNDS) return S.scenes[S.scenes.length - 1];
  const index = S.scenes.findIndex((scene) => scene.id === S.sceneId);
  if (index <= 0) return null;
  return S.scenes[index - 1];
}

function liveTrackIds() {
  return new Set(engine.list().map((inst) => inst.trackId));
}

function sceneSignature() {
  return `${[...liveTrackIds()].sort().join(',')}@${S.sceneId}`;
}

function renderScenes() {
  const list = $('#sceneList');
  const scroll = list.scrollTop;
  list.replaceChildren();
  lastSceneSig = sceneSignature();

  const live = liveTrackIds();
  const anyLive = live.size > 0;

  if (!S.scenes.length) {
    list.append(
      h('li', {
        class: 'scene-empty',
        text: 'No scenes yet. Create one with + Scene, or import a .zip whose folders become scenes.',
      })
    );
  } else {
    list.append(
      sceneRow({
        id: ALL_SOUNDS,
        label: 'All sounds',
        count: S.library.length,
        number: 'ALL',
        playing: anyLive,
        isAll: true,
      })
    );
    S.scenes.forEach((scene, index) => {
      list.append(
        sceneRow({
          id: scene.id,
          label: scene.name,
          count: scene.tracks.filter((id) => S.trackIndex.has(id)).length,
          number: String(index + 1),
          playing: scene.tracks.some((id) => live.has(id)),
          index,
        })
      );
    });
  }

  list.scrollTop = scroll;

  const index = S.scenes.findIndex((scene) => scene.id === S.sceneId);
  $('#scenePos').textContent =
    S.sceneId === ALL_SOUNDS
      ? 'ALL SOUNDS'
      : index >= 0
        ? `SCENE ${index + 1}/${S.scenes.length}`
        : 'NO SCENES';
  $('#sceneCount').textContent = `${S.scenes.length} scene${S.scenes.length === 1 ? '' : 's'} · ${S.library.length} sound${S.library.length === 1 ? '' : 's'}`;

  const next = nextSceneTarget();
  $('#nextSceneName').textContent = next ? next.name : S.scenes.length ? 'END' : '—';

  const editBtn = $('#editSoundsBtn');
  editBtn.disabled = S.sceneId === ALL_SOUNDS;
  editBtn.title =
    S.sceneId === ALL_SOUNDS
      ? 'Select a scene first'
      : `Choose which sounds are in “${activeSceneLabel()}”`;
}

function sceneRow({ id, label, count, number, playing, isAll = false, index = -1 }) {
  const active = S.sceneId === id;
  const scene = isAll ? null : S.scenes[index];
  const actions = scene
    ? h(
        'div',
        { class: 'scene-actions' },
        sceneAct('↑', 'Move scene up', () => moveScene(scene.id, -1), index === 0),
        sceneAct('↓', 'Move scene down', () => moveScene(scene.id, 1), index === S.scenes.length - 1),
        sceneAct('✎', 'Edit scene', () => openSceneDialog(scene)),
        sceneAct('✕', 'Delete scene', () => deleteScene(scene), false, 'danger')
      )
    : null;

  const li = h(
    'li',
    {
      class: `scene${active ? ' active' : ''}${playing ? ' playing' : ''}${isAll ? ' all' : ''}`,
      'data-scene': id,
      role: 'button',
      tabindex: '0',
      'aria-pressed': active ? 'true' : 'false',
    },
    h('span', { class: 'scene-num', text: number }),
    h(
      'div',
      { class: 'scene-main' },
      h('span', { class: 'scene-name', text: label }),
      h('span', {
        class: 'scene-sub',
        text: `${count} sound${count === 1 ? '' : 's'}${playing ? ' · playing' : ''}`,
      })
    ),
    playing ? h('span', { class: 'scene-live', title: 'Sounds from this scene are playing' }) : null,
    actions
  );
  li.addEventListener('click', () => selectScene(id));
  li.addEventListener('keydown', (event) => {
    if (event.key === 'Enter' || event.key === ' ') {
      event.preventDefault();
      event.stopPropagation();
      selectScene(id);
    }
  });
  return li;
}

function sceneAct(text, title, onClick, disabled = false, extraClass = '') {
  const btn = h('button', {
    class: `scene-act${extraClass ? ` ${extraClass}` : ''}`,
    type: 'button',
    title,
    'aria-label': title,
    text,
    disabled: disabled || false,
  });
  btn.addEventListener('click', (event) => {
    event.stopPropagation();
    if (btn.disabled) return;
    onClick();
  });
  return btn;
}

function selectScene(id) {
  if (S.sceneId === id) return;
  S.sceneId = id;
  persistScene();
  renderScenes();
  renderPads();
  requestState();
  scrollSceneIntoView();
}

function moveScene(id, delta) {
  const index = S.scenes.findIndex((scene) => scene.id === id);
  const target = index + delta;
  if (index < 0 || target < 0 || target >= S.scenes.length) return;
  const next = S.scenes.slice();
  [next[index], next[target]] = [next[target], next[index]];
  saveScenes(next);
}

async function deleteScene(scene) {
  if (!scene) return;
  const ok = window.confirm(`Delete scene “${scene.name}”?\n\nThe sound files stay in the library.`);
  if (!ok) return;
  const next = S.scenes.filter((item) => item.id !== scene.id);
  const selectId = S.sceneId === scene.id ? next[0]?.id || ALL_SOUNDS : S.sceneId;
  await saveScenes(next, { selectId });
  toast(`Deleted “${scene.name}”`);
}

async function saveScenes(next, { selectId } = {}) {
  S.scenes = next;
  S.scenesLoaded = true;
  S.sceneSig = scenesSignature(next);
  if (selectId !== undefined) S.sceneId = selectId;
  ensureScene();
  persistScene();
  renderScenes();
  renderPads();
  requestState();

  try {
    const res = await fetch('/api/scenes', {
      method: 'PUT',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ scenes: next }),
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.error || `Save failed (${res.status})`);
    if (Array.isArray(data.scenes)) {
      S.sceneSig = scenesSignature(data.scenes);
      S.scenes = data.scenes;
      ensureScene();
      persistScene();
      renderScenes();
      renderPads();
      requestState();
    }
    return true;
  } catch (err) {
    toast(err.message || 'Could not save scenes', 'error');
    return false;
  }
}

function nextScene() {
  const target = nextSceneTarget();
  if (!target) {
    toast(S.scenes.length ? 'End of scenes' : 'No scenes yet — create one first');
    return;
  }
  selectScene(target.id);
  flashGo();
}

function previousScene() {
  const target = previousSceneTarget();
  if (!target) {
    toast(S.scenes.length ? 'First scene' : 'No scenes yet');
    return;
  }
  selectScene(target.id);
  scrollSceneIntoView();
}

function scrollSceneIntoView() {
  const row = [...document.querySelectorAll('#sceneList .scene')].find(
    (el) => el.dataset.scene === S.sceneId
  );
  row?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
}

// ---- Scene editor -------------------------------------------------------

let dialogSceneId = null;
let pickSelected = new Set();

function openSceneDialog(scene = null) {
  const dialog = $('#sceneDialog');
  dialogSceneId = scene ? scene.id : null;
  $('#sceneDialogTitle').textContent = scene ? 'Edit scene' : 'New scene';
  $('#sceneName').value = scene ? scene.name : '';
  $('#sceneDeleteBtn').hidden = !scene;
  $('#pickFilter').value = '';
  pickSelected = new Set(scene ? scene.tracks : []);
  renderPickList();
  if (!dialog.open) dialog.showModal();
  setTimeout(() => {
    const input = $('#sceneName');
    input.focus();
    input.select();
  }, 30);
}

function renderPickList() {
  const list = $('#pickList');
  const filter = $('#pickFilter').value.trim().toLowerCase();
  list.replaceChildren();
  const tracks = S.library.filter((track) => {
    if (!filter) return true;
    return `${track.name} ${track.folder}`.toLowerCase().includes(filter);
  });

  for (const track of tracks) {
    const box = h('input', { type: 'checkbox', class: 'pick-box' });
    box.checked = pickSelected.has(track.id);
    box.addEventListener('change', () => {
      if (box.checked) pickSelected.add(track.id);
      else pickSelected.delete(track.id);
      paintPickCount();
    });
    list.append(
      h(
        'label',
        { class: 'pick-row' },
        box,
        h(
          'span',
          { class: 'pick-main' },
          h('span', { class: 'pick-name', text: track.name }),
          h('span', { class: 'pick-folder', text: track.folder || 'Library' })
        )
      )
    );
  }

  $('#pickEmpty').hidden = S.library.length > 0;
  paintPickCount();
}

function paintPickCount() {
  const n = pickSelected.size;
  $('#pickCount').textContent = `${n} sound${n === 1 ? '' : 's'} selected`;
}

async function submitScene(event) {
  if (event) event.preventDefault();
  const isEdit = !!dialogSceneId;
  const name = $('#sceneName').value.replace(/\s+/g, ' ').trim();
  if (!name) {
    toast('Give the scene a name', 'error');
    $('#sceneName').focus();
    return;
  }
  const duplicate = S.scenes.find(
    (scene) => scene.name.toLowerCase() === name.toLowerCase() && scene.id !== dialogSceneId
  );
  if (duplicate) {
    toast(`“${duplicate.name}” already exists`, 'error');
    $('#sceneName').focus();
    return;
  }

  const tracks = S.library.filter((track) => pickSelected.has(track.id)).map((track) => track.id);
  const previous = isEdit ? sceneById(dialogSceneId) : null;
  for (const id of previous?.tracks || []) {
    if (!S.trackIndex.has(id) && pickSelected.has(id)) tracks.push(id);
  }

  let next;
  let id;
  if (isEdit) {
    id = dialogSceneId;
    next = S.scenes.map((scene) =>
      scene.id === id ? { ...scene, name, tracks } : scene
    );
  } else {
    id = newSceneId();
    next = [...S.scenes, { id, name, tracks }];
  }

  $('#sceneDialog').close();
  const saved = await saveScenes(next, { selectId: id });
  if (saved) toast(isEdit ? `Saved “${name}”` : `Created “${name}”`);
}

function deleteFromDialog() {
  const scene = dialogSceneId ? sceneById(dialogSceneId) : null;
  if (!scene) return;
  $('#sceneDialog').close();
  deleteScene(scene);
}

// ---- Pads ---------------------------------------------------------------

function padContext(track) {
  return track.folder || 'Library';
}

function renderPads() {
  ensureScene();
  const wrap = $('#pads');
  const search = $('#padSearch').value.trim();
  const query = search.toLowerCase();
  const scene = activeScene();
  const sceneSounds = sceneTracks(scene);
  const list = sceneSounds.filter((track) => {
    if (!query) return true;
    return `${track.name} ${track.folder}`.toLowerCase().includes(query);
  });

  wrap.replaceChildren();
  padEls.clear();

  for (const track of list) {
    const ready = engine.hasBuffer(track.id);
    const pad = h(
      'button',
      {
        class: `pad${ready ? ' ready' : ''}`,
        'data-track': track.id,
        title: `${track.name}\n${track.folder || 'Library'}\nClick to play · click again to stop`,
      },
      h('span', { class: 'pad-name', text: track.name }),
      h('span', { class: 'pad-folder', text: padContext(track) }),
      h(
        'span',
        { class: 'pad-foot' },
        h('span', { class: 'pad-dur', text: ready ? fmt(engine.duration(track.id)) : '…' }),
        h('span', { class: 'pad-dot' })
      )
    );
    pad.addEventListener('click', () => togglePad(track.id));
    wrap.append(pad);
    padEls.set(track.id, pad);
  }

  $('#padScene').textContent = activeSceneLabel();
  $('#padCount').textContent = `${list.length} sound${list.length === 1 ? '' : 's'}`;

  const libraryEmpty = S.library.length === 0;
  $('#padsEmpty').hidden = !libraryEmpty;
  $('#noScenes').hidden = libraryEmpty || S.scenes.length > 0;

  const noMatch = !libraryEmpty && S.scenes.length > 0 && list.length === 0;
  $('#padsNoMatch').hidden = !noMatch;
  if (noMatch) {
    $('#noMatchTitle').textContent = query ? 'Nothing matches' : 'No sounds in this scene';
    $('#noMatchText').textContent = query
      ? `Nothing matches “${search}” in ${activeSceneLabel()}.`
      : 'Add sounds to this scene, or switch to All sounds.';
    $('#editSoundsEmptyBtn').hidden = !scene || !!query;
    $('#showAllBtn').hidden = S.sceneId === ALL_SOUNDS && !query;
  }

  const editEmpty = $('#editSoundsEmptyBtn');
  editEmpty.disabled = !scene;

  const editBtn = $('#editSoundsBtn');
  editBtn.disabled = !scene;
}

async function togglePad(trackId) {
  engine.unlock();
  const active = engine.forTrack(trackId);
  if (active.length) {
    for (const inst of active) engine.stop(inst.iid, 0.05);
    return;
  }
  if (!engine.hasBuffer(trackId)) {
    toast('This sound is still decoding…');
    return;
  }
  const track = S.trackIndex.get(trackId);
  if (!track) return;
  const scene =
    activeScene() || S.scenes.find((item) => item.tracks.includes(trackId)) || null;
  try {
    engine.play({
      trackId,
      name: track.name,
      scene: scene ? scene.name : null,
      sceneKey: scene ? scene.id : null,
      gain: 1,
      fadeIn: 0.01,
      loop: false,
    });
  } catch (err) {
    toast(`Could not play: ${err.message}`, 'error');
  }
}

// ---- Now playing --------------------------------------------------------

function createNpCard(inst) {
  const vol = h('input', {
    type: 'range',
    min: '0',
    max: '100',
    step: '1',
    class: 'np-vol',
    'aria-label': `Volume for ${inst.name}`,
  });
  vol.addEventListener('input', () => {
    engine.setGain(inst.iid, Number(vol.value) / 100);
  });

  const mute = h('button', { class: 'np-mute', title: 'Mute' }, 'MUTE');
  mute.addEventListener('click', () => {
    const current = engine.instances.get(inst.iid);
    if (current) engine.setMuted(inst.iid, !current.muted);
  });

  const stop = h('button', { class: 'np-stop', title: 'Stop' }, '■');
  stop.addEventListener('click', () => engine.stop(inst.iid, 0.08));

  const fill = h('i');
  const time = h('span', { class: 'np-time', text: '0:00 / 0:00' });
  const loop = h('span', { class: 'np-loop', text: inst.loop ? 'LOOP' : 'ONE-SHOT' });

  const root = h(
    'div',
    { class: 'np', 'data-iid': inst.iid },
    h(
      'div',
      { class: 'np-head' },
      h('span', { class: 'np-name', text: inst.name }),
      inst.scene ? h('span', { class: 'np-scene', text: inst.scene }) : null
    ),
    h('div', { class: 'np-progress' }, fill),
    h('div', { class: 'np-meta' }, time, loop),
    h('div', { class: 'np-controls' }, vol, mute, stop)
  );

  return { root, fill, time, vol, mute, stop };
}

function updateNpCard(card, inst) {
  const duration = inst.duration || 0;
  const pos = engine.position(inst.iid);
  card.fill.style.width = duration ? `${clamp((pos / duration) * 100, 0, 100)}%` : '0%';
  card.time.textContent = `${fmt(pos)} / ${fmt(duration)}`;
  if (document.activeElement !== card.vol) {
    card.vol.value = String(Math.round((inst.muted ? 0 : inst.gain) * 100));
  }
  card.mute.classList.toggle('on', inst.muted);
  card.mute.textContent = inst.muted ? 'UNMUTE' : 'MUTE';
}

function syncPlaying() {
  const list = engine.list();
  const seen = new Set();
  for (const inst of list) {
    seen.add(inst.iid);
    let card = npEls.get(inst.iid);
    if (!card) {
      card = createNpCard(inst);
      npEls.set(inst.iid, card);
      $('#playingList').append(card.root);
    }
    updateNpCard(card, inst);
  }
  for (const [iid, card] of npEls) {
    if (!seen.has(iid)) {
      card.root.remove();
      npEls.delete(iid);
    }
  }
  $('#npEmpty').hidden = list.length > 0;
  $('#npCount').textContent = list.length ? `${list.length} live` : '';

  const activeTracks = new Set(list.map((inst) => inst.trackId));
  for (const [trackId, pad] of padEls) {
    pad.classList.toggle('playing', activeTracks.has(trackId));
  }

  const sig = sceneSignature();
  if (sig !== lastSceneSig) {
    lastSceneSig = sig;
    renderScenes();
  }
}

function tick() {
  syncPlaying();
}

// ---- Master / panic -----------------------------------------------------

function paintMaster() {
  $('#masterFader').value = String(Math.round(S.master * 100));
  $('#masterVal').textContent = `${Math.round(S.master * 100)}%`;
}

function setMaster(value) {
  S.master = clamp(Number(value) || 0, 0, 1);
  engine.setMaster(S.master);
  try {
    localStorage.setItem('soundy.master', String(S.master));
  } catch {
    /* ignore */
  }
  paintMaster();
  requestState();
}

function panic() {
  const active = engine.list().length;
  engine.stopAll(0.6);
  requestState();
  renderScenes();
  if (active) toast(`Faded out ${active} sound${active === 1 ? '' : 's'}`);
}

function flashGo() {
  const btn = $('#nextSceneBtn');
  btn.classList.remove('flash');
  void btn.offsetWidth;
  btn.classList.add('flash');
}

// ---- Pairing / misc -----------------------------------------------------

async function openPair() {
  const dialog = $('#pairDialog');
  if (!dialog.open) dialog.showModal();
  paintLink();
  $('#pairQr').replaceChildren(h('div', { class: 'qr-skeleton' }));
  $('#pairAppQr').replaceChildren(h('div', { class: 'qr-skeleton' }));
  $('#pairAppWrap').hidden = true;
  $('#pairUrl').textContent = '…';
  try {
    const data = await (await fetch('/api/pairing')).json();
    pairUrlCache = data.url;
    const img = new Image();
    img.src = data.qr;
    img.alt = 'QR code for the phone mixer';
    img.className = 'qr';
    $('#pairQr').replaceChildren(img);
    $('#pairUrl').textContent = data.url;

    if (data.appQr) {
      const appImg = new Image();
      appImg.src = data.appQr;
      appImg.alt = 'QR code to download the Soundy Android app';
      appImg.className = 'qr';
      $('#pairAppQr').replaceChildren(appImg);
      $('#pairAppWrap').hidden = false;
    }
  } catch {
    $('#pairQr').textContent = 'Could not create pairing code';
    $('#pairUrl').textContent = '—';
  }
}

async function copyPairLink() {
  if (!pairUrlCache) return;
  try {
    await navigator.clipboard.writeText(pairUrlCache);
    toast('Mixer link copied');
  } catch {
    toast(pairUrlCache);
  }
}

async function revealLibrary() {
  try {
    const res = await fetch('/api/reveal', { method: 'POST' });
    if (!res.ok) throw new Error('not available');
    toast('Opening library folder');
  } catch {
    toast('Open the library folder from the Show menu');
  }
}

// ---- Importing ----------------------------------------------------------

function pickZip() {
  $('#zipInput').click();
}

function setImporting(on) {
  S.importing = on;
  for (const id of ['#importBtn', '#emptyImportBtn', '#emptySceneImportBtn']) {
    const btn = $(id);
    if (!btn) continue;
    btn.disabled = on;
    btn.textContent = on ? 'Importing…' : 'Import .zip';
  }
}

async function importZipFile(file) {
  if (!file) return false;
  if (!/\.zip$/i.test(file.name)) {
    toast('Scene packs must be .zip files', 'error');
    return false;
  }
  if (S.importing) {
    toast('An import is already running');
    return false;
  }

  setImporting(true);
  try {
    const res = await fetch(`/api/import?name=${encodeURIComponent(file.name)}`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/octet-stream' },
      body: file,
    });
    let data = {};
    try {
      data = await res.json();
    } catch {
      /* non-JSON error */
    }
    if (!res.ok) throw new Error(data.error || `Import failed (${res.status})`);

    const imported = (Array.isArray(data.scenes) ? data.scenes : []).filter(
      (scene) => scene && scene.id
    );
    S.libSig = '';
    await loadLibrary();
    if (imported.length) {
      S.sceneId = imported[0].id;
      ensureScene();
      persistScene();
      renderScenes();
      renderPads();
      requestState();
    }

    const skipped = data.skipped ? ` · ${data.skipped} skipped` : '';
    const where =
      imported.length > 1
        ? `${imported.length} scenes`
        : `“${imported[0]?.name || 'Imported'}”`;
    toast(
      `Imported ${data.imported} sound${data.imported === 1 ? '' : 's'} into ${where}${skipped}`
    );
    return true;
  } catch (err) {
    toast(err.message || 'Import failed', 'error');
    return false;
  } finally {
    setImporting(false);
    syncPlaying();
  }
}

async function importFiles(files) {
  for (const file of files) {
    const ok = await importZipFile(file);
    if (!ok) break;
  }
}

function showAllSounds() {
  S.sceneId = ALL_SOUNDS;
  $('#padSearch').value = '';
  persistScene();
  renderScenes();
  renderPads();
  requestState();
}

async function seedScenesFromFolders() {
  if (S.scenes.length || !S.library.length) return;
  const groups = new Map();
  for (const track of S.library) {
    const root = track.folder ? track.folder.split('/')[0] : '';
    if (!groups.has(root)) groups.set(root, []);
    groups.get(root).push(track.id);
  }
  const scenes = [...groups.entries()]
    .map(([folder, tracks]) => ({
      id: newSceneId(),
      name: folder || 'Library',
      tracks,
    }))
    .sort((a, b) =>
      a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })
    );
  const saved = await saveScenes(scenes, { selectId: scenes[0]?.id || ALL_SOUNDS });
  if (saved) toast(`Created ${scenes.length} scene${scenes.length === 1 ? '' : 's'} from folders`);
}

function hasFiles(event) {
  return !!event.dataTransfer && [...event.dataTransfer.types].includes('Files');
}

function showDropOverlay(show) {
  $('#dropOverlay').hidden = !show;
}

function toast(message, kind = 'info') {
  const el = $('#toast');
  el.textContent = message;
  el.className = `toast show${kind === 'error' ? ' error' : ''}`;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    el.classList.remove('show');
  }, 2600);
}

window.soundyToast = toast;
window.soundyOpenPair = openPair;
window.soundyImportZip = pickZip;

// ---- Events -------------------------------------------------------------

function bindUI() {
  $('#nextSceneBtn').addEventListener('click', () => {
    engine.unlock();
    nextScene();
  });
  $('#prevSceneBtn').addEventListener('click', () => {
    engine.unlock();
    previousScene();
  });
  $('#panicBtn').addEventListener('click', () => {
    engine.unlock();
    panic();
  });

  $('#masterFader').addEventListener('input', (event) => {
    engine.unlock();
    setMaster(Number(event.target.value) / 100);
  });

  $('#pairBtn').addEventListener('click', openPair);
  $('#pairCopy').addEventListener('click', copyPairLink);
  $('#revealBtn').addEventListener('click', revealLibrary);
  $('#emptyRevealBtn').addEventListener('click', revealLibrary);

  $('#newSceneBtn').addEventListener('click', () => openSceneDialog());
  $('#emptyNewSceneBtn').addEventListener('click', () => openSceneDialog());
  $('#editSoundsBtn').addEventListener('click', () => {
    const scene = activeScene();
    if (scene) openSceneDialog(scene);
  });
  $('#editSoundsEmptyBtn').addEventListener('click', () => {
    const scene = activeScene();
    if (scene) openSceneDialog(scene);
  });
  $('#sceneForm').addEventListener('submit', submitScene);
  $('#pickFilter').addEventListener('input', renderPickList);
  $('#pickClearBtn').addEventListener('click', () => {
    pickSelected.clear();
    renderPickList();
  });
  $('#sceneDeleteBtn').addEventListener('click', deleteFromDialog);
  for (const btn of document.querySelectorAll('[data-close-dialog]')) {
    btn.addEventListener('click', () => btn.closest('dialog')?.close());
  }

  $('#importBtn').addEventListener('click', pickZip);
  $('#emptyImportBtn').addEventListener('click', pickZip);
  $('#emptySceneImportBtn').addEventListener('click', pickZip);
  $('#seedScenesBtn').addEventListener('click', seedScenesFromFolders);
  $('#showAllBtn').addEventListener('click', showAllSounds);
  $('#zipInput').addEventListener('change', async (event) => {
    const files = [...event.target.files];
    event.target.value = '';
    if (files.length) await importFiles(files);
  });

  let dragDepth = 0;
  window.addEventListener('dragenter', (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    dragDepth += 1;
    showDropOverlay(true);
  });
  window.addEventListener('dragover', (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = 'copy';
  });
  window.addEventListener('dragleave', (event) => {
    if (!hasFiles(event)) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (!dragDepth) showDropOverlay(false);
  });
  window.addEventListener('drop', async (event) => {
    if (!hasFiles(event)) return;
    event.preventDefault();
    dragDepth = 0;
    showDropOverlay(false);
    const files = [...event.dataTransfer.files];
    if (files.length) await importFiles(files);
  });

  $('#stopAllBtn').addEventListener('click', () => {
    engine.unlock();
    const count = engine.list().length;
    engine.stopAll(0.4);
    if (count) toast(`Stopped ${count} sound${count === 1 ? '' : 's'}`);
  });

  $('#padSearch').addEventListener('input', () => {
    renderPads();
    syncPlaying();
  });

  document.addEventListener('keydown', (event) => {
    const tag = event.target.tagName;
    const typing = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
    if ($('#pairDialog').open || $('#sceneDialog').open) return;
    if (typing) return;

    if (event.code === 'Space' || event.key === ' ') {
      event.preventDefault();
      engine.unlock();
      nextScene();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      engine.unlock();
      panic();
    } else if (event.key === 'Backspace') {
      event.preventDefault();
      previousScene();
    }
  });

  document.addEventListener('pointerdown', () => engine.unlock(), { once: true });
}

init().catch((err) => {
  console.error(err);
  toast(`Startup error: ${err.message}`, 'error');
});
