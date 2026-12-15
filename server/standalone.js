'use strict';

// Runs Soundy without Electron, for development:
//   npm run server   ->   http://localhost:4400

const path = require('path');
const { exec } = require('child_process');
const { createSoundyServer } = require('./index');

const ROOT = path.join(__dirname, '..');

(async () => {
  const srv = await createSoundyServer({
    port: Number(process.env.SOUNDY_PORT || 4400),
    libraryDir: path.join(ROOT, 'library'),
    openPath: (dir) => {
      if (process.platform === 'win32') exec(`explorer "${dir}"`);
      return Promise.resolve();
    },
  });
  console.log(`Soundy desktop: http://localhost:${srv.port}/`);
  console.log(`Phone mixer:    ${srv.lanUrl}`);
  if (srv.discoveryPort) {
    console.log(`Phone app:      finds this laptop automatically on the same Wi-Fi`);
  }
})().catch((err) => {
  console.error('Could not start Soundy:', err.message);
  process.exit(1);
});
