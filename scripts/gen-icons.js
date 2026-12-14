'use strict';

// Generates the Soundy mark as PNGs with no image dependencies: the same flat
// rounded-square + three-bar logo used in the UI. Writes the Electron build
// icon and every Android launcher density.

const fs = require('fs');
const path = require('path');
const zlib = require('zlib');

const ROOT = path.join(__dirname, '..');
const AMBER = [255, 180, 84];
const INK = [36, 22, 7];

// 32x32 design grid from desktop/index.html.
const BARS = [
  [8, 12, 3, 8],
  [14, 8, 3, 16],
  [20, 14, 3, 6],
];
const RADIUS = 1.5;

function inRoundRect(x, y, rx, ry, rw, rh, r) {
  if (x < rx || y < ry || x > rx + rw || y > ry + rh) return false;
  const cx = Math.max(rx + r, Math.min(x, rx + rw - r));
  const cy = Math.max(ry + r, Math.min(y, ry + rh - r));
  const dx = x - cx;
  const dy = y - cy;
  return dx * dx + dy * dy <= r * r;
}

function sampleColor(x, y) {
  // x/y in 0..32 design units.
  for (const [bx, by, bw, bh] of BARS) {
    if (inRoundRect(x, y, bx, by, bw, bh, RADIUS)) return INK;
  }
  return AMBER;
}

function render(size) {
  const px = Buffer.alloc(size * size * 4);
  const ss = size <= 96 ? 4 : 3;
  const scale = 32 / size;
  for (let y = 0; y < size; y += 1) {
    for (let x = 0; x < size; x += 1) {
      let r = 0;
      let g = 0;
      let b = 0;
      let a = 0;
      for (let sy = 0; sy < ss; sy += 1) {
        for (let sx = 0; sx < ss; sx += 1) {
          const ux = (x + (sx + 0.5) / ss) * scale;
          const uy = (y + (sy + 0.5) / ss) * scale;
          // Rounded-square silhouette, radius 7 on the 32 grid.
          if (!inRoundRect(ux, uy, 0, 0, 32, 32, 7)) continue;
          const [cr, cg, cb] = sampleColor(ux, uy);
          r += cr;
          g += cg;
          b += cb;
          a += 1;
        }
      }
      const total = ss * ss;
      const idx = (y * size + x) * 4;
      if (a === 0) {
        px[idx] = 0;
        px[idx + 1] = 0;
        px[idx + 2] = 0;
        px[idx + 3] = 0;
      } else {
        px[idx] = Math.round(r / a);
        px[idx + 1] = Math.round(g / a);
        px[idx + 2] = Math.round(b / a);
        px[idx + 3] = Math.round((a / total) * 255);
      }
    }
  }
  return px;
}

function crc32(buf) {
  let crc = 0xffffffff;
  for (let i = 0; i < buf.length; i += 1) {
    crc ^= buf[i];
    for (let k = 0; k < 8; k += 1) {
      crc = crc & 1 ? (crc >>> 1) ^ 0xedb88320 : crc >>> 1;
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const out = Buffer.alloc(12 + data.length);
  out.writeUInt32BE(data.length, 0);
  out.write(type, 4, 'ascii');
  data.copy(out, 8);
  out.writeUInt32BE(crc32(out.subarray(4, 8 + data.length)), 8 + data.length);
  return out;
}

function encodePng(size, pixels) {
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(size, 0);
  ihdr.writeUInt32BE(size, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // RGBA
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const rows = Buffer.alloc((size * 4 + 1) * size);
  for (let y = 0; y < size; y += 1) {
    rows[y * (size * 4 + 1)] = 0;
    pixels.copy(rows, y * (size * 4 + 1) + 1, y * size * 4, (y + 1) * size * 4);
  }

  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk('IHDR', ihdr),
    chunk('IDAT', zlib.deflateSync(rows, { level: 9 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

function write(file, size) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, encodePng(size, render(size)));
  return file;
}

const targets = [
  [path.join(ROOT, 'build', 'icon.png'), 512],
  [path.join(ROOT, 'android', 'res', 'mipmap-mdpi', 'ic_launcher.png'), 48],
  [path.join(ROOT, 'android', 'res', 'mipmap-hdpi', 'ic_launcher.png'), 72],
  [path.join(ROOT, 'android', 'res', 'mipmap-xhdpi', 'ic_launcher.png'), 96],
  [path.join(ROOT, 'android', 'res', 'mipmap-xxhdpi', 'ic_launcher.png'), 144],
  [path.join(ROOT, 'android', 'res', 'mipmap-xxxhdpi', 'ic_launcher.png'), 192],
];

for (const [file, size] of targets) {
  write(file, size);
  console.log(`icon ${size}x${size} -> ${path.relative(ROOT, file)}`);
}
