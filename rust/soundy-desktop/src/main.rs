#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Soundy desktop - native Rust soundboard with an embedded server.
//!
//! No HTML, no WebView: the UI is drawn with egui, audio is decoded and played
//! in-process with rodio, and the same binary embeds the `soundyd` server.

mod app;
mod audio;
mod bt;
mod midi;
mod net;
mod pdf_view;
mod prefs;
mod tray;
mod usb;

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;
use soundy_core::MixerPermission;

use crate::net::{spawn_net, NetConfig};
use crate::prefs::Prefs;

#[derive(Parser, Debug)]
#[command(
    name = "soundy-desktop",
    version,
    about = "Soundy desktop soundboard (native Rust, no WebView)"
)]
struct Cli {
    /// Folder that holds the audio library (used when this app embeds the server)
    #[arg(long, default_value = "library", value_name = "DIR")]
    library: PathBuf,
    /// Address for the embedded server to bind
    #[arg(long, default_value = "0.0.0.0", value_name = "ADDR")]
    host: String,
    /// First port for the embedded server to try (4400-4419)
    #[arg(long, default_value_t = 4400, value_name = "PORT")]
    port: u16,
    /// Do not answer UDP discovery probes for the embedded server
    #[arg(long)]
    no_discovery: bool,
    /// Connect to an already running Soundy server instead of starting one
    #[arg(long, value_name = "URL")]
    server: Option<String>,
    /// Run the connection and playback smoke test without opening a window
    #[arg(long)]
    headless: bool,
    /// How many seconds the headless smoke test waits for initial sync
    #[arg(long, default_value_t = 15, value_name = "SECONDS")]
    smoke_timeout: u64,
}

#[cfg(all(target_os = "windows", not(debug_assertions)))]
fn attach_parent_console_for_cli() {
    // When launched with CLI args (e.g. --headless or --help) from a terminal,
    // re-attach so stdout/stderr remain visible; double-clicking opens no CMD.
    if std::env::args_os().nth(1).is_none() {
        return;
    }
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    const STD_OUTPUT_HANDLE: i32 = -11;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetStdHandle(nStdHandle: i32) -> isize;
        fn AttachConsole(dwProcessId: u32) -> i32;
    }
    unsafe {
        if GetStdHandle(STD_OUTPUT_HANDLE) == 0 {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(all(target_os = "windows", not(debug_assertions))))]
fn attach_parent_console_for_cli() {}

fn load_window_icon() -> Option<eframe::egui::IconData> {
    let bytes = include_bytes!("../../../build/icon.png");
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let data = &buf[..info.buffer_size()];
    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for c in data.chunks_exact(3) {
                out.extend_from_slice(&[c[0], c[1], c[2], 255]);
            }
            out
        }
        _ => return None,
    };
    Some(eframe::egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}

fn cleanup_stale_updates() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(dir) = exe.parent() else {
        return;
    };
    for suffix in ["soundy-desktop.exe.old", "soundy-desktop.exe.new"] {
        let p = dir.join(suffix);
        if p.is_file() {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn main() {
    attach_parent_console_for_cli();
    cleanup_stale_updates();
    let cli = Cli::parse();
    let prefs = if cli.headless {
        Prefs::default()
    } else {
        Prefs::load()
    };
    let external = cli
        .server
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string);
    let pin = {
        let t = prefs.pairing_pin.trim();
        if t.is_empty() || cli.headless {
            None
        } else {
            Some(t.to_string())
        }
    };
    let cfg = NetConfig {
        external,
        library_dir: cli.library,
        host: cli.host,
        port: cli.port,
        discovery: !cli.no_discovery,
        pairing_pin: pin,
        permission: if cli.headless {
            MixerPermission::Full
        } else {
            prefs.mixer_permission
        },
    };

    if cli.headless {
        let timeout = Duration::from_secs(cli.smoke_timeout.max(1));
        match app::run_headless_smoke(cfg, timeout) {
            Ok(()) => println!("headless smoke: OK"),
            Err(err) => {
                eprintln!("headless smoke: FAILED: {err}");
                std::process::exit(1);
            }
        }
        return;
    }

    let (net, events, thread) = spawn_net(cfg);
    let shutdown = net.clone();
    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_title("Soundy")
        .with_inner_size([1280.0, 820.0])
        .with_min_inner_size([980.0, 620.0]);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(std::sync::Arc::new(icon));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Soundy",
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::SoundyApp::new(net, events, cc)) as Box<dyn eframe::App>)
        }),
    );
    if let Err(err) = result {
        eprintln!("soundy-desktop: {err}");
    }
    shutdown.shutdown();
    let _ = thread.join();
}
