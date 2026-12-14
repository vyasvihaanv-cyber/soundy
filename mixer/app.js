const $ = (sel) => document.querySelector(sel);
const clamp = (v, min, max) => Math.min(max, Math.max(min, v));
const fmt = (seconds) => {
  const s = Math.max(0, Number(seconds) || 0);
  if (s > 0 && s < 10) return `${s.toFixed(1)}s`;
  return `${Math.floor(s / 60)}:${String(Math.floor(s % 60)).padStart(2, '0')}`;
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

function vibrate(ms) {
  try {
    navigator.vibrate?.(ms);
  } catch {
    /* unsupported */
  }
}

// ---- Fader --------------------------------------------------------------

function createFader({ value = 0.8, orientation = 'vertical', onInput } = {}) {
  const el = h('div', { class: `fader ${orientation}`, role: 'slider', tabindex: '0' });
  el.setAttribute('aria-valuemin', '0');
  el.setAttribute('aria-valuemax', '100');
  el.setAttribute('aria-orientation', orientation);

  const fill = h('div', { class: 'fader-fill' });
  const thumb = h('div', { class: 'fader-thumb' });
  el.append(fill, thumb);

  let val = clamp(value, 0, 1);
  let dragging = false;

  function paint() {
    el.style.setProperty('--v', val.toFixed(4));
    el.setAttribute('aria-valuenow', String(Math.round(val * 100)));
  }

  function set(next, emit = false) {
    val = clamp(next, 0, 1);
    paint();
    if (emit) onInput?.(val);
  }

  function fromEvent(event) {
    const rect = el.getBoundingClientRect();
    if (orientation === 'vertical') {
      return 1 - (event.clientY - rect.top) / rect.height;
    }
    return (event.clientX - rect.left) / rect.width;
  }

  el.addEventListener('pointerdown', (event) => {
    event.preventDefault();
    dragging = true;
    el.classList.add('dragging');
    try {
      el.setPointerCapture(event.pointerId);
    } catch {
      /* ignore */
    }
    set(fromEvent(event), true);
  });
  el.addEventListener('pointermove', (event) => {
    if (!dragging) return;
    set(fromEvent(event), true);
  });
  const end = (event) => {
    if (!dragging) return;
    dragging = false;
    el.classList.remove('dragging');
    try {
      el.releasePointerCapture(event.pointerId);
    } catch {
      /* ignore */
    }
  };
  el.addEventListener('pointerup', end);
  el.addEventListener('pointercancel', end);
  el.addEventListener('lostpointercapture', end);

  el.addEventListener('keydown', (event) => {
    const step = event.shiftKey ? 0.01 : 0.05;
    if (event.key === 'ArrowUp' || event.key === 'ArrowRight') {
      set(val + step, true);
      event.preventDefault();
    } else if (event.key === 'ArrowDown' || event.key === 'ArrowLeft') {
      set(val - step, true);
      event.preventDefault();
    } else if (event.key === 'Home') {
      set(0, true);
      event.preventDefault();
    } else if (event.key === 'End') {
      set(1, true);
      event.preventDefault();
    }
  });

  paint();
  return {
    el,
    set,
    get value() {
      return val;
    },
    get dragging() {
      return dragging;
    },
  };
}

// ---- State --------------------------------------------------------------

let ws = null;
let retry = 0;
let state = null;
let masterFader = null;
let wakeLock = null;

const cards = new Map();
const runtime = new Map(); // iid -> { pos, at, duration, loop }

function send(payload) {
  if (ws && ws.readyState === 1) {
    ws.send(JSON.stringify({ type: 'command', payload }));
  }
}

function setStatus(kind) {
  const dot = $('#dot');
  const label = $('#conn');
  dot.className = 'dot';
  if (kind === 'live') {
    dot.classList.add('on');
    label.textContent = 'LIVE';
  } else if (kind === 'waiting') {
    dot.classList.add('warn');
    label.textContent = 'WAITING FOR LAPTOP';
  } else {
    label.textContent = 'RECONNECTING…';
  }
}

function paintEmpty() {
  const empty = $('#empty');
  const show = cards.size === 0;
  empty.hidden = !show;
  if (!show) return;

  if (!ws || ws.readyState !== 1) {
    $('#emptyTitle').textContent = 'Reconnecting…';
    $('#emptyText').textContent = 'Make sure the laptop is still running Soundy and on the same Wi-Fi.';
  } else if (!state) {
    $('#emptyTitle').textContent = 'Waiting for Soundy…';
    $('#emptyText').textContent =
      'Open Soundy on the laptop. Every sound that plays will appear here with its own fader.';
  } else {
    $('#emptyTitle').textContent = 'No sounds playing';
    $('#emptyText').textContent = 'Trigger a pad on the laptop and its fader will appear here.';
  }
}

// ---- Track cards --------------------------------------------------------

function createCard(track) {
  const iid = track.iid;

  const name = h('h2', { class: 'track-name', text: track.name || 'Untitled' });
  const scene = h('span', { class: 'scene-tag', text: track.scene || '' });
  scene.hidden = !track.scene;

  const pos = h('span', { class: 'pos', text: '0:00' });
  const dur = h('span', { class: 'dur', text: '/ 0:00' });
  const loopTag = h('span', { class: 'loop-tag', text: 'LOOP' });
  loopTag.hidden = true;
  const bar = h('i');

  const pct = h('span', { class: 'pct', text: `${Math.round(clamp(track.gain ?? 1, 0, 1) * 100)}%` });

  const card = {
    iid,
    name,
    scene,
    pos,
    dur,
    loopTag,
    bar,
    pct,
    muted: !!track.muted,
    pendingGain: null,
    gainRaf: 0,
    el: null,
    fader: null,
    mute: null,
    stop: null,
  };

  const fader = createFader({
    value: clamp(track.gain ?? 0.8, 0, 1),
    orientation: 'vertical',
    onInput: (value) => {
      pct.textContent = `${Math.round(value * 100)}%`;
      queueGain(iid, value);
    },
  });
  card.fader = fader;

  const mute = h('button', { class: 'mute', type: 'button', title: 'Mute this sound' }, 'MUTE');
  const stop = h('button', { class: 'stop', type: 'button', title: 'Stop this sound' }, '■ STOP');
  card.mute = mute;
  card.stop = stop;

  mute.addEventListener('click', () => {
    card.muted = !card.muted;
    applyMuted(card);
    send({ action: 'mute', iid, value: card.muted });
    vibrate(8);
  });
  stop.addEventListener('click', () => {
    card.el.classList.add('stopping');
    send({ action: 'stop', iid });
    vibrate(12);
  });

  card.el = h(
    'article',
    { class: 'track', 'data-iid': iid },
    h('div', { class: 'track-head' }, name, scene),
    h('div', { class: 'time' }, pos, dur, loopTag),
    h('div', { class: 'bar' }, bar),
    h('div', { class: 'track-body' }, fader.el),
    h('div', { class: 'track-foot' }, pct, h('span', { class: 'spacer' }), mute, stop)
  );

  applyMuted(card);
  return card;
}

function applyMuted(card) {
  card.el.classList.toggle('muted', card.muted);
  card.mute.textContent = card.muted ? 'UNMUTE' : 'MUTE';
  card.mute.classList.toggle('on', card.muted);
}

function queueGain(iid, value) {
  const card = cards.get(iid);
  if (!card) return;
  card.pendingGain = value;
  if (card.gainRaf) return;
  card.gainRaf = requestAnimationFrame(() => {
    card.gainRaf = 0;
    const pending = card.pendingGain;
    if (pending !== null) send({ action: 'gain', iid, value: pending });
    card.pendingGain = null;
  });
}

function renderTracks(tracks) {
  const wrap = $('#tracks');
  const seen = new Set();

  for (const track of tracks) {
    seen.add(track.iid);
    let card = cards.get(track.iid);
    if (!card) {
      card = createCard(track);
      cards.set(track.iid, card);
      wrap.append(card.el);
    }

    card.name.textContent = track.name || 'Untitled';
    card.scene.hidden = !track.scene;
    card.scene.textContent = track.scene || '';
    card.muted = !!track.muted;
    applyMuted(card);
    card.el.classList.remove('stopping');

    if (!card.fader.dragging) {
      const gain = clamp(track.gain ?? 1, 0, 1);
      card.fader.set(gain, false);
      card.pct.textContent = `${Math.round(gain * 100)}%`;
    }
  }

  for (const [iid, card] of cards) {
    if (!seen.has(iid)) {
      card.el.remove();
      cards.delete(iid);
    }
  }

  paintEmpty();
}

// ---- Master fader -------------------------------------------------------

function queueMaster(value) {
  if (queueMaster.raf) return;
  queueMaster.value = value;
  queueMaster.raf = requestAnimationFrame(() => {
    queueMaster.raf = 0;
    send({ action: 'master', value: queueMaster.value });
  });
}
queueMaster.raf = 0;
queueMaster.value = 0.8;

function mountMaster() {
  const host = $('#masterFader');
  const fader = createFader({
    value: 0.8,
    orientation: 'horizontal',
    onInput: (value) => {
      $('#masterVal').textContent = `${Math.round(value * 100)}%`;
      queueMaster(value);
    },
  });
  host.replaceWith(fader.el);
  masterFader = fader;
}

// ---- WebSocket ----------------------------------------------------------

function connect() {
  setStatus('closed');
  const proto = location.protocol === 'https:' ? 'wss' : 'ws';
  let sock;
  try {
    sock = new WebSocket(`${proto}://${location.host}/ws?role=mixer`);
  } catch {
    setTimeout(connect, 1500);
    return;
  }
  ws = sock;

  sock.onopen = () => {
    retry = 0;
    setStatus(state ? 'live' : 'waiting');
    paintEmpty();
    requestWakeLock();
    send({ action: 'hello' });
  };
  sock.onclose = () => {
    if (ws !== sock) return;
    ws = null;
    state = null;
    runtime.clear();
    renderTracks([]);
    setStatus('closed');
    paintEmpty();
    const delay = Math.min(4000, 600 + retry++ * 700);
    setTimeout(connect, delay);
  };
  sock.onerror = () => sock.close();
  sock.onmessage = (event) => {
    let msg;
    try {
      msg = JSON.parse(event.data);
    } catch {
      return;
    }
    if (msg.type === 'state') applyState(msg.payload);
  };
}

function applyState(payload) {
  state = payload;
  const now = performance.now();

  if (!payload) {
    runtime.clear();
    renderTracks([]);
    setStatus(ws && ws.readyState === 1 ? 'waiting' : 'closed');
    $('#nextScene').textContent = 'NEXT —';
    $('#showInfo').textContent = '';
    paintEmpty();
    return;
  }

  if (masterFader && !masterFader.dragging) {
    const master = clamp(payload.master ?? 0.8, 0, 1);
    masterFader.set(master, false);
    $('#masterVal').textContent = `${Math.round(master * 100)}%`;
  }

  runtime.clear();
  for (const track of payload.tracks || []) {
    runtime.set(track.iid, {
      pos: Number(track.pos) || 0,
      at: now,
      duration: Number(track.duration) || 0,
      loop: !!track.loop,
    });
  }

  renderTracks(payload.tracks || []);
  setStatus('live');

  const next = payload.nextScene;
  $('#nextScene').textContent = next
    ? `NEXT ${next.label}`
    : payload.scene && payload.scene.total
      ? 'END OF SCENES'
      : 'NO SCENES';

  const live = (payload.tracks || []).length;
  const current = payload.scene || {};
  $('#showInfo').textContent = `${live} live · ${current.label || 'All sounds'}`;
}

// ---- Playhead tick ------------------------------------------------------

setInterval(() => {
  const now = performance.now();
  for (const [iid, card] of cards) {
    const rt = runtime.get(iid);
    if (!rt) continue;
    let pos = rt.pos + (now - rt.at) / 1000;
    if (rt.loop && rt.duration > 0) pos %= rt.duration;
    if (rt.duration > 0) pos = Math.min(pos, rt.duration);

    card.pos.textContent = fmt(pos);
    card.dur.textContent = `/ ${fmt(rt.duration)}`;
    card.bar.style.width = rt.duration > 0 ? `${Math.min(100, (pos / rt.duration) * 100)}%` : '0%';
    card.loopTag.hidden = !rt.loop;
  }
}, 100);

// ---- Wake lock ----------------------------------------------------------

async function requestWakeLock() {
  try {
    if ('wakeLock' in navigator && !wakeLock) {
      wakeLock = await navigator.wakeLock.request('screen');
      wakeLock.addEventListener('release', () => {
        wakeLock = null;
      });
    }
  } catch {
    /* not supported / denied */
  }
}

document.addEventListener('visibilitychange', () => {
  if (document.visibilityState === 'visible') {
    requestWakeLock();
    if (!ws || ws.readyState !== 1) connect();
  }
});

document.addEventListener('pointerdown', () => {
  requestWakeLock();
}, { once: true });

mountMaster();
setStatus('closed');
paintEmpty();
connect();
