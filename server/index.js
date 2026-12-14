'use strict';

const express = require('express');
const http = require('http');
const path = require('path');
const os = require('os');
const fs = require('fs');
const crypto = require('crypto');
const { WebSocketServer } = require('ws');
const QRCode = require('qrcode');
const { Library } = require('./library');
const { readJson, writeJson } = require('./store');
const { MAX_IMPORT_BYTES, sanitizeBoardName, saveUpload, importZip, tempZipPath } = require('./import');

const ROOT = path.join(__dirname, '..');
const DEFAULT_PORT = 4400;
const APK_NAME = 'soundy-mixer.apk';

function findApk() {
  const candidates = [
    process.resourcesPath ? path.join(process.resourcesPath, APK_NAME) : null,
    path.join(ROOT, 'release', APK_NAME),
  ].filter(Boolean);
  return candidates.find((file) => {
    try {
      return fs.statSync(file).isFile();
    } catch {
      return false;
    }
  }) || null;
}

const MIME = {
  '.wav': 'audio/wav',
  '.wave': 'audio/wav',
  '.mp3': 'audio/mpeg',
  '.ogg': 'audio/ogg',
  '.oga': 'audio/ogg',
  '.opus': 'audio/ogg',
  '.flac': 'audio/flac',
  '.m4a': 'audio/mp4',
  '.aac': 'audio/aac',
  '.webm': 'audio/webm',
};

function lanAddress() {
  const candidates = [];
  const nets = os.networkInterfaces();
  const skipName = /(vmware|virtualbox|vbox|vethernet|hyper-?v|wsl|docker|tailscale|zerotier|loopback)/i;
  for (const name of Object.keys(nets)) {
    if (skipName.test(name)) continue;
    for (const net of nets[name] || []) {
      if (net.family === 'IPv4' && !net.internal && !net.address.startsWith('169.254.')) {
        candidates.push({ name, address: net.address });
      }
    }
  }
  const score = (c) => {
    let s = 0;
    if (c.address.startsWith('192.168.')) s += 30;
    else if (c.address.startsWith('10.')) s += 20;
    else if (/^172\.(1[6-9]|2\d|3[01])\./.test(c.address)) s += 10;
    if (/(wi-?fi|wlan|wireless|ethernet)/i.test(c.name)) s += 5;
    return s;
  };
  candidates.sort((a, b) => score(b) - score(a));
  return candidates[0]?.address || '127.0.0.1';
}

function str(value, max = 200) {
  return String(value ?? '').slice(0, max);
}

function num(value, fallback, min, max) {
  const n = Number(value);
  return Number.isFinite(n) ? Math.min(max, Math.max(min, n)) : fallback;
}

function sanitizeShow(input) {
  const src = input && typeof input === 'object' ? input : {};
  const cues = Array.isArray(src.cues)
    ? src.cues.slice(0, 500).map((c) => ({
        id: str(c?.id, 80) || crypto.randomUUID(),
        label: str(c?.label, 40),
        trackId: str(c?.trackId, 100),
        trackName: str(c?.trackName, 200),
        notes: str(c?.notes, 500),
        fadeIn: num(c?.fadeIn, 0.1, 0, 30),
        fadeOut: num(c?.fadeOut, 0.5, 0, 30),
        volume: num(c?.volume, 1, 0, 1.5),
        loop: !!c?.loop,
      }))
    : [];
  const position = Math.min(
    cues.length,
    Math.max(0, Math.floor(num(src.position, 0, 0, cues.length)))
  );
  return { version: 1, cues, position };
}

async function createSoundyServer(options = {}) {
  const libraryDir = path.resolve(options.libraryDir || path.join(ROOT, 'library'));
  const dataDir = path.resolve(options.dataDir || path.join(ROOT, 'data'));
  const host = options.host || '0.0.0.0';
  const basePort = Number(options.port || DEFAULT_PORT);
  const openPath = typeof options.openPath === 'function' ? options.openPath : null;

  fs.mkdirSync(libraryDir, { recursive: true });
  fs.mkdirSync(dataDir, { recursive: true });

  const showPath = path.join(dataDir, 'show.json');
  let show = sanitizeShow(readJson(showPath, { cues: [], position: 0 }));

  const library = new Library(libraryDir);
  await library.scan();

  let actualPort = basePort;
  let lanUrl = '';
  let heartbeat = null;
  let clearTimer = null;
  let latestState = null;
  let importing = false;
  const apkPath = findApk();

  const app = express();
  app.disable('x-powered-by');

  const server = http.createServer(app);
  const wss = new WebSocketServer({ noServer: true, maxPayload: 1024 * 1024 });

  function countRole(role) {
    let n = 0;
    for (const client of wss.clients) {
      if (client.role === role && client.readyState === 1) n += 1;
    }
    return n;
  }

  function sendTo(ws, msg) {
    if (ws.readyState === 1) ws.send(JSON.stringify(msg));
  }

  function broadcast(role, msg) {
    const raw = JSON.stringify(msg);
    for (const client of wss.clients) {
      if (client.readyState === 1 && (!role || client.role === role)) client.send(raw);
    }
  }

  function notifyClients() {
    broadcast('desktop', {
      type: 'clients',
      mixers: countRole('mixer'),
      desktops: countRole('desktop'),
    });
  }

  async function pairing() {
    const base = `http://${lanAddress()}:${actualPort}`;
    const url = `${base}/mixer`;
    const qr = await QRCode.toDataURL(url, {
      margin: 1,
      width: 420,
      color: { dark: '#0e1116', light: '#ffffff' },
    });
    let appUrl = null;
    let appQr = null;
    if (apkPath) {
      appUrl = `${base}/${APK_NAME}`;
      appQr = await QRCode.toDataURL(appUrl, {
        margin: 1,
        width: 420,
        color: { dark: '#0e1116', light: '#ffffff' },
      });
    }
    return { url, qr, appUrl, appQr, port: actualPort, mixers: countRole('mixer') };
  }

  const noCache = (res) => res.setHeader('Cache-Control', 'no-cache');

  // ---- API ---------------------------------------------------------------

  app.get('/api/info', (req, res) => {
    let apk = null;
    try {
      apk = apkPath ? { url: `/${APK_NAME}`, bytes: fs.statSync(apkPath).size } : null;
    } catch {
      apk = null;
    }
    res.json({
      libraryDir,
      dataDir,
      port: actualPort,
      lanUrl,
      version: require('../package.json').version,
      apk,
    });
  });

  app.get(`/${APK_NAME}`, (req, res) => {
    if (!apkPath) return res.status(404).json({ error: 'phone app not built' });
    res.setHeader('Content-Type', 'application/vnd.android.package-archive');
    res.setHeader('Content-Disposition', `attachment; filename="Soundy-Mixer.apk"`);
    res.setHeader('Cache-Control', 'no-cache');
    res.sendFile(apkPath, (err) => {
      if (err && !res.headersSent) res.status(404).end();
    });
  });

  app.get('/api/library', (req, res) => {
    res.json({ tracks: library.files });
  });

  app.get('/api/audio/:id', (req, res) => {
    const file = library.find(req.params.id);
    if (!file) return res.status(404).json({ error: 'not found' });
    const type = MIME[path.extname(file.rel).toLowerCase()] || 'application/octet-stream';
    res.setHeader('Content-Type', type);
    res.setHeader('Cache-Control', 'no-cache');
    res.sendFile(library.absPath(file), (err) => {
      if (err && !res.headersSent) res.status(404).end();
    });
  });

  app.get('/api/show', (req, res) => {
    res.json(show);
  });

  app.put('/api/show', express.json({ limit: '2mb' }), (req, res) => {
    show = sanitizeShow(req.body);
    try {
      writeJson(showPath, show);
    } catch (err) {
      console.error('[show] save failed:', err);
    }
    res.json({ ok: true, show });
  });

  app.get('/api/pairing', async (req, res) => {
    try {
      res.json(await pairing());
    } catch (err) {
      console.error('[pairing]', err);
      res.status(500).json({ error: 'could not create pairing code' });
    }
  });

  app.post('/api/reveal', async (req, res) => {
    if (!openPath) return res.status(501).json({ error: 'not supported here' });
    try {
      await openPath(libraryDir);
      res.json({ ok: true });
    } catch (err) {
      res.status(500).json({ error: String(err) });
    }
  });

  app.post('/api/import', async (req, res) => {
    if (importing) {
      res.status(409).json({ error: 'Another soundboard is still importing' });
      return;
    }
    const declared = Number(req.headers['content-length'] || 0);
    if (declared > MAX_IMPORT_BYTES) {
      res.status(413).json({ error: 'Zip is larger than the 1 GB limit' });
      return;
    }

    importing = true;
    const uploadPath = tempZipPath();
    try {
      const bytes = await saveUpload(req, uploadPath);
      if (!bytes) {
        res.status(400).json({ error: 'The upload was empty' });
        return;
      }
      const board = sanitizeBoardName(req.query.name);
      const result = await importZip({ uploadPath, libraryDir, board });
      await library.scan();
      broadcast(null, { type: 'library', payload: library.files });
      res.json({ ok: true, ...result });
    } catch (err) {
      console.error('[import]', err.message);
      if (!res.headersSent) {
        res.status(err.code === 'TOO_LARGE' ? 413 : 400).json({
          error: err.message || 'Could not import that zip',
        });
      }
    } finally {
      importing = false;
      fs.promises.rm(uploadPath, { force: true }).catch(() => {});
    }
  });

  app.use('/mixer', express.static(path.join(ROOT, 'mixer'), { setHeaders: noCache }));
  app.use('/', express.static(path.join(ROOT, 'desktop'), { setHeaders: noCache }));

  app.use('/api', (req, res) => res.status(404).json({ error: 'unknown endpoint' }));

  // ---- Realtime ----------------------------------------------------------

  server.on('upgrade', (req, socket, head) => {
    let url;
    try {
      url = new URL(req.url, 'http://localhost');
    } catch {
      socket.destroy();
      return;
    }
    if (url.pathname !== '/ws') {
      socket.destroy();
      return;
    }
    const role = url.searchParams.get('role') === 'mixer' ? 'mixer' : 'desktop';
    wss.handleUpgrade(req, socket, head, (ws) => {
      ws.role = role;
      wss.emit('connection', ws, req);
    });
  });

  const onDesktopGone = () => {
    clearTimeout(clearTimer);
    clearTimer = setTimeout(() => {
      if (countRole('desktop') === 0) {
        latestState = null;
        broadcast('mixer', { type: 'state', payload: null });
      }
    }, 2000);
  };

  wss.on('connection', (ws) => {
    ws.isAlive = true;
    ws.on('pong', () => {
      ws.isAlive = true;
    });
    ws.on('error', () => {});

    if (ws.role === 'mixer') {
      sendTo(ws, { type: 'state', payload: latestState });
    } else {
      clearTimeout(clearTimer);
      sendTo(ws, { type: 'library', payload: library.files });
      sendTo(ws, { type: 'state', payload: latestState });
    }
    notifyClients();

    ws.on('message', (raw) => {
      let msg;
      try {
        msg = JSON.parse(raw.toString());
      } catch {
        return;
      }
      if (ws.role === 'desktop') {
        if (msg.type === 'state' && msg.payload) {
          latestState = msg.payload;
          broadcast('mixer', { type: 'state', payload: latestState });
        }
      } else if (msg.type === 'command' && msg.payload) {
        broadcast('desktop', { type: 'command', payload: msg.payload });
      } else if (msg.type === 'ping') {
        sendTo(ws, { type: 'pong', t: msg.t });
      }
    });

    ws.on('close', () => {
      if (ws.role === 'desktop') onDesktopGone();
      notifyClients();
    });
  });

  // ---- Boot --------------------------------------------------------------

  function listen(port) {
    return new Promise((resolve, reject) => {
      const onError = (err) => {
        server.removeListener('listening', onListening);
        reject(err);
      };
      const onListening = () => {
        server.removeListener('error', onError);
        resolve();
      };
      server.once('error', onError);
      server.once('listening', onListening);
      server.listen(port, host);
    });
  }

  let chosen = null;
  for (let p = basePort; p < basePort + 20; p += 1) {
    try {
      await listen(p);
      chosen = p;
      break;
    } catch (err) {
      if (err.code !== 'EADDRINUSE') throw err;
    }
  }
  if (chosen === null) {
    throw new Error(`No free port between ${basePort} and ${basePort + 19}`);
  }
  actualPort = chosen;
  lanUrl = `http://${lanAddress()}:${actualPort}/mixer`;

  library.watch((files) => {
    broadcast(null, { type: 'library', payload: files });
  });

  heartbeat = setInterval(() => {
    for (const client of wss.clients) {
      if (client.isAlive === false) {
        client.terminate();
        continue;
      }
      client.isAlive = false;
      try {
        client.ping();
      } catch {
        /* ignore */
      }
    }
  }, 15000);

  async function close() {
    clearInterval(heartbeat);
    clearTimeout(clearTimer);
    await library.close().catch(() => {});
    for (const client of wss.clients) {
      try {
        client.terminate();
      } catch {
        /* ignore */
      }
    }
    await new Promise((resolve) => wss.close(() => resolve()));
    await new Promise((resolve) => server.close(() => resolve()));
  }

  async function rescan() {
    await library.scan();
    broadcast(null, { type: 'library', payload: library.files });
    return library.files;
  }

  return {
    app,
    server,
    wss,
    library,
    libraryDir,
    dataDir,
    pairing,
    rescan,
    close,
    get port() {
      return actualPort;
    },
    get lanUrl() {
      return lanUrl;
    },
  };
}

module.exports = { createSoundyServer };
