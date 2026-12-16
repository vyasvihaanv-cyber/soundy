//! REST correctness checks, load hammering and import/lock scenarios.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use soundy_core::{
    clean_name, track_id, ImportResponse, InfoResponse, LibraryResponse, PairingResponse, Scene,
    Track, MAX_IMPORT_BYTES,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::task::JoinSet;

use crate::metrics::{Metrics, Rng};
use crate::report::Checks;
use crate::setup::{make_zip, rel_track_id};
use crate::Target;

fn snippet(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let trimmed: String = text.chars().take(180).collect();
    trimmed
}

fn looks_like_html(bytes: &[u8]) -> bool {
    let lower = String::from_utf8_lossy(bytes).to_ascii_lowercase();
    lower.contains("<html")
        || lower.contains("<!doctype")
        || lower.contains("<script")
        || lower.contains("<body")
        || lower.contains("<div")
}

fn is_lower_hex_12(value: &str) -> bool {
    value.len() == 12 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_scene_id(id: &str) -> bool {
    (6..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Client call returning status, lowercase headers and the full body.
pub async fn http_call(
    client: &reqwest::Client,
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<Vec<u8>>,
) -> Result<(u16, HashMap<String, String>, Vec<u8>), String> {
    let method = reqwest::Method::from_bytes(method.as_bytes()).map_err(|err| err.to_string())?;
    let mut request = client.request(method, url);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if let Some(body) = body {
        request = request.body(body);
    }
    let response = request.send().await.map_err(|err| format!("request {url}: {err}"))?;
    let status = response.status().as_u16();
    let mut map = HashMap::new();
    for (name, value) in response.headers() {
        map.insert(
            name.as_str().to_ascii_lowercase(),
            value.to_str().unwrap_or("").to_string(),
        );
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|err| format!("read body {url}: {err}"))?
        .to_vec();
    Ok((status, map, bytes))
}

async fn get_json<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    target: &Target,
    path: &str,
) -> Result<(u16, T), String> {
    let (status, _, body) = http_call(client, "GET", &format!("{}{path}", target.base), &[], None).await?;
    let value = serde_json::from_slice::<T>(&body)
        .map_err(|err| format!("GET {path}: invalid JSON ({err}): {}", snippet(&body)))?;
    Ok((status, value))
}

pub async fn fetch_info(client: &reqwest::Client, target: &Target) -> Result<InfoResponse, String> {
    let (status, info) = get_json::<InfoResponse>(client, target, "/api/info").await?;
    if status != 200 {
        return Err(format!("GET /api/info -> {status}"));
    }
    Ok(info)
}

pub async fn fetch_library(client: &reqwest::Client, target: &Target) -> Result<LibraryResponse, String> {
    let (status, library) = get_json::<LibraryResponse>(client, target, "/api/library").await?;
    if status != 200 {
        return Err(format!("GET /api/library -> {status}"));
    }
    Ok(library)
}

fn validate_scenes_list(scenes: &[Scene]) -> Result<(), String> {
    let mut names = HashSet::new();
    let mut ids = HashSet::new();
    for (idx, scene) in scenes.iter().enumerate() {
        if scene.name.is_empty() || scene.name.trim() != scene.name || scene.name.chars().count() > 60 {
            return Err(format!("scene {idx} name {:?} is not normalised", scene.name));
        }
        if !names.insert(scene.name.to_lowercase()) {
            return Err(format!("scene {idx} duplicate name {:?}", scene.name));
        }
        if !valid_scene_id(&scene.id) || !ids.insert(scene.id.clone()) {
            return Err(format!("scene {idx} bad id {:?}", scene.id));
        }
        let mut seen = HashSet::new();
        for id in &scene.tracks {
            if !is_lower_hex_12(id) || !seen.insert(id.clone()) {
                return Err(format!("scene {idx} has invalid/duplicate track id {id:?}"));
            }
        }
    }
    Ok(())
}

fn validate_put_response(value: &Value, expected: &[(Option<String>, String, Vec<String>)]) -> Result<(), String> {
    if value.get("ok") != Some(&Value::Bool(true)) {
        return Err(format!("ok != true: {}", snippet(value.to_string().as_bytes())));
    }
    let scenes = value
        .get("scenes")
        .and_then(Value::as_array)
        .ok_or_else(|| "response has no scenes array".to_string())?;
    if scenes.len() != expected.len() {
        return Err(format!("scene count {} != expected {}", scenes.len(), expected.len()));
    }
    let mut ids = HashSet::new();
    for (idx, (got, (want_id, want_name, want_tracks))) in scenes.iter().zip(expected).enumerate() {
        let name = got.get("name").and_then(Value::as_str).unwrap_or("");
        if name != want_name {
            return Err(format!("scene {idx} name {name:?} != {want_name:?}"));
        }
        let id = got.get("id").and_then(Value::as_str).unwrap_or("");
        if !valid_scene_id(id) {
            return Err(format!("scene {idx} invalid id {id:?}"));
        }
        if !ids.insert(id.to_string()) {
            return Err(format!("scene {idx} duplicate id {id:?}"));
        }
        match want_id {
            Some(want) => {
                if id != want {
                    return Err(format!("scene {idx} id {id:?} != provided {want:?}"));
                }
            }
            None => {
                // Invalid or duplicate input ids are regenerated as 10-hex ids.
                if !(is_lower_hex_12(id) || (id.len() == 10 && id.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))) {
                    return Err(format!("scene {idx} invalid id was not regenerated: {id:?}"));
                }
            }
        }
        let got_tracks: Vec<&str> = got
            .get("tracks")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("scene {idx} has no tracks array"))?
            .iter()
            .map(|value| value.as_str().unwrap_or(""))
            .collect();
        let wanted: Vec<&str> = want_tracks.iter().map(String::as_str).collect();
        if got_tracks != wanted {
            return Err(format!("scene {idx} tracks {got_tracks:?} != {wanted:?}"));
        }
    }
    Ok(())
}

const SCENE_NAME_POOL: &[&str] = &[
    "Doors",
    "Windows",
    "Drums",
    "Footsteps",
    "Voices",
    "FX",
    "  Pad  Rack  ",
    "...Claps",
    "Bass: Subs?",
    "  Voices  ",
];

/// Builds a PUT /api/scenes body with dirty-but-valid input plus the expected
/// normalised result.
fn build_scenes_payload(rng: &mut Rng, tracks: &[Track]) -> (Value, Vec<(Option<String>, String, Vec<String>)>) {
    let count = 2 + rng.below(3);
    let start = rng.below(SCENE_NAME_POOL.len());
    let mut used_names: HashSet<String> = HashSet::new();
    let mut used_ids: HashSet<String> = HashSet::new();
    let mut expected = Vec::new();
    let mut scenes_json: Vec<Value> = Vec::new();
    let mut first_raw: Option<String> = None;

    for i in 0..count {
        let mut chosen: Option<(&str, String)> = None;
        for step in 0..SCENE_NAME_POOL.len() {
            let candidate = SCENE_NAME_POOL[(start + i + step) % SCENE_NAME_POOL.len()];
            let cleaned = clean_name(candidate);
            if !cleaned.is_empty() && !used_names.contains(&cleaned.to_lowercase()) {
                chosen = Some((candidate, cleaned));
                break;
            }
        }
        let (raw_name, cleaned) = match chosen {
            Some(pair) => (pair.0.to_string(), pair.1),
            None => {
                let raw = format!("Extra Scene {}", i + 1);
                let cleaned = clean_name(&raw);
                (raw, cleaned)
            }
        };
        used_names.insert(cleaned.to_lowercase());
        if first_raw.is_none() {
            first_raw = Some(raw_name.clone());
        }

        let mut raw_tracks: Vec<String> = Vec::new();
        let mut want_tracks: Vec<String> = Vec::new();
        let mut seen = HashSet::new();
        let track_count = 1 + rng.below(4);
        for _ in 0..track_count {
            let id = rng.pick(tracks).id.clone();
            if seen.insert(id.clone()) {
                want_tracks.push(id.clone());
            }
            raw_tracks.push(id);
        }
        if rng.below(2) == 0 {
            raw_tracks.push("ABCDEF012345".to_string()); // uppercase, invalid
        }
        if rng.below(2) == 0 {
            raw_tracks.push("not-a-track".to_string());
        }

        let (id_json, expected_id): (String, Option<String>) = if rng.below(7) == 0 {
            ("x".to_string(), None) // too short -> server generates
        } else {
            let id = format!("st{:04x}{:02x}", rng.next() & 0xffff, i);
            if used_ids.insert(id.clone()) {
                (id.clone(), Some(id))
            } else {
                (id, None) // duplicate -> server generates
            }
        };

        scenes_json.push(json!({
            "id": id_json,
            "name": raw_name,
            "tracks": raw_tracks,
        }));
        expected.push((expected_id, cleaned, want_tracks));
    }

    if let Some(raw) = first_raw {
        if rng.below(2) == 0 {
            // Duplicate (case-insensitive, after cleaning) scene is dropped.
            scenes_json.push(json!({
                "id": "dupe0001",
                "name": format!("  {raw} "),
                "tracks": [],
            }));
        }
    }
    if rng.below(2) == 0 {
        scenes_json.push(json!({ "id": "empty001", "name": "   ...", "tracks": [] }));
        scenes_json.push(json!("not an object"));
    }
    (json!({ "scenes": scenes_json }), expected)
}

const OP_CATEGORIES: [&str; 10] = [
    "REST GET /api/library",
    "REST GET /api/info",
    "REST GET /api/pairing",
    "REST PUT /api/scenes",
    "REST GET /api/audio/:id (full)",
    "REST GET audio Range 0-N",
    "REST GET audio Range mid",
    "REST GET audio Range suffix",
    "REST GET audio Range 416",
    "REST GET /mixer WebUI & 404 JSON",
];

async fn do_op(
    op: usize,
    client: &reqwest::Client,
    target: &Target,
    tracks: &[Track],
    small: &[usize],
    full_pool: &[usize],
    rng: &mut Rng,
    iter: usize,
) -> Result<(), String> {
    match op {
        0 => {
            let (status, headers, body) =
                http_call(client, "GET", &format!("{}/api/library", target.base), &[], None).await?;
            if status != 200 {
                return Err(format!("status {status}: {}", snippet(&body)));
            }
            require_json(&headers)?;
            if looks_like_html(&body) {
                return Err("library response looks like HTML".to_string());
            }
            let library: LibraryResponse =
                serde_json::from_slice(&body).map_err(|err| format!("bad library JSON: {err}"))?;
            if library.tracks.is_empty() {
                return Err("library tracks empty".to_string());
            }
            for track in &library.tracks {
                if !is_lower_hex_12(&track.id) || track.url != format!("/api/audio/{}", track.id) {
                    return Err(format!("bad track shape: {:?}", track.id));
                }
            }
            validate_scenes_list(&library.scenes)
        }
        1 => {
            let (status, _, body) =
                http_call(client, "GET", &format!("{}/api/info", target.base), &[], None).await?;
            if status != 200 {
                return Err(format!("status {status}: {}", snippet(&body)));
            }
            if looks_like_html(&body) {
                return Err("info response looks like HTML".to_string());
            }
            let info: InfoResponse =
                serde_json::from_slice(&body).map_err(|err| format!("bad info JSON: {err}"))?;
            if info.port != target.port || info.version.is_empty() || info.library_dir.is_empty() {
                return Err(format!("unexpected info: port={} version={:?}", info.port, info.version));
            }
            Ok(())
        }
        2 => {
            let (status, _, body) =
                http_call(client, "GET", &format!("{}/api/pairing", target.base), &[], None).await?;
            if status != 200 {
                return Err(format!("status {status}: {}", snippet(&body)));
            }
            let pairing: PairingResponse =
                serde_json::from_slice(&body).map_err(|err| format!("bad pairing JSON: {err}"))?;
            if pairing.port != target.port
                || !pairing.url.ends_with(&format!(":{}/mixer", target.port))
                || !pairing.qr.starts_with("data:image/svg+xml;base64,")
            {
                return Err(format!("unexpected pairing: port={} url={:?}", pairing.port, pairing.url));
            }
            Ok(())
        }
        3 => {
            let (payload, expected) = build_scenes_payload(rng, tracks);
            let (status, _, body) = http_call(
                client,
                "PUT",
                &format!("{}/api/scenes", target.base),
                &[("content-type", "application/json")],
                Some(payload.to_string().into_bytes()),
            )
            .await?;
            if status != 200 {
                return Err(format!("status {status}: {}", snippet(&body)));
            }
            let value: Value =
                serde_json::from_slice(&body).map_err(|err| format!("bad PUT JSON: {err}"))?;
            validate_put_response(&value, &expected)
        }
        4 => {
            let track = &tracks[full_pool[rng.below(full_pool.len())]];
            let (status, headers, body) =
                http_call(client, "GET", &format!("{}{}", target.base, track.url), &[], None).await?;
            if status != 200 {
                return Err(format!("status {status}: {}", snippet(&body)));
            }
            let content_type = headers.get("content-type").map(String::as_str).unwrap_or("");
            if !(content_type.starts_with("audio/") || content_type == "application/octet-stream") {
                return Err(format!("unexpected content-type {content_type:?}"));
            }
            if headers.get("content-length").map(String::as_str) != Some(track.bytes.to_string().as_str()) {
                return Err(format!("content-length mismatch for {}", track.rel));
            }
            if headers.get("accept-ranges").map(String::as_str) != Some("bytes")
                || headers.get("cache-control").map(String::as_str) != Some("no-cache")
            {
                return Err(format!("missing accept-ranges/cache-control for {}", track.rel));
            }
            if body.len() as u64 != track.bytes {
                return Err(format!("body {} bytes != {}", body.len(), track.bytes));
            }
            if track.ext == "wav" && !body.starts_with(b"RIFF") {
                return Err(format!("wav {} does not start with RIFF", track.rel));
            }
            Ok(())
        }
        5 | 6 | 7 | 8 => {
            let track = &tracks[small[rng.below(small.len())]];
            let len = track.bytes;
            if len == 0 {
                return Err("zero-length track in audio pool".to_string());
            }
            let (range, want_status, want_range) = match op {
                5 => {
                    let end = (len - 1).min(1023);
                    (format!("bytes=0-{end}"), 206, format!("bytes 0-{end}/{len}"))
                }
                6 => {
                    let start = len / 3;
                    let end = (len - 1).min(start + 2047);
                    (format!("bytes={start}-{end}"), 206, format!("bytes {start}-{end}/{len}"))
                }
                7 => {
                    let count = len.min(256);
                    let start = len - count;
                    (format!("bytes=-{count}"), 206, format!("bytes {start}-{}/{len}", len - 1))
                }
                _ => (format!("bytes={len}-"), 416, format!("bytes */{len}")),
            };
            let (status, headers, body) = http_call(
                client,
                "GET",
                &format!("{}{}", target.base, track.url),
                &[("range", range.as_str())],
                None,
            )
            .await?;
            if status != want_status {
                return Err(format!("Range {range} on {} bytes -> status {status}, want {want_status}", track.rel));
            }
            if headers.get("content-range").map(String::as_str) != Some(want_range.as_str()) {
                return Err(format!(
                    "Range {range} -> content-range {:?}, want {want_range:?}",
                    headers.get("content-range")
                ));
            }
            let want_len = match op {
                5 => (len - 1).min(1023) + 1,
                6 => (len - 1).min(len / 3 + 2047) - len / 3 + 1,
                7 => len.min(256),
                _ => 0,
            };
            if body.len() as u64 != want_len {
                return Err(format!("Range {range} body {} bytes != {want_len}", body.len()));
            }
            Ok(())
        }
        _ => {
            if iter % 2 == 0 {
                let (status, headers, body) =
                    http_call(client, "GET", &format!("{}/mixer", target.base), &[], None).await?;
                if status != 200 {
                    return Err(format!("/mixer -> status {status}, want 200"));
                }
                let ct = headers.get("content-type").map(String::as_str).unwrap_or("");
                if !ct.starts_with("text/html") {
                    return Err(format!("/mixer -> content-type {ct:?}, want text/html"));
                }
                if !looks_like_html(&body) {
                    return Err("/mixer body does not look like HTML".to_string());
                }
                Ok(())
            } else {
                let path = "/api/does-not-exist";
                let (status, headers, body) =
                    http_call(client, "GET", &format!("{}{}", target.base, path), &[], None).await?;
                if status != 404 {
                    return Err(format!("{path} -> status {status}, want 404"));
                }
                require_json(&headers)?;
                if looks_like_html(&body) {
                    return Err(format!("{path} served HTML: {}", snippet(&body)));
                }
                let value: Value = serde_json::from_slice(&body)
                    .map_err(|err| format!("{path}: bad error JSON: {err}"))?;
                if value.get("error").and_then(Value::as_str).unwrap_or("").is_empty() {
                    return Err(format!("{path}: error message missing"));
                }
                Ok(())
            }
        }
    }
}

fn require_json(headers: &HashMap<String, String>) -> Result<(), String> {
    let content_type = headers.get("content-type").map(String::as_str).unwrap_or("");
    if !content_type.starts_with("application/json") {
        return Err(format!("expected application/json, got {content_type:?}"));
    }
    Ok(())
}

/// Runs the mixed REST workload across worker tasks.
pub async fn run_rest_load(
    client: &reqwest::Client,
    target: &Target,
    tracks: &[Track],
    workers: usize,
    iters: usize,
    seed: u64,
) -> Metrics {
    let mut metrics = Metrics::new();
    let tracks = Arc::new(tracks.to_vec());
    let audio_pool: Vec<usize> = {
        let small: Vec<usize> = tracks
            .iter()
            .enumerate()
            .filter(|(_, track)| track.bytes > 0 && track.bytes <= 262_144)
            .map(|(idx, _)| idx)
            .collect();
        if small.is_empty() {
            tracks
                .iter()
                .enumerate()
                .filter(|(_, track)| track.bytes > 0)
                .map(|(idx, _)| idx)
                .collect()
        } else {
            small
        }
    };
    let audio_pool = Arc::new(audio_pool);
    let has_audio = !audio_pool.is_empty();

    let mut set = JoinSet::new();
    for worker in 0..workers {
        let client = client.clone();
        let target = target.clone();
        let tracks = tracks.clone();
        let audio_pool = audio_pool.clone();
        set.spawn(async move {
            let mut local = Metrics::new();
            let mut rng = Rng::new(seed ^ ((worker as u64 + 1).wrapping_mul(0x9e37_79b9_7f4a_7c15)));
            for iter in 0..iters {
                let mut op = (worker * 3 + iter * 7 + (iter / 3) + worker * iter % 2) % 10;
                if (4..=8).contains(&op) && !has_audio {
                    op = 0;
                }
                let category = OP_CATEGORIES[op];
                let started = Instant::now();
                let result = do_op(op, &client, &target, &tracks, &audio_pool, &audio_pool, &mut rng, iter).await;
                let micros = started.elapsed().as_micros() as u64;
                match result {
                    Ok(()) => local.record(category, true, micros, None),
                    Err(err) => local.record(category, false, micros, Some(err)),
                }
            }
            local
        });
    }
    while let Some(joined) = set.join_next().await {
        match joined {
            Ok(local) => metrics.merge(local),
            Err(err) => metrics.record("REST worker", false, 0, Some(format!("worker panicked: {err}"))),
        }
    }
    metrics
}

// ---- Correctness checks that do not depend on load ------------------------

pub async fn consistency_checks(
    client: &reqwest::Client,
    target: &Target,
    info: &InfoResponse,
    tracks: &[Track],
    checks: &mut Checks,
) -> Result<(), String> {
    checks.check(
        "GET /api/info shape and port",
        info.port == target.port && !info.version.is_empty() && !info.library_dir.is_empty(),
        format!(
            "port={} version={} libraryDir={} discovery={:?}",
            info.port, info.version, info.library_dir, info.discovery
        ),
    );

    // / and /mixer serve the phone browser WebUI; unknown routes return 404 JSON.
    let mut webui_ok = true;
    let mut webui_detail = String::new();
    for path in ["/", "/mixer", "/mixer/"] {
        let (status, headers, body) = http_call(client, "GET", &format!("{}{path}", target.base), &[], None).await?;
        let ct = headers.get("content-type").cloned().unwrap_or_default();
        let text = String::from_utf8_lossy(&body);
        if status != 200 || !ct.starts_with("text/html") || !text.contains("Soundy Mixer") {
            webui_ok = false;
            webui_detail.push_str(&format!("{path}: status={status} ct={ct:?}; "));
        }
    }
    checks.check(
        "WebUI served at / and /mixer",
        webui_ok,
        if webui_ok { "/, /mixer, /mixer/ -> 200 text/html".to_string() } else { webui_detail },
    );

    let mut html_ok = true;
    let mut html_detail = String::new();
    for path in ["/unknown", "/index.html", "/api/unknown", "/api/"] {
        let (status, headers, body) = http_call(client, "GET", &format!("{}{path}", target.base), &[], None).await?;
        let content_type = headers.get("content-type").cloned().unwrap_or_default();
        let is_json = content_type.starts_with("application/json");
        let parsed_error = serde_json::from_slice::<Value>(&body)
            .ok()
            .and_then(|value| value.get("error").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_default();
        let ok = status == 404 && is_json && !looks_like_html(&body) && !parsed_error.is_empty();
        if !ok {
            html_ok = false;
            html_detail.push_str(&format!(
                "{path}: status={status} content-type={content_type:?} body={} ; ",
                snippet(&body)
            ));
        }
    }
    checks.check(
        "unknown routes return 404 JSON (not HTML)",
        html_ok,
        if html_ok { "/unknown, /index.html, /api/unknown, /api/".to_string() } else { html_detail },
    );

    // Pairing endpoint.
    let (status, pairing_value) = get_json::<Value>(client, target, "/api/pairing").await?;
    let pairing = serde_json::from_value::<PairingResponse>(pairing_value.clone());
    match pairing {
        Ok(pairing) => {
            let svg = pairing
                .qr
                .strip_prefix("data:image/svg+xml;base64,")
                .map(|_| true)
                .unwrap_or(false);
            let app_ok = match &info.apk {
                Some(apk) => {
                    pairing.app_url.as_deref().map(|url| url.ends_with(&apk.url)).unwrap_or(false)
                        && pairing
                            .app_qr
                            .as_deref()
                            .map(|qr| qr.starts_with("data:image/svg+xml;base64,"))
                            .unwrap_or(false)
                }
                None => pairing.app_url.is_none() && pairing.app_qr.is_none(),
            };
            checks.check(
                "GET /api/pairing returns LAN URL + SVG QR data URL",
                status == 200
                    && svg
                    && pairing.url.ends_with(&format!(":{}/mixer", target.port))
                    && pairing.port == target.port
                    && app_ok,
                format!(
                    "url={} qr={} bytes, appUrl={:?}, port={}",
                    pairing.url,
                    pairing.qr.len(),
                    pairing.app_url,
                    pairing.port
                ),
            );
        }
        Err(err) => {
            checks.check("GET /api/pairing returns LAN URL + SVG QR data URL", false, err.to_string());
        }
    }

    // APK endpoint presence matches /api/info.
    match &info.apk {
        Some(apk) => {
            let (status, headers, body) =
                http_call(client, "GET", &format!("{}{}", target.base, apk.url), &[], None).await?;
            let ok = status == 200
                && body.len() as u64 == apk.bytes
                && headers.get("content-type").map(String::as_str)
                    == Some("application/vnd.android.package-archive")
                && headers
                    .get("content-disposition")
                    .map(|value| value.contains("Soundy-Mixer.apk"))
                    .unwrap_or(false)
                && headers.get("cache-control").map(String::as_str) == Some("no-cache");
            checks.check(
                "/soundy-mixer.apk serves the configured APK",
                ok,
                format!("status={status} bytes={} expected={}", body.len(), apk.bytes),
            );
        }
        None => {
            let (status, headers, body) =
                http_call(client, "GET", &format!("{}/soundy-mixer.apk", target.base), &[], None).await?;
            let ok = status == 404
                && headers.get("content-type").map(String::as_str).unwrap_or("").starts_with("application/json")
                && serde_json::from_slice::<Value>(&body)
                    .ok()
                    .and_then(|value| value["error"].as_str().map(str::to_string))
                    .map(|message| message.contains("not built"))
                    .unwrap_or(false);
            checks.check(
                "/soundy-mixer.apk returns 404 JSON without an APK",
                ok,
                format!("status={status} body={}", snippet(&body)),
            );
        }
    }

    // Invalid writes are rejected.
    let (status, _, body) = http_call(
        client,
        "PUT",
        &format!("{}/api/scenes", target.base),
        &[("content-type", "application/json")],
        Some(br#"{"scenes": {"not": "an array"}}"#.to_vec()),
    )
    .await?;
    checks.check(
        "PUT /api/scenes rejects non-array scenes with 400",
        status == 400 && !looks_like_html(&body),
        format!("status={status} body={}", snippet(&body)),
    );

    // Full download + byte-exact Range behaviour on the largest track.
    let largest = tracks.iter().max_by_key(|track| track.bytes);
    let Some(largest) = largest else {
        checks.check("library contains audio tracks", false, "no tracks found");
        return Ok(());
    };
    let url = format!("{}{}", target.base, largest.url);
    let (status, _, full) = http_call(client, "GET", &url, &[], None).await?;
    let full_ok = status == 200 && full.len() as u64 == largest.bytes;
    if !full_ok {
        checks.check(
            "audio full GET returns the complete track",
            false,
            format!("{} status={status} len={} expected={}", largest.rel, full.len(), largest.bytes),
        );
        return Ok(());
    }
    checks.check(
        "audio full GET returns the complete track",
        true,
        format!("{} ({} bytes, {})", largest.rel, full.len(), largest.ext),
    );

    let len = full.len() as u64;
    if len >= 16 {
        let head_end = (len - 1).min(4095);
        let mid_start = len / 3;
        let mid_end = (len - 1).min(mid_start + 4095);
        let suffix_count = len.min(512);
        let open_start = len.saturating_sub(100);
        let clamp_start = len.saturating_sub(10);
        let cases: [(&str, String, u64, u64); 5] = [
            ("head", format!("bytes=0-{head_end}"), 0, head_end),
            ("mid", format!("bytes={mid_start}-{mid_end}"), mid_start, mid_end),
            ("suffix", format!("bytes=-{suffix_count}"), len - suffix_count, len - 1),
            ("open", format!("bytes={open_start}-"), open_start, len - 1),
            ("clamped", format!("bytes={clamp_start}-{}", len + 5000), clamp_start, len - 1),
        ];
        let mut all_ok = true;
        let mut detail = String::new();
        for (name, header, start, end) in cases {
            let (status, headers, body) = http_call(client, "GET", &url, &[("range", header.as_str())], None).await?;
            let want_range = format!("bytes {start}-{end}/{len}");
            let slice_ok = body.as_slice() == &full[start as usize..=end as usize];
            let ok = status == 206
                && slice_ok
                && body.len() as u64 == end - start + 1
                && headers.get("content-range").map(String::as_str) == Some(want_range.as_str())
                && headers.get("content-length").map(String::as_str) == Some((end - start + 1).to_string().as_str());
            if !ok {
                all_ok = false;
                detail.push_str(&format!(
                    "{name} ({header}): status={status} len={} content-range={:?} bytesEqual={slice_ok}; ",
                    body.len(),
                    headers.get("content-range")
                ));
            }
        }
        checks.check(
            "HTTP Range slices match full bytes (head/mid/suffix/open/clamped)",
            all_ok,
            if all_ok {
                format!("track={} len={len}", largest.rel)
            } else {
                detail
            },
        );

        let (status, headers, _) =
            http_call(client, "GET", &url, &[("range", &format!("bytes={len}-"))], None).await?;
        checks.check(
            "unsatisfiable Range returns 416 + Content-Range bytes */len",
            status == 416 && headers.get("content-range").map(String::as_str) == Some(format!("bytes */{len}").as_str()),
            format!("status={status} content-range={:?}", headers.get("content-range")),
        );
    } else {
        checks.skip("HTTP Range slices", format!("largest track is only {len} bytes"));
    }

    let mut missing_id = "000000000000".to_string();
    let mut nonce = 1u64;
    while tracks.iter().any(|track| track.id == missing_id) {
        missing_id = format!("{nonce:012x}");
        nonce += 1;
    }
    let (status, headers, body) =
        http_call(client, "GET", &format!("{}/api/audio/{missing_id}", target.base), &[], None).await?;
    checks.check(
        "unknown audio id returns 404 JSON",
        status == 404 && headers.get("content-type").map(String::as_str).unwrap_or("").starts_with("application/json") && !body.is_empty(),
        format!("status={status} body={}", snippet(&body)),
    );

    Ok(())
}

// ---- Imports: lock conflicts, merge and zip handling ----------------------

async fn raw_exchange_head(stream: &mut TcpStream, head: &str) -> Result<(), String> {
    stream
        .write_all(head.as_bytes())
        .await
        .map_err(|err| format!("write request head: {err}"))?;
    stream.flush().await.map_err(|err| format!("flush: {err}"))
}

async fn read_http_response(mut stream: TcpStream, label: &str, secs: u64) -> Result<(u16, HashMap<String, String>, Vec<u8>), String> {
    let mut raw = Vec::new();
    tokio::time::timeout(Duration::from_secs(secs), stream.read_to_end(&mut raw))
        .await
        .map_err(|_| format!("{label}: timed out reading response"))?
        .map_err(|err| format!("{label}: read response: {err}"))?;
    parse_raw_http(&raw, label)
}

fn parse_raw_http(raw: &[u8], label: &str) -> Result<(u16, HashMap<String, String>, Vec<u8>), String> {
    let split = raw
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .ok_or_else(|| format!("{label}: malformed HTTP response: {}", snippet(raw)))?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let body = raw[split + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or_else(|| format!("{label}: bad status line"))?;
    let mut headers = HashMap::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
        }
    }
    Ok((status, headers, body))
}

async fn raw_connect(target: &Target) -> Result<TcpStream, String> {
    let stream = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|err| format!("tcp connect {}:{}: {err}", target.host, target.port))?;
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

fn import_error_message(body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|value| value.get("error").and_then(Value::as_str).map(str::to_string))
        .unwrap_or_else(|| snippet(body))
}

pub async fn import_scenarios(
    client: &reqwest::Client,
    target: &Target,
    metrics: &mut Metrics,
    checks: &mut Checks,
    conflicts: usize,
) -> Result<(), String> {
    let lock_bytes = crate::setup::lock_zip()?;
    let wrapper_bytes = crate::setup::wrapper_zip()?;
    let before = fetch_library(client, target).await?;
    let tracks_before = before.tracks.len();

    // 1. Content-Length over 1 GB is rejected immediately.
    {
        let started = Instant::now();
        let outcome = async {
            let mut stream = raw_connect(target).await?;
            let head = format!(
                "POST /api/import?name=Huge.zip HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                target.host,
                target.port,
                MAX_IMPORT_BYTES + 1
            );
            raw_exchange_head(&mut stream, &head).await?;
            read_http_response(stream, "413 import", 8).await
        }
        .await;
        let micros = started.elapsed().as_micros() as u64;
        let category = "REST POST /api/import (413 > 1 GB)";
        match outcome {
            Ok((status, _, body)) => {
                let message = import_error_message(&body);
                let ok = status == 413 && message.contains("1 GB");
                metrics.record(category, ok, micros, (!ok).then(|| format!("status={status} body={message}")));
                checks.check(
                    "import larger than 1 GB is rejected with 413 before upload",
                    ok,
                    format!("status={status} error={message:?}"),
                );
            }
            Err(err) => {
                metrics.record(category, false, micros, Some(err.clone()));
                checks.check("import larger than 1 GB is rejected with 413 before upload", false, err);
            }
        }
    }

    // 2. Hold the import lock with a slow upload (2.5 MB zip) and flood it.
    let started = Instant::now();
    let mut slow = raw_connect(target).await?;
    let prefix_len = 64.min(lock_bytes.len());
    let head = format!(
        "POST /api/import?name=LockTest.zip HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nContent-Type: application/zip\r\nContent-Length: {}\r\n\r\n",
        target.host,
        target.port,
        lock_bytes.len()
    );
    raw_exchange_head(&mut slow, &head).await?;
    slow.write_all(&lock_bytes[..prefix_len])
        .await
        .map_err(|err| format!("slow import prefix: {err}"))?;
    slow.flush().await.map_err(|err| format!("slow import flush: {err}"))?;
    tokio::time::sleep(Duration::from_millis(180)).await;

    let mut conflict_set = JoinSet::new();
    for index in 0..conflicts {
        let target = target.clone();
        let bytes = lock_bytes.clone();
        conflict_set.spawn(async move {
            let started = Instant::now();
            let result = (|| async {
                let mut stream = raw_connect(&target).await?;
                let head = format!(
                    "POST /api/import?name=Conflict{index}.zip HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\nContent-Type: application/zip\r\nContent-Length: {}\r\n\r\n",
                    target.host,
                    target.port,
                    bytes.len()
                );
                raw_exchange_head(&mut stream, &head).await?;
                // Partial body only: the server must answer 409 from the lock
                // without waiting for or draining the full upload.
                let prefix = bytes.len().min(128);
                stream
                    .write_all(&bytes[..prefix])
                    .await
                    .map_err(|err| format!("conflict import prefix: {err}"))?;
                stream.flush().await.map_err(|err| format!("conflict import flush: {err}"))?;
                read_http_response(stream, "conflict import", 10).await
            })()
            .await;
            (started.elapsed().as_micros() as u64, result)
        });
    }
    let mut conflicts_ok = 0usize;
    let mut conflict_errors: Vec<String> = Vec::new();
    while let Some(joined) = conflict_set.join_next().await {
        match joined {
            Ok((micros, Ok((status, _, body)))) => {
                let message = import_error_message(&body);
                let ok = status == 409 && message.to_ascii_lowercase().contains("import");
                metrics.record(
                    "REST POST /api/import (409 conflict)",
                    ok,
                    micros,
                    (!ok).then(|| format!("status={status} body={message}")),
                );
                if ok {
                    conflicts_ok += 1;
                } else {
                    conflict_errors.push(format!("status={status} body={message}"));
                }
            }
            Ok((micros, Err(err))) => {
                metrics.record("REST POST /api/import (409 conflict)", false, micros, Some(err.clone()));
                conflict_errors.push(err);
            }
            Err(err) => conflict_errors.push(format!("conflict task panicked: {err}")),
        }
    }
    checks.check(
        "concurrent imports during an upload all get 409",
        conflicts_ok == conflicts && conflict_errors.is_empty(),
        format!(
            "{conflicts_ok}/{} got 409{}",
            conflicts,
            if conflict_errors.is_empty() { String::new() } else { format!("; errors: {}", conflict_errors.join(" | ")) }
        ),
    );

    // Finish the slow upload; it must be the one that succeeds.
    slow.write_all(&lock_bytes[prefix_len..])
        .await
        .map_err(|err| format!("slow import rest: {err}"))?;
    slow.flush().await.map_err(|err| format!("slow import rest flush: {err}"))?;
    let slow_outcome = read_http_response(slow, "lock holder import", 30).await;
    let micros = started.elapsed().as_micros() as u64;
    match slow_outcome {
        Ok((status, _, body)) => {
            let parsed = serde_json::from_slice::<ImportResponse>(&body)
                .map_err(|err| format!("lock import response JSON: {err}: {}", snippet(&body)));
            match parsed {
                Ok(result) => {
                    let names: Vec<&str> = result.scenes.iter().map(|scene| scene.name.as_str()).collect();
                    let counts: Vec<usize> = result.scenes.iter().map(|scene| scene.imported).collect();
                    let all_new = result.scenes.iter().all(|scene| scene.created && scene.added == scene.imported);
                    let ok = status == 200
                        && result.ok
                        && result.imported == 6
                        && result.scenes.len() == 2
                        && names == vec!["Imp A", "Imp B"]
                        && counts == vec![3, 3]
                        && all_new;
                    metrics.record(
                        "REST POST /api/import (lock holder 200)",
                        ok,
                        micros,
                        (!ok).then(|| format!("status={status} result={result:?}")),
                    );
                    checks.check(
                        "held import upload completes with 200 and merges scenes",
                        ok,
                        format!("status={status} imported={} scenes={names:?} counts={counts:?}", result.imported),
                    );
                }
                Err(err) => {
                    metrics.record("REST POST /api/import (lock holder 200)", false, micros, Some(err.clone()));
                    checks.check("held import upload completes with 200 and merges scenes", false, err);
                }
            }
        }
        Err(err) => {
            metrics.record("REST POST /api/import (lock holder 200)", false, micros, Some(err.clone()));
            checks.check("held import upload completes with 200 and merges scenes", false, err);
        }
    }

    // Verify imported files, track ids and scene merge in the library.
    let after_first = fetch_library(client, target).await?;
    let expected_rels = [
        "Imp A/Alpha.wav",
        "Imp A/Beta.wav",
        "Imp A/Long Hiss.wav",
        "Imp B/Gamma.ogg",
        "Imp B/Delta.mp3",
        "Imp B/sub/Epsilon.flac",
    ];
    let mut detail = String::new();
    let mut files_ok = true;
    for rel in expected_rels {
        let id = rel_track_id(rel);
        if !after_first.tracks.iter().any(|track| track.rel == rel && track.id == id) {
            files_ok = false;
            detail.push_str(&format!("missing track {rel} ({id}); "));
        }
    }
    let scenes_by_name: HashMap<&str, &Scene> = after_first
        .scenes
        .iter()
        .map(|scene| (scene.name.as_str(), scene))
        .collect();
    let mut scenes_ok = true;
    for (name, rels) in [
        ("Imp A", &expected_rels[0..3]),
        ("Imp B", &expected_rels[3..6]),
    ] {
        let wanted: Vec<String> = rels.iter().map(|rel| track_id(rel)).collect();
        match scenes_by_name.get(name) {
            Some(scene) if scene.tracks == wanted => {}
            Some(scene) => {
                scenes_ok = false;
                detail.push_str(&format!("scene {name} tracks {:?} != {wanted:?}; ", scene.tracks));
            }
            None => {
                scenes_ok = false;
                detail.push_str(&format!("scene {name} missing; "));
            }
        }
    }
    checks.check(
        "imported zip files are scanned and added to scenes",
        files_ok && scenes_ok && after_first.tracks.len() == tracks_before + 6,
        format!(
            "tracks {} -> {}; {}{}",
            tracks_before,
            after_first.tracks.len(),
            if detail.is_empty() { "all files and scenes present".to_string() } else { detail },
            ""
        ),
    );
    checks.check(
        "imported scene names are unique after merge",
        validate_scenes_list(&after_first.scenes).is_ok(),
        validate_scenes_list(&after_first.scenes).err().unwrap_or_else(|| format!("{} scenes", after_first.scenes.len())),
    );

    // 3. Re-importing the same zip must merge without duplicating.
    {
        let started = Instant::now();
        let url = format!("{}/api/import?name=LockTest.zip", target.base);
        let outcome = http_call(
            client,
            "POST",
            &url,
            &[("content-type", "application/zip")],
            Some(lock_bytes.clone()),
        )
        .await;
        let micros = started.elapsed().as_micros() as u64;
        let category = "REST POST /api/import (re-import merge)";
        match outcome {
            Ok((status, _, body)) => match serde_json::from_slice::<ImportResponse>(&body) {
                Ok(result) => {
                    let ok = status == 200
                        && result.ok
                        && result.imported == 6
                        && result.scenes.len() == 2
                        && result.scenes.iter().all(|scene| !scene.created && scene.added == 0 && scene.imported == 3);
                    metrics.record(category, ok, micros, (!ok).then(|| format!("status={status} result={result:?}")));
                    checks.check(
                        "re-import merges without duplicating tracks",
                        ok,
                        format!(
                            "status={status} imported={} created={:?} added={:?}",
                            result.imported,
                            result.scenes.iter().map(|s| s.created).collect::<Vec<_>>(),
                            result.scenes.iter().map(|s| s.added).collect::<Vec<_>>()
                        ),
                    );
                }
                Err(err) => {
                    metrics.record(category, false, micros, Some(format!("{err}: {}", snippet(&body))));
                    checks.check("re-import merges without duplicating tracks", false, format!("bad JSON: {}", snippet(&body)));
                }
            },
            Err(err) => {
                metrics.record(category, false, micros, Some(err.clone()));
                checks.check("re-import merges without duplicating tracks", false, err);
            }
        }
        let after_again = fetch_library(client, target).await?;
        checks.check(
            "re-import leaves library tracks and scenes unchanged",
            after_again.tracks.len() == after_first.tracks.len() && after_again.scenes.len() == after_first.scenes.len(),
            format!(
                "tracks {} -> {}, scenes {} -> {}",
                after_first.tracks.len(),
                after_again.tracks.len(),
                after_first.scenes.len(),
                after_again.scenes.len()
            ),
        );
    }

    // 4. Wrapper folder named after the zip is stripped and folders become scenes.
    {
        let started = Instant::now();
        let url = format!("{}/api/import?name=Wrapper.zip", target.base);
        let outcome = http_call(
            client,
            "POST",
            &url,
            &[("content-type", "application/zip")],
            Some(wrapper_bytes),
        )
        .await;
        let micros = started.elapsed().as_micros() as u64;
        let category = "REST POST /api/import (wrapper zip)";
        match outcome {
            Ok((status, _, body)) => match serde_json::from_slice::<ImportResponse>(&body) {
                Ok(result) => {
                    let names: Vec<&str> = result.scenes.iter().map(|scene| scene.name.as_str()).collect();
                    let counts: Vec<usize> = result.scenes.iter().map(|scene| scene.imported).collect();
                    let ok = status == 200
                        && result.ok
                        && result.imported == 4
                        && result.skipped == 0
                        && names == vec!["Wrapper", "Scene X", "Scene Y"]
                        && counts == vec![1, 2, 1]
                        && result.scenes.iter().all(|scene| scene.created && scene.added == scene.imported);
                    metrics.record(category, ok, micros, (!ok).then(|| format!("status={status} result={result:?}")));
                    checks.check(
                        "zip wrapper folder is stripped and root audio gets the zip scene",
                        ok,
                        format!("status={status} imported={} scenes={names:?} counts={counts:?}", result.imported),
                    );
                }
                Err(err) => {
                    metrics.record(category, false, micros, Some(format!("{err}: {}", snippet(&body))));
                    checks.check("zip wrapper folder is stripped and root audio gets the zip scene", false, snippet(&body));
                }
            },
            Err(err) => {
                metrics.record(category, false, micros, Some(err.clone()));
                checks.check("zip wrapper folder is stripped and root audio gets the zip scene", false, err);
            }
        }
        let after_wrapper = fetch_library(client, target).await?;
        let wx = after_wrapper.scenes.iter().find(|scene| scene.name == "Wrapper");
        let sx = after_wrapper.scenes.iter().find(|scene| scene.name == "Scene X");
        let sy = after_wrapper.scenes.iter().find(|scene| scene.name == "Scene Y");
        let ok = after_wrapper.tracks.len() == after_first.tracks.len() + 4
            && wx.map(|scene| scene.tracks == vec![track_id("Wrapper/Top.wav")]).unwrap_or(false)
            && sx.map(|scene| scene.tracks == vec![track_id("Scene X/X1.wav"), track_id("Scene X/X2.wav")]).unwrap_or(false)
            && sy.map(|scene| scene.tracks == vec![track_id("Scene Y/Y1.mp3")]).unwrap_or(false)
            && after_wrapper.tracks.iter().any(|track| track.rel == "Scene Y/Y1.mp3" && track.ext == "mp3");
        checks.check(
            "wrapper import exposes new tracks and scene links",
            ok,
            format!("tracks={} scenes={}", after_wrapper.tracks.len(), after_wrapper.scenes.len()),
        );

        // 5. Corrupt zip and no-audio zip are rejected with 400 JSON.
        let bad_started = Instant::now();
        let bad = http_call(
            client,
            "POST",
            &format!("{}/api/import?name=Bad.zip", target.base),
            &[("content-type", "application/zip")],
            Some(b"this is definitely not a zip archive".to_vec()),
        )
        .await;
        let bad_micros = bad_started.elapsed().as_micros() as u64;
        let bad_category = "REST POST /api/import (bad zip)";
        match bad {
            Ok((status, _, body)) => {
                let message = import_error_message(&body);
                let ok = status == 400 && !message.is_empty();
                metrics.record(bad_category, ok, bad_micros, (!ok).then(|| format!("status={status} body={message}")));
                checks.check(
                    "corrupt zip is rejected with 400 JSON",
                    ok,
                    format!("status={status} error={message:?}"),
                );
            }
            Err(err) => {
                metrics.record(bad_category, false, bad_micros, Some(err.clone()));
                checks.check("corrupt zip is rejected with 400 JSON", false, err);
            }
        }

        let no_audio_entries = vec![("Empty/readme.txt".to_string(), b"no audio here".to_vec())];
        let no_audio_bytes = make_zip(&no_audio_entries, true)?;
        let no_audio_started = Instant::now();
        let outcome = http_call(
            client,
            "POST",
            &format!("{}/api/import?name=NoAudio.zip", target.base),
            &[("content-type", "application/zip")],
            Some(no_audio_bytes),
        )
        .await;
        let no_audio_micros = no_audio_started.elapsed().as_micros() as u64;
        let no_audio_category = "REST POST /api/import (no audio)";
        match outcome {
            Ok((status, _, body)) => {
                let message = import_error_message(&body);
                let ok = status == 400 && message.to_ascii_lowercase().contains("no audio");
                metrics.record(no_audio_category, ok, no_audio_micros, (!ok).then(|| format!("status={status} body={message}")));
                checks.check(
                    "zip without audio is rejected with a clear 400",
                    ok,
                    format!("status={status} error={message:?}"),
                );
            }
            Err(err) => {
                metrics.record(no_audio_category, false, no_audio_micros, Some(err.clone()));
                checks.check("zip without audio is rejected with a clear 400", false, err);
            }
        }

        let after_bad = fetch_library(client, target).await?;
        checks.check(
            "rejected imports leave the library untouched",
            after_bad.tracks.len() == after_wrapper.tracks.len() && after_bad.scenes.len() == after_wrapper.scenes.len(),
            format!(
                "tracks {} -> {}, scenes {} -> {}",
                after_wrapper.tracks.len(),
                after_bad.tracks.len(),
                after_wrapper.scenes.len(),
                after_bad.scenes.len()
            ),
        );
    }

    Ok(())
}
