'use strict';

// Builds the Soundy Mixer APK with the Android SDK build-tools directly —
// no Gradle, no Android Studio project, no downloads beyond the SDK itself.
//
//   npm run apk
//
// If no SDK is configured, a minimal build-tools + platform pair is downloaded
// into .android-sdk/ (Windows). Set ANDROID_SDK_ROOT/ANDROID_HOME to use an
// existing SDK on any platform.

const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const yazl = require('yazl');
const yauzl = require('yauzl');

const ROOT = path.join(__dirname, '..');
const ANDROID = path.join(ROOT, 'android');
const BUILD = path.join(ROOT, '.android-build');
const LOCAL_SDK = path.join(ROOT, '.android-sdk');
const OUT_DIR = path.join(ROOT, 'release');
const OUT_APK = path.join(OUT_DIR, 'soundy-mixer.apk');
const KEYSTORE = path.join(LOCAL_SDK, 'debug.keystore');
const KS_PASS = 'soundy-local';

const BUILD_TOOLS_ZIP = 'https://dl.google.com/android/repository/build-tools_r36_windows.zip';
const PLATFORM_ZIP = 'https://dl.google.com/android/repository/platform-36_r02.zip';
const MIN_SDK = 24;
const TARGET_SDK = 34;
const VERSION_CODE = 2;
const VERSION_NAME = require('../package.json').version;

const MIN_API = MIN_SDK;

function run(file, args, options = {}) {
  const result = spawnSync(file, args, {
    cwd: options.cwd || ROOT,
    stdio: options.quiet ? 'pipe' : 'inherit',
    encoding: 'utf8',
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const detail = options.quiet ? `\n${result.stderr || result.stdout || ''}` : '';
    throw new Error(`${path.basename(file)} failed with exit code ${result.status}${detail}`);
  }
  return result;
}

function tool(base) {
  return process.platform === 'win32' ? `${base}.exe` : base;
}

function jdkTool(name) {
  const home = process.env.JAVA_HOME;
  if (home) {
    const candidate = path.join(home, 'bin', tool(name));
    if (fs.existsSync(candidate)) return candidate;
  }
  return tool(name);
}

function has(dir, ...parts) {
  return fs.existsSync(path.join(dir, ...parts));
}

function versionScore(name) {
  const match = name.match(/(\d+)(?:\.(\d+))?/);
  return match ? Number(match[1]) * 1000 + Number(match[2] || 0) : 0;
}

function findToolchain(root) {
  const btRoot = path.join(root, 'build-tools');
  if (!fs.existsSync(btRoot)) return null;
  const buildTools = fs
    .readdirSync(btRoot)
    .filter((v) => has(btRoot, v, tool('aapt2')) && has(btRoot, v, tool('zipalign')))
    .sort((a, b) => versionScore(b) - versionScore(a))
    .map((v) => path.join(btRoot, v))[0];
  if (!buildTools) return null;

  const platformRoot = path.join(root, 'platforms');
  if (!fs.existsSync(platformRoot)) return null;
  const platform = fs
    .readdirSync(platformRoot)
    .filter((v) => has(platformRoot, v, 'android.jar'))
    .sort((a, b) => versionScore(b) - versionScore(a))
    .map((v) => path.join(platformRoot, v))[0];
  if (!platform) return null;

  return { buildTools, androidJar: path.join(platform, 'android.jar') };
}

async function download(url, dest) {
  console.log(`· downloading ${url}`);
  const res = await fetch(url, { redirect: 'follow' });
  if (!res.ok) throw new Error(`Download failed (${res.status}) for ${url}`);
  const bytes = Buffer.from(await res.arrayBuffer());
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.writeFileSync(dest, bytes);
  console.log(`  ${(bytes.length / 1024 / 1024).toFixed(1)} MB`);
}

function unzip(zip, dest) {
  fs.mkdirSync(dest, { recursive: true });
  if (process.platform === 'win32') {
    const safe = (p) => p.replace(/'/g, "''");
    run('powershell.exe', [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `Expand-Archive -LiteralPath '${safe(zip)}' -DestinationPath '${safe(dest)}' -Force`,
    ]);
  } else {
    run('unzip', ['-q', '-o', zip, '-d', dest]);
  }
}

async function ensureSdk() {
  const envRoots = [process.env.ANDROID_SDK_ROOT, process.env.ANDROID_HOME].filter(Boolean);
  for (const root of envRoots) {
    const found = findToolchain(root);
    if (found) return { root, ...found };
  }
  const local = findToolchain(LOCAL_SDK);
  if (local) return { root: LOCAL_SDK, ...local };

  if (process.platform !== 'win32') {
    throw new Error(
      'No Android SDK found. Set ANDROID_SDK_ROOT to a SDK with build-tools and a platform installed, then rerun npm run apk.'
    );
  }

  console.log('No Android SDK found — setting up a minimal one in .android-sdk/');
  const downloads = path.join(LOCAL_SDK, '.downloads');
  const btZip = path.join(downloads, 'build-tools.zip');
  const platformZip = path.join(downloads, 'platform.zip');
  if (!fs.existsSync(btZip)) await download(BUILD_TOOLS_ZIP, btZip);
  if (!fs.existsSync(platformZip)) await download(PLATFORM_ZIP, platformZip);

  console.log('· extracting SDK');
  if (!findToolchain(LOCAL_SDK)) {
    unzip(btZip, path.join(LOCAL_SDK, 'build-tools'));
    unzip(platformZip, path.join(LOCAL_SDK, 'platforms'));
  }

  const found = findToolchain(LOCAL_SDK);
  if (!found) throw new Error('SDK setup finished but build-tools/platform were not found');
  return { root: LOCAL_SDK, ...found };
}

function walk(dir, filter, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, filter, out);
    else if (filter(full)) out.push(full);
  }
  return out;
}

// Android 11+ refuses APKs whose resources.arsc is deflated, and every
// uncompressed entry must sit on a 4-byte boundary (zipalign). The JDK jar tool
// always compresses, so the archive is written here instead: resources.arsc is
// stored, everything else is deflated.
const STORED_ENTRIES = new Set(['resources.arsc']);

function writeZip(stage, out) {
  return new Promise((resolve, reject) => {
    const zip = new yazl.ZipFile();
    for (const file of walk(stage, () => true)) {
      const name = path.relative(stage, file).split(path.sep).join('/');
      zip.addFile(file, name, { compress: !STORED_ENTRIES.has(name) });
    }
    const stream = fs.createWriteStream(out);
    const fail = (err) => reject(err);
    zip.outputStream.on('error', fail);
    stream.on('error', fail);
    stream.on('close', resolve);
    zip.outputStream.pipe(stream);
    zip.end();
  });
}

// Reads each entry's compression method (0 = stored, 8 = deflated).
function zipMethods(apk) {
  return new Promise((resolve, reject) => {
    yauzl.open(apk, { lazyEntries: true }, (err, zip) => {
      if (err) {
        reject(err);
        return;
      }
      const methods = {};
      zip.on('entry', (entry) => {
        methods[entry.fileName] = entry.compressionMethod;
        zip.readEntry();
      });
      zip.on('end', () => resolve(methods));
      zip.on('error', reject);
      zip.readEntry();
    });
  });
}

function keystore() {
  if (fs.existsSync(KEYSTORE)) return KEYSTORE;
  console.log('· creating a local signing key');
  fs.mkdirSync(path.dirname(KEYSTORE), { recursive: true });
  run(jdkTool('keytool'), [
    '-genkeypair',
    '-noprompt',
    '-keystore',
    KEYSTORE,
    '-storepass',
    KS_PASS,
    '-keypass',
    KS_PASS,
    '-alias',
    'soundy',
    '-keyalg',
    'RSA',
    '-keysize',
    '2048',
    '-validity',
    '36500',
    '-dname',
    'CN=Soundy Mixer, OU=Soundy, O=Soundy, C=US',
  ]);
  return KEYSTORE;
}

async function main() {
  const sdk = await ensureSdk();
  console.log(`SDK: ${sdk.root}`);
  console.log(`build-tools: ${path.basename(sdk.buildTools)}`);

  fs.rmSync(BUILD, { recursive: true, force: true });
  const gen = path.join(BUILD, 'gen');
  const genJava = path.join(gen, 'java');
  const classes = path.join(gen, 'classes');
  const dex = path.join(gen, 'dex');
  const stage = path.join(gen, 'stage');
  for (const dir of [gen, genJava, classes, dex, stage]) fs.mkdirSync(dir, { recursive: true });

  const aapt2 = path.join(sdk.buildTools, tool('aapt2'));
  const zipalign = path.join(sdk.buildTools, tool('zipalign'));
  const d8Jar = path.join(sdk.buildTools, 'lib', 'd8.jar');
  const signerJar = path.join(sdk.buildTools, 'lib', 'apksigner.jar');
  const java = jdkTool('java');
  const jar = jdkTool('jar');

  if (!fs.existsSync(d8Jar) || !fs.existsSync(signerJar)) {
    throw new Error('build-tools is missing lib/d8.jar or lib/apksigner.jar');
  }

  console.log('· compiling resources');
  const resZip = path.join(gen, 'res.zip');
  run(aapt2, ['compile', '--dir', path.join(ANDROID, 'res'), '-o', resZip]);

  console.log('· linking manifest');
  const baseApk = path.join(gen, 'base.apk');
  run(aapt2, [
    'link',
    '-o',
    baseApk,
    '-I',
    sdk.androidJar,
    '--manifest',
    path.join(ANDROID, 'AndroidManifest.xml'),
    '-R',
    resZip,
    '--java',
    genJava,
    '--min-sdk-version',
    String(MIN_SDK),
    '--target-sdk-version',
    String(TARGET_SDK),
    '--version-code',
    String(VERSION_CODE),
    '--version-name',
    VERSION_NAME,
    '--auto-add-overlay',
  ]);

  console.log('· compiling Java');
  const sources = [
    ...walk(path.join(ANDROID, 'java'), (f) => f.endsWith('.java')),
    ...walk(genJava, (f) => f.endsWith('.java')),
  ];
  const sourceList = path.join(gen, 'sources.txt');
  fs.writeFileSync(
    sourceList,
    sources.map((s) => `"${s.replace(/\\/g, '\\\\')}"`).join('\r\n'),
    'utf8'
  );
  run(jdkTool('javac'), [
    '-encoding',
    'UTF-8',
    '-source',
    '1.8',
    '-target',
    '1.8',
    '-bootclasspath',
    sdk.androidJar,
    '-d',
    classes,
    `@${sourceList}`,
  ]);

  console.log('· dexing');
  const classFiles = walk(classes, (f) => f.endsWith('.class'));
  run(java, ['-cp', d8Jar, 'com.android.tools.r8.D8', '--release', '--lib', sdk.androidJar, '--min-api', String(MIN_API), '--output', dex, ...classFiles]);

  console.log('· packaging');
  run(jar, ['--extract', '--file', baseApk], { cwd: stage });
  fs.copyFileSync(path.join(dex, 'classes.dex'), path.join(stage, 'classes.dex'));
  const unaligned = path.join(gen, 'unaligned.apk');
  await writeZip(stage, unaligned);

  const aligned = path.join(gen, 'aligned.apk');
  run(zipalign, ['-f', '-p', '4', unaligned, aligned]);

  console.log('· signing');
  fs.mkdirSync(OUT_DIR, { recursive: true });
  run(java, [
    '-jar',
    signerJar,
    'sign',
    '--ks',
    keystore(),
    '--ks-key-alias',
    'soundy',
    '--ks-pass',
    `pass:${KS_PASS}`,
    '--key-pass',
    `pass:${KS_PASS}`,
    '--min-sdk-version',
    String(MIN_SDK),
    '--v1-signing-enabled',
    'true',
    '--v2-signing-enabled',
    'true',
    '--out',
    OUT_APK,
    aligned,
  ]);

  run(java, ['-jar', signerJar, 'verify', '--print-certs', OUT_APK]);

  const methods = await zipMethods(OUT_APK);
  if (methods['resources.arsc'] !== 0) {
    throw new Error('resources.arsc must be stored uncompressed for Android 11+ to install the APK');
  }
  if (methods['classes.dex'] == null || methods['AndroidManifest.xml'] == null) {
    throw new Error('APK is missing classes.dex or AndroidManifest.xml');
  }

  const size = fs.statSync(OUT_APK).size;
  console.log(`\nAPK ready: ${path.relative(ROOT, OUT_APK)} (${(size / 1024 / 1024).toFixed(2)} MB)`);
  console.log('Install it on the phone, or serve it from the laptop with npm start.');
}

main().catch((err) => {
  console.error(`\nAPK build failed: ${err.message}`);
  process.exit(1);
});
