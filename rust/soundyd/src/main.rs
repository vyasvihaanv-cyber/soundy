use std::path::PathBuf;

use clap::Parser;
use soundyd::{start_server, ServerConfig};
use tracing_subscriber::EnvFilter;

#[derive(Parser, Debug)]
#[command(name = "soundyd", version, about = "Soundy LAN server (pure Rust)")]
struct Cli {
    /// Folder that holds the audio library (created if missing)
    #[arg(long, default_value = "library")]
    library: PathBuf,
    /// Address to bind
    #[arg(long, default_value = "0.0.0.0")]
    host: String,
    /// First port to try (4400-4419)
    #[arg(long, default_value_t = 4400)]
    port: u16,
    /// Do not answer UDP discovery probes on 4401-4410
    #[arg(long)]
    no_discovery: bool,
    /// Optional phone mixer APK to offer at /soundy-mixer.apk
    #[arg(long)]
    apk: Option<PathBuf>,
    /// Only log warnings and errors
    #[arg(long)]
    quiet: bool,
}

#[tokio::main]
async fn main() {
    let cli = Cli::parse();
    let default_level = if cli.quiet { "warn" } else { "info" };
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(default_level));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();

    let config = ServerConfig {
        library_dir: cli.library,
        host: cli.host,
        port: cli.port,
        discovery: !cli.no_discovery,
        version: env!("CARGO_PKG_VERSION").to_string(),
        apk_path: cli.apk,
        ..Default::default()
    };

    match start_server(config).await {
        Ok(handle) => {
            let info = handle.info().clone();
            println!("Soundy server (Rust) {}", info.version);
            println!("Library:   {}", info.library_dir.display());
            println!("API:       http://localhost:{}/api/info", info.port);
            println!("Phone app: finds this laptop on the same Wi-Fi (UDP discovery port {})", info.discovery_port.map(|p| p.to_string()).unwrap_or_else(|| "off".to_string()));
            println!("Press Ctrl+C to stop.");
            let _ = tokio::signal::ctrl_c().await;
            handle.shutdown().await;
        }
        Err(err) => {
            eprintln!("soundyd: {err}");
            std::process::exit(1);
        }
    }
}
