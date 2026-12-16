# Soundy

A scene-based soundboard built for drama sound technicians. Every sound is decoded
into memory, so pads start on the same audio frame as the click — then your phone
becomes a live mixer that knows exactly what is playing.

> **Pure-Rust rewrite (`0.3.0`):** `rust/` contains the native Rust implementation
> (`soundyd` server, `soundy-desktop` egui/rodio app, `soundy-stress` harness, and
> `soundy-android` NativeActivity mixer — no HTML/WebView). The legacy Node/Electron/WebView app
> remains in place for reference. See [`rust/README.md`](rust/README.md).


![Soundy show control](docs/desktop.jpg)

## What it does

- **A scene list you build.** Create each scene yourself, name it, and tick the
  sounds it holds. Drag the order with the ↑ ↓ buttons — **Next** / **Prev** walks
  that order cue by cue. A sound can appear in more than one scene.
- **Instant playback.** The whole library is fetched and decoded into Web Audio
  buffers when Soundy starts. Firing a pad allocates nothing at show time;
  playback begins immediately, with sample-accurate start times and no spinner.
- **One-step scene packs.** Import a `.zip` and each top-level folder inside it
  becomes a scene, already filled with that folder's sounds. Audio at the root of
  the zip becomes a scene named after the zip, and importing into a scene that
  already exists adds the new sounds to it.
- **Phone mixer.** Scan the QR from **Pair phone**, and any phone on the same
  Wi-Fi opens a mixer that lists every live track with its position, scene and a
  fader of its own. Volume, mute and stop commands go back to the laptop over
  WebSockets.
- **Android app.** The same mixer in a tiny native wrapper. It finds the laptop
  on the Wi-Fi by itself (so a new IP is never a problem), remembers it, reopens
  the mixer on launch, reconnects itself and keeps the screen awake. Scan the APK
  QR in the pairing dialog, or download it from **Releases**, to install it.
- **Panic.** One key (Esc) fades every live sound out over 600 ms while leaving
  master volume intact.
- **Memory.** The selected scene and master volume are remembered on the laptop.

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
| `dist/Soundy-Setup-0.2.0.exe` | Installer. Adds a Start Menu shortcut and launches like any app. |
| `dist/Soundy-Portable-0.2.0.exe` | Single portable executable. No install. |
| `release/soundy-mixer.apk` | Android mixer app, also bundled into both Windows builds. |
| `dist/win-unpacked/` | The unpacked app, useful for testing without installing. |

For day-to-day development:

```bash
npm run server      # server + desktop UI at http://localhost:4400, no Electron
npm start           # full Electron app
```

The builds are unsigned, so Windows may show a SmartScreen prompt the first time.
Choose **More info → Run anyway**. The installer needs no admin rights.

Prebuilt apps are attached to every
[GitHub Release](https://github.com/vyasvihaanv-cyber/soundy/releases): the Windows
installer, the portable EXE and the Android APK, with SHA-256 sums.

### Phone app

```bash
npm run apk
```

The APK is written to `release/soundy-mixer.apk` and is served by the laptop at
`/soundy-mixer.apk`. In **Pair phone** there are two QR codes: one opens the browser
mixer, the other downloads the Android app. The app is also attached to every
[GitHub Release](https://github.com/vyasvihaanv-cyber/soundy/releases), which is the
easiest way to install it over HTTPS (no laptop needed). Android asks once for
permission to install apps from that browser; after that the APK installs like any
other app.

The app is a WebView shell, so it always runs the mixer from the laptop — update
the desktop and the phone is up to date. On launch it broadcasts a small probe on
UDP 4401–4410 and connects to whichever Soundy answers, showing **Looking for
Soundy on your Wi-Fi…** for a moment. If nothing answers, it tries the last address
it used. The error screen has **Try again**, **Find laptop on Wi-Fi** and
**Enter address**; the address shown in **Pair phone** can always be typed in.

The phone needs Android 7 or later (minSdk 24) and a WebView recent enough for the
mixer. If the app cannot reach the laptop, the laptop's firewall is the usual
cause: allow Soundy (or Node, when running from source) on private networks. Guest
Wi-Fi and networks that isolate clients block phone-to-laptop traffic even when
both devices show full signal.

Building the APK needs a JDK 17+ in `PATH`. On Windows, if no Android SDK is found,
the build downloads a minimal build-tools + platform into `.android-sdk/`
automatically. On other platforms set `ANDROID_SDK_ROOT` with build-tools and a
platform installed.

## Building scenes

Scenes are created by hand. Nothing is generated from library folders on a rescan.

1. Click **+ Scene**, give it a name (for example `Act 1`), then tick the sounds it
   holds. The picker lists the whole library with each sound's folder underneath.
   Filter the list if it is long. **Save scene** adds it to the end of the list.
2. Click a scene in the list to load its pads. Pads stay in library order.
3. Use the buttons that appear on a scene row:
   - **↑ ↓** move it earlier or later in the show order.
   - **✎** renames it or changes its sounds.
   - **✕** deletes the scene. The audio files stay in the library.
4. **Edit sounds** in the pads header edits the scene you are looking at. **All
   sounds** is a browse-everything view and is not part of the show order.

On a brand-new library with no scenes, the empty state offers **Use library
folders** — a one-click starting point that makes one scene per top-level folder.
It only ever runs when you press it, and you can reorder or delete the results.

A sound can belong to several scenes (an overture, a doorbell that recurs). The
library is watched, so adding or removing audio files updates the pads while
Soundy runs, but it never changes your scene list or its order.

## Importing scenes

- **Import .zip** in the scenes header, **Show → Import scene pack**, or drag a zip
  onto the window.
- Each top-level folder in the zip becomes a scene filled with that folder's
  sounds:

  ```text
  Packed Show.zip
    Opening/        -> scene "Opening"
      Door slam.wav
      Doorbell.mp3
    Finale/         -> scene "Finale"
      Curtain call.mp3
  ```

- If the zip wraps everything in one container folder, that wrapper is removed
  when it is named after the zip, has a generic name (`Audio`, `Scenes`, …), or
  holds several scene folders.
- Audio files at the root of the zip become one scene named after the zip.
- Folders with the same name as an existing scene add their sounds to it;
  same-named files are replaced. New scene names are appended to the end of the
  list, so drag them into place.
- Mac metadata (`__MACOSX`, dotfiles), hidden folders and non-audio files are
  skipped. Zip contents are staged first, so a bad archive never leaves the real
  library half-written.
- Imported scene names are cleaned up for Windows, and reserved names are made
  safe.

Supported: `.wav`, `.mp3`, `.ogg`, `.oga`, `.opus`, `.flac`, `.m4a`, `.aac`, `.webm`.
Anything Chromium can decode works; files that fail are marked `⚠` on their pad.

## Using it in a show

1. Build and order the scene list. Put each part of the show in its own scenes, or
   import a zip of folders and drag the scenes into order.
2. Click the first scene. Its pads fill the pads panel.
3. Open **Pair phone**. On the phone, open the installed app — it finds the laptop
   by itself. (Or scan the browser QR to use the mixer without installing anything.)
   Keep the phone on the same Wi-Fi as the laptop.
4. Fire pads as the scene runs. Press **Next** (or space) when the show moves on;
   **Prev** (or Backspace) goes back. The phone shows the current scene and what is
   coming next.
5. Watch the phone for live tracks and ride individual faders — no need to lean
   over the laptop.
6. **Esc** is panic: everything fades out.

| Key | Action |
| --- | --- |
| Space | Next scene |
| Backspace | Previous scene |
| Esc | Panic — fade everything out |
| F5 | Rescan the library |

## How instant playback works

On load the desktop fetches each library file and calls `decodeAudioData`, keeping
the PCM in memory. Playing a pad creates an `AudioBufferSourceNode → GainNode →
master` chain and calls `start(ctx.currentTime + 0.005)`. No media element, no
streaming, no seek. Per-track volume and fades are scheduled on the gain parameter,
so phone fader moves are smooth ramps rather than stepped updates.

The desktop renderer disables Chromium background throttling and the main process
holds a power-save blocker, so state broadcasts and audio keep running when the
window is not focused.

## Phone remote

- The embedded server listens on `0.0.0.0` (port 4400 by default, next free port if
  busy) and serves the mixer at `/mixer`. The Android app finds it through a UDP
  probe on 4401–4410 and receives the current URL back, so DHCP changes do not
  matter.
- Phones only need the same LAN. Nothing leaves the network and no cloud service is
  involved.
- The desktop is the audio source of truth. It broadcasts a state snapshot
  (master, live tracks with positions and scenes, current scene, next scene) at
  1 Hz and whenever something changes. The server caches the latest snapshot for
  late-joining phones.
- Mixer commands are `gain`, `mute`, `stop` and `master`, relayed to the desktop.
- If the laptop drops off, the phone shows **WAITING FOR LAPTOP** and reconnects
  automatically when it returns.

If a phone cannot connect, allow Node/Electron through the Windows firewall for
private networks, or check that both devices are on the same subnet (guest Wi-Fi
often blocks peer-to-peer traffic). The browser mixer is the quickest way to prove
the laptop side works: if it opens on the phone, the app's **Try again** should too.

## Where things live

- `library/` — audio files (dev runs; ignored by git). Subfolders are still useful
  for keeping files tidy: the sound picker shows each file's folder, and **Use
  library folders** can build scenes from them once.
- `library/.soundy/scenes.json` — the ordered scene list. It lives next to the
  audio, so copying the library folder carries the scenes with it.
- Packaged builds use `Music/Soundy` as the library when no `SOUNDY_LIBRARY` is set.
- The selected scene and master volume are stored in the desktop's local storage.
- `release/soundy-mixer.apk` — built APK, served to phones and bundled in EXEs.

## Project layout

```text
electron/   Electron main process: embedded server, window, menus, power blocker
server/     Express + ws server: scan/watch, scenes, zip import, pairing, discovery
desktop/    Technician UI: scene list, pads, now-playing rail, Web Audio engine
mixer/      Phone mixer: custom touch faders, live track cards, wake lock
android/    Android WebView shell (manifest, activity, resources)
scripts/    Icon generation and the Gradle-free APK builder
build/      Generated app icons (electron-builder resources)
```

REST: `/api/library`, `/api/scenes` (PUT the ordered list), `/api/audio/:id` (with
Range support), `/api/import` (POST zip), `/api/pairing` (both QRs), `/api/info`,
`/api/reveal`, `/soundy-mixer.apk`.
WebSocket: `/ws?role=desktop` and `/ws?role=mixer`.
UDP discovery: `4401`–`4410` (the app probes, the laptop answers with its mixer URL).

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
install over an existing copy. An APK built on a different machine has a different
key, so Android may refuse the update with **App not installed**; uninstall the old
Soundy Mixer once, then install the new one.

## Continuous builds

`.github/workflows/build.yml` can build the Windows installer, portable EXE and APK
on GitHub's Windows runners. Trigger it manually or push a `v*` tag; the artifacts
are attached to the workflow run.

## Roadmap ideas

- Output device picker (route to a USB interface via `setSinkId`)
- Duplicate a scene as a starting point for the next one
- Scene crossfades and per-scene default gains
- Phone scene jumping or remote Next
- Waveform scrubbing and trim points

## License

MIT
