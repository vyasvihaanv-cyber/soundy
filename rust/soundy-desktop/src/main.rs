#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Soundy desktop - native Rust soundboard with an embedded server.
//!
//! No HTML, no WebView: the UI is drawn with egui, audio is decoded and played
//! in-process with rodio, and the same binary embeds the `soundyd` server.

mod app;
mod audio;
mod net;
mod prefs;
mod usb;

use std::path::PathBuf;
use std::time::Duration;

use clap::Parser;

use crate::net::{spawn_net, NetConfig};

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

fn main() {
    attach_parent_console_for_cli();
    let cli = Cli::parse();
    let external = cli
        .server
        .as_deref()
        .map(str::trim)
        .filter(|url| !url.is_empty())
        .map(str::to_string);
    let cfg = NetConfig {
        external,
        library_dir: cli.library,
        host: cli.host,
        port: cli.port,
        discovery: !cli.no_discovery,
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
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("Soundy")
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([980.0, 620.0]),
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
