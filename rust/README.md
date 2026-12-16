# Soundy (Rust rewrite)

This workspace is the pure-Rust rewrite of Soundy (no HTML/WebView). The legacy
Node/Electron/Android WebView app remains in the repository root until the Rust
rewrite is fully verified.

## Workspace crates

- `soundy-core` — library scan, scene store, zip import, protocol types, discovery helpers.
- `soundyd` — Axum/Tokio server (REST + WebSocket + audio Range serving + UDP discovery).
- `soundy-desktop` — native egui desktop soundboard (embeds `soundyd` by default) + rodio playback.
- `soundy-stress` — load/stress harness (REST/WS/import conflict scenarios, latency report).
- `soundy-android` — native Android mixer (NativeActivity + egui, no HTML/Java; excluded from workspace).

## Build / test

Run commands from `rust/` (this directory contains the workspace `Cargo.toml`).

Windows (MinGW toolchain on PATH as used in this environment):

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\Users\vihaa_e\AppData\Local\Microsoft\WinGet\Packages\BrechtSanders.WinLibs.POSIX.UCRT_Microsoft.Winget.Source_8wekyb3d8bbwe\mingw64\bin;$env:Path"
cargo test --workspace
```

## Run

Server only:

```powershell
cargo run -p soundyd -- --library ../library --port 4400
```

Desktop (embeds server):

```powershell
cargo run -p soundy-desktop -- --library ../library
```

Desktop against an existing server:

```powershell
cargo run -p soundy-desktop -- --server http://127.0.0.1:4400
```

Headless desktop smoke (no window; starts embedded server, syncs, decodes, exercises playback/state/pairing):

```powershell
cargo run -p soundy-desktop -- --library <dir-with-audio> --port 0 --no-discovery --headless
```

## Stress test

Quick:

```powershell
cargo run -p soundy-stress -- --quick --report stress-report.json
```

Full:

```powershell
cargo run -p soundy-stress -- --report stress-report.json
```

Useful modes:

```powershell
# Spawn the real soundyd binary
cargo run -p soundy-stress -- --quick --spawn target/debug/soundyd.exe

# Run against an already-running server (import scenarios are skipped)
cargo run -p soundy-stress -- --quick --url http://127.0.0.1:4400
```

## Android APK (pure Rust, no WebView/Java)

See [`soundy-android/README.md`](soundy-android/README.md). Host checks run via
`cargo check` and `cargo test --lib` inside `rust/soundy-android/`, and an installable
multi-ABI (`arm64-v8a`, `armeabi-v7a`) APK can be built into `release/soundy-mixer.apk`
with `node rust/soundy-android/build-apk.js`.
