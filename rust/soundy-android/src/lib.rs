//! Native Rust Android mixer for Soundy.
//!
//! No WebView, no HTML, no Java UI code: this is a NativeActivity app that
//! renders its mixer with egui/eframe and talks to `soundyd` over the same
//! HTTP/WebSocket API as the desktop and legacy phone mixer.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

mod app;
mod bt;
mod device;
mod midi;
mod net;
mod updater;

#[cfg(target_os = "android")]
use android_logger::Config;
#[cfg(target_os = "android")]
use eframe::NativeOptions;
#[cfg(target_os = "android")]
use winit::platform::android::activity::AndroidApp;

#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: AndroidApp) {
    android_logger::init_once(Config::default().with_max_level(log::LevelFilter::Info));
    let options = NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Soundy Mixer",
        options,
        Box::new(|cc| Ok(Box::new(crate::app::MixerApp::new(cc)) as Box<dyn eframe::App>)),
    );
    if let Err(err) = result {
        log::error!("soundy-android failed: {err}");
    }
}

// Host builds are not the delivery target; this keeps the crate's sources
// packageable and makes intent explicit when accidentally built on desktop.
#[cfg(not(target_os = "android"))]
pub fn android_only() {
    eprintln!("soundy-android is an Android NativeActivity app; build it with cargo-ndk / Android targets.");
}
