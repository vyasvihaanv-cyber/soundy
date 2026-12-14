'use strict';

const { app, BrowserWindow, Menu, shell, dialog, clipboard, powerSaveBlocker } = require('electron');
const path = require('path');
const fs = require('fs');
const { createSoundyServer } = require('../server');

const ROOT = path.join(__dirname, '..');
const APP_NAME = 'Soundy';

if (!app.requestSingleInstanceLock()) {
  app.quit();
}

app.setName(APP_NAME);
app.commandLine.appendSwitch('autoplay-policy', 'no-user-gesture-required');
app.commandLine.appendSwitch('disable-renderer-backgrounding');

let srv = null;
let win = null;
let blocker = null;
let libraryDir = null;
let dataDir = null;
let quitting = false;

function resolveLibraryDir() {
  if (process.env.SOUNDY_LIBRARY) return path.resolve(process.env.SOUNDY_LIBRARY);
  if (app.isPackaged) return path.join(app.getPath('music'), 'Soundy');
  return path.join(ROOT, 'library');
}

async function startServer() {
  fs.mkdirSync(libraryDir, { recursive: true });
  fs.mkdirSync(dataDir, { recursive: true });
  srv = await createSoundyServer({
    port: Number(process.env.SOUNDY_PORT || 4400),
    libraryDir,
    dataDir,
    openPath: (dir) => shell.openPath(dir),
  });
}

function createWindow() {
  win = new BrowserWindow({
    width: 1440,
    height: 900,
    minWidth: 1000,
    minHeight: 640,
    backgroundColor: '#0b0d10',
    title: APP_NAME,
    autoHideMenuBar: true,
    show: false,
    webPreferences: {
      backgroundThrottling: false,
      contextIsolation: true,
      nodeIntegration: false,
      sandbox: true,
      spellcheck: false,
    },
  });

  win.loadURL(`http://127.0.0.1:${srv.port}/`);
  win.once('ready-to-show', () => win.show());

  win.webContents.setWindowOpenHandler(({ url }) => {
    if (url.startsWith('http://') || url.startsWith('https://')) shell.openExternal(url);
    return { action: 'deny' };
  });

  win.on('closed', () => {
    win = null;
  });
}

function aboutDialog() {
  dialog.showMessageBox({
    type: 'info',
    title: `About ${APP_NAME}`,
    message: `${APP_NAME} ${app.getVersion()}`,
    detail:
      'Instant-cue soundboard for drama sound technicians.\n\n' +
      `Library: ${libraryDir}\nShow data: ${dataDir}\n\n` +
      'Repository: github.com/vyasvihaanv-cyber/soundy',
    buttons: ['OK'],
  });
}

function buildMenu() {
  const template = [
    {
      label: 'File',
      submenu: [
        {
          label: 'Open show folder',
          click: () => shell.openPath(dataDir),
        },
        { type: 'separator' },
        { role: 'quit' },
      ],
    },
    {
      label: 'Show',
      submenu: [
        {
          label: 'Open library folder',
          accelerator: 'CmdOrCtrl+L',
          click: () => shell.openPath(libraryDir),
        },
        {
          label: 'Import soundboard (.zip)…',
          accelerator: 'CmdOrCtrl+I',
          click: () =>
            win && win.webContents.executeJavaScript('window.soundyImportZip && window.soundyImportZip()'),
        },
        {
          label: 'Rescan library',
          accelerator: 'F5',
          click: () => srv && srv.rescan(),
        },
        { type: 'separator' },
        {
          label: 'Pair a phone…',
          click: () =>
            win && win.webContents.executeJavaScript('window.soundyOpenPair && window.soundyOpenPair()'),
        },
        {
          label: 'Copy mixer link',
          click: async () => {
            if (!srv) return;
            clipboard.writeText(srv.lanUrl);
            if (win) win.webContents.executeJavaScript('window.soundyToast && window.soundyToast("Mixer link copied")');
          },
        },
      ],
    },
    {
      label: 'View',
      submenu: [
        { role: 'reload' },
        { role: 'forceReload' },
        { role: 'toggleDevTools' },
        { type: 'separator' },
        { role: 'resetZoom' },
        { role: 'zoomIn' },
        { role: 'zoomOut' },
        { type: 'separator' },
        { role: 'togglefullscreen' },
      ],
    },
    {
      label: 'Help',
      submenu: [
        { label: `About ${APP_NAME}`, click: aboutDialog },
        {
          label: 'GitHub repository',
          click: () => shell.openExternal('https://github.com/vyasvihaanv-cyber/soundy'),
        },
      ],
    },
  ];
  Menu.setApplicationMenu(Menu.buildFromTemplate(template));
}

app.whenReady().then(async () => {
  libraryDir = resolveLibraryDir();
  dataDir = path.join(app.getPath('userData'), 'data');

  try {
    await startServer();
  } catch (err) {
    dialog.showErrorBox('Soundy could not start', String(err && err.message ? err.message : err));
    app.quit();
    return;
  }

  blocker = powerSaveBlocker.start('prevent-app-suspension');
  buildMenu();
  createWindow();

  app.on('activate', () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

app.on('second-instance', () => {
  if (win) {
    if (win.isMinimized()) win.restore();
    win.focus();
  }
});

app.on('window-all-closed', () => {
  app.quit();
});

app.on('before-quit', async (event) => {
  if (quitting) return;
  quitting = true;
  event.preventDefault();
  if (blocker && powerSaveBlocker.isStarted(blocker)) powerSaveBlocker.stop(blocker);
  try {
    if (srv) await srv.close();
  } catch {
    /* ignore */
  }
  app.exit(0);
});
