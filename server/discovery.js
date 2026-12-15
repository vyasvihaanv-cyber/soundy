'use strict';

// Lets the Android app find this laptop without typing an address.
//
// The phone broadcasts a small probe ("soundy") to UDP 4401-4410. Whichever
// Soundy instance is listening answers with the URL a phone on that subnet can
// actually reach, so a changed DHCP address never strands the remote.

const dgram = require('dgram');
const os = require('os');

const BASE_PORT = 4401;
const SPAN = 10;
const PROBE = /soundy/i;

function ipToInt(ip) {
  const parts = String(ip).split('.').map(Number);
  if (parts.length !== 4 || parts.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return null;
  return ((parts[0] << 24) >>> 0) + (parts[1] << 16) + (parts[2] << 8) + parts[3];
}

// The address to advertise is the one on the phone's own subnet.
function addressFor(remote) {
  const want = ipToInt(remote);
  let fallback = null;
  for (const nets of Object.values(os.networkInterfaces())) {
    for (const net of nets || []) {
      if (net.family !== 'IPv4' || net.internal || net.address.startsWith('169.254.')) continue;
      if (!fallback) fallback = net.address;
      const ip = ipToInt(net.address);
      const mask = ipToInt(net.netmask);
      if (want == null || ip == null || mask == null) continue;
      if ((ip & mask) === (want & mask)) return net.address;
    }
  }
  return fallback || '127.0.0.1';
}

function bindOn(base) {
  return new Promise((resolve) => {
    let attempt = 0;
    const next = () => {
      const port = base + attempt;
      if (attempt >= SPAN) {
        resolve(null);
        return;
      }
      attempt += 1;
      const socket = dgram.createSocket('udp4');
      const fail = (err) => {
        socket.close();
        if (err && err.code !== 'EADDRINUSE') {
          resolve(null);
          return;
        }
        next();
      };
      socket.once('error', fail);
      socket.bind(port, '0.0.0.0', () => {
        socket.removeListener('error', fail);
        resolve({ socket, port });
      });
    };
    next();
  });
}

async function createDiscovery({ getInfo, log = () => {} } = {}) {
  const bound = await bindOn(BASE_PORT);
  if (!bound) {
    log(`no free UDP port between ${BASE_PORT} and ${BASE_PORT + SPAN - 1}`);
    return null;
  }
  const { socket, port } = bound;

  let closed = false;

  socket.on('error', (err) => {
    if (!closed) log(err.message);
  });

  socket.on('message', (msg, rinfo) => {
    if (closed) return;
    let probe = '';
    try {
      probe = msg.toString('utf8', 0, Math.min(msg.length, 160));
    } catch {
      return;
    }
    if (!PROBE.test(probe)) return;
    let info = {};
    try {
      info = (typeof getInfo === 'function' ? getInfo() : getInfo) || {};
    } catch {
      return;
    }
    if (!info.port) return;
    const host = addressFor(rinfo.address);
    const reply = {
      app: 'soundy',
      name: os.hostname(),
      version: info.version || null,
      port: info.port,
      url: `http://${host}:${info.port}/mixer`,
    };
    const bytes = Buffer.from(JSON.stringify(reply));
    try {
      socket.send(bytes, rinfo.port, rinfo.address);
    } catch {
      /* a phone that gave up is not a problem */
    }
  });

  // Never keep the process alive on its own.
  socket.unref();

  return {
    port,
    close() {
      if (closed) return;
      closed = true;
      try {
        socket.close();
      } catch {
        /* ignore */
      }
    },
  };
}

module.exports = { createDiscovery, BASE_PORT, SPAN };
