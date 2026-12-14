# Soundy

A soundboard built for drama sound technicians. Every sound is decoded into memory,
so cues start on the same audio frame as the keypress — then your phone becomes a
live mixer that knows exactly what is playing.

![Soundy show control](docs/desktop.jpg)

## What it does

- **Instant playback.** The whole library is fetched and decoded into Web Audio
  buffers when Soundy starts. Firing a cue allocates nothing at show time; playback
  begins immediately, with sample-accurate start times and no loading spinner.
- **Pads and soundboards.** Every file in the library becomes a pad. Subfolders
  become soundboards, and a `.zip` of audio can be imported in one step — each zip
  becomes its own board. The board picker and filter keep large libraries usable.
- **Cue list.** Ordered, persistent theatre cues with label, notes, fades, loop and
  per-cue volume. **GO** (space bar) fires the next cue and advances; **Back**
  re-arms. Cues survive restarts, including the next-cue position.
- **Phone mixer.** Scan the QR from **Pair phone**, and any phone on the same
  Wi-Fi opens a mixer that lists every live track with its position and a fader of
  its own. Volume, mute and stop commands go back to the laptop over WebSockets.
- **Android app.** The same mixer in a tiny native wrapper that remembers the
  laptop address, reopens the mixer on launch, reconnects itself and keeps the
  screen awake. Scan the APK QR in the pairing dialog to install it directly.
- **Panic.** One key (Esc) fades every live sound out over 600 ms while leaving
  master volume intact.
- **Show persistence.** Cue lists save to disk on every change.

![Phone mixer](docs/mixer.jpg)

## Install and launch

The easiest path is a packaged build:

```bash
npm install
npm run dist        # builds the phone APK, then the Windows app
```

Outputs:

| File | What it is |
| --- | --- |
| `dist/Soundy-Setup-0.1.0.exe` | Installer. Adds a Start Menu shortcut and launches like any app. |
| `dist/Soundy-Portable-0.1.0.exe` | Single portable executable. No install. |
| `release/soundy-mixer.apk` | Android mixer app, also bundled into both Windows builds. |
| `dist/win-unpacked/` | The unpacked app, useful for testing without installing. |

For day-to-day development:

```bash
npm run server      # server + desktop UI at http://localhost:4400, no Electron
npm start           # full Electron app
```

The builds are unsigned, so Windows may show a SmartScreen prompt the first time.
Choose **More info → Run anyway**. The installer needs no admin rights.

### Phone app

```bash
npm run apk
```

The APK is written to `release/soundy-mixer.apk` and is served by the laptop at
`/soundy-mixer.apk`. In **Pair phone** there are two QR codes: one opens the browser
mixer, the other downloads the Android app. Android asks once for permission to
install apps from that browser; after that the APK installs like any other app.
The app is a WebView shell, so it always runs the mixer from the laptop — update
the desktop and the phone is up to date.

Building the APK needs a JDK 17+ in `PATH`. On Windows, if no Android SDK is found,
the build downloads a minimal build-tools + platform into `.android-sdk/`
automatically. On other platforms set `ANDROID_SDK_ROOT` with build-tools and a
platform installed.

## Importing soundboards

- **Import .zip** in the pads header, **Show → Import soundboard**, or drag a zip
  onto the window.
- Every zip becomes a board named after the file. A single wrapper folder inside
  the zip (`Act 1/...`) is stripped, so files land directly on the board.
- Mac metadata (`__MACOSX`, dotfiles) and non-audio files are skipped.
- Zip contents are extracted to a staging folder first; a bad zip never leaves the
  real library half-written.
- Loose folders dropped straight into the library folder also become boards. Files
  at the top level appear as **Library**.
- Files added, removed or changed while Soundy runs are picked up automatically.
  **F5** forces a rescan.

Supported: `.wav`, `.mp3`, `.ogg`, `.oga`, `.opus`, `.flac`, `.m4a`, `.aac`, `.webm`.
Anything Chromium can decode works; files that fail are marked `⚠` on their pad.

## Using it in a show

1. Put all show audio in `library/`, ideally one subfolder or zip per scene.
2. Build the cue list with **+ Add cue**: pick a sound, a label (`Q1`, `LX 12`, …),
   optional fades, loop and volume.
3. Open **Pair phone** and scan either QR code. Keep the phone on the same Wi-Fi as
   the laptop.
4. Hit **GO** (or space) as the show runs. Watch the phone for live tracks and ride
   individual faders — no need to lean over the laptop.
5. **Esc** is panic: everything fades out.

| Key | Action |
| --- | --- |
| Space | GO — fire next cue |
| Backspace | Back — re-arm previous cue |
| Esc | Panic — fade everything out |
| F5 | Rescan the library |

## How instant playback works

On load the desktop fetches each library file and calls `decodeAudioData`, keeping
the PCM in memory. Playing a cue creates an `AudioBufferSourceNode → GainNode →
master` chain and calls `start(ctx.currentTime + 0.005)`. No media element, no
streaming, no seek. Fades and per-track volume are scheduled on the gain parameter,
so phone fader moves are smooth ramps rather than stepped updates.

The desktop renderer disables Chromium background throttling and the main process
holds a power-save blocker, so state broadcasts and audio keep running when the
window is not focused.

## Phone remote

- The embedded server listens on `0.0.0.0` (port 4400 by default, next free port if
  busy) and serves the mixer at `/mixer`.
- Phones only need the same LAN. Nothing leaves the network and no cloud service is
  involved.
- The desktop is the audio source of truth. It broadcasts a state snapshot
  (master, live tracks with positions, next cue) at 1 Hz and whenever something
  changes. The server caches the latest snapshot for late-joining phones.
- Mixer commands are `gain`, `mute`, `stop` and `master`, relayed to the desktop.
- If the laptop drops off, the phone shows **WAITING FOR LAPTOP** and reconnects
  automatically when it returns.

If a phone cannot connect, allow Node/Electron through the Windows firewall for
private networks, or check that both devices are on the same subnet (guest Wi-Fi
often blocks peer-to-peer traffic).

## Where things live

- `library/` — audio files (dev runs; ignored by git). Subfolders are boards.
- Show data — cue list and position, saved as `show.json`:
  - dev: `./data/show.json`
  - app: `%APPDATA%/Soundy/data/show.json` (menu **File → Open show folder**)
- Package builds use `Music/Soundy` as the library when no `SOUNDY_LIBRARY` is set.
- `release/soundy-mixer.apk` — built APK, served to phones and bundled in EXEs.

## Project layout

```
electron/   Electron main process: embedded server, window, menus, power blocker
server/     Express + ws server: library scan/watch, zip import, audio, show store
desktop/    Technician UI: pads, cue list, now-playing rail, Web Audio engine
mixer/      Phone mixer: custom touch faders, live track cards, wake lock
android/    Android WebView shell (manifest, activity, resources)
scripts/    Icon generation and the Gradle-free APK builder
build/      Generated app icons (electron-builder resources)
```

REST: `/api/library`, `/api/audio/:id` (with Range support), `/api/show` (GET/PUT),
`/api/import` (POST zip), `/api/pairing` (both QRs), `/api/info`, `/api/reveal`,
`/soundy-mixer.apk`.
WebSocket: `/ws?role=desktop` and `/ws?role=mixer`.

## Development scripts

| Command | Result |
| --- | --- |
| `npm start` | Electron app from source |
| `npm run server` | Express server + UI in a browser |
| `npm run apk` | Signed debug APK in `release/` |
| `npm run dist` | APK + installer + portable EXE |
| `npm run dist:portable` | APK + portable EXE only |
| `npm run dist:installer` | APK + installer only |
| `npm run icons` | Regenerate app and Android launcher icons |

The APK is signed with a local debug key created at
`.android-sdk/debug.keystore`. Keep that file if you want to ship updates that
install over an existing copy.

## Continuous builds

`.github/workflows/build.yml` can build the Windows installer, portable EXE and APK
on GitHub's Windows runners. Trigger it manually or push a `v*` tag; the artifacts
are attached to the workflow run.

## Roadmap ideas

- Output device picker (route to a USB interface via `setSinkId`)
- Crossfades and multi-point fades
- Cue groups / act tabs and printable cue sheets
- Remote GO with a hold-to-confirm gesture
- Waveform scrubbing and trim points

## License

MIT
