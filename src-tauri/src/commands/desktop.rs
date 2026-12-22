//! Everything that goes through the desktop (GIO and GTK): opening, "open with", drives and
//! network folders, the clipboard and dragging out. Passwords for network shares and locked
//! drives are asked by GTK's own dialog, so they never reach the window.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::{cell::RefCell, rc::Rc};

use gtk::gdk;
use gtk::gio::{self, Cancellable};
use gtk::glib;
use gtk::prelude::*;
use serde::Serialize;
use simple_files_core::{env, paths};
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::{CmdError, CmdResult, blocking};
use crate::state::AppState;

fn gerr(e: glib::Error) -> CmdError {
    CmdError::new("desktop", e.message().to_string())
}

pub fn from_uri(uri: &str) -> Option<PathBuf> {
    gio::File::for_uri(uri).path()
}

/// Starts programs without the AppImage's own library paths.
fn launch_context() -> Option<gtk::gdk::AppLaunchContext> {
    let context = gtk::gdk::Display::default()?.app_launch_context()?;
    for (key, value) in env::changes() {
        match value {
            Some(value) => context.setenv(key, value),
            None => context.unsetenv(key),
        }
    }
    Some(context)
}

fn content_type(path: &Path) -> String {
    gio::File::for_path(path)
        .query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, Cancellable::NONE)
        .ok()
        .and_then(|i| i.content_type())
        .map(Into::into)
        .unwrap_or_else(|| "application/octet-stream".into())
}

fn is_program(path: &Path, kind: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    if kind == "application/x-desktop" {
        return true;
    }
    let executable = path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
    executable && ["executable", "sharedlib", "shellscript", "appimage"].iter().any(|k| kind.contains(k))
}

fn run_program(path: &Path, kind: &str) -> CmdResult<()> {
    if kind == "application/x-desktop" {
        let app = gio::DesktopAppInfo::from_filename(path).ok_or_else(|| CmdError::invalid("This launcher is not valid"))?;
        return app.launch(&[], launch_context().as_ref()).map_err(gerr);
    }
    let mut command = std::process::Command::new(path);
    env::clean(&mut command);
    let mut child = command.current_dir(path.parent().unwrap_or(Path::new("/"))).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens with the default application. A program is only run when `run` says the person agreed.
#[tauri::command]
pub fn open(app: AppHandle, path: String, run: bool) -> CmdResult<()> {
    let real = crate::protocol::real_file(&app.state::<AppState>(), &path)?;
    let kind = content_type(&real);
    if is_program(&real, &kind) {
        if path.contains(paths::ARCHIVE) {
            return Err(CmdError::invalid("Extract the program before running it"));
        }
        return if run { run_program(&real, &kind) } else { Err(CmdError::new("confirm-run", "This is a program")) };
    }
    gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&real).uri(), launch_context().as_ref()).map_err(gerr)
}

#[derive(Serialize)]
pub struct Handler {
    id: String,
    name: String,
    /// Made for this kind of file.
    suggested: bool,
}

#[tauri::command]
pub fn open_with_list(path: String) -> CmdResult<Vec<Handler>> {
    let kind = content_type(&paths::decode(&path)?);
    let suggested: Vec<gio::AppInfo> = gio::AppInfo::all_for_type(&kind);
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    let mut add = |app: &gio::AppInfo, suggested: bool, out: &mut Vec<Handler>| {
        let Some(id) = app.id() else { return };
        if app.should_show() && seen.insert(id.to_string()) {
            out.push(Handler { id: id.into(), name: app.display_name().into(), suggested });
        }
    };
    suggested.iter().for_each(|a| add(a, true, &mut out));
    let mut rest = Vec::new();
    gio::AppInfo::all().iter().filter(|a| a.supports_files() || a.supports_uris()).for_each(|a| add(a, false, &mut rest));
    rest.sort_by_key(|h| h.name.to_lowercase());
    out.extend(rest);
    Ok(out)
}

#[tauri::command]
pub fn open_with(app_id: String, paths_in: Vec<String>) -> CmdResult<()> {
    let app = gio::DesktopAppInfo::new(&app_id).ok_or_else(|| CmdError::invalid("That application is gone"))?;
    let files: Vec<gio::File> = paths::decode_all(&paths_in)?.iter().map(gio::File::for_path).collect();
    app.launch(&files, launch_context().as_ref()).map_err(gerr)
}

const ICON: &[u8] = include_bytes!("../../icons/128x128.png");

/// The name the deb and rpm packages install their menu entry under.
const PACKAGED: &str = "Simple Files.desktop";

/// Makes folders open here. An AppImage first gets a menu entry, which also puts it in the launcher.
#[tauri::command]
pub fn set_default_manager(app: AppHandle) -> CmdResult<()> {
    let id = if let Some(appimage) = std::env::var_os("APPIMAGE") {
        let data = app.state::<AppState>().dirs.data.parent().map(Path::to_path_buf).unwrap_or_default();
        let exec = appimage.to_str().ok_or_else(|| CmdError::invalid("The AppImage is in a folder with an unusual name"))?;
        // Quoting as the desktop entry specification asks.
        let exec = exec.replace('\\', "\\\\\\\\").replace('"', "\\\\\"").replace('`', "\\\\`").replace('$', "\\\\$").replace('%', "%%");
        std::fs::create_dir_all(data.join("applications"))?;
        std::fs::create_dir_all(data.join("icons/hicolor/128x128/apps"))?;
        std::fs::write(data.join("icons/hicolor/128x128/apps/simple-files.png"), ICON)?;
        std::fs::write(
            data.join("applications/simple-files.desktop"),
            format!(
                "[Desktop Entry]\nType=Application\nName=Simple Files\nExec=\"{exec}\" %F\nIcon=simple-files\nCategories=System;FileTools;FileManager;\nMimeType=inode/directory;\n"
            ),
        )?;
        "simple-files.desktop"
    } else {
        PACKAGED
    };
    let entry = gio::DesktopAppInfo::new(id).ok_or_else(|| CmdError::invalid("Install Simple Files from a package or AppImage first"))?;
    entry.set_as_default_for_type("inode/directory").map_err(gerr)
}

#[derive(Serialize)]
pub struct Place {
    /// Stable name for mounting and unmounting; empty for plain folders.
    id: String,
    name: String,
    path: Option<String>,
    icon: &'static str,
    can_mount: bool,
    can_unmount: bool,
    free: u64,
    total: u64,
}

#[derive(Serialize)]
pub struct Places {
    folders: Vec<Place>,
    drives: Vec<Place>,
    network: Vec<Place>,
}

fn place(id: String, name: String, path: Option<PathBuf>, icon: &'static str) -> Place {
    let space = path.as_deref().and_then(|p| rustix::fs::statvfs(p).ok());
    Place {
        id,
        name,
        free: space.as_ref().map_or(0, |s| s.f_bavail * s.f_frsize),
        total: space.as_ref().map_or(0, |s| s.f_blocks * s.f_frsize),
        path: path.map(paths::encode),
        icon,
        can_mount: false,
        can_unmount: false,
    }
}

fn volume_id(volume: &gio::Volume) -> String {
    let key = volume.identifier("unix-device").or_else(|| volume.identifier("uuid")).map(String::from);
    format!("v:{}", key.unwrap_or_else(|| volume.name().into()))
}

fn mount_id(mount: &gio::Mount) -> String {
    format!("m:{}", mount.root().uri())
}

// Synchronous: GIO's volume monitor belongs to the interface thread.
#[tauri::command]
pub fn places(state: tauri::State<AppState>) -> Places {
    use glib::UserDirectory as D;
    let mut folders = vec![place(String::new(), "Home".into(), Some(state.dirs.home.clone()), "home")];
    for (kind, name, icon) in [
        (D::Desktop, "Desktop", "desktop"),
        (D::Documents, "Documents", "documents"),
        (D::Downloads, "Downloads", "downloads"),
        (D::Pictures, "Pictures", "pictures"),
        (D::Music, "Music", "music"),
        (D::Videos, "Videos", "videos"),
    ] {
        if let Some(path) = glib::user_special_dir(kind).filter(|p| p.is_dir() && *p != state.dirs.home) {
            folders.push(place(String::new(), name.into(), Some(path), icon));
        }
    }
    let monitor = gio::VolumeMonitor::get();
    let mut drives = vec![place(String::new(), "File system".into(), Some("/".into()), "disk")];
    let mut network = Vec::new();
    for volume in monitor.volumes() {
        let mount = volume.get_mount();
        let root = mount.as_ref().and_then(|m| m.root().path());
        let removable = volume.drive().is_some_and(|d| d.is_removable());
        let mut p = place(volume_id(&volume), volume.name().into(), root, if removable { "usb" } else { "disk" });
        p.can_mount = mount.is_none() && volume.can_mount();
        p.can_unmount = mount.as_ref().is_some_and(|m| m.can_unmount() || m.can_eject());
        drives.push(p);
    }
    for mount in monitor.mounts() {
        if mount.volume().is_some() || mount.is_shadowed() {
            continue;
        }
        let root = mount.root();
        let remote = !root.has_uri_scheme("file");
        let mut p = place(mount_id(&mount), mount.name().into(), root.path(), if remote { "network" } else { "disk" });
        p.can_unmount = mount.can_unmount() || mount.can_eject();
        if remote { network.push(p) } else { drives.push(p) }
    }
    Places { folders, drives, network }
}

/// Tells the windows when drives come and go.
pub fn watch_places(app: &AppHandle) {
    let monitor = gio::VolumeMonitor::get();
    let tell = |app: AppHandle| move || drop(app.emit("places", ()));
    let t = tell(app.clone());
    monitor.connect_mount_added(move |_, _| t());
    let t = tell(app.clone());
    monitor.connect_mount_removed(move |_, _| t());
    let t = tell(app.clone());
    monitor.connect_volume_added(move |_, _| t());
    let t = tell(app.clone());
    monitor.connect_volume_removed(move |_, _| t());
    // The signals stop if the monitor is dropped.
    std::mem::forget(monitor);
}

/// Starts a GIO operation on the interface thread and waits for its callback.
async fn on_main<T: Send + 'static>(app: &AppHandle, start: impl FnOnce(Sender<T>) + Send + 'static) -> CmdResult<T> {
    let (send, receive) = channel();
    app.run_on_main_thread(move || start(send))?;
    blocking(move || receive.recv().map_err(|_| CmdError::new("internal", "The operation stopped unexpectedly"))).await
}

fn prompt(window: &WebviewWindow) -> gtk::MountOperation {
    gtk::MountOperation::new(window.gtk_window().ok().as_ref())
}

fn finish(result: Result<(), glib::Error>, root: impl FnOnce() -> Option<PathBuf>) -> CmdResult<String> {
    match result {
        Err(e) if !e.matches(gio::IOErrorEnum::AlreadyMounted) => Err(gerr(e)),
        _ => root()
            .map(paths::encode)
            .ok_or_else(|| CmdError::new("desktop", "Connected, but there is no folder for it. Install “gvfs-fuse” and sign in again.")),
    }
}

#[tauri::command]
pub async fn mount(app: AppHandle, window: WebviewWindow, id: String) -> CmdResult<String> {
    on_main(&app, move |send| {
        let Some(volume) = gio::VolumeMonitor::get().volumes().into_iter().find(|v| volume_id(v) == id) else {
            let _ = send.send(Err(CmdError::invalid("That drive is gone")));
            return;
        };
        let after = volume.clone();
        volume.mount(gio::MountMountFlags::NONE, Some(&prompt(&window)), Cancellable::NONE, move |result| {
            let _ = send.send(finish(result, || after.get_mount().and_then(|m| m.root().path())));
        });
    })
    .await?
}

#[tauri::command]
pub async fn unmount(app: AppHandle, window: WebviewWindow, id: String) -> CmdResult<()> {
    on_main(&app, move |send| {
        let monitor = gio::VolumeMonitor::get();
        let mount = monitor
            .volumes()
            .into_iter()
            .find(|v| volume_id(v) == id)
            .and_then(|v| v.get_mount())
            .or_else(|| monitor.mounts().into_iter().find(|m| mount_id(m) == id));
        let Some(mount) = mount else {
            let _ = send.send(Err(CmdError::invalid("It is not mounted")));
            return;
        };
        let done = move |result: Result<(), glib::Error>| drop(send.send(result.map_err(gerr)));
        let operation = prompt(&window);
        if mount.can_eject() {
            mount.eject_with_operation(gio::MountUnmountFlags::NONE, Some(&operation), Cancellable::NONE, done);
        } else {
            mount.unmount_with_operation(gio::MountUnmountFlags::NONE, Some(&operation), Cancellable::NONE, done);
        }
    })
    .await?
}

const SCHEMES: [&str; 6] = ["smb", "sftp", "ftp", "ftps", "dav", "davs"];

/// Mounts a network folder through GVfs and gives the local path of it.
#[tauri::command]
pub async fn connect(app: AppHandle, window: WebviewWindow, url: String) -> CmdResult<String> {
    let scheme = url.split_once("://").map(|(s, _)| s.to_ascii_lowercase()).unwrap_or_default();
    if !SCHEMES.contains(&scheme.as_str()) {
        return Err(CmdError::invalid("Use an address starting with smb://, sftp://, ftp://, ftps://, dav:// or davs://"));
    }
    on_main(&app, move |send| {
        let file = gio::File::for_uri(&url);
        let after = file.clone();
        file.mount_enclosing_volume(gio::MountMountFlags::NONE, Some(&prompt(&window)), Cancellable::NONE, move |result| {
            let _ = send.send(finish(result, || after.path()));
        });
    })
    .await?
}

const GNOME: &str = "x-special/gnome-copied-files";
const KDE_CUT: &str = "application/x-kde-cutselection";

/// Puts files on the clipboard the way other file managers read them.
#[tauri::command]
pub fn clipboard_write(paths_in: Vec<String>, cut: bool) -> CmdResult<()> {
    let files = paths::decode_all(&paths_in)?;
    let uris: Vec<String> = files.iter().map(|p| gio::File::for_path(p).uri().into()).collect();
    let text = files.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\n");
    let targets: Vec<gtk::TargetEntry> = [GNOME, "text/uri-list", KDE_CUT, "UTF8_STRING", "text/plain;charset=utf-8"]
        .iter()
        .zip(0..)
        .map(|(t, i)| gtk::TargetEntry::new(t, gtk::TargetFlags::empty(), i))
        .collect();
    let ok = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD).set_with_data(&targets, move |_, data, info| {
        let value = match info {
            0 => format!("{}\n{}", if cut { "cut" } else { "copy" }, uris.join("\n")),
            1 => uris.iter().map(|u| format!("{u}\r\n")).collect(),
            2 => if cut { "1" } else { "0" }.to_string(),
            _ => text.clone(),
        };
        data.set(&data.target(), 8, value.as_bytes());
    });
    if ok { Ok(()) } else { Err(CmdError::new("desktop", "The clipboard is not available")) }
}

#[derive(Serialize)]
pub struct Clip {
    paths: Vec<String>,
    cut: bool,
}

#[tauri::command]
pub fn clipboard_read() -> Option<Clip> {
    let clipboard = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
    let read = |target: &str| {
        clipboard.wait_for_contents(&gtk::gdk::Atom::intern(target)).map(|s| String::from_utf8_lossy(&s.data()).into_owned())
    };
    let local = |lines: std::str::Lines| lines.filter_map(|u| from_uri(u.trim())).map(paths::encode).collect::<Vec<_>>();
    let (paths, cut) = match read(GNOME) {
        Some(data) => {
            let mut lines = data.lines();
            let cut = lines.next() == Some("cut");
            (local(lines), cut)
        }
        None => (local(read("text/uri-list")?.lines()), read(KDE_CUT).is_some_and(|v| v.starts_with('1'))),
    };
    (!paths.is_empty()).then_some(Clip { paths, cut })
}

/// Hands the drag over to the desktop, so files can be dropped on other applications.
#[tauri::command]
pub fn drag_out(window: WebviewWindow, paths_in: Vec<String>) -> CmdResult<()> {
    let uris: Vec<String> = paths::decode_all(&paths_in)?.iter().map(|f| gio::File::for_path(f).uri().to_string()).collect();
    let source = window.gtk_window()?;
    source.drag_source_set(gdk::ModifierType::BUTTON1_MASK, &[], gdk::DragAction::COPY);
    source.drag_source_add_uri_targets();
    let data = source.connect_drag_data_get(move |_, _, selection, _, _| {
        selection.set_uris(&uris.iter().map(String::as_str).collect::<Vec<_>>());
    });
    // Undone at "drag-end", which comes after the other application has fetched the files.
    let handlers = Rc::new(RefCell::new(vec![data]));
    let held = handlers.clone();
    let end = source.connect_drag_end(move |source, _| {
        source.drag_source_unset();
        held.borrow_mut().drain(..).for_each(|id| source.disconnect(id));
    });
    handlers.borrow_mut().push(end);
    let started = source
        .drag_source_get_target_list()
        .and_then(|targets| source.drag_begin_with_coordinates(&targets, gdk::DragAction::COPY, 1, None, -1, -1));
    let Some(context) = started else {
        source.drag_source_unset();
        handlers.borrow_mut().drain(..).for_each(|id| source.disconnect(id));
        return Err(CmdError::new("desktop", "The drag could not be started"));
    };
    context.drag_set_icon_name("text-x-generic", 0, 0);
    Ok(())
}
