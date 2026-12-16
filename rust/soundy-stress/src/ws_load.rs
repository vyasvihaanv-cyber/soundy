//! Concurrent WebSocket relay stress: desktop publishers + phone mixer floods.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

use crate::metrics::Metrics;
use crate::report::Checks;
use crate::Target;

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;
type Sink = SplitSink<WsStream, Message>;
type ReadHalf = SplitStream<WsStream>;

fn mono_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Role {
    Desktop,
    Mixer,
}

pub struct WsConfig {
    pub desktops: usize,
    pub mixers: usize,
    pub states_per_desktop: usize,
    pub commands_per_mixer: usize,
    pub pings_per_mixer: usize,
}

pub struct WsOutcome {
    pub frames: u64,
    pub states_sent: usize,
    pub commands_sent: usize,
    pub pings_sent: usize,
    pub elapsed_ms: u128,
}

enum WsEvent {
    Opened { client: usize, role: Role },
    Text { client: usize, recv_us: u64, text: String },
    Closed { client: usize, reason: String },
}

#[derive(Default)]
struct ClientRecord {
    role: Option<Role>,
    closed: bool,
    close_reason: String,
    library_msgs: u64,
    scenes_msgs: u64,
    state_null_msgs: u64,
    state_payload_msgs: u64,
    command_msgs: u64,
    pong_msgs: u64,
    clients_msgs: u64,
    pong_latencies: Vec<u64>,
    unexpected: Vec<String>,
    last_master: Option<f64>,
    last_clients: Option<(u64, u64)>,
    command_recv: HashMap<i64, u64>,
    state_recv: HashMap<i64, u64>,
}

struct Collector {
    frames: u64,
    malformed: u64,
    malformed_samples: Vec<String>,
    records: Vec<ClientRecord>,
}

impl Collector {
    fn new(capacity: usize) -> Self {
        Self {
            frames: 0,
            malformed: 0,
            malformed_samples: Vec::new(),
            records: (0..capacity).map(|_| ClientRecord::default()).collect(),
        }
    }
}

fn process_event(collector: &mut Collector, event: WsEvent) {
    match event {
        WsEvent::Opened { client, role } => {
            if let Some(record) = collector.records.get_mut(client) {
                record.role = Some(role);
            }
        }
        WsEvent::Closed { client, reason } => {
            if let Some(record) = collector.records.get_mut(client) {
                record.closed = true;
                record.close_reason = reason;
            }
        }
        WsEvent::Text { client, recv_us, text } => {
            collector.frames += 1;
            let value: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(err) => {
                    collector.malformed += 1;
                    if collector.malformed_samples.len() < 10 {
                        collector.malformed_samples.push(format!("client {client}: {err}: {text:.120}"));
                    }
                    return;
                }
            };
            let Some(record) = collector.records.get_mut(client) else {
                return;
            };
            let role = record.role;
            let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "library" => {
                    if value.get("payload").map(Value::is_array).unwrap_or(false) {
                        record.library_msgs += 1;
                    } else {
                        record.unexpected.push(format!("bad library frame for {role:?}"));
                    }
                }
                "scenes" => {
                    if value.get("payload").map(Value::is_array).unwrap_or(false) {
                        record.scenes_msgs += 1;
                    } else {
                        record.unexpected.push(format!("bad scenes frame for {role:?}"));
                    }
                }
                "state" => {
                    let payload = &value["payload"];
                    if payload.is_null() {
                        record.state_null_msgs += 1;
                        record.last_master = None;
                    } else if let Some(object) = payload.as_object() {
                        record.state_payload_msgs += 1;
                        for key in ["master", "tracks", "scene", "libraryCount"] {
                            if !object.contains_key(key) {
                                record.unexpected.push(format!("state missing {key}"));
                            }
                        }
                        if !object.get("tracks").map(Value::is_array).unwrap_or(false) {
                            record.unexpected.push("state.tracks is not an array".to_string());
                        }
                        if !object.get("scene").map(Value::is_object).unwrap_or(false) {
                            record.unexpected.push("state.scene is not an object".to_string());
                        }
                        if let Some(master) = object.get("master").and_then(Value::as_f64) {
                            record.last_master = Some(master);
                        }
                        if let Some(seq) = object.get("stressSeq").and_then(Value::as_i64) {
                            record.state_recv.insert(seq, recv_us);
                        }
                    } else {
                        record.unexpected.push("state payload is neither null nor object".to_string());
                    }
                }
                "command" => {
                    if role == Some(Role::Desktop) {
                        record.command_msgs += 1;
                        let payload = &value["payload"];
                        if !payload.get("action").map(Value::is_string).unwrap_or(false) {
                            record.unexpected.push("command payload has no action".to_string());
                        }
                        if let Some(seq) = payload.get("stressSeq").and_then(Value::as_i64) {
                            record.command_recv.insert(seq, recv_us);
                        }
                    } else {
                        record.unexpected.push("mixer received a command frame".to_string());
                    }
                }
                "clients" => {
                    if role == Some(Role::Desktop) {
                        record.clients_msgs += 1;
                        match (value.get("mixers").and_then(Value::as_u64), value.get("desktops").and_then(Value::as_u64)) {
                            (Some(mixers), Some(desktops)) => record.last_clients = Some((mixers, desktops)),
                            _ => record.unexpected.push("clients counts missing".to_string()),
                        }
                    } else {
                        record.unexpected.push("mixer received a clients frame".to_string());
                    }
                }
                "pong" => {
                    if role == Some(Role::Mixer) {
                        record.pong_msgs += 1;
                        match value.get("t").and_then(Value::as_u64) {
                            Some(token) if token > 0 => {
                                record.pong_latencies.push(recv_us.saturating_sub(token));
                            }
                            _ => record.unexpected.push("pong without echo token".to_string()),
                        }
                    } else {
                        record.unexpected.push("desktop received a pong frame".to_string());
                    }
                }
                other => record.unexpected.push(format!("unexpected frame type {other:?}")),
            }
        }
    }
}

async fn reader(mut read: ReadHalf, client: usize, tx: mpsc::UnboundedSender<WsEvent>) {
    loop {
        match read.next().await {
            Some(Ok(Message::Text(text))) => {
                let recv_us = mono_us();
                if tx
                    .send(WsEvent::Text {
                        client,
                        recv_us,
                        text: text.to_string(),
                    })
                    .is_err()
                {
                    break;
                }
            }
            Some(Ok(Message::Binary(bytes))) => {
                let recv_us = mono_us();
                let text = String::from_utf8_lossy(&bytes).to_string();
                if tx.send(WsEvent::Text { client, recv_us, text }).is_err() {
                    break;
                }
            }
            Some(Ok(Message::Close(_))) | None => {
                let _ = tx.send(WsEvent::Closed {
                    client,
                    reason: "connection closed".to_string(),
                });
                break;
            }
            Some(Err(err)) => {
                let _ = tx.send(WsEvent::Closed {
                    client,
                    reason: err.to_string(),
                });
                break;
            }
            // Ping/Pong and raw frames are handled internally by tungstenite.
            _ => {}
        }
    }
}

async fn open_client(
    ws_base: &str,
    role: Role,
    id: usize,
    tx: mpsc::UnboundedSender<WsEvent>,
) -> Result<(Sink, JoinHandle<()>), String> {
    let role_name = match role {
        Role::Desktop => "desktop",
        Role::Mixer => "mixer",
    };
    let url = format!("{ws_base}?role={role_name}");
    let (stream, _) = connect_async(url.as_str())
        .await
        .map_err(|err| format!("ws connect {role_name} #{id}: {err}"))?;
    let (sink, read) = stream.split();
    let _ = tx.send(WsEvent::Opened { client: id, role });
    let handle = tokio::spawn(reader(read, id, tx));
    Ok((sink, handle))
}

async fn wait_until(shared: &Arc<Mutex<Collector>>, secs: u64, pred: impl Fn(&Collector) -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if pred(&shared.lock().unwrap()) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(8)).await;
    }
}

#[derive(Clone, Copy)]
enum RecvKind {
    Command,
    State,
}

fn collect_latencies(
    sent: &HashMap<i64, u64>,
    records: &[ClientRecord],
    recipients: &[usize],
    kind: RecvKind,
) -> (Vec<u64>, usize) {
    let mut latencies = Vec::with_capacity(sent.len());
    let mut missing = 0usize;
    for (seq, sent_us) in sent {
        let mut best: Option<u64> = None;
        for &idx in recipients {
            let recv = match kind {
                RecvKind::Command => records[idx].command_recv.get(seq),
                RecvKind::State => records[idx].state_recv.get(seq),
            };
            if let Some(&recv_us) = recv {
                best = Some(best.map_or(recv_us, |current| current.min(recv_us)));
            }
        }
        match best {
            Some(recv_us) => latencies.push(recv_us.saturating_sub(*sent_us)),
            None => missing += 1,
        }
    }
    (latencies, missing)
}

fn record_latencies(metrics: &mut Metrics, category: &str, latencies: &[u64], missing: usize, error: &str) {
    for &micros in latencies {
        metrics.record(category, true, micros, None);
    }
    for _ in 0..missing {
        metrics.record(category, false, 0, Some(error.to_string()));
    }
}

async fn close_sink(sink: Option<Sink>) {
    let Some(mut sink) = sink else { return };
    let _ = timeout(Duration::from_secs(2), sink.send(Message::Close(None))).await;
    let _ = timeout(Duration::from_secs(2), sink.close()).await;
}

fn close_summary(collector: &Collector, ids: &[usize]) -> Vec<String> {
    ids.iter()
        .filter_map(|&id| {
            let record = &collector.records[id];
            if record.closed {
                Some(format!("client {id} closed: {}", record.close_reason))
            } else {
                None
            }
        })
        .collect()
}

pub async fn run_ws_load(
    target: &Target,
    library_len: usize,
    dummy_track_id: &str,
    cfg: &WsConfig,
    metrics: &mut Metrics,
    checks: &mut Checks,
) -> Result<WsOutcome, String> {
    let phase_started = Instant::now();
    let desktops = cfg.desktops;
    let mixers = cfg.mixers;
    let states_per_desktop = cfg.states_per_desktop;
    let commands_per_mixer = cfg.commands_per_mixer;
    let pings_per_mixer = cfg.pings_per_mixer;
    let total_states = desktops * states_per_desktop;
    let total_commands = mixers * commands_per_mixer;
    let late_id = desktops + mixers;
    let capacity = late_id + 1;

    let ws_base = format!("ws://{}:{}/ws", target.host, target.port);
    let (tx, rx) = mpsc::unbounded_channel::<WsEvent>();
    let collector = Arc::new(Mutex::new(Collector::new(capacity)));
    let collect_task = {
        let collector = collector.clone();
        tokio::spawn(async move {
            let mut rx = rx;
            while let Some(event) = rx.recv().await {
                process_event(&mut collector.lock().unwrap(), event);
            }
        })
    };

    // 1. Connect desktops and verify initial library/scenes/state sync.
    let mut desktop_sinks: Vec<Option<Sink>> = Vec::with_capacity(desktops);
    let mut reader_handles: Vec<JoinHandle<()>> = Vec::new();
    for d in 0..desktops {
        let (sink, handle) = open_client(&ws_base, Role::Desktop, d, tx.clone()).await?;
        desktop_sinks.push(Some(sink));
        reader_handles.push(handle);
    }
    let desktop_ids: Vec<usize> = (0..desktops).collect();
    let initial_ok = wait_until(&collector, 5, |c| {
        desktop_ids.iter().all(|&d| {
            let r = &c.records[d];
            r.library_msgs >= 1 && r.scenes_msgs >= 1 && r.state_null_msgs == 1 && r.state_payload_msgs == 0
        })
    })
    .await;
    if !initial_ok {
        let detail = {
            let c = collector.lock().unwrap();
            (0..desktops)
                .map(|d| {
                    let r = &c.records[d];
                    format!("desktop {d}: lib={} scenes={} state_null={} payload={}", r.library_msgs, r.scenes_msgs, r.state_null_msgs, r.state_payload_msgs)
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        for handle in reader_handles {
            handle.abort();
        }
        collect_task.abort();
        return Err(format!("desktops did not get initial frames: {detail}"));
    }

    // 2. Connect mixers concurrently; they must only receive state (initially null).
    let mut mixer_set = tokio::task::JoinSet::new();
    for m in 0..mixers {
        let id = desktops + m;
        let ws_base = ws_base.clone();
        let tx = tx.clone();
        mixer_set.spawn(async move {
            let result = open_client(&ws_base, Role::Mixer, id, tx).await;
            (m, result)
        });
    }
    let mut mixer_sinks: Vec<Option<Sink>> = (0..mixers).map(|_| None).collect();
    while let Some(joined) = mixer_set.join_next().await {
        match joined {
            Ok((m, Ok((sink, handle)))) => {
                mixer_sinks[m] = Some(sink);
                reader_handles.push(handle);
            }
            Ok((_, Err(err))) => {
                for handle in reader_handles {
                    handle.abort();
                }
                collect_task.abort();
                return Err(err);
            }
            Err(err) => {
                for handle in reader_handles {
                    handle.abort();
                }
                collect_task.abort();
                return Err(format!("mixer connect task panicked: {err}"));
            }
        }
    }
    let mixer_ids: Vec<usize> = (desktops..desktops + mixers).collect();
    let mixers_ready = wait_until(&collector, 5, |c| {
        mixer_ids.iter().all(|&i| {
            let r = &c.records[i];
            r.state_null_msgs == 1
                && r.state_payload_msgs == 0
                && r.command_msgs == 0
                && r.unexpected.is_empty()
        })
    })
    .await;
    let clients_ok = wait_until(&collector, 5, |c| {
        desktop_ids
            .iter()
            .all(|&d| c.records[d].last_clients == Some((mixers as u64, desktops as u64)))
    })
    .await;
    checks.check(
        "WS initial sync: desktops get library+scenes+state, mixers only state",
        mixers_ready,
        format!("{desktops} desktops, {mixers} mixers; initial state null for all"),
    );
    checks.check(
        "WS clients broadcast reports desktop/mixer counts",
        clients_ok,
        {
            let c = collector.lock().unwrap();
            format!(
                "desktop 0 saw clients={:?}, expected ({mixers}, {desktops})",
                c.records[0].last_clients
            )
        },
    );

    // 3. Flood: desktops publish states while mixers fire commands and pings.
    let state_sent: Arc<Mutex<HashMap<i64, u64>>> = Arc::new(Mutex::new(HashMap::new()));
    let command_sent: Arc<Mutex<HashMap<i64, u64>>> = Arc::new(Mutex::new(HashMap::new()));
    let flood_started = Instant::now();

    let mut desktop_tasks: Vec<JoinHandle<Result<Sink, String>>> = Vec::new();
    for (d, sink) in desktop_sinks.drain(..).enumerate() {
        let Some(mut sink) = sink else { continue };
        let state_sent = state_sent.clone();
        let dummy = dummy_track_id.to_string();
        desktop_tasks.push(tokio::spawn(async move {
            for i in 0..states_per_desktop {
                let seq = (d * states_per_desktop + i + 1) as i64;
                let master = 0.5 + d as f64 * 0.03 + i as f64 * 0.0001;
                let payload = json!({
                    "master": master,
                    "tracks": [{
                        "iid": (i % 5 + 1),
                        "trackId": dummy,
                        "name": "Stress Pad",
                        "scene": "Stress",
                        "gain": 1.0,
                        "muted": false,
                        "loop": false,
                        "duration": 1.0,
                        "pos": 0.25,
                    }],
                    "scene": { "key": "stress", "label": "Stress", "index": 1, "total": 1 },
                    "nextScene": Value::Null,
                    "libraryCount": library_len,
                    "sentAt": soundy_core::now_ms(),
                    "stressSeq": seq,
                });
                let text = json!({ "type": "state", "payload": payload }).to_string();
                state_sent.lock().unwrap().insert(seq, mono_us());
                sink.send(Message::Text(text.into()))
                    .await
                    .map_err(|err| format!("desktop #{d} send state: {err}"))?;
                if i % 16 == 15 {
                    tokio::task::yield_now().await;
                }
            }
            Ok::<Sink, String>(sink)
        }));
    }

    let mut mixer_tasks: Vec<JoinHandle<Result<Sink, String>>> = Vec::new();
    for (m, sink) in mixer_sinks.drain(..).enumerate() {
        let Some(mut sink) = sink else { continue };
        let command_sent = command_sent.clone();
        mixer_tasks.push(tokio::spawn(async move {
            for i in 0..commands_per_mixer {
                let seq = (m * commands_per_mixer + i + 1) as i64;
                let payload = match (m + i) % 4 {
                    0 => json!({
                        "action": "gain",
                        "iid": (m % 8 + 1),
                        "value": 0.1 + ((i % 9) as f64) * 0.1,
                        "stressSeq": seq,
                    }),
                    1 => json!({
                        "action": "mute",
                        "iid": (m % 8 + 1),
                        "value": i % 2 == 0,
                        "stressSeq": seq,
                    }),
                    2 => json!({
                        "action": "stop",
                        "iid": (m % 8 + 1),
                        "stressSeq": seq,
                    }),
                    _ => json!({
                        "action": "master",
                        "value": 0.25 + (((m + i) % 10) as f64) * 0.05,
                        "stressSeq": seq,
                    }),
                };
                let text = json!({ "type": "command", "payload": payload }).to_string();
                command_sent.lock().unwrap().insert(seq, mono_us());
                sink.send(Message::Text(text.into()))
                    .await
                    .map_err(|err| format!("mixer #{m} send command: {err}"))?;
                if i % 16 == 15 {
                    tokio::task::yield_now().await;
                }
            }
            for p in 0..pings_per_mixer {
                let token = mono_us();
                let text = json!({ "type": "ping", "t": token }).to_string();
                sink.send(Message::Text(text.into()))
                    .await
                    .map_err(|err| format!("mixer #{m} send ping: {err}"))?;
                if p % 4 == 3 {
                    tokio::task::yield_now().await;
                }
            }
            Ok::<Sink, String>(sink)
        }));
    }

    let mut send_errors: Vec<String> = Vec::new();
    let mut desktop_sinks: Vec<Option<Sink>> = (0..desktops).map(|_| None).collect();
    for (idx, task) in desktop_tasks.into_iter().enumerate() {
        match task.await {
            Ok(Ok(sink)) => desktop_sinks[idx] = Some(sink),
            Ok(Err(err)) => send_errors.push(err),
            Err(err) => send_errors.push(format!("desktop task panicked: {err}")),
        }
    }
    let mut mixer_sinks: Vec<Option<Sink>> = (0..mixers).map(|_| None).collect();
    for (idx, task) in mixer_tasks.into_iter().enumerate() {
        match task.await {
            Ok(Ok(sink)) => mixer_sinks[idx] = Some(sink),
            Ok(Err(err)) => send_errors.push(err),
            Err(err) => send_errors.push(format!("mixer task panicked: {err}")),
        }
    }
    if !send_errors.is_empty() {
        for handle in reader_handles {
            handle.abort();
        }
        collect_task.abort();
        return Err(format!("WS send failures: {}", send_errors.join(" | ")));
    }

    let delivered = wait_until(&collector, 20, |c| {
        desktop_ids.iter().all(|&d| {
            let r = &c.records[d];
            r.command_msgs == total_commands as u64 && r.library_msgs >= 1 && r.scenes_msgs >= 1
        }) && mixer_ids.iter().all(|&i| {
            let r = &c.records[i];
            r.state_payload_msgs == total_states as u64
                && r.pong_msgs == pings_per_mixer as u64
                && r.command_msgs == 0
        })
    })
    .await;
    let flood_elapsed = flood_started.elapsed();
    let _ = flood_elapsed;

    if !delivered {
        let detail = {
            let c = collector.lock().unwrap();
            let mut parts = Vec::new();
            for &d in &desktop_ids {
                let r = &c.records[d];
                parts.push(format!(
                    "desktop {d}: cmds {}/{total_commands}, lib {}, scenes {}",
                    r.command_msgs, r.library_msgs, r.scenes_msgs
                ));
            }
            for (m, &i) in mixer_ids.iter().enumerate().take(3) {
                let r = &c.records[i];
                parts.push(format!(
                    "mixer {m}: states {}/{total_states}, pongs {}/{pings_per_mixer}, cmds {}",
                    r.state_payload_msgs, r.pong_msgs, r.command_msgs
                ));
            }
            parts.join("; ")
        };
        checks.check("WS flood delivers every command, state and pong", false, detail.clone());
        for handle in reader_handles {
            handle.abort();
        }
        collect_task.abort();
        return Err(format!("WS flood incomplete: {detail}"));
    }
    checks.check(
        "WS flood delivers every command, state and pong",
        true,
        format!(
            "{total_states} states -> {mixers} mixers ({} deliveries), {total_commands} commands -> {desktops} desktops ({} deliveries), {} pings",
            total_states * mixers,
            total_commands * desktops,
            mixers * pings_per_mixer
        ),
    );

    // Snapshot flood stats: closed connections, unexpected frames, latencies.
    let (closed_during_flood, unexpected_all, pong_lats, frame_count) = {
        let c = collector.lock().unwrap();
        let closed = close_summary(&c, &(0..desktops + mixers).collect::<Vec<_>>());
        let mut unexpected: Vec<String> = c
            .malformed_samples
            .iter()
            .map(|sample| format!("malformed frame: {sample}"))
            .collect();
        if c.malformed > c.malformed_samples.len() as u64 {
            unexpected.push(format!("... {} malformed frames total", c.malformed));
        }
        for idx in 0..desktops + mixers {
            for message in &c.records[idx].unexpected {
                if unexpected.len() < 20 {
                    unexpected.push(format!("client {idx}: {message}"));
                }
            }
        }
        let mut pong_latencies = Vec::new();
        for &i in &mixer_ids {
            pong_latencies.extend(c.records[i].pong_latencies.iter().copied());
        }
        (closed, unexpected, pong_latencies, c.frames)
    };
    checks.check(
        "WS connections stay open through the flood",
        closed_during_flood.is_empty(),
        if closed_during_flood.is_empty() {
            format!("{} clients connected", desktops + mixers)
        } else {
            closed_during_flood.join("; ")
        },
    );
    checks.check(
        "WS frames all have expected types and shapes",
        unexpected_all.is_empty(),
        if unexpected_all.is_empty() {
            format!("{frame_count} frames inspected")
        } else {
            unexpected_all.join("; ")
        },
    );
    let echo_ok = {
        let c = collector.lock().unwrap();
        mixer_ids.iter().all(|&i| c.records[i].command_msgs == 0)
    };
    checks.check(
        "WS commands are relayed only to desktops (never echoed to mixers)",
        echo_ok,
        format!("{total_commands} commands sent by mixers"),
    );

    // Latency percentiles from the flood.
    let (cmd_lats, cmd_missing, state_lats, state_missing) = {
        let sent_commands = command_sent.lock().unwrap();
        let sent_states = state_sent.lock().unwrap();
        let c = collector.lock().unwrap();
        let (cmd_lats, cmd_missing) =
            collect_latencies(&sent_commands, &c.records, &desktop_ids, RecvKind::Command);
        let (state_lats, state_missing) =
            collect_latencies(&sent_states, &c.records, &mixer_ids, RecvKind::State);
        (cmd_lats, cmd_missing, state_lats, state_missing)
    };
    let expected_pongs = mixers * pings_per_mixer;
    let pong_missing = expected_pongs.saturating_sub(pong_lats.len());
    record_latencies(metrics, "WS command -> desktop", &cmd_lats, cmd_missing, "command not delivered");
    record_latencies(metrics, "WS state -> mixer", &state_lats, state_missing, "state not delivered");
    record_latencies(metrics, "WS ping -> pong", &pong_lats, pong_missing, "pong not received");

    // 4. Malformed frames must be ignored without breaking the connection.
    if let Some(sink) = desktop_sinks[0].as_mut() {
        for garbage in [
            "not json {",
            r#"{"type":123}"#,
            r#"{"type":"state"}"#,
            r#"{"type":"state","payload":0}"#,
            r#"{"type":"bogus"}"#,
        ] {
            sink.send(Message::Text(garbage.to_string().into()))
                .await
                .map_err(|err| format!("desktop malformed send: {err}"))?;
        }
    }
    let pong_before = collector.lock().unwrap().records[desktops].pong_msgs;
    if let Some(sink) = mixer_sinks[0].as_mut() {
        for garbage in [
            "{",
            r#"{"type":"command","payload":0}"#,
            r#"{"type":"command","payload":false}"#,
            r#"{"type":"command","payload":null}"#,
            r#"{"type":"bogus"}"#,
        ] {
            sink.send(Message::Text(garbage.to_string().into()))
                .await
                .map_err(|err| format!("mixer malformed send: {err}"))?;
        }
        let token = mono_us();
        sink.send(Message::Text(json!({ "type": "ping", "t": token }).to_string().into()))
            .await
            .map_err(|err| format!("mixer ping after garbage: {err}"))?;
    }
    let alive_after_garbage = wait_until(&collector, 4, |c| {
        c.records[desktops].pong_msgs == pong_before + 1
            && (0..desktops + mixers).all(|idx| !c.records[idx].closed)
    })
    .await;
    let (garbage_ok_detail, extra_pong_latency) = {
        let c = collector.lock().unwrap();
        let closed = close_summary(&c, &(0..desktops + mixers).collect::<Vec<_>>());
        let unexpected: Vec<String> = (0..desktops + mixers)
            .flat_map(|idx| c.records[idx].unexpected.iter().cloned())
            .take(10)
            .collect();
        let last_pong = c.records[desktops].pong_latencies.last().copied();
        (
            format!(
                "pongs {pong_before} -> {}, closed={:?}, unexpected={:?}",
                c.records[desktops].pong_msgs, closed, unexpected
            ),
            last_pong,
        )
    };
    let garbage_ok = alive_after_garbage && extra_pong_latency.is_some();
    checks.check(
        "WS malformed frames are ignored and the connection stays usable",
        garbage_ok,
        garbage_ok_detail,
    );
    match (garbage_ok, extra_pong_latency) {
        (true, Some(latency)) => metrics.record("WS malformed then ping -> pong", true, latency, None),
        _ => metrics.record(
            "WS malformed then ping -> pong",
            false,
            0,
            Some("connection did not answer ping after malformed frames".to_string()),
        ),
    }

    // 5. Late mixer gets the cached state; last desktop leaving clears it once.
    let marker_seq = (total_states + 1) as i64;
    let marker_master = 0.4242;
    let marker_payload = json!({
        "master": marker_master,
        "tracks": [{
            "iid": 1,
            "trackId": dummy_track_id,
            "name": "Stress Pad",
            "scene": "Stress",
            "gain": 1.0,
            "muted": false,
            "loop": true,
            "duration": 1.0,
            "pos": 0.5,
        }],
        "scene": { "key": "stress", "label": "Stress", "index": 1, "total": 1 },
        "nextScene": null,
        "libraryCount": library_len,
        "sentAt": soundy_core::now_ms(),
        "stressSeq": marker_seq,
    });
    if let Some(sink) = desktop_sinks[0].as_mut() {
        state_sent.lock().unwrap().insert(marker_seq, mono_us());
        sink.send(Message::Text(json!({ "type": "state", "payload": marker_payload }).to_string().into()))
            .await
            .map_err(|err| format!("marker state send: {err}"))?;
    }
    let marker_delivered = wait_until(&collector, 5, |c| {
        mixer_ids.iter().all(|&i| {
            let r = &c.records[i];
            r.state_payload_msgs == (total_states + 1) as u64
                && r.last_master
                    .map(|master| (master - marker_master).abs() < 1e-9)
                    .unwrap_or(false)
        })
    })
    .await;
    checks.check(
        "WS desktop state broadcast reaches every mixer",
        marker_delivered,
        format!("marker master={marker_master}, {mixers} mixers"),
    );

    let (late_sink, late_handle) = open_client(&ws_base, Role::Mixer, late_id, tx.clone()).await?;
    let mut late_sink = Some(late_sink);
    reader_handles.push(late_handle);
    let late_ok = wait_until(&collector, 5, |c| {
        let r = &c.records[late_id];
        r.state_payload_msgs == 1
            && r.last_master
                .map(|master| (master - marker_master).abs() < 1e-9)
                .unwrap_or(false)
            && r.command_msgs == 0
            && r.unexpected.is_empty()
    })
    .await;
    checks.check(
        "WS late mixer immediately receives cached desktop state",
        late_ok,
        {
            let c = collector.lock().unwrap();
            let r = &c.records[late_id];
            format!(
                "payload_states={} last_master={:?} commands={} unexpected={:?}",
                r.state_payload_msgs, r.last_master, r.command_msgs, r.unexpected
            )
        },
    );

    // Close every desktop. The server should broadcast exactly one null state
    // after its 2 s grace period, even when several desktops disconnect.
    for sink in desktop_sinks.iter_mut() {
        close_sink(sink.take()).await;
    }
    let all_mixer_ids: Vec<usize> = (desktops..=late_id).collect();
    let cleared = wait_until(&collector, 7, |c| {
        mixer_ids.iter().all(|&i| c.records[i].state_null_msgs >= 2)
            && c.records[late_id].state_null_msgs >= 1
    })
    .await;
    tokio::time::sleep(Duration::from_millis(250)).await;
    let (clear_detail, clear_once, null_counts) = {
        let c = collector.lock().unwrap();
        let counts: Vec<u64> = all_mixer_ids.iter().map(|&i| c.records[i].state_null_msgs).collect();
        let masters_cleared = all_mixer_ids
            .iter()
            .all(|&i| c.records[i].last_master.is_none());
        let once = mixer_ids.iter().all(|&i| c.records[i].state_null_msgs == 2)
            && c.records[late_id].state_null_msgs == 1
            && masters_cleared;
        (
            format!(
                "null states per mixer: {counts:?} (expected {:?}), masters cleared={}",
                {
                    let mut want = vec![2u64; mixers];
                    want.push(1);
                    want
                },
                masters_cleared
            ),
            once,
            counts,
        )
    };
    checks.check(
        "WS cached state clears ~2 s after the last desktop disconnects",
        cleared && clear_once,
        clear_detail,
    );
    checks.check(
        "WS desktop-gone clear is emitted once (debounced across several desktops)",
        clear_once,
        format!("{} null frames seen across mixers", null_counts.iter().sum::<u64>()),
    );

    let final_frames = collector.lock().unwrap().frames;
    let _ = state_sent;

    // Deliberate shutdown of mixers and helper tasks.
    for sink in mixer_sinks.iter_mut() {
        close_sink(sink.take()).await;
    }
    close_sink(late_sink.take()).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    for handle in reader_handles {
        handle.abort();
    }
    collect_task.abort();

    Ok(WsOutcome {
        frames: final_frames,
        states_sent: total_states + 1,
        commands_sent: total_commands,
        pings_sent: mixers * pings_per_mixer + 1,
        elapsed_ms: phase_started.elapsed().as_millis(),
    })
}
