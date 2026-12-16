# soundy-android

Native Rust Android mixer for Soundy. **No WebView, no HTML, no Java UI code**.

This crate is excluded from the main `rust/` workspace because it builds a
`cdylib` `NativeActivity` via `eframe`/`winit`/`egui` targeting Android ABIs.

## What it does

- Native egui UI (dark/amber style consistent with Soundy).
- On launch, broadcasts a UDP discovery probe on ports 4401-4410 and connects to
  the first `soundyd` that answers (same discovery protocol as the legacy app).
- Manual server address entry/connect fallback (defaults to `:4400` if port omitted).
- Connects to `/ws?role=mixer`, receives `state`/`clients` frames, sends mixer
  commands: `master`, `gain`, `mute`, `stop`.
- Shows live tracks with scene, next scene header, interpolated position bar,
  per-track fader/mute/stop, and master volume.

## Host check / unit tests

```powershell
cd rust/soundy-android
cargo check
cargo test --lib
```

## Build installable APK

Prerequisites:

- Android SDK (`build-tools`, `platforms`) + Android NDK (`ANDROID_SDK_ROOT`/`ANDROID_HOME` or `.android-sdk/`)
- Rust Android targets (`rustup target add aarch64-linux-android armv7-linux-androideabi`)
- Java JDK (`keytool`, `jar`, `java`) and Node.js (for `build-apk.js` packaging)

Build and sign `release/soundy-mixer.apk` (`arm64-v8a` + `armeabi-v7a`, `minSdkVersion 24`, `targetSdkVersion 34`):

```powershell
node rust/soundy-android/build-apk.js
```
