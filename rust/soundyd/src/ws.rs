//! WebSocket hub, wire-compatible with the legacy Node app.
//!
//! Roles:
//! - `desktop`: sends state snapshots and receives phone commands.
//! - `mixer`: sends commands, receives state snapshots.
//!
//! The hub caches the latest desktop state for newly connected phones and
//! clears it two seconds after the last desktop goes away.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Query, State};
use axum::response::Response;
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{json, Value};
use soundy_core::{parse_command, ClientsMessage, MixerCommand, MixerPermission};
use tokio::sync::mpsc;

use crate::AppState;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Desktop,
    Mixer,
}

pub struct Client {
    pub role: Role,
    pub tx: mpsc::UnboundedSender<Message>,
    pub alive: bool,
}

#[derive(Default)]
pub struct Hub {
    pub clients: HashMap<u64, Client>,
    pub next_id: u64,
    pub latest_state: Option<Value>,
    pub desktop_epoch: u64,
    /// Bumped whenever a desktop joins or leaves so only the last pending
    /// "desktop gone" timer clears the cached state (like the legacy timer).
    pub clear_gen: u64,
}

impl Hub {
    pub fn count(&self, role: Role) -> usize {
        self.clients.values().filter(|client| client.role == role).count()
    }

    pub fn broadcast_text(&self, role: Option<Role>, text: &str) {
        for client in self.clients.values() {
            if role.map(|wanted| wanted == client.role).unwrap_or(true) {
                let _ = client.tx.send(Message::Text(text.to_string().into()));
            }
        }
    }
}

#[derive(Deserialize)]
pub struct WsQuery {
    pub role: Option<String>,
    pub pin: Option<String>,
}

pub async fn ws_handler(
    ws: WebSocketUpgrade,
    Query(query): Query<WsQuery>,
    State(state): State<Arc<AppState>>,
) -> Response {
    let role = if query.role.as_deref() == Some("mixer") {
        Role::Mixer
    } else {
        Role::Desktop
    };
    let provided_pin = query.pin.clone();
    ws.max_message_size(1024 * 1024)
        .on_upgrade(move |socket| handle_socket(socket, role, provided_pin, state))
}

async fn handle_socket(
    mut socket: WebSocket,
    role: Role,
    provided_pin: Option<String>,
    state: Arc<AppState>,
) {
    if role == Role::Mixer {
        let expected_pin = state.access.read().unwrap().pin.clone();
        if let Some(expected) = expected_pin {
            if provided_pin.as_deref().map(str::trim) != Some(expected.as_str()) {
                let _ = socket
                    .send(Message::Close(Some(CloseFrame {
                        code: 4001,
                        reason: "Invalid or missing PIN".into(),
                    })))
                    .await;
                let _ = socket.close().await;
                return;
            }
        }
    }
    let (mut sink, mut stream) = socket.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<Message>();
    let id = register(&state, role, tx.clone());
    let mut shutdown = state.shutdown.subscribe();

    let writer = tokio::spawn(async move {
        while let Some(message) = rx.recv().await {
            if sink.send(message).await.is_err() {
                break;
            }
        }
        let _ = sink.close().await;
    });

    loop {
        if *shutdown.borrow() {
            break;
        }
        tokio::select! {
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
            frame = stream.next() => {
                let Some(Ok(message)) = frame else { break };
                match message {
                    Message::Text(text) => {
                        mark_alive(&state, id);
                        process_text(&state, id, role, text.as_str());
                    }
                    Message::Binary(bytes) => {
                        mark_alive(&state, id);
                        if let Ok(text) = std::str::from_utf8(&bytes) {
                            process_text(&state, id, role, text);
                        }
                    }
                    Message::Ping(_) | Message::Pong(_) => mark_alive(&state, id),
                    Message::Close(_) => break,
                }
            }
        }
    }

    remove_client(&state, id);
    drop(tx);
    let _ = writer.await;
}

fn register(state: &Arc<AppState>, role: Role, tx: mpsc::UnboundedSender<Message>) -> u64 {
    // Read the library/scenes before locking the hub so lock order stays simple.
    let snapshot = if role == Role::Desktop {
        let library = state.library.read().unwrap().files().to_vec();
        let scenes = state.scenes.lock().unwrap().list().to_vec();
        Some((library, scenes))
    } else {
        None
    };

    let mut hub = state.hub.lock().unwrap();
    let id = hub.next_id;
    hub.next_id = hub.next_id.wrapping_add(1);
    hub.clients.insert(
        id,
        Client {
            role,
            tx: tx.clone(),
            alive: true,
        },
    );

    let mut initial: Vec<Value> = Vec::new();
    if let Some((library, scenes)) = snapshot {
        hub.desktop_epoch = hub.desktop_epoch.wrapping_add(1);
        hub.clear_gen = hub.clear_gen.wrapping_add(1);
        initial.push(json!({ "type": "library", "payload": library }));
        initial.push(json!({ "type": "scenes", "payload": scenes }));
        initial.push(json!({ "type": "state", "payload": hub.latest_state.clone() }));
    } else {
        initial.push(json!({ "type": "state", "payload": hub.latest_state.clone() }));
    }
    for value in initial {
        let _ = tx.send(Message::Text(value.to_string().into()));
    }

    let clients = ClientsMessage::new(hub.count(Role::Mixer), hub.count(Role::Desktop));
    let text = serde_json::to_string(&clients).unwrap();
    hub.broadcast_text(Some(Role::Desktop), &text);
    id
}

fn mark_alive(state: &Arc<AppState>, id: u64) {
    let mut hub = state.hub.lock().unwrap();
    if let Some(client) = hub.clients.get_mut(&id) {
        client.alive = true;
    }
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().map(|n| n != 0.0).unwrap_or(false),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

fn process_text(state: &Arc<AppState>, id: u64, role: Role, text: &str) {
    let Ok(message) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let kind = message.get("type").and_then(Value::as_str).unwrap_or("");
    match role {
        Role::Desktop => {
            if kind == "state" {
                let Some(payload) = message.get("payload") else { return };
                if !truthy(payload) {
                    return;
                }
                let out = json!({ "type": "state", "payload": payload }).to_string();
                let mut hub = state.hub.lock().unwrap();
                hub.latest_state = Some(payload.clone());
                hub.broadcast_text(Some(Role::Mixer), &out);
            }
        }
        Role::Mixer => {
            if kind == "command" {
                let Some(payload) = message.get("payload") else {
                    return;
                };
                if !truthy(payload) {
                    return;
                }
                let permission = state.access.read().unwrap().permission;
                if !command_allowed(permission, payload) {
                    return;
                }
                let out = json!({ "type": "command", "payload": payload }).to_string();
                let hub = state.hub.lock().unwrap();
                hub.broadcast_text(Some(Role::Desktop), &out);
            } else if kind == "ping" {
                let mut pong = json!({ "type": "pong" });
                if let Some(t) = message.get("t") {
                    pong["t"] = t.clone();
                }
                let hub = state.hub.lock().unwrap();
                if let Some(client) = hub.clients.get(&id) {
                    let _ = client.tx.send(Message::Text(pong.to_string().into()));
                }
            }
        }
    }
}

pub(crate) fn remove_client(state: &Arc<AppState>, id: u64) {
    let removed = {
        let mut hub = state.hub.lock().unwrap();
        let Some(client) = hub.clients.remove(&id) else {
            return;
        };
        if client.role == Role::Desktop {
            hub.clear_gen = hub.clear_gen.wrapping_add(1);
        }
        (
            client.role,
            hub.desktop_epoch,
            hub.clear_gen,
            hub.count(Role::Desktop),
        )
    };
    state.notify_clients();
    if removed.0 == Role::Desktop {
        let state = state.clone();
        let epoch = removed.1;
        let generation = removed.2;
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let mut hub = state.hub.lock().unwrap();
            if hub.desktop_epoch == epoch
                && hub.clear_gen == generation
                && hub.count(Role::Desktop) == 0
            {
                hub.latest_state = None;
                let out = json!({ "type": "state", "payload": null }).to_string();
                hub.broadcast_text(Some(Role::Mixer), &out);
            }
        });
    }
}

pub(crate) fn spawn_heartbeat(state: Arc<AppState>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut shutdown = state.shutdown.subscribe();
        let mut ticker = tokio::time::interval(Duration::from_secs(15));
        ticker.tick().await;
        loop {
            if *shutdown.borrow() {
                break;
            }
            tokio::select! {
                changed = shutdown.changed() => {
                    if changed.is_err() || *shutdown.borrow() {
                        break;
                    }
                }
                _ = ticker.tick() => {
                    let dead: Vec<u64> = {
                        let mut hub = state.hub.lock().unwrap();
                        let mut dead = Vec::new();
                        for (id, client) in hub.clients.iter_mut() {
                            if !client.alive {
                                dead.push(*id);
                                continue;
                            }
                            client.alive = false;
                            let _ = client.tx.send(Message::Ping(Bytes::new()));
                        }
                        dead
                    };
                    for id in dead {
                        {
                            let hub = state.hub.lock().unwrap();
                            if let Some(client) = hub.clients.get(&id) {
                                let _ = client.tx.send(Message::Close(None));
                            }
                        }
                        remove_client(&state, id);
                    }
                }
            }
        }
    })
}

fn command_allowed(permission: MixerPermission, payload: &Value) -> bool {
    match permission {
        MixerPermission::Full => true,
        MixerPermission::ReadOnly => false,
        MixerPermission::MixerOnly => match parse_command(payload) {
            Some(
                MixerCommand::Gain { .. }
                | MixerCommand::Mute { .. }
                | MixerCommand::Loop { .. }
                | MixerCommand::Seek { .. }
                | MixerCommand::Stop { .. }
                | MixerCommand::StopTrack { .. }
                | MixerCommand::FadeOut { .. }
                | MixerCommand::Master { .. }
                | MixerCommand::MasterMute { .. }
                | MixerCommand::StopAll,
            ) => true,
            _ => false,
        },
    }
}

pub(crate) fn kick_mixers(state: &Arc<AppState>, code: u16, reason: &str) {
    let ids: Vec<u64> = {
        let hub = state.hub.lock().unwrap();
        let mut ids = Vec::new();
        for (id, client) in &hub.clients {
            if client.role == Role::Mixer {
                let _ = client.tx.send(Message::Close(Some(CloseFrame {
                    code,
                    reason: reason.into(),
                })));
                ids.push(*id);
            }
        }
        ids
    };
    for id in ids {
        remove_client(state, id);
    }
}
