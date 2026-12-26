//! The switch in Settings that makes this the file manager for the whole desktop. There are three
//! places to set, and the switch can put each back as it was:
//! - the default app for folders;
//! - who answers "Show in folder" (a D-Bus service file, which wins over the system's);
//! - who shows other programs' Open and Save dialogs (the desktop portal's settings). This needs
//!   the files that the deb and rpm packages install, see `packaging/linux`.

use std::path::{Path, PathBuf};

use gtk::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};
use simple_files_core::env;
use tauri::{AppHandle, Manager};

use super::{CmdError, CmdResult, blocking, service};
use crate::state::AppState;

const FOLDERS: &str = "inode/directory";
const SHOW_FILE: &str = "dbus-1/services/org.freedesktop.FileManager1.service";
const PORTAL_FILE: &str = "xdg-desktop-portal/portals/simple-files.portal";
const CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";
const ICON: &[u8] = include_bytes!("../../icons/128x128.png");

/// How things were before the switch was turned on.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Before {
    folders: Option<String>,
    portals: Option<Edited>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Edited {
    file: PathBuf,
    /// `None`: there was no such file.
    before: Option<String>,
    after: String,
}

fn gerr(e: glib::Error) -> CmdError {
    CmdError::new("desktop", e.message().to_string())
}

/// The menu entry: the packages' own, or the one `add_entry` makes for an AppImage.
fn entry_id() -> &'static str {
    if std::env::var_os("APPIMAGE").is_some() { "simple-files.desktop" } else { "Simple Files.desktop" }
}

fn default_id() -> Option<String> {
    gio::AppInfo::default_for_type(FOLDERS, false)?.id().map(Into::into)
}

pub fn is_default() -> bool {
    default_id().is_some_and(|id| id == entry_id())
}

fn system_file(name: &str) -> Option<PathBuf> {
    glib::system_data_dirs().iter().map(|d| d.join(name)).find(|f| f.is_file())
}

fn has_dialogs() -> bool {
    glib::user_data_dir().join(PORTAL_FILE).is_file() || system_file(PORTAL_FILE).is_some()
}

/// Gives an AppImage a menu entry, which also puts it in the launcher.
fn add_entry(program: &str) -> CmdResult<()> {
    let data = glib::user_data_dir();
    // Quoting as the desktop entry specification asks.
    let exec = program.replace('\\', "\\\\\\\\").replace('"', "\\\\\"").replace('`', "\\\\`").replace('$', "\\\\$").replace('%', "%%");
    std::fs::create_dir_all(data.join("applications"))?;
    std::fs::create_dir_all(data.join("icons/hicolor/128x128/apps"))?;
    std::fs::write(data.join("icons/hicolor/128x128/apps/simple-files.png"), ICON)?;
    let entry = format!(
        "[Desktop Entry]\nType=Application\nName=Simple Files\nExec=\"{exec}\" %F\nIcon=simple-files\nCategories=System;FileTools;FileManager;\nMimeType=inode/directory;\n"
    );
    Ok(std::fs::write(data.join("applications/simple-files.desktop"), entry)?)
}

/// The service that answers "Show in folder". If this app is gone one day, `other`, the system's
/// own file manager, answers again.
fn show_service(program: &str, other: Option<&str>) -> Option<String> {
    // D-Bus daemons differ in how they read escapes, so there are none.
    let plain = |text: &str| !text.contains(['\'', '\\', '\n']);
    let other = other.filter(|o| plain(o)).unwrap_or("false");
    plain(program).then(|| {
        format!("[D-BUS Service]\nName=org.freedesktop.FileManager1\nExec=/bin/sh -c 'if [ -x \"$0\" ]; then exec \"$0\" --service; fi; exec {other}' '{program}'\n")
    })
}

fn exec_line(service: &str) -> Option<&str> {
    service.lines().find_map(|l| l.strip_prefix("Exec=")).map(str::trim).filter(|e| !e.is_empty())
}

/// The portal's settings that apply here. It reads the first file it finds and no other.
fn portals_conf() -> Option<PathBuf> {
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default().to_ascii_lowercase();
    let mut names: Vec<String> =
        desktops.split(':').filter(|d| !d.is_empty() && !d.contains('/')).map(|d| format!("{d}-portals.conf")).collect();
    names.push("portals.conf".into());
    let mut folders = vec![glib::user_config_dir()];
    folders.extend(glib::system_config_dirs());
    folders.push("/etc".into());
    folders.push(glib::user_data_dir());
    folders.extend(glib::system_data_dirs());
    folders.iter().flat_map(|f| names.iter().map(move |n| f.join("xdg-desktop-portal").join(n))).find(|f| f.is_file())
}

/// The settings with only the file dialogs' line changed. `None` removes it.
fn with_chooser(settings: &str, value: Option<&str>) -> CmdResult<String> {
    let file = glib::KeyFile::new();
    if !settings.trim().is_empty() {
        file.load_from_data(settings, glib::KeyFileFlags::KEEP_COMMENTS).map_err(gerr)?;
    }
    match value {
        Some(value) => file.set_string("preferred", CHOOSER, value),
        // Fails if there is no such line.
        None => drop(file.remove_key("preferred", CHOOSER)),
    }
    Ok(file.to_data().into())
}

fn chooser_of(settings: &str) -> Option<String> {
    let file = glib::KeyFile::new();
    file.load_from_data(settings, glib::KeyFileFlags::NONE).ok()?;
    file.string("preferred", CHOOSER).ok().map(Into::into)
}

/// Sends the dialogs here. The settings in force are copied, since a file of the person's replaces
/// the system's whole. The portal goes on to the desktop's own dialogs if this app is gone.
fn take_dialogs() -> CmdResult<Option<Edited>> {
    let active = portals_conf();
    let name = active.as_deref().and_then(Path::file_name).unwrap_or("portals.conf".as_ref());
    let file = glib::user_config_dir().join("xdg-desktop-portal").join(name);
    let settings = active.as_ref().map(std::fs::read_to_string).transpose()?.unwrap_or_default();
    if chooser_of(&settings).as_deref() == Some("simple-files") {
        return Ok(None);
    }
    let after = with_chooser(&settings, Some("simple-files"))?;
    let before = std::fs::read_to_string(&file).ok();
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(&file, &after)?;
    Ok(Some(Edited { file, before, after }))
}

fn give_back_dialogs(edited: &Edited) -> CmdResult<()> {
    let Ok(now) = std::fs::read_to_string(&edited.file) else { return Ok(()) };
    let old = if now != edited.after {
        // Changed by someone since: only this one line is put back.
        Some(with_chooser(&now, edited.before.as_deref().and_then(chooser_of).as_deref())?)
    } else {
        edited.before.clone()
    };
    Ok(match old {
        Some(old) => std::fs::write(&edited.file, old),
        None => std::fs::remove_file(&edited.file),
    }?)
}

/// Makes D-Bus and the portal read their settings again.
fn reload() {
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        let bus_name = "org.freedesktop.DBus";
        let flags = gio::DBusCallFlags::NONE;
        let _ = bus.call_sync(
            Some(bus_name),
            "/org/freedesktop/DBus",
            bus_name,
            "ReloadConfig",
            None,
            None,
            flags,
            5000,
            gio::Cancellable::NONE,
        );
    }
    let mut command = std::process::Command::new("/usr/bin/systemctl");
    env::clean(&mut command);
    // Not every system has it; then this takes effect at the next login.
    let _ = command.args(["--user", "--quiet", "try-restart", "xdg-desktop-portal.service"]).status();
}

/// Written by `turn_on`, and not by the person or another program.
fn is_ours(file: &Path) -> bool {
    std::fs::read_to_string(file).is_ok_and(|text| text.contains("\"$0\" --service"))
}

fn turn_on(state: &AppState) -> CmdResult<()> {
    if std::env::var_os("FLATPAK_ID").is_some() {
        return Err(CmdError::invalid("Choose Simple Files under Default Apps in your system's settings"));
    }
    let program = match std::env::var_os("APPIMAGE") {
        Some(appimage) => PathBuf::from(appimage),
        None => std::env::current_exe()?,
    };
    let odd = || CmdError::invalid("Simple Files is in a folder with an unusual name");
    let program = program.to_str().ok_or_else(odd)?;
    let other = system_file(SHOW_FILE).and_then(|f| std::fs::read_to_string(f).ok());
    let service = show_service(program, other.as_deref().and_then(exec_line)).ok_or_else(odd)?;
    if std::env::var_os("APPIMAGE").is_some() {
        add_entry(program)?;
    }
    let entry =
        gio::DesktopAppInfo::new(entry_id()).ok_or_else(|| CmdError::invalid("Install Simple Files from a package or AppImage first"))?;

    // Turned on twice, the first record still says how things were.
    let mut before = state.config().before.unwrap_or_default();
    if before.folders.is_none() {
        before.folders = default_id().filter(|id| id != entry_id());
    }
    if has_dialogs()
        && let Some(edited) = take_dialogs()?
        && before.portals.is_none()
    {
        before.portals = Some(edited);
    }
    state.update_config(|c| c.before = Some(before))?;
    let file = glib::user_data_dir().join(SHOW_FILE);
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if file.exists() && !is_ours(&file) {
        std::fs::rename(&file, file.with_extension("service.before"))?;
    }
    std::fs::write(file, service)?;
    entry.set_as_default_for_type(FOLDERS).map_err(gerr)
}

fn turn_off(state: &AppState) -> CmdResult<()> {
    let before = state.config().before.unwrap_or_default();
    gio::AppInfo::reset_type_associations(FOLDERS);
    if let Some(old) = before.folders.as_deref().filter(|old| default_id().as_deref() != Some(old)).and_then(gio::DesktopAppInfo::new) {
        old.set_as_default_for_type(FOLDERS).map_err(gerr)?;
    }
    let file = glib::user_data_dir().join(SHOW_FILE);
    if is_ours(&file) {
        std::fs::remove_file(&file)?;
        let kept = file.with_extension("service.before");
        if kept.exists() {
            std::fs::rename(kept, file)?;
        }
    }
    if let Some(edited) = &before.portals {
        give_back_dialogs(edited)?;
    }
    Ok(state.update_config(|c| c.before = None)?)
}

#[derive(Serialize)]
pub struct Status {
    on: bool,
    /// Other programs' file dialogs can come here too.
    dialogs: bool,
}

#[tauri::command]
pub fn default_manager() -> Status {
    Status { on: is_default(), dialogs: has_dialogs() }
}

#[tauri::command]
pub async fn set_default_manager(app: AppHandle, on: bool) -> CmdResult<Status> {
    let handle = app.clone();
    blocking(move || {
        let state = handle.state::<AppState>();
        let done = if on { turn_on(&state) } else { turn_off(&state) };
        reload();
        done
    })
    .await?;
    let status = default_manager();
    let on = status.on;
    app.run_on_main_thread(move || service::show_items(on))?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_file_dialogs_line_of_the_portal_settings_changes() {
        let system = "[preferred]\ndefault=gnome;gtk;\norg.freedesktop.impl.portal.Secret=oo7-portal;gnome-keyring;\n";
        let ours = with_chooser(system, Some("simple-files")).unwrap();
        assert_eq!(chooser_of(&ours).as_deref(), Some("simple-files"));
        assert!(ours.contains("default=gnome;gtk;") && ours.contains("Secret=oo7-portal;gnome-keyring;"), "{ours}");
        assert_eq!(with_chooser(&ours, None).unwrap().trim(), system.trim());
        assert_eq!(chooser_of(&with_chooser("", Some("simple-files")).unwrap()).as_deref(), Some("simple-files"));
    }

    #[test]
    fn dialogs_are_given_back_without_losing_later_changes() {
        let file = std::env::temp_dir().join(format!("sf-portals-{}.conf", std::process::id()));
        let after = with_chooser("[preferred]\ndefault=gtk\n", Some("simple-files")).unwrap();
        let mut edited = Edited { file: file.clone(), before: None, after: after.clone() };
        std::fs::write(&file, &after).unwrap();
        give_back_dialogs(&edited).unwrap();
        assert!(!file.exists());

        edited.before = Some(format!("[preferred]\ndefault=gtk\n{CHOOSER}=kde\n"));
        std::fs::write(&file, &after).unwrap();
        give_back_dialogs(&edited).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), edited.before.clone().unwrap());

        std::fs::write(&file, after.replace("gtk", "lxqt")).unwrap();
        give_back_dialogs(&edited).unwrap();
        let left = std::fs::read_to_string(&file).unwrap();
        assert!(left.contains("default=lxqt") && chooser_of(&left).as_deref() == Some("kde"), "{left}");
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn show_in_folder_falls_back_to_the_systems_file_manager() {
        let run = |program: &str| {
            let service = show_service(program, exec_line("[D-BUS Service]\nExec=/bin/echo other --flag\n")).unwrap();
            // Split the way D-Bus does.
            let arguments = glib::shell_parse_argv(exec_line(&service).unwrap()).unwrap();
            let out = std::process::Command::new(&arguments[0]).args(&arguments[1..]).output().unwrap();
            String::from_utf8(out.stdout).unwrap()
        };
        assert_eq!(run("/bin/echo"), "--service\n");
        assert_eq!(run("/no/such program"), "other --flag\n");
        assert!(show_service("/it's/here", None).is_none());
    }
}
