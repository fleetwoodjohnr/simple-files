pub mod desktop;
pub mod files;
pub mod jobs;
pub mod search;
pub mod update;

use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::state::{AppState, Config, lock};

/// A message for the person. `confirm-run` as code asks before running a program.
#[derive(Debug, Serialize)]
pub struct CmdError {
    pub code: &'static str,
    pub message: String,
}

impl CmdError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        CmdError { code, message: message.into() }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid", message)
    }
}

impl From<simple_files_core::Error> for CmdError {
    fn from(e: simple_files_core::Error) -> Self {
        CmdError::new("failed", e.0)
    }
}

impl From<std::io::Error> for CmdError {
    fn from(e: std::io::Error) -> Self {
        simple_files_core::Error::from(e).into()
    }
}

impl From<tauri::Error> for CmdError {
    fn from(e: tauri::Error) -> Self {
        CmdError::new("internal", e.to_string())
    }
}

pub type CmdResult<T> = Result<T, CmdError>;

/// Runs slow work off the interface threads.
pub async fn blocking<T: Send + 'static>(f: impl FnOnce() -> CmdResult<T> + Send + 'static) -> CmdResult<T> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|_| CmdError::new("internal", "The operation stopped unexpectedly"))?
}

pub fn open_window(app: &AppHandle, label: &str, folders: Vec<String>) -> tauri::Result<()> {
    let state = app.state::<AppState>();
    lock(&state.pending).insert(label.into(), folders);
    let window = WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Simple Files")
        .inner_size(1180.0, 760.0)
        .min_inner_size(640.0, 420.0)
        .decorations(state.config().system_titlebar)
        .build()?;
    let _ = window.set_focus();
    Ok(())
}

#[derive(Serialize)]
pub struct Startup {
    version: &'static str,
    home: String,
    token: String,
    media_port: u16,
    open: Vec<String>,
    /// The first window restores the last session.
    main: bool,
    config: Config,
}

#[tauri::command]
pub fn startup(window: WebviewWindow, state: State<AppState>) -> Startup {
    Startup {
        version: update::VERSION,
        home: simple_files_core::paths::encode(&state.dirs.home),
        token: state.token.clone(),
        media_port: state.media_port,
        open: lock(&state.pending).remove(window.label()).unwrap_or_default(),
        main: window.label() == "main",
        config: state.config(),
    }
}

#[tauri::command]
pub fn set_config(app: AppHandle, updates: bool, index: bool, index_hidden: bool, system_titlebar: bool) -> CmdResult<()> {
    let state = app.state::<AppState>();
    let before = state.config();
    state.update_config(|c| {
        (c.updates, c.index, c.index_hidden, c.system_titlebar) = (updates, index, index_hidden, system_titlebar);
    })?;
    if before.system_titlebar != system_titlebar {
        for window in app.webview_windows().values() {
            window.set_decorations(system_titlebar)?;
        }
    }
    if before.index != index || before.index_hidden != index_hidden {
        search::rebuild(&app);
    }
    Ok(())
}

// Async: building a window from a synchronous command can deadlock.
#[tauri::command]
pub async fn new_window(app: AppHandle, folders: Vec<String>) -> CmdResult<()> {
    let n = app.state::<AppState>().windows.fetch_add(1, Ordering::Relaxed);
    open_window(&app, &format!("w-{n}"), folders)?;
    Ok(())
}

/// The person chose to quit while jobs were running.
#[tauri::command]
pub fn quit(app: AppHandle) {
    jobs::cancel_all(&app);
    app.exit(0);
}
