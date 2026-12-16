//! Soundy stress harness.
//!
//! By default it starts an embedded `soundyd` on an ephemeral port with a
//! synthetic library, then hammers REST, WebSocket relay and imports, checks
//! wire shapes and prints latency percentiles. It can also spawn a built
//! `soundyd` executable (`--spawn`) or point at an existing server (`--url`).

mod http_load;
mod metrics;
mod report;
mod setup;
mod ws_load;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use clap::Parser;
use reqwest::Client;
use serde_json::json;
use soundy_core::{InfoResponse, Track};
use soundyd::{start_server, ServerConfig, ServerHandle};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};

use crate::http_load::{consistency_checks, fetch_info, fetch_library, http_call, import_scenarios, run_rest_load};
use crate::metrics::Metrics;
use crate::report::Checks;
use crate::ws_load::{run_ws_load, WsConfig};

#[derive(Clone, Debug)]
pub struct Target {
    pub base: String,
    pub host: String,
    pub port: u16,
}

#[derive(Parser, Debug)]
#[command(name = "soundy-stress", version, about = "Stress and correctness harness for Soundy (pure Rust)")]
struct Cli {
    /// Run against an already running server, e.g. http://127.0.0.1:4400
    #[arg(long, value_name = "URL", conflicts_with = "spawn")]
    url: Option<String>,
    /// Spawn a soundyd executable for this run (uses its own temp library)
    #[arg(long, value_name = "PATH")]
    spawn: Option<PathBuf>,
    /// Smaller, faster workload
    #[arg(long)]
    quick: bool,
    /// Keep the synthetic library folder for inspection
    #[arg(long)]
    keep: bool,
    /// Seed for deterministic workload generation
    #[arg(long, default_value_t = 0x5eed)]
    seed: u64,
    /// Write a JSON report to this path
    #[arg(long, value_name = "FILE")]
    report: Option<PathBuf>,
    /// Concurrent REST worker tasks
    #[arg(long)]
    rest_workers: Option<usize>,
    /// REST iterations per worker
    #[arg(long)]
    rest_iters: Option<usize>,
    /// Desktop WebSocket clients
    #[arg(long)]
    desktops: Option<usize>,
    /// Mixer WebSocket clients
    #[arg(long)]
    mixers: Option<usize>,
    /// State frames each desktop publishes
    #[arg(long)]
    states: Option<usize>,
    /// Commands each mixer sends
    #[arg(long)]
    commands: Option<usize>,
    /// Ping frames each mixer sends
    #[arg(long)]
    pings: Option<usize>,
    /// Concurrent import attempts during the held lock
    #[arg(long)]
    conflicts: Option<usize>,
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "soundy-stress-{tag}-{}-{}",
        std::process::id(),
        soundy_core::random_hex(4)
    ));
    let _ = fs::remove_dir_all(&dir);
    dir
}

async fn seed_initial_scenes(client: &Client, target: &Target, tracks: &[Track]) -> Result<usize, String> {
    let body = setup::initial_scenes_body(tracks);
    let expected = body["scenes"].as_array().map(Vec::len).unwrap_or(0);
    let (status, _, bytes) = http_call(
        client,
        "PUT",
        &format!("{}/api/scenes", target.base),
        &[("content-type", "application/json")],
        Some(body.to_string().into_bytes()),
    )
    .await?;
    if status != 200 {
        return Err(format!(
            "seed scenes PUT -> {status}: {}",
            String::from_utf8_lossy(&bytes)
        ));
    }
    let value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|err| format!("seed scenes bad JSON: {err}"))?;
    let got = value["scenes"].as_array().map(Vec::len).unwrap_or(0);
    if got != expected {
        return Err(format!("seed scenes returned {got} scenes, expected {expected}"));
    }
    Ok(got)
}

struct SpawnedServer {
    child: Child,
    port: u16,
}

impl SpawnedServer {
    async fn start(binary: &Path, library: &Path) -> Result<Self, String> {
        if !binary.is_file() {
            return Err(format!("soundyd executable not found: {}", binary.display()));
        }
        let mut child = Command::new(binary)
            .arg("--library")
            .arg(library)
            .arg("--host")
            .arg("127.0.0.1")
            .arg("--port")
            .arg("0")
            .arg("--no-discovery")
            .arg("--quiet")
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true)
            .spawn()
            .map_err(|err| format!("spawn {}: {err}", binary.display()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "spawned soundyd has no stdout".to_string())?;
        let mut lines = BufReader::new(stdout).lines();
        let port = tokio::time::timeout(Duration::from_secs(15), async {
            while let Some(line) = lines.next_line().await.map_err(|err| format!("read soundyd stdout: {err}"))? {
                if let Some(rest) = line.trim().strip_prefix("API:") {
                    let url = rest.trim().trim_end_matches("/api/info");
                    if let Some(port) = url.rsplit(':').next().and_then(|text| text.parse::<u16>().ok()) {
                        return Ok::<u16, String>(port);
                    }
                }
            }
            Err("soundyd exited before reporting its port".to_string())
        })
        .await
        .map_err(|_| "timed out waiting for soundyd to report its port".to_string())??;
        // Keep draining stdout so the child never blocks on a full pipe.
        tokio::spawn(async move {
            while let Ok(Some(_)) = lines.next_line().await {}
        });
        Ok(Self { child, port })
    }

    async fn stop(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
    }
}

enum ServerMode {
    Embedded(Option<ServerHandle>),
    Spawned(Option<SpawnedServer>),
    External,
}

impl ServerMode {
    async fn stop(&mut self) {
        match self {
            ServerMode::Embedded(handle) => {
                if let Some(handle) = handle.take() {
                    handle.shutdown().await;
                }
            }
            ServerMode::Spawned(spawned) => {
                if let Some(spawned) = spawned.take() {
                    spawned.stop().await;
                }
            }
            ServerMode::External => {}
        }
    }
}

async fn wait_http_ready(client: &Client, target: &Target) -> Result<InfoResponse, String> {
    let mut last_error = String::new();
    for _ in 0..100 {
        match fetch_info(client, target).await {
            Ok(info) => return Ok(info),
            Err(err) => {
                last_error = err;
                tokio::time::sleep(Duration::from_millis(60)).await;
            }
        }
    }
    Err(format!("server at {} never became ready: {last_error}", target.base))
}

fn parse_external_target(raw: &str) -> Result<Target, String> {
    let trimmed = raw.trim().trim_end_matches('/');
    let url = reqwest::Url::parse(trimmed).map_err(|err| format!("invalid --url {raw:?}: {err}"))?;
    if url.scheme() != "http" {
        return Err(format!("--url must use http://, got {:?}", url.scheme()));
    }
    let host = url
        .host_str()
        .ok_or_else(|| format!("--url {raw:?} has no host"))?
        .to_string();
    let port = url
        .port_or_known_default()
        .ok_or_else(|| format!("--url {raw:?} has no port"))?;
    Ok(Target {
        base: trimmed.to_string(),
        host,
        port,
    })
}

fn fmt_ms(micros: u64) -> String {
    format!("{:.3}", micros as f64 / 1000.0)
}

fn print_metrics(metrics: &Metrics) {
    println!();
    println!(
        "{:<46} {:>7} {:>6} {:>9} {:>9} {:>9} {:>9}",
        "category", "count", "errors", "p50 ms", "p95 ms", "p99 ms", "max ms"
    );
    println!("{}", "-".repeat(100));
    for (category, bucket) in &metrics.buckets {
        if let Some(summary) = metrics.summary(category) {
            println!(
                "{:<46} {:>7} {:>6} {:>9} {:>9} {:>9} {:>9}",
                category,
                summary.count,
                summary.errors,
                fmt_ms(summary.p50_us),
                fmt_ms(summary.p95_us),
                fmt_ms(summary.p99_us),
                fmt_ms(summary.max_us),
            );
            let _ = bucket;
        }
    }
    if !metrics.error_samples.is_empty() {
        println!();
        println!("Error samples:");
        for sample in &metrics.error_samples {
            println!("  {sample}");
        }
    }
}

async fn run() -> Result<i32, String> {
    let cli = Cli::parse();
    let quick = cli.quick;
    let rest_workers = cli.rest_workers.unwrap_or(if quick { 4 } else { 16 });
    let rest_iters = cli.rest_iters.unwrap_or(if quick { 25 } else { 120 });
    let ws_cfg = WsConfig {
        desktops: cli.desktops.unwrap_or(if quick { 2 } else { 4 }),
        mixers: cli.mixers.unwrap_or(if quick { 8 } else { 60 }),
        states_per_desktop: cli.states.unwrap_or(if quick { 20 } else { 80 }),
        commands_per_mixer: cli.commands.unwrap_or(if quick { 40 } else { 120 }),
        pings_per_mixer: cli.pings.unwrap_or(if quick { 10 } else { 10 }),
    };
    let conflicts = cli.conflicts.unwrap_or(if quick { 8 } else { 24 });
    let external = cli.url.is_some();
    let mut mode = match (&cli.url, &cli.spawn) {
        (Some(_), _) => ServerMode::External,
        (None, Some(_)) => ServerMode::Spawned(None),
        (None, None) => ServerMode::Embedded(None),
    };

    let run_started = Instant::now();
    let mut checks = Checks::new();
    let mut metrics = Metrics::new();
    let mut temp_root: Option<PathBuf> = None;
    let mut library_created = 0usize;

    let client = Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .build()
        .map_err(|err| format!("build HTTP client: {err}"))?;

    let result = async {
        let target = match (&cli.url, &cli.spawn) {
            (Some(url), _) => parse_external_target(url)?,
            (None, Some(binary)) => {
                let root = temp_dir("spawn");
                let library = root.join("library");
                temp_root = Some(root);
                let tracks = setup::create_library(&library)?;
                library_created = tracks.len();
                let spawned = SpawnedServer::start(binary, &library).await?;
                let port = spawned.port;
                mode = ServerMode::Spawned(Some(spawned));
                Target {
                    base: format!("http://127.0.0.1:{port}"),
                    host: "127.0.0.1".to_string(),
                    port,
                }
            }
            (None, None) => {
                let root = temp_dir("embedded");
                let library = root.join("library");
                temp_root = Some(root);
                let tracks = setup::create_library(&library)?;
                library_created = tracks.len();
                let config = ServerConfig {
                    library_dir: library,
                    host: "127.0.0.1".to_string(),
                    port: 0,
                    discovery: false,
                    version: env!("CARGO_PKG_VERSION").to_string(),
                    apk_path: None,
                    ..Default::default()
                };
                let handle = start_server(config)
                    .await
                    .map_err(|err| format!("start embedded server: {err}"))?;
                let port = handle.info().port;
                mode = ServerMode::Embedded(Some(handle));
                Target {
                    base: format!("http://127.0.0.1:{port}"),
                    host: "127.0.0.1".to_string(),
                    port,
                }
            }
        };

        println!(
            "Soundy stress harness v{} | mode={} | {} | seed={}",
            env!("CARGO_PKG_VERSION"),
            match &mode {
                ServerMode::Embedded(_) => "embedded",
                ServerMode::Spawned(_) => "spawn",
                ServerMode::External => "external",
            },
            target.base,
            cli.seed
        );
        if !external {
            println!("Synthetic library: {library_created} tracks in {}", temp_root.as_ref().unwrap().join("library").display());
        }

        let info = wait_http_ready(&client, &target).await?;
        if !external {
            let library = fetch_library(&client, &target).await?;
            let seeded = seed_initial_scenes(&client, &target, &library.tracks).await?;
            println!("Seeded {seeded} scenes across {} tracks", library.tracks.len());
        }
        let library = fetch_library(&client, &target).await?;
        if library.tracks.is_empty() {
            return Err("server library has no audio tracks to stress".to_string());
        }
        let tracks = library.tracks.clone();
        println!(
            "Library: {} tracks, {} scenes | server version {} | discovery {:?}",
            tracks.len(),
            library.scenes.len(),
            info.version,
            info.discovery
        );

        // 1. Correctness checks on the live HTTP surface.
        consistency_checks(&client, &target, &info, &tracks, &mut checks).await?;

        // 2. Mixed REST load.
        println!(
            "\nREST load: {rest_workers} workers x {rest_iters} iterations ..."
        );
        let rest_started = Instant::now();
        let rest_metrics = run_rest_load(&client, &target, &tracks, rest_workers, rest_iters, cli.seed).await;
        let rest_elapsed = rest_started.elapsed();
        let rest_total = rest_metrics.buckets.values().map(|b| b.count).sum::<u64>();
        metrics.merge(rest_metrics);
        println!(
            "REST load finished: {rest_total} requests in {:.2}s ({:.0} req/s)",
            rest_elapsed.as_secs_f64(),
            rest_total as f64 / rest_elapsed.as_secs_f64().max(0.001)
        );

        // 3. Imports: lock conflicts, merge semantics, corrupt zips.
        if external {
            checks.skip("import scenarios", "skipped in --url mode (library is not owned by the harness)");
        } else {
            println!("Import scenarios: oversized upload rejection, held-lock conflicts x{conflicts}, merge/re-import, wrapper strip, corrupt zips ...");
            let import_started = Instant::now();
            import_scenarios(&client, &target, &mut metrics, &mut checks, conflicts).await?;
            println!("Import scenarios finished in {:.2}s", import_started.elapsed().as_secs_f64());
        }

        let post_import_library = fetch_library(&client, &target).await?;
        let dummy_track_id = post_import_library
            .tracks
            .first()
            .map(|track| track.id.clone())
            .ok_or_else(|| "library became empty after imports".to_string())?;

        // 4. WebSocket relay stress.
        println!(
            "\nWebSocket load: {} desktops x {} states, {} mixers x {} commands + {} pings ...",
            ws_cfg.desktops,
            ws_cfg.states_per_desktop,
            ws_cfg.mixers,
            ws_cfg.commands_per_mixer,
            ws_cfg.pings_per_mixer
        );
        let ws_outcome = run_ws_load(
            &target,
            post_import_library.tracks.len(),
            &dummy_track_id,
            &ws_cfg,
            &mut metrics,
            &mut checks,
        )
        .await?;
        println!(
            "WebSocket load finished: {} frames in {:.2}s ({} states, {} commands, {} pings sent)",
            ws_outcome.frames,
            ws_outcome.elapsed_ms as f64 / 1000.0,
            ws_outcome.states_sent,
            ws_outcome.commands_sent,
            ws_outcome.pings_sent
        );

        let total_elapsed = run_started.elapsed();
        let (total_count, total_errors) = metrics.total();
        checks.print();
        print_metrics(&metrics);
        println!();
        println!(
            "Totals: {total_count} measured operations in {:.2}s ({:.0} ops/s), {total_errors} errors, {} failed checks, {} skipped",
            total_elapsed.as_secs_f64(),
            total_count as f64 / total_elapsed.as_secs_f64().max(0.001),
            checks.failed(),
            checks.items.iter().filter(|item| item.status == report::Status::Skip).count()
        );
        if let Some(keep_root) = &temp_root {
            if cli.keep {
                println!("Kept temp library: {}", keep_root.display());
            }
        }

        if let Some(report_path) = &cli.report {
            let summaries: serde_json::Map<String, serde_json::Value> = metrics
                .buckets
                .keys()
                .filter_map(|category| {
                    let summary = metrics.summary(category)?;
                    Some((
                        category.clone(),
                        json!({
                            "count": summary.count,
                            "errors": summary.errors,
                            "p50_ms": summary.p50_us as f64 / 1000.0,
                            "p95_ms": summary.p95_us as f64 / 1000.0,
                            "p99_ms": summary.p99_us as f64 / 1000.0,
                            "max_ms": summary.max_us as f64 / 1000.0,
                            "avg_ms": summary.avg_us as f64 / 1000.0,
                        }),
                    ))
                })
                .collect();
            let report = json!({
                "tool": "soundy-stress",
                "version": env!("CARGO_PKG_VERSION"),
                "quick": quick,
                "seed": cli.seed,
                "mode": match &mode {
                    ServerMode::Embedded(_) => "embedded",
                    ServerMode::Spawned(_) => "spawn",
                    ServerMode::External => "external",
                },
                "base": target.base,
                "elapsed_ms": total_elapsed.as_millis() as u64,
                "total_operations": total_count,
                "total_errors": total_errors,
                "failed_checks": checks.failed(),
                "checks": checks.items.iter().map(|item| json!({
                    "name": item.name,
                    "status": item.status.as_str(),
                    "detail": item.detail,
                })).collect::<Vec<_>>(),
                "metrics": summaries,
                "ws": {
                    "config": {
                        "desktops": ws_cfg.desktops,
                        "mixers": ws_cfg.mixers,
                        "states_per_desktop": ws_cfg.states_per_desktop,
                        "commands_per_mixer": ws_cfg.commands_per_mixer,
                        "pings_per_mixer": ws_cfg.pings_per_mixer,
                    },
                    "outcome": {
                        "frames": ws_outcome.frames,
                        "states_sent": ws_outcome.states_sent,
                        "commands_sent": ws_outcome.commands_sent,
                        "pings_sent": ws_outcome.pings_sent,
                        "elapsed_ms": ws_outcome.elapsed_ms as u64,
                    },
                },
                "library_tracks": post_import_library.tracks.len(),
            });
            let pretty = serde_json::to_string_pretty(&report).map_err(|err| format!("serialize report: {err}"))?;
            if let Some(parent) = report_path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).map_err(|err| format!("create report dir: {err}"))?;
                }
            }
            fs::write(report_path, pretty).map_err(|err| format!("write report {}: {err}", report_path.display()))?;
            println!("Report written to {}", report_path.display());
        }

        Ok(if checks.failed() == 0 && total_errors == 0 { 0 } else { 1 })
    }
    .await;

    mode.stop().await;
    if let Some(root) = temp_root {
        if !cli.keep {
            let _ = fs::remove_dir_all(&root);
        }
    }
    result
}

#[tokio::main]
async fn main() {
    match run().await {
        Ok(code) => {
            if code != 0 {
                std::process::exit(code);
            }
        }
        Err(err) => {
            eprintln!("soundy-stress: {err}");
            std::process::exit(2);
        }
    }
}
