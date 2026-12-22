#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod commands;
mod protocol;
mod state;

use std::path::PathBuf;

use simple_files_core::paths;
use tauri::{DragDropEvent, Emitter, Manager, WindowEvent};

use state::{AppState, lock};

fn fatal(what: &str, e: impl std::fmt::Display) -> ! {
    eprintln!("simple-files: {what}: {e}");
    std::process::exit(1)
}

/// Folders (or files, which open their folder) named on the command line.
fn opened(args: &[String], cwd: &std::path::Path) -> Vec<String> {
    args.iter()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .filter_map(|a| {
            let path = match a.strip_prefix("file://") {
                Some(_) => commands::desktop::from_uri(a)?,
                None => cwd.join(a),
            };
            let path: PathBuf = path.canonicalize().ok()?;
            Some(paths::encode(if path.is_dir() { path.as_path() } else { path.parent()? }))
        })
        .collect()
}

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, cwd| {
            let folders = opened(&args, std::path::Path::new(&cwd));
            let windows = app.webview_windows();
            let window = windows.values().find(|w| w.is_focused().unwrap_or(false)).or_else(|| windows.values().next());
            if let Some(window) = window {
                let _ = window.unminimize();
                let _ = window.set_focus();
                if !folders.is_empty() {
                    let _ = window.emit_to(window.label(), "open", folders);
                }
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol("sf", |context, request, responder| {
            let app = context.app_handle().clone();
            // Thumbnails can mean running a video decoder: never on the interface thread.
            std::thread::spawn(move || responder.respond(protocol::serve(&app, request)));
        })
        .setup(|app| {
            app.manage(AppState::load()?);
            let handle = app.handle().clone();
            commands::desktop::watch_places(&handle);
            commands::search::start(&handle);
            let cwd = std::env::current_dir().unwrap_or_default();
            let args: Vec<String> = std::env::args().collect();
            commands::open_window(&handle, "main", opened(&args, &cwd))?;
            Ok(())
        })
        .on_window_event(|window, event| {
            let app = window.app_handle();
            match event {
                WindowEvent::DragDrop(DragDropEvent::Drop { paths: dropped, position }) => {
                    let dropped: Vec<String> = dropped.iter().map(paths::encode).collect();
                    let _ = window.emit_to(window.label(), "dropped", (dropped, position.x, position.y));
                }
                WindowEvent::CloseRequested { api, .. } => {
                    // Closing the last window would end copies half way.
                    if app.webview_windows().len() == 1 && commands::jobs::running(app) {
                        api.prevent_close();
                        let _ = window.emit_to(window.label(), "close-blocked", ());
                    }
                }
                WindowEvent::Destroyed => {
                    let state = app.state::<AppState>();
                    lock(&state.watched).remove(window.label());
                    commands::jobs::abandon(app, window.label());
                    commands::search::refresh_watches(&state);
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::startup,
            commands::set_config,
            commands::new_window,
            commands::quit,
            commands::files::list,
            commands::files::space,
            commands::files::properties,
            commands::files::set_mode,
            commands::files::create,
            commands::files::link,
            commands::files::rename,
            commands::files::undo,
            commands::files::redo,
            commands::jobs::op_start,
            commands::jobs::op_answer,
            commands::jobs::op_control,
            commands::files::trash_list,
            commands::files::trash_restore,
            commands::files::trash_purge,
            commands::search::search_run,
            commands::search::search_stop,
            commands::search::index_search,
            commands::search::index_status,
            commands::search::index_rebuild,
            commands::search::watch,
            protocol::preview,
            commands::desktop::open,
            commands::desktop::open_with_list,
            commands::desktop::open_with,
            commands::desktop::set_default_manager,
            commands::desktop::places,
            commands::desktop::mount,
            commands::desktop::unmount,
            commands::desktop::connect,
            commands::desktop::clipboard_write,
            commands::desktop::clipboard_read,
            commands::desktop::drag_out,
            commands::update::update_check,
            commands::update::update_apply,
        ])
        .build(tauri::generate_context!())
        .unwrap_or_else(|e| fatal("cannot start the user interface", e));

    app.run(|_, _| {});
}
