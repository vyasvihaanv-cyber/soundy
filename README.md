# Soundy

A soundboard built for drama sound technicians: instant playback, a theatre-style
cue list, and a phone mixer remote that sees and controls every sound that is playing.

## Planned features

- **Instant playback** — files are decoded into memory when the library loads, so a
  cue starts on the same audio frame as the keypress.
- **Pads** — trigger any file from the library immediately, many at once.
- **Cue list** — ordered theatre cues with GO (space bar), fades, loops and notes.
- **Phone mixer** — open `http://<laptop-ip>:PORT/mixer` on any phone on the same
  Wi-Fi; it lists live tracks, shows position, and gives each track its own fader,
  mute and stop.
- **Panic** — one key fades everything out.
- **Show persistence** — cue lists are saved and survive restarts.

## Running

```bash
npm install
npm start
```

Audio files go in the `library/` folder (wav, mp3, ogg, flac, m4a).
Click **Pair phone** in the app for a QR code that opens the mixer.

## Layout

```
electron/   Electron main process (starts the embedded server, opens the window)
server/     HTTP + WebSocket server, library scanning, file streaming
desktop/    Technician UI (pads, cue list, transport)
mixer/      Phone mixer UI
library/    Drop audio files here
data/       Show data (cue lists) — created at runtime
```
