# Soundy

A soundboard built for drama sound technicians. Every sound is decoded into memory,
so cues start on the same audio frame as the keypress — then your phone becomes a
live mixer that knows exactly what is playing.

![Soundy show control](docs/desktop.jpg)

## What it does

- **Instant playback.** The whole library is fetched and decoded into Web Audio
  buffers when Soundy starts. Firing a cue allocates nothing at show time; playback
  begins immediately, with sample-accurate start times and no loading spinner.
- **Pads.** Every file in the library becomes a pad. Click to play, click again to
  stop. Many sounds can run at once; each keeps its own fader.
- **Cue list.** Ordered, persistent theatre cues with label, notes, fades, loop and
  per-cue volume. **GO** (space bar) fires the next cue and advances; **Back**
  re-arms. Cues survive restarts, including the next-cue position.
- **Phone mixer.** Scan the QR code from **Pair phone**, and any phone on the same
  Wi-Fi opens a mixer that lists every live track with its position and a fader of
  its own. Volume, mute and stop commands go back to the laptop over WebSockets.
- **Panic.** One key (Esc) fades every live sound out over 600 ms while leaving
  master volume intact.
- **Show persistence.** Cue lists save to disk on every change.

![Phone mixer](docs/mixer.jpg)

## Quick start

```bash
npm install
npm start
```

Drop audio files into the `library/` folder (subfolders are fine) or use
**Show → Open library folder**. Files added or removed while Soundy is running are
picked up automatically.

Supported: `.wav`, `.mp3`, `.ogg`, `.oga`, `.opus`, `.flac`, `.m4a`, `.aac`, `.webm`.
Anything Chromium can decode works; files that fail to decode are marked `⚠` on
their pad.

## Using it in a show

1. Put all show audio in `library/`, ideally with folders per scene or act.
2. Build the cue list with **+ Add cue**: pick a sound, a label (`Q1`, `LX 12`, …),
   optional fades, loop and volume.
3. Open **Pair phone** and scan the QR code on the phone you will hold. Keep the
   phone on the same Wi-Fi as the laptop.
4. Hit **GO** (or space) as the show runs. Watch the phone for live tracks and ride
   individual faders — no need to lean over the laptop.
5. **Esc** is panic: everything fades out.

| Key | Action |
| --- | --- |
| Space | GO — fire next cue |
| Backspace | Back — re-arm previous cue |
| Esc | Panic — fade everything out |

## How instant playback works

On load the desktop fetches each library file and calls `decodeAudioData`, keeping
the PCM in memory. Playing a cue creates a `AudioBufferSourceNode → GainNode →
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

- `library/` — audio files (dev runs; ignored by git).
- Show data — cue list and position, saved as `show.json`:
  - dev: `./data/show.json`
  - app: `%APPDATA%/Soundy/data/show.json` (menu **File → Open show folder**)
- Packaged builds keep the library in `Music/Soundy`.

## Development

```bash
npm run server   # server + desktop UI at http://localhost:4400, no Electron
npm start        # full Electron app
```

```
electron/   Electron main process: embedded server, window, menus, power blocker
server/     Express + ws server: library scan/watch, audio streaming, show store
desktop/    Technician UI: pads, cue list, now-playing rail, Web Audio engine
mixer/      Phone mixer: custom touch faders, live track cards, wake lock
```

REST: `/api/library`, `/api/audio/:id` (with Range support), `/api/show` (GET/PUT),
`/api/pairing` (QR data URL), `/api/info`, `/api/reveal`.
WebSocket: `/ws?role=desktop` and `/ws?role=mixer`.

## Roadmap ideas

- Output device picker (route to a USB interface via `setSinkId`)
- Crossfades and multi-point fades
- Cue groups / act tabs and printable cue sheets
- Remote GO with a hold-to-confirm gesture
- Waveform scrubbing and trim points

## License

MIT
