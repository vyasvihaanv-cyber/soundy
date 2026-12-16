//! Watches the library folder and broadcasts a fresh scan 400 ms after the
//! last change. Dot-folders (`.soundy`, `.import-*`) are ignored so scene
//! writes never trigger a rescan.

use std::sync::Arc;
use std::time::Duration;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::json;

use crate::AppState;

pub fn start(state: Arc<AppState>) -> Option<(RecommendedWatcher, tokio::task::JoinHandle<()>)> {
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let filter_dir = state.library_dir.clone();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        let Ok(event) = res else { return };
        if !matches!(
            event.kind,
            EventKind::Create(_)
                | EventKind::Modify(_)
                | EventKind::Remove(_)
                | EventKind::Any
                | EventKind::Other
        ) {
            return;
        }
        let relevant = event.paths.iter().any(|path| {
            let Ok(rel) = path.strip_prefix(&filter_dir) else {
                return false;
            };
            !rel.components()
                .any(|component| component.as_os_str().to_string_lossy().starts_with('.'))
        });
        if relevant {
            let _ = tx.send(());
        }
    })
    .ok()?;
    watcher.watch(&state.library_dir, RecursiveMode::Recursive).ok()?;

    let task = tokio::spawn(async move {
        let mut shutdown = state.shutdown.subscribe();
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
                item = rx.recv() => {
                    if item.is_none() {
                        break;
                    }
                    // Debounce: wait until 400 ms pass without another event.
                    loop {
                        if *shutdown.borrow() {
                            return;
                        }
                        tokio::select! {
                            changed = shutdown.changed() => {
                                if changed.is_err() || *shutdown.borrow() {
                                    return;
                                }
                            }
                            more = tokio::time::timeout(Duration::from_millis(400), rx.recv()) => {
                                match more {
                                    Ok(Some(())) => continue,
                                    Ok(None) => return,
                                    Err(_) => break,
                                }
                            }
                        }
                    }
                    let scan_state = state.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        let mut library = scan_state.library.write().unwrap();
                        library.scan()
                    })
                    .await;
                    if let Ok(Ok(files)) = result {
                        state.broadcast(None, &json!({ "type": "library", "payload": files }));
                    }
                }
            }
        }
    });

    Some((watcher, task))
}
