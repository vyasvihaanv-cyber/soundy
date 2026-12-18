use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use soundy_core::track_id;
use soundyd::{config_for, start_server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio_tungstenite::tungstenite::Message;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

struct HttpResponse {
    status: u16,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

impl HttpResponse {
    fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("response body is JSON")
    }
}

async fn read_response(mut stream: TcpStream) -> HttpResponse {
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap_or(0);
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("http headers end marker");
    let head = String::from_utf8_lossy(&raw[..split]).to_string();
    let body = raw[split + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    HttpResponse {
        status,
        headers,
        body,
    }
}

async fn send(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: &[u8]) -> HttpResponse {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    stream.flush().await.unwrap();
    read_response(stream).await
}

async fn get(port: u16, path: &str) -> HttpResponse {
    send(port, "GET", path, &[], &[]).await
}

async fn json(method: &str, port: u16, path: &str, value: &serde_json::Value) -> HttpResponse {
    send(
        port,
        method,
        path,
        &[("content-type", "application/json")],
        value.to_string().as_bytes(),
    )
    .await
}

fn temp_base(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "soundyd-it-{tag}-{}-{}",
        std::process::id(),
        soundy_core::random_hex(4)
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn wav(seconds: usize) -> Vec<u8> {
    let rate = 8000usize;
    let samples = rate * seconds;
    let mut bytes = Vec::with_capacity(44 + samples * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((36 + samples * 2) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&(rate as u32).to_le_bytes());
    bytes.extend_from_slice(&((rate * 2) as u32).to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&((samples * 2) as u32).to_le_bytes());
    for i in 0..samples {
        let sample = ((2.0 * std::f32::consts::PI * 110.0 * i as f32) / rate as f32).sin();
        bytes.extend_from_slice(&((sample * 8000.0) as i16).to_le_bytes());
    }
    bytes
}

fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let file = File::create(path).unwrap();
    let mut writer = ZipWriter::new(file);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    for (name, data) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap();
}

#[tokio::test]
async fn serves_library_ranges_pairing_and_webui() {
    let base = temp_base("basic");
    let lib = base.join("lib");
    fs::create_dir_all(lib.join("Drums")).unwrap();
    let kick = wav(2);
    fs::write(lib.join("Drums/Kick.wav"), &kick).unwrap();
    fs::write(lib.join("notes.txt"), b"not audio").unwrap();

    let handle = start_server(config_for(&lib, 0)).await.unwrap();
    let port = handle.info().port;

    let info = get(port, "/api/info").await;
    assert_eq!(info.status, 200);
    let info_json = info.json();
    assert_eq!(info_json["port"], port);
    assert_eq!(info_json["discovery"], serde_json::Value::Null);
    assert_eq!(info_json["apk"], serde_json::Value::Null);

    for path in ["/", "/mixer", "/mixer/"] {
        let response = get(port, path).await;
        assert_eq!(response.status, 200, "{path}");
        let ct = response.headers.get("content-type").map(String::as_str).unwrap_or("");
        assert!(ct.starts_with("text/html"), "{path} content-type={ct}");
        let body = String::from_utf8_lossy(&response.body);
        assert!(body.contains("Soundy Mixer"), "{path} must serve mixer WebUI");
    }

    for path in ["/unknown", "/index.html", "/api/unknown"] {
        let response = get(port, path).await;
        assert_eq!(response.status, 404, "{path}");
        assert!(
            !String::from_utf8_lossy(&response.body).contains("<html"),
            "{path} must not serve HTML"
        );
        assert!(response.json()["error"].is_string(), "{path}");
    }

    let library = get(port, "/api/library").await.json();
    let tracks = library["tracks"].as_array().unwrap();
    assert_eq!(tracks.len(), 1);
    let track = &tracks[0];
    let id = track["id"].as_str().unwrap();
    assert_eq!(id, track_id("Drums/Kick.wav"));
    assert_eq!(track["url"], format!("/api/audio/{id}"));

    // Full stream.
    let full = get(port, &format!("/api/audio/{id}")).await;
    assert_eq!(full.status, 200);
    assert_eq!(full.body, kick);
    assert_eq!(full.headers.get("content-type").unwrap(), "audio/wav");
    assert_eq!(full.headers.get("accept-ranges").unwrap(), "bytes");
    assert_eq!(full.headers.get("cache-control").unwrap(), "no-cache");

    // Explicit range.
    let range = send(port, "GET", &format!("/api/audio/{id}"), &[("range", "bytes=100-599")], &[]).await;
    assert_eq!(range.status, 206);
    assert_eq!(range.body, kick[100..600]);
    assert_eq!(
        range.headers.get("content-range").unwrap(),
        &format!("bytes 100-599/{}", kick.len())
    );

    // Suffix range.
    let suffix = send(port, "GET", &format!("/api/audio/{id}"), &[("range", "bytes=-64")], &[]).await;
    assert_eq!(suffix.status, 206);
    assert_eq!(suffix.body, kick[kick.len() - 64..]);

    // Open-ended range.
    let open = send(port, "GET", &format!("/api/audio/{id}"), &[("range", "bytes=32000-")], &[]).await;
    assert_eq!(open.status, 206);
    assert_eq!(open.body, kick[32000..]);

    // Unsatisfiable range.
    for header in ["bytes=999999-", "bytes=20-10", "bytes=-0"] {
        let bad = send(port, "GET", &format!("/api/audio/{id}"), &[("range", header)], &[]).await;
        assert_eq!(bad.status, 416, "{header}");
        assert_eq!(bad.headers.get("content-range").unwrap(), &format!("bytes */{}", kick.len()));
    }

    // Unknown id.
    assert_eq!(get(port, "/api/audio/0123456789ab").await.status, 404);

    // Pairing.
    let pairing = get(port, "/api/pairing").await.json();
    assert_eq!(pairing["port"], port);
    assert!(pairing["url"].as_str().unwrap().ends_with(&format!(":{port}/mixer")));
    assert!(pairing["qr"].as_str().unwrap().starts_with("data:image/svg+xml;base64,"));
    assert!(pairing["appUrl"].is_null());
    assert!(pairing["appQr"].is_null());
    assert_eq!(pairing["mixers"], 0);

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn scene_put_normalizes_persists_and_rejects_bad_shape() {
    let base = temp_base("scenes");
    let lib = base.join("lib");
    let handle = start_server(config_for(&lib, 0)).await.unwrap();
    let port = handle.info().port;

    let body = serde_json::json!({
        "scenes": [
            { "id": "drum01", "name": "  Drums  ", "tracks": ["0123456789ab", "bad", "0123456789ab", "ABCDEF012345"] },
            { "id": "drum01", "name": "DRUMS", "tracks": [] },
            { "name": "...", "tracks": [] },
            { "id": "x", "name": "Lights", "tracks": [] },
            { "id": "drum01", "name": "Second", "tracks": [] }
        ]
    });
    let response = json("PUT", port, "/api/scenes", &body).await;
    assert_eq!(response.status, 200);
    let data = response.json();
    assert_eq!(data["ok"], true);
    let scenes = data["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), 3);
    assert_eq!(scenes[0]["id"], "drum01");
    assert_eq!(scenes[0]["name"], "Drums");
    assert_eq!(scenes[0]["tracks"], serde_json::json!(["0123456789ab"]));
    assert_eq!(scenes[1]["name"], "Lights");
    let lights_id = scenes[1]["id"].as_str().unwrap();
    assert_ne!(lights_id, "x");
    assert_eq!(lights_id.len(), 10);
    assert_eq!(scenes[2]["name"], "Second");
    assert_ne!(scenes[2]["id"], lights_id);

    let disk: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(lib.join(".soundy/scenes.json")).unwrap()).unwrap();
    assert_eq!(disk["version"], 1);
    assert_eq!(disk["scenes"], data["scenes"]);

    let library = get(port, "/api/library").await.json();
    assert_eq!(library["scenes"], data["scenes"]);

    let bad = json("PUT", port, "/api/scenes", &serde_json::json!({ "scenes": "nope" })).await;
    assert_eq!(bad.status, 400);
    let bad2 = send(port, "PUT", "/api/scenes", &[("content-type", "application/json")], b"not json").await;
    assert!(bad2.status == 400 || bad2.status == 422);

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn import_for_script_merges_scenes_and_rejects_conflicts() {
    let base = temp_base("import");
    let lib = base.join("lib");
    fs::create_dir_all(&lib).unwrap();

    let old_id = track_id("Doors/Old.wav");
    let zip_path = base.join("Pack.zip");
    let one = wav(1);
    make_zip(
        &zip_path,
        &[
            ("Pack/Doors/New.wav", &one),
            ("Pack/Doors/Sub/Knock.ogg", b"ogg"),
            ("Pack/Windows/Open.mp3", b"mp3"),
            ("Pack/notes.txt", b"ignore"),
            ("Pack/__MACOSX/._junk.wav", b"ignore"),
            ("../../evil.wav", &one),
            ("C:/Windows/evil.wav", &one),
        ],
    );
    let zip_bytes = fs::read(&zip_path).unwrap();

    let handle = start_server(config_for(&lib, 0)).await.unwrap();
    let port = handle.info().port;

    // Seed a scene that should be merged with the imported "Doors" folder.
    let seeded = json(
        "PUT",
        port,
        "/api/scenes",
        &serde_json::json!({
            "scenes": [{ "id": "seed01", "name": "Doors", "tracks": [old_id] }]
        }),
    )
    .await;
    assert_eq!(seeded.status, 200);

    // Hold the import lock with a slow upload, then try a concurrent import.
    let mut slow = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head = format!(
        "POST /api/import?name=Slow HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Type: application/zip\r\nContent-Length: {}\r\n\r\n",
        zip_bytes.len()
    );
    slow.write_all(head.as_bytes()).await.unwrap();
    slow.write_all(&zip_bytes[..16]).await.unwrap();
    slow.flush().await.unwrap();
    tokio::time::sleep(Duration::from_millis(80)).await;

    let conflict = send(
        port,
        "POST",
        "/api/import?name=Other",
        &[("content-type", "application/zip")],
        &zip_bytes,
    )
    .await;
    assert_eq!(conflict.status, 409);
    assert!(conflict.json()["error"].as_str().unwrap().contains("import"));

    // Finish the slow import.
    slow.write_all(&zip_bytes[16..]).await.unwrap();
    slow.flush().await.unwrap();
    let slow_response = read_response(slow).await;
    assert_eq!(slow_response.status, 200, "{}", String::from_utf8_lossy(&slow_response.body));
    let slow_json = slow_response.json();
    assert_eq!(slow_json["ok"], true);
    assert_eq!(slow_json["imported"], 3);
    let scenes = slow_json["scenes"].as_array().unwrap();
    assert_eq!(scenes.len(), 2);
    assert_eq!(scenes[0]["name"], "Doors");
    assert_eq!(scenes[0]["id"], "seed01");
    assert_eq!(scenes[0]["created"], false);
    assert_eq!(scenes[0]["added"], 2);
    assert_eq!(scenes[1]["name"], "Windows");
    assert_eq!(scenes[1]["created"], true);
    assert_eq!(scenes[1]["added"], 1);

    // Files published, traversal and macOS junk ignored.
    assert!(lib.join("Doors/New.wav").is_file());
    assert!(lib.join("Doors/Sub/Knock.ogg").is_file());
    assert!(lib.join("Windows/Open.mp3").is_file());
    assert!(!lib.join("notes.txt").exists());
    assert!(!lib.join("evil.wav").exists());
    assert!(!base.join("evil.wav").exists());

    let library = get(port, "/api/library").await.json();
    assert_eq!(library["tracks"].as_array().unwrap().len(), 3);
    let stored = library["scenes"].as_array().unwrap();
    assert_eq!(stored.len(), 2);
    let door_tracks: Vec<&str> = stored[0]["tracks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(
        door_tracks,
        vec![
            old_id.as_str(),
            track_id("Doors/New.wav").as_str(),
            track_id("Doors/Sub/Knock.ogg").as_str(),
        ]
    );

    // The lock is released: re-importing the same zip merges without duplicating.
    let again = send(
        port,
        "POST",
        "/api/import?name=Pack.zip",
        &[("content-type", "application/zip")],
        &zip_bytes,
    )
    .await;
    assert_eq!(again.status, 200);
    let again_json = again.json();
    assert_eq!(again_json["scenes"][0]["created"], false);
    assert_eq!(again_json["scenes"][0]["added"], 0);
    assert_eq!(again_json["scenes"][1]["created"], false);
    assert_eq!(again_json["scenes"][1]["added"], 0);

    // Invalid zips are rejected cleanly and do not leave temp files in the library.
    let bad_zip = base.join("bad.zip");
    fs::write(&bad_zip, b"not a zip at all").unwrap();
    let bad = send(
        port,
        "POST",
        "/api/import?name=Bad.zip",
        &[("content-type", "application/zip")],
        &fs::read(&bad_zip).unwrap(),
    )
    .await;
    assert_eq!(bad.status, 400);
    assert!(bad.json()["error"].is_string());

    let no_audio = base.join("noaudio.zip");
    make_zip(&no_audio, &[("Pack/readme.txt", b"nothing")]);
    let no_audio_response = send(
        port,
        "POST",
        "/api/import",
        &[("content-type", "application/zip")],
        &fs::read(&no_audio).unwrap(),
    )
    .await;
    assert_eq!(no_audio_response.status, 400);
    assert!(no_audio_response.json()["error"].as_str().unwrap().contains("No audio"));
    assert!(fs::read_dir(&lib).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().starts_with(".import-")));

    let empty = send(port, "POST", "/api/import", &[("content-type", "application/zip")], &[]).await;
    assert_eq!(empty.status, 400);
    assert!(!empty.json()["error"].as_str().unwrap().is_empty());

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn rejects_imports_over_one_gigabyte_before_reading_the_body() {
    let base = temp_base("toolarge");
    let lib = base.join("lib");
    let handle = start_server(config_for(&lib, 0)).await.unwrap();
    let port = handle.info().port;

    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let head = format!(
        "POST /api/import?name=Huge.zip HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
        soundy_core::MAX_IMPORT_BYTES + 1
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.flush().await.unwrap();
    let response = tokio::time::timeout(Duration::from_secs(5), read_response(stream))
        .await
        .expect("server answers without waiting for a 1 GB body");
    assert_eq!(response.status, 413);
    assert!(response.json()["error"].as_str().unwrap().contains("1 GB"));

    // And the lock is free afterwards.
    let bad = send(port, "POST", "/api/import", &[], b"nope").await;
    assert_eq!(bad.status, 400);

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn websocket_hub_relays_state_and_commands() {
    let base = temp_base("ws");
    let lib = base.join("lib");
    let handle = start_server(config_for(&lib, 0)).await.unwrap();
    let port = handle.info().port;

    let (mut desktop, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?role=desktop"))
        .await
        .unwrap();
    let first = desktop.next().await.unwrap().unwrap();
    let first_text = first.into_text().unwrap();
    assert!(first_text.contains("\"type\":\"library\""), "{first_text}");
    let _ = desktop.next().await.unwrap().unwrap(); // scenes
    let _ = desktop.next().await.unwrap().unwrap(); // state

    let (mut mixer, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?role=mixer"))
        .await
        .unwrap();
    let mixer_first = mixer.next().await.unwrap().unwrap().into_text().unwrap();
    let mixer_first: serde_json::Value = serde_json::from_str(&mixer_first).unwrap();
    assert_eq!(mixer_first["type"], "state");
    assert!(mixer_first["payload"].is_null());

    // Wait for the clients broadcast on desktop.
    let mut saw_clients = false;
    for _ in 0..4 {
        let text = tokio::time::timeout(Duration::from_secs(2), desktop.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "clients" && value["mixers"] == 1 && value["desktops"] == 1 {
            saw_clients = true;
            break;
        }
    }
    assert!(saw_clients, "desktop should see both clients connected");

    let state = serde_json::json!({
        "type": "state",
        "payload": { "master": 0.7, "tracks": [], "scene": { "key": null, "label": "No scene", "index": 0, "total": 0 }, "nextScene": null, "libraryCount": 0, "sentAt": 1 }
    });
    desktop
        .send(Message::Text(state.to_string().into()))
        .await
        .unwrap();
    let relayed = tokio::time::timeout(Duration::from_secs(2), mixer.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap()
        .into_text()
        .unwrap();
    let relayed: serde_json::Value = serde_json::from_str(&relayed).unwrap();
    assert_eq!(relayed["type"], "state");
    assert_eq!(relayed["payload"]["master"], 0.7);

    // A late mixer gets the cached state immediately.
    let (mut late, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?role=mixer"))
        .await
        .unwrap();
    let late_text = late.next().await.unwrap().unwrap().into_text().unwrap();
    let late_value: serde_json::Value = serde_json::from_str(&late_text).unwrap();
    assert_eq!(late_value["payload"]["master"], 0.7);

    // Commands go to desktops only.
    mixer
        .send(Message::Text(
            r#"{"type":"command","payload":{"action":"master","value":0.25}}"#.into(),
        ))
        .await
        .unwrap();
    let command = loop {
        let text = tokio::time::timeout(Duration::from_secs(2), desktop.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "command" {
            break value;
        }
    };
    assert_eq!(command["payload"]["action"], "master");
    assert_eq!(command["payload"]["value"], 0.25);

    // Ping gets a pong with the same token.
    mixer
        .send(Message::Text(r#"{"type":"ping","t":99}"#.into()))
        .await
        .unwrap();
    let pong = loop {
        let text = tokio::time::timeout(Duration::from_secs(2), mixer.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        if value["type"] == "pong" {
            break value;
        }
    };
    assert_eq!(pong["t"], 99);

    // Closing the desktop clears the mixer's cached state after the grace period.
    desktop.close(None).await.unwrap();
    drop(desktop);
    let cleared = tokio::time::timeout(Duration::from_secs(4), async {
        loop {
            let text = mixer.next().await.unwrap().unwrap().into_text().unwrap();
            let value: serde_json::Value = serde_json::from_str(&text).unwrap();
            if value["type"] == "state" && value["payload"].is_null() {
                return true;
            }
        }
    })
    .await;
    assert_eq!(cleared, Ok(true));

    let _ = late.close(None).await;
    let _ = mixer.close(None).await;
    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn serves_apk_when_configured() {
    let base = temp_base("apk");
    let lib = base.join("lib");
    let apk = base.join("soundy-mixer.apk");
    let apk_bytes = b"PK\x03\x04 pretend this is a signed apk";
    fs::write(&apk, apk_bytes).unwrap();

    let mut config = config_for(&lib, 0);
    config.apk_path = Some(apk.clone());
    let handle = start_server(config).await.unwrap();
    let port = handle.info().port;

    let info = get(port, "/api/info").await.json();
    assert_eq!(info["apk"]["url"], "/soundy-mixer.apk");
    assert_eq!(info["apk"]["bytes"], apk_bytes.len());

    let download = get(port, "/soundy-mixer.apk").await;
    assert_eq!(download.status, 200);
    assert_eq!(download.body, apk_bytes);
    assert_eq!(
        download.headers.get("content-type").unwrap(),
        "application/vnd.android.package-archive"
    );
    assert!(download.headers.get("content-disposition").unwrap().contains("Soundy-Mixer.apk"));
    assert_eq!(download.headers.get("cache-control").unwrap(), "no-cache");

    let pairing = get(port, "/api/pairing").await.json();
    assert!(pairing["appUrl"].as_str().unwrap().ends_with("/soundy-mixer.apk"));
    assert!(pairing["appQr"].as_str().unwrap().starts_with("data:image/svg+xml;base64,"));

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn udp_discovery_answers_probes_with_lan_url() {
    let base = temp_base("discovery");
    let lib = base.join("lib");
    let mut config = config_for(&lib, 0);
    config.discovery = true;
    config.version = "9.9.9-test".to_string();
    let handle = start_server(config).await.unwrap();
    let info = handle.info().clone();

    if let Some(discovery_port) = info.discovery_port {
        let socket = UdpSocket::bind(("127.0.0.1", 0)).await.unwrap();
        socket.send_to(br#"{"soundy":"discover"}"#, ("127.0.0.1", discovery_port)).await.unwrap();
        let mut buf = [0u8; 2048];
        let (len, _) = tokio::time::timeout(Duration::from_secs(3), socket.recv_from(&mut buf))
            .await
            .expect("discovery reply arrives")
            .unwrap();
        let reply: serde_json::Value = serde_json::from_slice(&buf[..len]).unwrap();
        assert_eq!(reply["app"], "soundy");
        assert_eq!(reply["port"], info.port);
        assert_eq!(reply["version"], "9.9.9-test");
        assert!(reply["url"].as_str().unwrap().ends_with(&format!(":{}/mixer", info.port)));
    }

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn track_edit_order_settings_and_delete_update_scenes_and_disk() {
    let base = temp_base("trackedit");
    let lib = base.join("lib");
    fs::create_dir_all(lib.join("Doors")).unwrap();
    let wav_bytes = wav(1);
    fs::write(lib.join("Doors/Creak.wav"), &wav_bytes).unwrap();
    fs::write(lib.join("Bell.wav"), &wav_bytes).unwrap();

    let handle = start_server(config_for(&lib, 0)).await.unwrap();
    let port = handle.info().port;

    let creak_id = track_id("Doors/Creak.wav");
    let bell_id = track_id("Bell.wav");
    let scene_put = json(
        "PUT",
        port,
        "/api/scenes",
        &serde_json::json!({
            "scenes": [{
                "id": "scene1",
                "name": "Act 1",
                "tracks": [creak_id, bell_id],
                "note": "Cue lights on door creak"
            }]
        }),
    )
    .await;
    assert_eq!(scene_put.status, 200);

    let order_put = json(
        "PUT",
        port,
        "/api/tracks/order",
        &serde_json::json!({ "order": [bell_id, creak_id] }),
    )
    .await;
    assert_eq!(order_put.status, 200);

    let edit_res = json(
        "POST",
        port,
        &format!("/api/tracks/{creak_id}/edit"),
        &serde_json::json!({
            "name": "Heavy Creak",
            "folder": "Act 1/SFX",
            "gain": 0.65,
            "looping": true,
            "fadeIn": 0.5,
            "fadeOut": 1.25,
            "delaySecs": 2.0,
            "duckRole": "duckOthers",
            "duckDepth": 0.3,
            "hotkey": "F2",
            "eq": { "enabled": true, "lowDb": 3.5, "midDb": -2.0, "highDb": 1.5 },
            "normalizeDb": -4.5,
            "note": "Wait for actor step",
            "bookmarks": [{ "label": "Squeak", "timeSecs": 0.4 }]
        }),
    )
    .await;
    assert_eq!(edit_res.status, 200);
    let edit_json = edit_res.json();
    let new_id = track_id("Act 1/SFX/Heavy Creak.wav");
    assert_eq!(edit_json["track"]["id"], new_id);
    assert_eq!(edit_json["track"]["name"], "Heavy Creak");
    assert_eq!(edit_json["track"]["folder"], "Act 1/SFX");
    assert!(lib.join("Act 1/SFX/Heavy Creak.wav").is_file());
    assert!(!lib.join("Doors/Creak.wav").exists());
    assert_eq!(edit_json["scenes"][0]["tracks"], serde_json::json!([new_id, bell_id]));
    assert_eq!(edit_json["scenes"][0]["note"], "Cue lights on door creak");
    assert_eq!(edit_json["config"]["order"], serde_json::json!([bell_id, new_id]));
    let saved = &edit_json["config"]["settings"][&new_id];
    assert_eq!(saved["looping"], true);
    assert_eq!(saved["fadeOut"], 1.25);
    assert_eq!(saved["delaySecs"], 2.0);
    assert_eq!(saved["duckRole"], "duckOthers");
    assert_eq!(saved["hotkey"], "F2");
    assert_eq!(saved["eq"]["enabled"], true);
    assert_eq!(saved["eq"]["lowDb"], 3.5);
    assert_eq!(saved["normalizeDb"], -4.5);
    assert_eq!(saved["note"], "Wait for actor step");
    assert_eq!(saved["bookmarks"][0]["label"], "Squeak");

    let clear_norm_res = json(
        "POST",
        port,
        &format!("/api/tracks/{new_id}/edit"),
        &serde_json::json!({ "clearNormalize": true }),
    )
    .await;
    assert_eq!(clear_norm_res.status, 200);
    assert!(clear_norm_res.json()["config"]["settings"][&new_id]["normalizeDb"].is_null());

    let del_res = send(port, "DELETE", &format!("/api/tracks/{new_id}"), &[], &[]).await;
    assert_eq!(del_res.status, 200);
    assert!(!lib.join("Act 1/SFX/Heavy Creak.wav").exists());
    let lib_after = get(port, "/api/library").await.json();
    assert_eq!(lib_after["tracks"].as_array().unwrap().len(), 1);
    assert_eq!(lib_after["scenes"][0]["tracks"], serde_json::json!([bell_id]));
    assert_eq!(lib_after["scenes"][0]["note"], "Cue lights on door creak");

    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn pin_auth_permissions_and_show_export_work_end_to_end() {
    let base = temp_base("access-export");
    let lib = base.join("lib");
    fs::create_dir_all(lib.join("Cue")).unwrap();
    fs::write(lib.join("Cue/Chime.wav"), wav(1)).unwrap();

    let mut cfg = config_for(&lib, 0);
    cfg.pairing_pin = Some("1234".to_string());
    cfg.permission = soundy_core::MixerPermission::MixerOnly;
    let handle = start_server(cfg).await.unwrap();
    let port = handle.info().port;

    let info = get(port, "/api/info").await.json();
    assert_eq!(info["pinRequired"], true);
    assert_eq!(info["permission"], "mixerOnly");

    let pairing = get(port, "/api/pairing").await.json();
    assert!(pairing["url"].as_str().unwrap().ends_with("?pin=1234"));

    // Connect desktop first.
    let (mut desktop, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?role=desktop"))
            .await
            .unwrap();
    let _ = desktop.next().await.unwrap();
    let _ = desktop.next().await.unwrap();
    let _ = desktop.next().await.unwrap();

    // Missing/bad PIN mixer receives Close(4001).
    let (mut bad_mixer, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?role=mixer&pin=9999"))
            .await
            .unwrap();
    let closed = tokio::time::timeout(Duration::from_secs(2), bad_mixer.next())
        .await
        .unwrap();
    match closed {
        Some(Ok(Message::Close(Some(frame)))) => assert_eq!(u16::from(frame.code), 4001),
        other => panic!("expected Close(4001), got {other:?}"),
    }

    // Valid PIN connects cleanly; MixerOnly blocks `play` but relays `master`.
    let (mut mixer, _) =
        tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{port}/ws?role=mixer&pin=1234"))
            .await
            .unwrap();
    let _ = mixer.next().await.unwrap();
    mixer
        .send(Message::Text(
            r#"{"type":"command","payload":{"action":"play","trackId":"0123456789ab"}}"#.into(),
        ))
        .await
        .unwrap();
    mixer
        .send(Message::Text(
            r#"{"type":"command","payload":{"action":"master","value":0.42}}"#.into(),
        ))
        .await
        .unwrap();
    let cmd = loop {
        let text = tokio::time::timeout(Duration::from_secs(2), desktop.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap()
            .into_text()
            .unwrap();
        let val: serde_json::Value = serde_json::from_str(&text).unwrap();
        if val["type"] == "command" {
            break val;
        }
    };
    assert_eq!(cmd["payload"]["action"], "master");
    assert_eq!(cmd["payload"]["value"], 0.42);

    // Local POST /api/access updates to ReadOnly and clears PIN.
    let acc = json(
        "POST",
        port,
        "/api/access",
        &serde_json::json!({ "pin": "", "permission": "readOnly" }),
    )
    .await;
    assert_eq!(acc.status, 200);
    assert_eq!(acc.json()["pinRequired"], false);
    assert_eq!(acc.json()["permission"], "readOnly");

    // GET /api/export returns a valid zip containing our audio file.
    let exported = get(port, "/api/export").await;
    assert_eq!(exported.status, 200);
    assert_eq!(exported.headers.get("content-type").unwrap(), "application/zip");
    assert!(exported.body.starts_with(b"PK\x03\x04"));

    let _ = desktop.close(None).await;
    let _ = mixer.close(None).await;
    handle.shutdown().await;
    let _ = fs::remove_dir_all(&base);
}
