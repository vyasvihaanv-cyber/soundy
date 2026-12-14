import { AudioEngine } from './audio.js';

const $ = (sel) => document.querySelector(sel);
const clamp = (v, min, max) => Math.min(max, Math.max(min, v));
const fmt = (seconds) => {
  const s = Math.max(0, Number(seconds) || 0);
  if (s > 0 && s < 10) return `${s.toFixed(1)}s`;
  const m = Math.floor(s / 60);
  const sec = Math.floor(s % 60);
  return `${m}:${String(sec).padStart(2, '0')}`;
};
const trimNum = (n) => String(Number(Number(n).toFixed(2)));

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
  cues: [],
  cuePos: 0,
  master: 0.8,
  mixers: 0,
  connected: false,
  showCueId: null,
  decodeGen: 0,
  editingIndex: null,
  editingId: null,
  libSig: '',
  libInitialized: false,
  board: '__all__',
  importing: false,
};

const padEls = new Map();
const npEls = new Map();
let ws = null;
let wsRetry = 0;
let sendTimer = null;
let saveTimer = null;
let toastTimer = null;
let lastCueSig = null;
let pairUrlCache = '';

// ---- Boot ---------------------------------------------------------------

async function init() {
  try {
    S.master = clamp(Number(localStorage.getItem('soundy.master') ?? 0.8), 0, 1);
    S.board = localStorage.getItem('soundy.board') || '__all__';
  } catch {
    S.master = 0.8;
    S.board = '__all__';
  }
  engine.setMaster(S.master);
  paintMaster();

  bindUI();
  connectWS();
  engine.onChange = () => {
    requestState();
    lastCueSig = null;
  };

  await Promise.all([loadShow(), loadLibrary(), loadInfo()]);
  renderCues();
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
  return {
    master: S.master,
    tracks: engine.list().map((inst) => ({
      iid: inst.iid,
      trackId: inst.trackId,
      name: inst.name,
      cueLabel: inst.cueLabel || null,
      gain: inst.gain,
      muted: inst.muted,
      loop: !!inst.loop,
      duration: inst.duration || 0,
      pos: engine.position(inst.iid),
    })),
    nextCue: S.cues[S.cuePos]
      ? {
          label: S.cues[S.cuePos].label || `Q${S.cuePos + 1}`,
          index: S.cuePos,
          total: S.cues.length,
        }
      : null,
    cuePos: S.cuePos,
    cueTotal: S.cues.length,
    libraryCount: S.library.length,
    sentAt: Date.now(),
  };
}

// ---- Library ------------------------------------------------------------

async function loadLibrary() {
  try {
    const data = await (await fetch('/api/library')).json();
    setLibrary(Array.isArray(data.tracks) ? data.tracks : []);
  } catch (err) {
    toast(`Could not load library: ${err.message}`, 'error');
  }
}

function setLibrary(tracks) {
  const prev = new Map(S.library.map((t) => [t.id, t.modified]));
  S.library = tracks;
  const sig = tracks.map((t) => `${t.id}:${t.modified}`).join('|');
  if (sig === S.libSig && S.libInitialized) return;

  for (const track of tracks) {
    if (prev.has(track.id) && prev.get(track.id) !== track.modified) {
      engine.buffers.delete(track.id);
    }
  }

  S.libSig = sig;
  S.libInitialized = true;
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

function boardList() {
  const counts = new Map();
  for (const track of S.library) {
    const board = track.board || '';
    counts.set(board, (counts.get(board) || 0) + 1);
  }
  return [...counts.entries()]
    .map(([name, count]) => ({ name, count, label: name || 'Library' }))
    .sort((a, b) =>
      a.name === '' ? -1 : b.name === '' ? 1 : a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: 'base' })
    );
}

function renderBoards() {
  const select = $('#boardSelect');
  const boards = boardList();
  select.replaceChildren(new Option(`All soundboards (${S.library.length})`, '__all__'));
  for (const board of boards) {
    select.append(new Option(`${board.label} (${board.count})`, board.name));
  }
  const exists = S.board === '__all__' || boards.some((b) => b.name === S.board);
  if (!exists) S.board = '__all__';
  select.value = S.board;
}

function renderPads() {
  renderBoards();
  const wrap = $('#pads');
  const search = $('#padSearch').value.trim();
  const query = search.toLowerCase();
  const list = S.library.filter((track) => {
    if (S.board !== '__all__' && (track.board || '') !== S.board) return false;
    if (query && !`${track.name} ${track.folder}`.toLowerCase().includes(query)) return false;
    return true;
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
        title: `${track.name}${track.folder ? `\n${track.folder}` : ''}\nClick to play · click again to stop`,
      },
      h('span', { class: 'pad-name', text: track.name }),
      h('span', { class: 'pad-folder', text: track.folder || 'Library' }),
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

  $('#padCount').textContent = `${list.length} sound${list.length === 1 ? '' : 's'}`;
  const libraryEmpty = S.library.length === 0;
  $('#padsEmpty').hidden = !libraryEmpty;
  const noMatch = !libraryEmpty && list.length === 0;
  $('#padsNoMatch').hidden = !noMatch;
  if (noMatch) {
    $('#noMatchText').textContent = search
      ? `Nothing matches “${search}”.`
      : 'This soundboard has no sounds. Try another one.';
  }
  $('#showAllBtn').hidden = S.board === '__all__' && !search;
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
  const track = S.library.find((t) => t.id === trackId);
  if (!track) return;
  try {
    engine.play({ trackId, name: track.name, gain: 1, fadeIn: 0.01, loop: false });
  } catch (err) {
    toast(`Could not play: ${err.message}`, 'error');
  }
}

// ---- Cues ---------------------------------------------------------------

async function loadShow() {
  try {
    const data = await (await fetch('/api/show')).json();
    S.cues = Array.isArray(data.cues) ? data.cues : [];
    S.cuePos = clamp(Number(data.position) || 0, 0, S.cues.length);
  } catch {
    S.cues = [];
    S.cuePos = 0;
  }
}

function saveShow() {
  clearTimeout(saveTimer);
  saveTimer = setTimeout(async () => {
    try {
      await fetch('/api/show', {
        method: 'PUT',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ cues: S.cues, position: S.cuePos }),
      });
    } catch {
      /* ignore */
    }
  }, 350);
}

function trackName(trackId) {
  return S.library.find((t) => t.id === trackId)?.name || '';
}

function cueSubtitle(cue) {
  const bits = [];
  if (cue.notes) bits.push(cue.notes);
  const tech = [];
  if (cue.fadeIn > 0) tech.push(`in ${trimNum(cue.fadeIn)}s`);
  if (cue.fadeOut > 0) tech.push(`out ${trimNum(cue.fadeOut)}s`);
  if (cue.loop) tech.push('loop');
  if (Math.abs((cue.volume ?? 1) - 1) > 0.01) tech.push(`${Math.round(cue.volume * 100)}%`);
  if (tech.length) bits.push(tech.join(' · '));
  return bits.join('  —  ');
}

function renderCues() {
  const list = $('#cueList');
  const scroll = list.scrollTop;
  list.replaceChildren();

  const activeCueIds = new Set(engine.list().map((i) => i.cueId).filter(Boolean));
  lastCueSig = [...activeCueIds].sort().join(',');

  if (!S.cues.length) {
    list.append(h('li', { class: 'cue-empty', text: 'No cues yet. Add a cue to build the show, then hit GO.' }));
  }

  S.cues.forEach((cue, index) => {
    const missing = cue.trackId && !trackName(cue.trackId);
    const hasActive = activeCueIds.has(cue.id);
    const li = h('li', {
      class: [
        'cue',
        index === S.cuePos ? 'next' : '',
        cue.id === S.showCueId ? 'current' : '',
        hasActive ? 'playing' : '',
      ]
        .filter(Boolean)
        .join(' '),
      'data-index': index,
    });

    li.append(
      h('div', { class: 'cue-num', text: index + 1 }),
      h(
        'div',
        { class: 'cue-main' },
        h(
          'div',
          { class: 'cue-title' },
          h('span', { class: 'cue-label', text: cue.label || `Q${index + 1}` }),
          h('span', {
            class: 'cue-file',
            text: missing ? `⚠ missing: ${cue.trackName || 'file'}` : cue.trackName || trackName(cue.trackId) || '—',
          })
        ),
        cueSubtitle(cue) ? h('div', { class: 'cue-sub', text: cueSubtitle(cue) }) : null
      ),
      h(
        'div',
        { class: 'cue-actions' },
        h('button', { class: 'icon', title: 'Play this cue now', onclick: () => fireCue(cue) }, '▶'),
        hasActive
          ? h(
              'button',
              {
                class: 'icon danger',
                title: 'Stop this cue',
                onclick: () => stopCue(cue),
              },
              '■'
            )
          : null,
        h('button', { class: 'icon', title: 'Edit cue', onclick: () => openCueEditor(cue, index) }, '✎'),
        h('button', { class: 'icon', title: 'Move up', onclick: () => moveCue(index, -1) }, '↑'),
        h('button', { class: 'icon', title: 'Move down', onclick: () => moveCue(index, 1) }, '↓'),
        h(
          'button',
          { class: 'icon danger', title: 'Delete cue', onclick: () => deleteCue(index) },
          '✕'
        )
      )
    );
    list.append(li);
  });

  list.scrollTop = scroll;
  const next = S.cues[S.cuePos];
  $('#cuePos').textContent = next
    ? `NEXT · ${next.label || `Q${S.cuePos + 1}`}`
    : S.cues.length
      ? 'END OF SHOW'
      : 'NO CUES';
  $('#goCue').textContent = next ? next.label || `Q${S.cuePos + 1}` : '—';
  $('#cueCount').textContent = `${S.cues.length} cue${S.cues.length === 1 ? '' : 's'}`;
}

function go() {
  if (!S.cues.length) {
    toast('Add a cue first');
    return;
  }
  if (S.cuePos >= S.cues.length) {
    toast('End of show — press Back to re-arm');
    return;
  }
  const cue = S.cues[S.cuePos];
  if (!fireCue(cue)) return;
  S.cuePos = Math.min(S.cues.length, S.cuePos + 1);
  saveShow();
  renderCues();
  flashGo();
  setTimeout(() => scrollToNext(), 30);
}

function back() {
  if (!S.cues.length) return;
  S.cuePos = Math.max(0, S.cuePos - 1);
  saveShow();
  renderCues();
}

function fireCue(cue) {
  if (!cue.trackId) {
    toast('This cue has no sound attached', 'error');
    return false;
  }
  if (!engine.hasBuffer(cue.trackId)) {
    toast(`“${cue.trackName || trackName(cue.trackId) || 'Sound'}” is still loading`, 'error');
    return false;
  }
  engine.unlock();
  try {
    engine.play({
      trackId: cue.trackId,
      name: cue.trackName || trackName(cue.trackId) || 'Cue',
      cueId: cue.id,
      cueLabel: cue.label,
      gain: cue.volume ?? 1,
      fadeIn: cue.fadeIn ?? 0,
      loop: !!cue.loop,
      fadeOut: cue.fadeOut ?? 0.5,
    });
  } catch (err) {
    toast(`Could not play cue: ${err.message}`, 'error');
    return false;
  }
  S.showCueId = cue.id;
  requestState();
  renderCues();
  return true;
}

function stopCue(cue) {
  engine.stopWhere((inst) => inst.cueId === cue.id, cue.fadeOut ?? 0.15);
  renderCues();
}

function moveCue(index, direction) {
  const target = index + direction;
  if (target < 0 || target >= S.cues.length) return;
  const tmp = S.cues[index];
  S.cues[index] = S.cues[target];
  S.cues[target] = tmp;
  if (S.cuePos === index) S.cuePos = target;
  else if (S.cuePos === target) S.cuePos = index;
  saveShow();
  renderCues();
}

function deleteCue(index) {
  S.cues.splice(index, 1);
  if (index < S.cuePos) S.cuePos -= 1;
  S.cuePos = clamp(S.cuePos, 0, S.cues.length);
  saveShow();
  renderCues();
}

function openCueEditor(cue = null, index = null) {
  S.editingIndex = index;
  S.editingId = cue?.id || crypto.randomUUID();
  const editing = cue || {
    label: `Q${S.cues.length + 1}`,
    trackId: '',
    trackName: '',
    notes: '',
    fadeIn: 0.1,
    fadeOut: 0.5,
    volume: 1,
    loop: false,
  };

  $('#cueDialogTitle').textContent = index === null ? 'New cue' : 'Edit cue';
  $('#fLabel').value = editing.label || '';
  $('#fFilter').value = '';
  $('#fFadeIn').value = editing.fadeIn ?? 0.1;
  $('#fFadeOut').value = editing.fadeOut ?? 0.5;
  $('#fLoop').checked = !!editing.loop;
  $('#fVolume').value = Math.round((editing.volume ?? 1) * 100);
  $('#fVolumeVal').textContent = `${Math.round((editing.volume ?? 1) * 100)}%`;
  $('#fNotes').value = editing.notes || '';
  buildTrackOptions('', editing.trackId);

  const dialog = $('#cueDialog');
  if (!dialog.open) dialog.showModal();
  setTimeout(() => $('#fLabel').select(), 40);
}

function buildTrackOptions(filter, selectedId) {
  const select = $('#fTrack');
  const q = (filter || '').trim().toLowerCase();
  select.replaceChildren();

  const tracks = S.library.filter(
    (t) => !q || `${t.name} ${t.folder}`.toLowerCase().includes(q)
  );
  for (const track of tracks) {
    const label = `${track.name}${track.folder ? `  ·  ${track.folder}` : ''}`;
    const option = new Option(label, track.id);
    option.selected = track.id === selectedId;
    select.append(option);
  }

  if (selectedId && !tracks.some((t) => t.id === selectedId)) {
    const option = new Option('⚠ missing sound', selectedId);
    option.selected = true;
    select.append(option);
  }
  if (!select.options.length) {
    const option = new Option('No sounds in the library yet', '');
    option.disabled = true;
    select.append(option);
  }
}

function submitCue(event) {
  event.preventDefault();
  const trackId = $('#fTrack').value;
  if (!trackId) {
    toast('Pick a sound for this cue', 'error');
    return;
  }
  const track = S.library.find((t) => t.id === trackId);
  const volume = clamp(Number($('#fVolume').value) / 100, 0, 1.5);
  const cue = {
    id: S.editingId || crypto.randomUUID(),
    label: $('#fLabel').value.trim() || `Q${S.cues.length + 1}`,
    trackId,
    trackName: track?.name || '',
    notes: $('#fNotes').value.trim(),
    fadeIn: clamp(Number($('#fFadeIn').value) || 0, 0, 30),
    fadeOut: clamp(Number($('#fFadeOut').value) || 0, 0, 30),
    volume,
    loop: $('#fLoop').checked,
  };

  if (S.editingIndex === null || S.editingIndex === undefined) S.cues.push(cue);
  else S.cues[S.editingIndex] = cue;

  $('#cueDialog').close();
  saveShow();
  renderCues();
  toast(`Saved ${cue.label}`);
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
      inst.cueLabel ? h('span', { class: 'np-cue', text: inst.cueLabel }) : null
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

  const sig = list
    .map((inst) => inst.cueId || '')
    .filter(Boolean)
    .sort()
    .join(',');
  if (sig !== lastCueSig) {
    lastCueSig = sig;
    renderCues();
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
  S.showCueId = null;
  requestState();
  renderCues();
  if (active) toast(`Faded out ${active} sound${active === 1 ? '' : 's'}`);
}

function flashGo() {
  const btn = $('#goBtn');
  btn.classList.remove('flash');
  void btn.offsetWidth;
  btn.classList.add('flash');
}

function scrollToNext() {
  const row = $(`#cueList .cue[data-index="${S.cuePos}"]`);
  row?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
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

// ---- Importing soundboards ----------------------------------------------

function pickZip() {
  $('#zipInput').click();
}

function setImporting(on) {
  S.importing = on;
  for (const id of ['#importBtn', '#emptyImportBtn']) {
    const btn = $(id);
    if (!btn) continue;
    btn.disabled = on;
    btn.textContent = on ? 'Importing…' : 'Import .zip';
  }
}

async function importZipFile(file) {
  if (!file) return false;
  if (!/\.zip$/i.test(file.name)) {
    toast('Soundboards must be .zip files', 'error');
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

    S.board = data.board;
    try {
      localStorage.setItem('soundy.board', S.board);
    } catch {
      /* ignore */
    }
    S.libSig = '';
    await loadLibrary();
    const skipped = data.skipped ? ` · ${data.skipped} skipped` : '';
    toast(`Imported ${data.imported} sound${data.imported === 1 ? '' : 's'} into “${data.board}”${skipped}`);
    return true;
  } catch (err) {
    toast(err.message || 'Import failed', 'error');
    return false;
  } finally {
    setImporting(false);
  }
}

async function importFiles(files) {
  for (const file of files) {
    const ok = await importZipFile(file);
    if (!ok) break;
  }
}

function showAllBoards() {
  S.board = '__all__';
  $('#padSearch').value = '';
  try {
    localStorage.setItem('soundy.board', S.board);
  } catch {
    /* ignore */
  }
  renderPads();
  syncPlaying();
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
  $('#goBtn').addEventListener('click', () => {
    engine.unlock();
    go();
  });
  $('#backBtn').addEventListener('click', () => {
    engine.unlock();
    back();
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

  $('#importBtn').addEventListener('click', pickZip);
  $('#emptyImportBtn').addEventListener('click', pickZip);
  $('#showAllBtn').addEventListener('click', showAllBoards);
  $('#zipInput').addEventListener('change', async (event) => {
    const files = [...event.target.files];
    event.target.value = '';
    if (files.length) await importFiles(files);
  });
  $('#boardSelect').addEventListener('change', (event) => {
    S.board = event.target.value;
    try {
      localStorage.setItem('soundy.board', S.board);
    } catch {
      /* ignore */
    }
    renderPads();
    syncPlaying();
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

  $('#addCueBtn').addEventListener('click', () => {
    engine.unlock();
    openCueEditor(null, null);
  });

  $('#stopAllBtn').addEventListener('click', () => {
    engine.unlock();
    const count = engine.list().length;
    engine.stopAll(0.4);
    if (count) toast(`Stopped ${count} sound${count === 1 ? '' : 's'}`);
  });

  $('#cueForm').addEventListener('submit', submitCue);
  $('#cueCancel').addEventListener('click', () => $('#cueDialog').close());
  $('#fVolume').addEventListener('input', (event) => {
    $('#fVolumeVal').textContent = `${event.target.value}%`;
  });
  $('#fFilter').addEventListener('input', (event) => {
    buildTrackOptions(event.target.value, $('#fTrack').value);
  });
  $('#fTrack').addEventListener('change', () => {
    $('#fFilter').value = '';
  });

  $('#padSearch').addEventListener('input', () => {
    renderPads();
    syncPlaying();
  });

  document.addEventListener('keydown', (event) => {
    const tag = event.target.tagName;
    const typing = tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
    if ($('#cueDialog').open || $('#pairDialog').open) return;
    if (typing) return;

    if (event.code === 'Space') {
      event.preventDefault();
      engine.unlock();
      go();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      engine.unlock();
      panic();
    } else if (event.key === 'Backspace') {
      event.preventDefault();
      back();
    }
  });

  document.addEventListener('pointerdown', () => engine.unlock(), { once: true });
}

init().catch((err) => {
  console.error(err);
  toast(`Startup error: ${err.message}`, 'error');
});
