'use strict';

const express = require('express');
const http = require('http');
const path = require('path');
const os = require('os');
const fs = require('fs');
const { WebSocketServer } = require('ws');
const QRCode = require('qrcode');
const { Library, trackId } = require('./library');
const { SceneStore } = require('./scenes');
const { createDiscovery } = require('./discovery');
const { MAX_IMPORT_BYTES, saveUpload, importZip, tempZipPath } = require('./import');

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

async function createSoundyServer(options = {}) {
  const libraryDir = path.resolve(options.libraryDir || path.join(ROOT, 'library'));
  const host = options.host || '0.0.0.0';
  const basePort = Number(options.port || DEFAULT_PORT);
  const openPath = typeof options.openPath === 'function' ? options.openPath : null;

  fs.mkdirSync(libraryDir, { recursive: true });

  const library = new Library(libraryDir);
  await library.scan();

  const scenes = new SceneStore(libraryDir);
  scenes.load();

  let actualPort = basePort;
  let lanUrl = '';
  let heartbeat = null;
  let clearTimer = null;
  let latestState = null;
  let importing = false;
  let discovery = null;
  const apkPath = findApk();
  const version = require('../package.json').version;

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
      port: actualPort,
      lanUrl,
      version,
      discovery: discovery ? discovery.port : null,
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
    res.json({ tracks: library.files, scenes: scenes.list() });
  });

  app.put('/api/scenes', express.json({ limit: '512kb' }), (req, res) => {
    const input = req.body && req.body.scenes;
    if (!Array.isArray(input)) {
      res.status(400).json({ error: 'Expected { scenes: [...] }' });
      return;
    }
    try {
      const saved = scenes.replace(input);
      broadcast(null, { type: 'scenes', payload: saved });
      res.json({ ok: true, scenes: saved });
    } catch (err) {
      console.error('[scenes]', err);
      res.status(500).json({ error: 'Could not save scenes' });
    }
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
      res.status(409).json({ error: 'Another import is still running' });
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
      const result = await importZip({ uploadPath, libraryDir, name: req.query.name });
      await library.scan();

      // Imported folders become scenes in the manual list; a same-named scene
      // grows instead of being duplicated.
      const added = scenes.addImported(
        result.scenes.map((scene) => ({
          name: scene.name,
          trackIds: (scene.files || []).map((rel) => trackId(rel)),
        }))
      );
      const summary = result.scenes.map((scene, index) => {
        const entry = added[index];
        return {
          id: entry ? entry.id : null,
          name: scene.name,
          imported: scene.imported,
          created: entry ? entry.created : false,
          added: entry ? entry.added : 0,
        };
      });

      broadcast(null, { type: 'library', payload: library.files });
      broadcast(null, { type: 'scenes', payload: scenes.list() });
      res.json({ ok: true, scenes: summary, imported: result.imported, skipped: result.skipped });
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
      sendTo(ws, { type: 'scenes', payload: scenes.list() });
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

  // The Android app probes for us on the LAN, so it does not need a typed IP.
  if (options.discovery !== false) {
    try {
      discovery = await createDiscovery({
        getInfo: () => ({ port: actualPort, version }),
        log: (message) => console.log(`[discovery] ${message}`),
      });
    } catch (err) {
      console.log(`[discovery] ${err.message}`);
      discovery = null;
    }
  }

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
    if (discovery) discovery.close();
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
    scenes,
    pairing,
    rescan,
    close,
    get port() {
      return actualPort;
    },
    get discoveryPort() {
      return discovery ? discovery.port : null;
    },
    get lanUrl() {
      return lanUrl;
    },
  };
}

module.exports = { createSoundyServer };
