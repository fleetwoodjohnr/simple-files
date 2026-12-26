pub mod desktop;
pub mod files;
pub mod jobs;
pub mod manager;
pub mod search;
pub mod service;
pub mod update;

use std::sync::atomic::Ordering;

use serde::Serialize;
use tauri::{AppHandle, Manager, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Wry};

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

/// A folder to show in a new tab.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Opening {
    pub folder: String,
    /// Items to select in it, as paths.
    pub select: Vec<String>,
    /// Also show the properties of those.
    pub properties: bool,
}

pub fn window<'a>(app: &'a AppHandle, label: &str, open: Vec<Opening>) -> WebviewWindowBuilder<'a, Wry, AppHandle> {
    let state = app.state::<AppState>();
    lock(&state.pending).insert(label.into(), open);
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Simple Files")
        .inner_size(1180.0, 760.0)
        .min_inner_size(640.0, 420.0)
        .decorations(state.config().system_titlebar)
        // This window can move and delete files: no other page may ever load in it.
        .on_navigation(|url| url.scheme() == "tauri" || (cfg!(debug_assertions) && url.host_str() == Some("localhost")))
}

/// The first window has the last session, which a window opened for certain folders leaves alone.
pub fn open_new(app: &AppHandle, open: Vec<Opening>) -> tauri::Result<()> {
    let label = if open.is_empty() && app.get_webview_window("main").is_none() {
        "main".into()
    } else {
        format!("w-{}", app.state::<AppState>().windows.fetch_add(1, Ordering::Relaxed))
    };
    let window = window(app, &label, open).build()?;
    let _ = window.set_focus();
    Ok(())
}

#[derive(Serialize)]
pub struct Startup {
    version: &'static str,
    home: String,
    token: String,
    media_port: u16,
    open: Vec<Opening>,
    /// What another program wants chosen here.
    pick: Option<service::Pick>,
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
        pick: service::asked(window.label()),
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
    let open = folders.into_iter().map(|folder| Opening { folder, ..Default::default() }).collect();
    Ok(open_new(&app, open)?)
}

/// The person chose to quit while jobs were running.
#[tauri::command]
pub fn quit(app: AppHandle) {
    jobs::cancel_all(&app);
    app.exit(0);
}
