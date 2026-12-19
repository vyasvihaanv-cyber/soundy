'use strict';

// Builds and signs the pure-Rust NativeActivity APK (`release/soundy-mixer.apk`)
// with no Java, no Gradle, and no HTML/WebView.
//
//   node rust/soundy-android/build-apk.js

const fs = require('fs');
const path = require('path');
const { spawnSync } = require('child_process');
const yazl = require('yazl');
const yauzl = require('yauzl');

const CRATE_DIR = __dirname;
const ROOT = path.resolve(CRATE_DIR, '..', '..');
const MANIFEST = path.join(CRATE_DIR, 'android', 'app', 'src', 'main', 'AndroidManifest.xml');
const RES_DIR = path.join(CRATE_DIR, 'android', 'app', 'src', 'main', 'res');
const LOCAL_SDK = path.join(ROOT, '.android-sdk');
const BUILD = path.join(ROOT, '.android-build', 'rust-apk');
const OUT_DIR = path.join(ROOT, 'release');
const OUT_APK = path.join(OUT_DIR, 'soundy-mixer.apk');
const KEYSTORE = path.join(LOCAL_SDK, 'debug.keystore');
const KS_PASS = 'soundy-local';

const MIN_SDK = 24;
const TARGET_SDK = 34;
const VERSION_CODE = 17;
const VERSION_NAME = '0.7.3';

const ABIS = [
  { target: 'aarch64-linux-android', abi: 'arm64-v8a', clang: 'aarch64-linux-android24-clang' },
  { target: 'armv7-linux-androideabi', abi: 'armeabi-v7a', clang: 'armv7a-linux-androideabi24-clang' },
];

function tool(base) {
  return process.platform === 'win32' ? `${base}.exe` : base;
}

function scriptTool(base) {
  return process.platform === 'win32' ? `${base}.cmd` : base;
}

function run(file, args, options = {}) {
  const result = spawnSync(file, args, {
    cwd: options.cwd || ROOT,
    env: options.env || process.env,
    stdio: options.quiet ? 'pipe' : 'inherit',
    encoding: 'utf8',
    shell: process.platform === 'win32' && /\.(cmd|bat)$/i.test(file),
    windowsHide: true,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    const detail = options.quiet ? `\n${result.stderr || result.stdout || ''}` : '';
    throw new Error(`${path.basename(file)} failed with exit code ${result.status}${detail}`);
  }
  return result;
}

function jdkTool(name) {
  const candidates = [
    process.env.JAVA_HOME && path.join(process.env.JAVA_HOME, 'bin', tool(name)),
    'C:\\Program Files\\Eclipse Adoptium\\jdk-17.0.21.10002-hotspot\\bin\\' + tool(name),
    tool(name),
  ].filter(Boolean);
  return candidates.find((p) => fs.existsSync(p)) || tool(name);
}

function versionScore(name) {
  const match = name.match(/(\d+)(?:\.(\d+))?/);
  return match ? Number(match[1]) * 1000 + Number(match[2] || 0) : 0;
}

function findSdk() {
  const roots = [process.env.ANDROID_SDK_ROOT, process.env.ANDROID_HOME, LOCAL_SDK].filter(Boolean);
  for (const root of roots) {
    const btRoot = path.join(root, 'build-tools');
    const platRoot = path.join(root, 'platforms');
    if (!fs.existsSync(btRoot) || !fs.existsSync(platRoot)) continue;
    const buildTools = fs
      .readdirSync(btRoot)
      .filter((v) => fs.existsSync(path.join(btRoot, v, tool('aapt2'))) && fs.existsSync(path.join(btRoot, v, tool('zipalign'))))
      .sort((a, b) => versionScore(b) - versionScore(a))
      .map((v) => path.join(btRoot, v))[0];
    const platform = fs
      .readdirSync(platRoot)
      .filter((v) => fs.existsSync(path.join(platRoot, v, 'android.jar')))
      .sort((a, b) => versionScore(b) - versionScore(a))
      .map((v) => path.join(platRoot, v))[0];
    if (buildTools && platform) {
      return { root, buildTools, androidJar: path.join(platform, 'android.jar') };
    }
  }
  throw new Error('Android SDK with build-tools and platforms not found (checked ANDROID_SDK_ROOT, ANDROID_HOME, .android-sdk).');
}

function findNdk(sdkRoot) {
  const explicit = [process.env.ANDROID_NDK_HOME, process.env.ANDROID_NDK_ROOT].filter(Boolean);
  for (const dir of explicit) {
    if (fs.existsSync(dir)) return dir;
  }
  const ndkRoot = path.join(sdkRoot, 'ndk');
  if (fs.existsSync(ndkRoot)) {
    const picked = fs
      .readdirSync(ndkRoot)
      .sort((a, b) => versionScore(b) - versionScore(a))
      .map((v) => path.join(ndkRoot, v))
      .find((p) => fs.existsSync(path.join(p, 'toolchains', 'llvm', 'prebuilt')));
    if (picked) return picked;
  }
  throw new Error('Android NDK not found (checked ANDROID_NDK_HOME, ANDROID_NDK_ROOT, .android-sdk/ndk).');
}

function llvmBin(ndkDir) {
  const prebuilt = path.join(ndkDir, 'toolchains', 'llvm', 'prebuilt');
  const host = fs.readdirSync(prebuilt)[0];
  return path.join(prebuilt, host, 'bin');
}

function keystore() {
  if (fs.existsSync(KEYSTORE)) return KEYSTORE;
  fs.mkdirSync(path.dirname(KEYSTORE), { recursive: true });
  run(jdkTool('keytool'), [
    '-genkeypair',
    '-noprompt',
    '-keystore', KEYSTORE,
    '-storepass', KS_PASS,
    '-keypass', KS_PASS,
    '-alias', 'soundy',
    '-keyalg', 'RSA',
    '-keysize', '2048',
    '-validity', '36500',
    '-dname', 'CN=Soundy Mixer, OU=Soundy, O=Soundy, C=US',
  ]);
  return KEYSTORE;
}

function walk(dir, out = []) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) walk(full, out);
    else out.push(full);
  }
  return out;
}

function writeZip(stage, out) {
  return new Promise((resolve, reject) => {
    const zip = new yazl.ZipFile();
    for (const file of walk(stage)) {
      const name = path.relative(stage, file).split(path.sep).join('/');
      zip.addFile(file, name, { compress: name !== 'resources.arsc' });
    }
    const stream = fs.createWriteStream(out);
    zip.outputStream.on('error', reject);
    stream.on('error', reject);
    stream.on('close', resolve);
    zip.outputStream.pipe(stream);
    zip.end();
  });
}

function zipEntries(apk) {
  return new Promise((resolve, reject) => {
    yauzl.open(apk, { lazyEntries: true }, (err, zip) => {
      if (err) return reject(err);
      const entries = {};
      zip.on('entry', (entry) => {
        entries[entry.fileName] = entry.compressionMethod;
        zip.readEntry();
      });
      zip.on('end', () => resolve(entries));
      zip.on('error', reject);
      zip.readEntry();
    });
  });
}

async function main() {
  const sdk = findSdk();
  const ndk = findNdk(sdk.root);
  const bin = llvmBin(ndk);
  console.log(`SDK: ${sdk.root}`);
  console.log(`NDK: ${ndk}`);

  const env = { ...process.env };
  const cargoBin = path.join(process.env.USERPROFILE || process.env.HOME || '', '.cargo', 'bin');
  if (cargoBin && fs.existsSync(cargoBin)) {
    env.PATH = `${cargoBin}${path.delimiter}${env.PATH || ''}`;
  }
  const ar = path.join(bin, tool('llvm-ar'));
  for (const { target, clang } of ABIS) {
    const upper = target.toUpperCase().replace(/-/g, '_');
    const under = target.replace(/-/g, '_');
    const cc = path.join(bin, scriptTool(clang));
    if (!fs.existsSync(cc)) throw new Error(`Missing NDK compiler ${cc}`);
    env[`CARGO_TARGET_${upper}_LINKER`] = cc;
    env[`CC_${under}`] = cc;
    env[`AR_${under}`] = ar;
  }

  for (const { target } of ABIS) {
    console.log(`· building soundy-android (${target}, release)`);
    run(tool('cargo'), ['build', '--release', '--target', target], { cwd: CRATE_DIR, env });
  }

  fs.rmSync(BUILD, { recursive: true, force: true });
  const stage = path.join(BUILD, 'stage');
  fs.mkdirSync(stage, { recursive: true });

  const aapt2 = path.join(sdk.buildTools, tool('aapt2'));
  const zipalign = path.join(sdk.buildTools, tool('zipalign'));
  const signerJar = path.join(sdk.buildTools, 'lib', 'apksigner.jar');
  const java = jdkTool('java');
  const jar = jdkTool('jar');

  console.log('· compiling resources');
  const resZip = path.join(BUILD, 'res.zip');
  run(aapt2, ['compile', '--dir', RES_DIR, '-o', resZip]);

  console.log('· linking manifest');
  const baseApk = path.join(BUILD, 'base.apk');
  run(aapt2, [
    'link',
    '-o', baseApk,
    '-I', sdk.androidJar,
    '--manifest', MANIFEST,
    '-R', resZip,
    '--min-sdk-version', String(MIN_SDK),
    '--target-sdk-version', String(TARGET_SDK),
    '--version-code', String(VERSION_CODE),
    '--version-name', VERSION_NAME,
    '--auto-add-overlay',
  ]);

  console.log('· packaging NativeActivity APK');
  run(jar, ['--extract', '--file', baseApk], { cwd: stage });
  for (const { target, abi } of ABIS) {
    const src = path.join(CRATE_DIR, 'target', target, 'release', 'libsoundy_android.so');
    if (!fs.existsSync(src)) throw new Error(`Missing built library: ${src}`);
    const dstDir = path.join(stage, 'lib', abi);
    fs.mkdirSync(dstDir, { recursive: true });
    fs.copyFileSync(src, path.join(dstDir, 'libsoundy_android.so'));
  }

  const unaligned = path.join(BUILD, 'unaligned.apk');
  await writeZip(stage, unaligned);
  const aligned = path.join(BUILD, 'aligned.apk');
  run(zipalign, ['-f', '-p', '4', unaligned, aligned]);

  console.log('· signing APK');
  fs.mkdirSync(OUT_DIR, { recursive: true });
  run(java, [
    '-jar', signerJar,
    'sign',
    '--ks', keystore(),
    '--ks-key-alias', 'soundy',
    '--ks-pass', `pass:${KS_PASS}`,
    '--key-pass', `pass:${KS_PASS}`,
    '--min-sdk-version', String(MIN_SDK),
    '--v1-signing-enabled', 'true',
    '--v2-signing-enabled', 'true',
    '--out', OUT_APK,
    aligned,
  ]);
  run(java, ['-jar', signerJar, 'verify', '--print-certs', OUT_APK]);

  const entries = await zipEntries(OUT_APK);
  if (entries['resources.arsc'] !== 0) {
    throw new Error('resources.arsc must be stored uncompressed for Android 11+');
  }
  if (entries['AndroidManifest.xml'] == null) {
    throw new Error('APK is missing AndroidManifest.xml');
  }
  for (const { abi } of ABIS) {
    if (entries[`lib/${abi}/libsoundy_android.so`] == null) {
      throw new Error(`APK is missing lib/${abi}/libsoundy_android.so`);
    }
  }
  if (entries['classes.dex'] != null) {
    throw new Error('Pure-Rust APK must not contain classes.dex');
  }

  const size = fs.statSync(OUT_APK).size;
  console.log(`\nPure-Rust APK ready: ${path.relative(ROOT, OUT_APK)} (${(size / 1024 / 1024).toFixed(2)} MB)`);
}

main().catch((err) => {
  console.error(`\nAPK build failed: ${err.message}`);
  process.exit(1);
});
