//! Searching below a folder, the whole-computer index, and watching the folders on screen.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{RecursiveMode, Watcher};
use serde::Serialize;
use simple_files_core::index::Index;
use simple_files_core::paths;
use simple_files_core::search::{self, Hit, Matcher, Query};
use tauri::ipc::Channel;
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};

use super::{CmdResult, blocking};
use crate::state::{AppState, lock};

/// Enough to scroll through; more means the words are too general.
const MOST: usize = 5000;

#[tauri::command]
pub async fn search_run(app: AppHandle, id: u32, path: String, query: Query, hits: Channel<Vec<Hit>>) -> CmdResult<bool> {
    let root = paths::decode(&path)?;
    let stop = Arc::new(AtomicBool::new(false));
    lock(&app.state::<AppState>().searches).insert(id, stop.clone());
    let complete = blocking(move || {
        let batch = Mutex::new((Vec::new(), Instant::now(), 0));
        search::search(&root, &query, &stop, &|hit| {
            let mut b = lock(&batch);
            b.0.push(hit);
            b.2 += 1;
            if b.2 >= MOST {
                stop.store(true, Ordering::Relaxed);
            }
            if b.0.len() >= 200 || b.1.elapsed() > Duration::from_millis(150) {
                let _ = hits.send(std::mem::take(&mut b.0));
                b.1 = Instant::now();
            }
        });
        let rest = std::mem::take(&mut lock(&batch).0);
        let _ = hits.send(rest);
        Ok(!stop.load(Ordering::Relaxed))
    })
    .await;
    lock(&app.state::<AppState>().searches).remove(&id);
    complete
}

#[tauri::command]
pub fn search_stop(state: State<AppState>, id: u32) {
    if let Some(stop) = lock(&state.searches).get(&id) {
        stop.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
pub async fn index_search(app: AppHandle, text: String, kind: String) -> CmdResult<Vec<Hit>> {
    blocking(move || {
        let state = app.state::<AppState>();
        let index = state.index.read().unwrap_or_else(|e| e.into_inner());
        let found = index.search(&Matcher::new(&text), &kind, 600);
        // What has gone since the last rebuild is left out.
        Ok(found.iter().filter_map(|p| search::hit(&paths::decode(p).ok()?)).take(500).collect())
    })
    .await
}

#[derive(Serialize, Clone)]
pub struct IndexStatus {
    names: usize,
    building: bool,
    enabled: bool,
}

fn status(state: &AppState) -> IndexStatus {
    IndexStatus {
        names: state.index.read().unwrap_or_else(|e| e.into_inner()).len(),
        building: state.indexing.load(Ordering::Relaxed),
        enabled: state.config().index,
    }
}

#[tauri::command]
pub fn index_status(state: State<AppState>) -> IndexStatus {
    status(&state)
}

fn index_file(state: &AppState) -> PathBuf {
    state.dirs.cache.join("simple-files/index")
}

/// Home, and drives mounted where the desktop puts them.
fn roots(state: &AppState) -> Vec<PathBuf> {
    let mut roots = vec![state.dirs.home.clone()];
    if let Some(user) = std::env::var_os("USER") {
        roots.push(PathBuf::from("/run/media").join(&user));
        roots.push(PathBuf::from("/media").join(&user));
    }
    roots.push("/mnt".into());
    roots
}

pub fn rebuild(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        let config = state.config();
        if !config.index {
            *state.index.write().unwrap_or_else(|e| e.into_inner()) = Index::default();
            let _ = std::fs::remove_file(index_file(&state));
            let _ = app.emit("index", status(&state));
            return;
        }
        if state.indexing.swap(true, Ordering::SeqCst) {
            return;
        }
        let _ = app.emit("index", status(&state));
        let index = Index::build(&roots(&state), config.index_hidden, &AtomicBool::new(false));
        let _ = index.save(&index_file(&state));
        *state.index.write().unwrap_or_else(|e| e.into_inner()) = index;
        state.indexing.store(false, Ordering::SeqCst);
        let _ = app.emit("index", status(&state));
    });
}

#[tauri::command]
pub fn index_rebuild(app: AppHandle) {
    rebuild(&app);
}

const PERIOD: Duration = Duration::from_secs(30 * 60);

/// The saved index at once, then a fresh one every half hour. The app often starts only to show a
/// file dialog: that must not read the whole disk each time.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let state = app.state::<AppState>();
        if state.config().index
            && let Ok(saved) = Index::load(&index_file(&state))
        {
            *state.index.write().unwrap_or_else(|e| e.into_inner()) = saved;
        }
        let age = index_file(&state).metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        // Give the first window a quiet start.
        std::thread::sleep(age.map_or(Duration::ZERO, |age| PERIOD.saturating_sub(age)).max(Duration::from_secs(3)));
        loop {
            rebuild(&app);
            std::thread::sleep(PERIOD);
        }
    });
}

fn watcher(app: AppHandle) -> Option<notify::RecommendedWatcher> {
    let (send, events) = channel::<PathBuf>();
    std::thread::spawn(move || {
        let mut changed = HashSet::new();
        loop {
            // Collects a burst (a copy makes thousands of events) into one message.
            match events.recv_timeout(Duration::from_millis(250)) {
                Ok(path) => {
                    changed.insert(path);
                    if changed.len() < 64 {
                        continue;
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) if changed.is_empty() => continue,
                Err(RecvTimeoutError::Timeout) => {}
            }
            let folders: Vec<String> = changed.drain().map(paths::encode).collect();
            let _ = app.emit("changed", folders);
            std::thread::sleep(Duration::from_millis(250));
        }
    });
    notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if matches!(event.kind, notify::EventKind::Access(_)) {
            return;
        }
        for path in event.paths {
            if let Some(parent) = path.parent() {
                let _ = send.send(parent.to_path_buf());
            }
        }
    })
    .ok()
}

/// Watches the union of what every window shows.
pub fn refresh_watches(state: &AppState) {
    let wanted: HashSet<PathBuf> = lock(&state.watched).values().flatten().cloned().collect();
    let mut guard = lock(&state.watcher);
    let Some((watcher, watching)) = guard.as_mut() else { return };
    for gone in watching.difference(&wanted) {
        let _ = watcher.unwatch(gone);
    }
    let mut now = HashSet::new();
    for folder in wanted {
        if watching.contains(&folder) || watcher.watch(&folder, RecursiveMode::NonRecursive).is_ok() {
            now.insert(folder);
        }
    }
    *watching = now;
}

#[tauri::command]
pub fn watch(app: AppHandle, window: WebviewWindow, folders: Vec<String>) {
    let state = app.state::<AppState>();
    {
        let mut guard = lock(&state.watcher);
        if guard.is_none() {
            *guard = watcher(app.clone()).map(|w| (w, HashSet::new()));
        }
    }
    let folders = folders.iter().filter_map(|f| paths::decode(f).ok()).collect();
    lock(&state.watched).insert(window.label().into(), folders);
    refresh_watches(&state);
}
