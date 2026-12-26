//! What the backend remembers: settings on disk, and running jobs, undo history and the index.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

use serde::{Deserialize, Serialize};
use simple_files_core::index::Index;
use simple_files_core::ops::Step;

/// Locks a mutex even if a thread panicked while holding it.
pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub updates: bool,
    pub index: bool,
    pub index_hidden: bool,
    pub system_titlebar: bool,
    /// Newest release information seen, and when it was last asked for (unix seconds).
    pub update_seen: i64,
    pub update_checked: i64,
    /// What the switch for the default file manager puts back.
    pub before: Option<crate::commands::manager::Before>,
}

impl Default for Config {
    fn default() -> Self {
        Config { updates: true, index: true, index_hidden: false, system_titlebar: false, update_seen: 0, update_checked: 0, before: None }
    }
}

pub struct Dirs {
    pub home: PathBuf,
    pub config: PathBuf,
    pub cache: PathBuf,
    /// Scratch space for previews and files opened from archives; removed at exit.
    pub work: PathBuf,
}

fn xdg(variable: &str, home: &std::path::Path, fallback: &str) -> PathBuf {
    std::env::var_os(variable).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home.join(fallback))
}

pub struct AppState {
    pub dirs: Dirs,
    pub config: Mutex<Config>,
    /// Asked for by preview addresses, so nothing but this app's window can use them.
    pub token: String,
    /// Where video and audio are served on 127.0.0.1; 0 if no socket could be opened.
    pub media_port: u16,
    /// Folders a new window should open, by window label.
    pub pending: Mutex<HashMap<String, Vec<crate::commands::Opening>>>,
    pub windows: AtomicU32,
    pub jobs: Mutex<HashMap<u32, crate::commands::jobs::Job>>,
    pub next_job: AtomicU32,
    /// Jobs that copy data take turns.
    pub lane: Mutex<()>,
    pub undo: Mutex<Vec<Step>>,
    pub redo: Mutex<Vec<Step>>,
    pub searches: Mutex<HashMap<u32, Arc<AtomicBool>>>,
    pub index: RwLock<Index>,
    pub indexing: AtomicBool,
    pub watched: Mutex<HashMap<String, HashSet<PathBuf>>>,
    pub watcher: Mutex<Option<(notify::RecommendedWatcher, HashSet<PathBuf>)>>,
}

fn random_token() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl AppState {
    pub fn load() -> std::io::Result<Self> {
        let home = std::env::var_os("HOME").map(PathBuf::from).ok_or_else(|| std::io::Error::other("HOME is not set"))?;
        let dirs = Dirs {
            config: xdg("XDG_CONFIG_HOME", &home, ".config").join("simple-files"),
            cache: xdg("XDG_CACHE_HOME", &home, ".cache"),
            work: xdg("XDG_CACHE_HOME", &home, ".cache").join("simple-files/work"),
            home,
        };
        // Left over from a copy that did not exit cleanly.
        let _ = std::fs::remove_dir_all(&dirs.work);
        let config = std::fs::read(dirs.config.join("config.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let token = random_token()?;
        Ok(AppState {
            media_port: crate::protocol::listen(token.clone()).unwrap_or(0),
            dirs,
            config: Mutex::new(config),
            token,
            pending: Default::default(),
            windows: AtomicU32::new(1),
            jobs: Default::default(),
            next_job: AtomicU32::new(1),
            lane: Default::default(),
            undo: Default::default(),
            redo: Default::default(),
            searches: Default::default(),
            index: Default::default(),
            indexing: AtomicBool::new(false),
            watched: Default::default(),
            watcher: Default::default(),
        })
    }

    /// `dirs.work`, made if needed. Others on this computer must not read what is in it.
    pub fn work(&self) -> std::io::Result<&std::path::Path> {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dirs.work)?;
        Ok(&self.dirs.work)
    }

    pub fn config(&self) -> Config {
        lock(&self.config).clone()
    }

    pub fn update_config(&self, change: impl FnOnce(&mut Config)) -> std::io::Result<()> {
        let mut config = lock(&self.config);
        change(&mut config);
        std::fs::create_dir_all(&self.dirs.config)?;
        let temp = self.dirs.config.join("config.json.new");
        std::fs::write(&temp, serde_json::to_vec_pretty(&*config)?)?;
        std::fs::rename(temp, self.dirs.config.join("config.json"))
    }

    pub fn remember(&self, step: Step) {
        let mut undo = lock(&self.undo);
        undo.push(step);
        if undo.len() > 100 {
            undo.remove(0);
        }
        lock(&self.redo).clear();
    }
}
