# Handoff: pure-Rust rewrite of Soundy + stress test

## Status (2026-12-15)

- No rewrite code has been written yet. The repository is clean at `main` == `origin/main` (`9b0036b`).
- This folder earlier contained only an empty Git repo; it was populated by importing the existing
  GitHub repo `vyasvihaanv-cyber/soundy`. `origin` is set to
  `https://github.com/vyasvihaanv-cyber/soundy.git` (HTTPS).
- `gh` CLI v2.107.0 is installed at `/usr/local/bin/gh`; logged in as `vyasvihaanv-cyber`.
  `gh auth setup-git` has configured Git's HTTPS credential helper. `git push` works.

## User's decisions (do not re-litigate)

1. Rewrite the app in **Rust**.
2. **No HTML** anywhere — including Android. Native Rust Android (no WebView, no Java UI).
3. Android deliverable is **source only** (NDK/SDK/Java are not installed here); no APK build.
4. After the rewrite, **stress test it**.
5. Scope is the "entire app" functionally: library/scenes/zip import/audio playback/remote control,
   desktop client, Android client.

## Environment / known blocker

- Toolchains: Node 24, npm 11, Python 3.12. Rust installed via apt: `rustc 1.75.0`, `cargo 1.75.0`.
- No Android SDK, NDK, or Java installed. No system keyring (gh token stored in plain text at
  `/root/.oc-opencode2/config/gh/hosts.yml`).
- Memory is limited (~5.5 GB total, ~1.7 GB available). Avoid many parallel compiles/watchers.
- **Blocker:** with Cargo 1.75, `cargo fetch` fails on `zeroize_derive 1.5.0`, whose manifest uses
  the unstable `edition2024` feature. Fix before starting the rewrite, either:
  - install a current stable toolchain with rustup (`rustup` itself may need installing), or
  - pin older crate versions in `Cargo.lock` (e.g. `cargo update -p zeroize_derive --precise 1.4.2`
    using a newer Cargo, then commit the lockfile).
- Crates.io itself is reachable; the failure was manifest parsing, not network.

## What the existing app does (preserve this behavior)

Full architectural map was produced earlier; key points:

- `server/` (Node/Express): REST API + WebSocket hub + zip import + library watcher.
  - `GET /api/info`, `GET /api/library`, `PUT /api/scenes`, `GET /api/audio/:id`,
    `GET /api/pairing`, `POST /api/reveal`, `POST /api/import?name=...` (raw zip body),
    static `/mixer` and `/` (HTML frontends), WS `/ws?role=desktop|mixer`.
  - Track ID = first 12 hex chars of SHA-1 of the relative path; supported extensions:
    wav/wave/mp3/ogg/oga/opus/flac/m4a/aac/webm. Recursive scan, ignore dotfiles, depth 10.
  - Scenes persist to `<library>/.soundy/scenes.json`:
    `{ "version":1, "scenes":[{"id":"...","name":"...","tracks":["<12-hex-id>", ...]}] }`.
    Names trimmed/collapsed, <=60 chars, case-insensitive dedupe; IDs regex `[a-z0-9]{6,32}`.
  - Import: 1 GB max, raw zip streamed to temp, staging dir `.import-*` inside library, safe path
    checks (`..`, absolute, drive letters), folder names map to scenes, same-named scenes merge by
    appending missing track IDs, then rescan + broadcast WS `library`/`scenes` events.
  - WS: desktop sends throttled state snapshots `{master, tracks:[...], scene, nextScene, ...}`;
    mixer sends commands `gain|mute|stop|master`; server relays to all clients.
- `desktop/`: Web Audio engine (decode to memory, per-instance gain/mute/fade, overlap, panic).
  Scenes are manually ordered; pads play/stop tracks; phone pairing via QR.
- `mixer/`: phone UI with faders/mute/stop/master, WS-driven.
- `electron/`: native shell, embedded server, power-save blocker.
- `android/`: Java WebView shell to `/mixer` (this is what must become native Rust).
- No tests exist in the original app.

Full source remains in the repo: `server/`, `desktop/`, `mixer/`, `electron/`, `android/`, `scripts/`,
`README.md`, `.github/workflows/build.yml`. README documents all workflows and build commands.

## Proposed Rust workspace (for the next agent)

```
rust/
  Cargo.toml                 # workspace
  soundy-core/               # library scan, scenes, zip import, protocol types (serde)
  soundyd/                   # tokio + axum server: REST + WS + audio streaming + watcher
  soundy-desktop/            # native client (ratatui/crossterm TUI + rodio audio, or egui)
  soundy-android/            # android-activity based native Rust app, source only
  soundy-stress/             # load/stress harness
```

Suggested crates (pin to versions compatible with the toolchain actually installed):
`tokio`, `axum 0.7` (ws feature), `serde`, `serde_json`, `sha1`, `zip 2`, `notify 6`,
`clap 4`, `tracing`/`tracing-subscriber`, `reqwest` (rustls), `futures-util`, `rand`,
`rodio`, `ratatui`/`crossterm` (or `egui`/`eframe` if a GUI is required).

Aim to keep the HTTP/WS API wire-compatible with the old app where practical — it makes the stress
harness and any future non-Rust clients straightforward.

## Stress test requirements

Build a `soundy-stress` binary that, against a running `soundyd`:
- opens many concurrent WS clients (e.g. 50–200) and sends command floods;
- hammers `GET /api/library`, `PUT /api/scenes`, `GET /api/audio/:id` (including Range requests),
  and concurrent `POST /api/import` (expect 409 for the import lock);
- creates a synthetic library with many tracks/scenes and a generated zip;
- records throughput, p50/p95/p99 latency, error counts, and checks for deadlocks/leaks;
- include unit tests for scene normalization, track IDs, path sanitization, and zip import merging.

## First commands for the next agent

```bash
cd /root/projects/Soundy
git status -sb                     # should be clean on main
rustc --version; cargo --version
# fix the edition2024/zeroize_derive issue first, then scaffold rust/ and build incrementally
```

Do not delete or overwrite the legacy app directories until the Rust rewrite is verified.
