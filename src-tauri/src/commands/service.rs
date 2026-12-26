//! What other programs ask of the desktop's file manager, over D-Bus: "Show in folder"
//! (`org.freedesktop.FileManager1`) and their Open and Save dialogs (as a backend of the desktop
//! portal, `org.freedesktop.impl.portal.FileChooser`). `manager.rs` makes the desktop ask here.
//!
//! A dialog is an ordinary window of the app, labelled `p-<n>`, that answers instead of opening
//! files. The window only says which paths were chosen; everything is checked again here.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{CString, OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::Ordering;

use gtk::gio::{self, Cancellable};
use gtk::glib::{self, FromVariant, ToVariant, Variant, VariantDict};
use gtk::prelude::*;
use serde::{Deserialize, Serialize};
use simple_files_core::paths;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};

use super::{CmdError, CmdResult, Opening};
use crate::state::{AppState, lock};

const SHOW: &str = "org.freedesktop.FileManager1";
const DIALOGS: &str = "org.freedesktop.impl.portal.desktop.simplefiles";
const CHOOSER: &str = "org.freedesktop.impl.portal.FileChooser";
const REQUEST: &str = "org.freedesktop.impl.portal.Request";

const INTERFACES: &str = r#"<node>
<interface name="org.freedesktop.FileManager1">
  <method name="ShowFolders"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
  <method name="ShowItems"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
  <method name="ShowItemProperties"><arg type="as" direction="in"/><arg type="s" direction="in"/></method>
</interface>
<interface name="org.freedesktop.impl.portal.FileChooser">
  <method name="OpenFile">
    <arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="a{sv}" direction="in"/><arg type="u" direction="out"/><arg type="a{sv}" direction="out"/>
  </method>
  <method name="SaveFile">
    <arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="a{sv}" direction="in"/><arg type="u" direction="out"/><arg type="a{sv}" direction="out"/>
  </method>
  <method name="SaveFiles">
    <arg type="o" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="s" direction="in"/>
    <arg type="a{sv}" direction="in"/><arg type="u" direction="out"/><arg type="a{sv}" direction="out"/>
  </method>
</interface>
<interface name="org.freedesktop.impl.portal.Request"><method name="Close"/></interface>
</node>"#;

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    Open,
    Folder,
    Save,
    /// A folder for several files whose names are given.
    SaveFiles,
}

#[derive(Clone, Serialize)]
struct Filter {
    name: String,
    globs: Vec<String>,
}

/// An extra question of the program's; without options it is a yes or no.
#[derive(Clone, Serialize)]
struct Extra {
    id: String,
    label: String,
    options: Vec<(String, String)>,
    value: String,
}

/// What a program wants chosen, as its dialog shows it.
#[derive(Clone, Serialize)]
pub struct Pick {
    mode: Mode,
    title: String,
    /// The program's name, if the desktop knows it.
    app: String,
    accept: String,
    multiple: bool,
    name: String,
    filters: Vec<Filter>,
    filter: usize,
    extras: Vec<Extra>,
    #[serde(skip)]
    names: Vec<OsString>,
}

struct Call(gio::DBusMethodInvocation);
// SAFETY: GLib lets a call be answered from any thread: it counts references atomically, and an
// answer is one message on the connection, which is made for use from several threads.
#[allow(unsafe_code)]
unsafe impl Send for Call {}

struct Waiting {
    invocation: gio::DBusMethodInvocation,
    request: Option<gio::RegistrationId>,
    pick: Pick,
    /// As they came, to be sent back.
    filters: Vec<Variant>,
}

thread_local! {
    /// Programs waiting for an answer, by the label of their dialog. Only on the interface thread.
    static WAITING: RefCell<HashMap<String, Waiting>> = RefCell::default();
    static SHOWING: RefCell<Option<gio::OwnerId>> = const { RefCell::new(None) };
}

/// Every dialog is a whole window: a program that asks for more at once is refused.
const MOST_DIALOGS: usize = 12;

const CANCELLED: u32 = 1;
const FAILED: u32 = 2;

fn is_dialog(label: &str) -> bool {
    label.starts_with("p-")
}

fn interface(name: &str) -> Option<gio::DBusInterfaceInfo> {
    gio::DBusNodeInfo::for_xml(INTERFACES).ok()?.lookup_interface(name)
}

fn serve(
    bus: &gio::DBusConnection,
    path: &str,
    name: &str,
    call: impl Fn(&str, Variant, gio::DBusMethodInvocation) + Send + Sync + 'static,
) -> Option<gio::RegistrationId> {
    bus.register_object(
        path,
        &interface(name)?,
        move |_, _, _, _, method, parameters, invocation| call(method, parameters, invocation),
        // There are no properties.
        |_, _, _, _, _| false.to_variant(),
        |_, _, _, _, _, _| false,
    )
    .ok()
}

fn bus() -> Option<gio::DBusConnection> {
    gio::bus_get_sync(gio::BusType::Session, Cancellable::NONE).ok()
}

/// If another holds the name, it is ours when that ends.
fn own(bus: &gio::DBusConnection, name: &str, flags: gio::BusNameOwnerFlags) -> gio::OwnerId {
    gio::bus_own_name_on_connection(bus, name, flags, |_, _| {}, |_, _| {})
}

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Takes questions for dialogs, on a thread of its own and from before the app is up. The portal
/// does nothing else until its backends answer, and starting GTK can ask the portal something: on
/// one thread, each would wait for the other.
pub fn listen() {
    // Here, as it reads the environment, which GTK changes.
    let Some(bus) = bus() else { return };
    std::thread::spawn(move || {
        let context = glib::MainContext::new();
        let _ = context.with_thread_default(|| {
            serve(&bus, "/org/freedesktop/portal/desktop", CHOOSER, |method, parameters, invocation| {
                let (app, method, call) = (APP.wait(), method.to_string(), Call(invocation));
                let _ = app.run_on_main_thread(move || {
                    let Call(invocation) = { call };
                    ask(app, &method, &parameters, invocation);
                });
            });
            // Not taken from another Simple Files: this one may be about to hand over to it and end.
            own(&bus, DIALOGS, gio::BusNameOwnerFlags::NONE);
            glib::MainLoop::new(Some(&context), false).run();
        });
    });
}

pub fn start(app: &AppHandle) {
    let _ = APP.set(app.clone());
    let Some(bus) = bus() else { return };
    let handle = app.clone();
    serve(&bus, "/org/freedesktop/FileManager1", SHOW, move |method, parameters, invocation| {
        let (uris, startup_id): (Vec<String>, String) = parameters.get().unwrap_or_default();
        let files = uris.iter().take(1000).filter_map(|u| super::desktop::from_uri(u));
        show(&handle, openings(files, method != "ShowFolders", method == "ShowItemProperties"), &startup_id);
        invocation.return_value(None);
    });
    show_items(super::manager::is_default());

    // Started for a question that never came.
    let app = app.clone();
    glib::timeout_add_seconds_local_once(30, move || {
        if app.webview_windows().is_empty() && WAITING.with_borrow(HashMap::is_empty) {
            app.exit(0);
        }
    });
}

/// Whether "Show in folder" of other programs comes here. On the interface thread.
pub fn show_items(on: bool) {
    let old = SHOWING.take();
    if !on {
        old.into_iter().for_each(gio::bus_unown_name);
    } else {
        let flags = gio::BusNameOwnerFlags::ALLOW_REPLACEMENT | gio::BusNameOwnerFlags::REPLACE;
        SHOWING.set(old.or_else(|| Some(own(&bus()?, SHOW, flags))));
    }
}

/// Folders to open for these paths. An item (and any file) is shown selected in its folder.
pub fn openings(files: impl Iterator<Item = PathBuf>, items: bool, properties: bool) -> Vec<Opening> {
    let mut out: Vec<Opening> = Vec::new();
    for path in files {
        let itself = !items && path.is_dir();
        let Some(folder) = (if itself { Some(path.as_path()) } else { path.parent() }).filter(|f| f.is_dir()) else { continue };
        let folder = paths::encode(folder);
        let at = out.iter().position(|o| o.folder == folder).unwrap_or_else(|| {
            out.push(Opening { folder, ..Default::default() });
            out.len() - 1
        });
        if !itself && path.symlink_metadata().is_ok() {
            out[at].select.push(paths::encode(&path));
            out[at].properties = properties;
        }
    }
    out
}

/// Shows folders in the window in use, or in a new one if there is none. Never in a dialog.
pub fn show(app: &AppHandle, open: Vec<Opening>, startup_id: &str) {
    let windows = app.webview_windows();
    let mut own = windows.values().filter(|w| !is_dialog(w.label()));
    let Some(window) = own.clone().find(|w| w.is_focused().unwrap_or(false)).or_else(|| own.next()).cloned() else {
        let app = app.clone();
        // Not from here: building a window from the interface thread can deadlock.
        tauri::async_runtime::spawn(async move { super::open_new(&app, open) });
        return;
    };
    let startup_id = startup_id.to_string();
    let _ = app.run_on_main_thread(move || {
        if let Ok(gtk) = window.gtk_window()
            && !startup_id.is_empty()
        {
            // Lets the desktop bring it to the front.
            gtk.set_startup_id(&startup_id);
        }
        let _ = window.unminimize();
        let _ = window.set_focus();
        if open.is_empty() {
            return;
        }
        // Before its page has asked what to open, there is nobody to tell.
        let state = window.state::<AppState>();
        if let Some(pending) = lock(&state.pending).get_mut(window.label()) {
            pending.extend(open);
        } else {
            let _ = window.emit_to(window.label(), "open", open);
        }
    });
}

/// File name patterns for a MIME type (`image/*` too), from the desktop's own list.
fn patterns(kind: &str) -> Vec<String> {
    static KNOWN: OnceLock<Vec<(String, String)>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        let mut folders = vec![glib::user_data_dir()];
        folders.extend(glib::system_data_dirs());
        let lists = folders.iter().filter_map(|f| std::fs::read_to_string(f.join("mime/globs2")).ok());
        lists.flat_map(|text| text.lines().filter_map(known_pattern).collect::<Vec<_>>()).collect()
    });
    known.iter().filter(|(of, _)| gio::content_type_is_a(of, kind)).map(|(_, glob)| glob.clone()).collect()
}

/// `50:image/png:*.png`
fn known_pattern(line: &str) -> Option<(String, String)> {
    let mut parts = line.split(':');
    parts.next()?.parse::<u32>().ok()?;
    Some((parts.next()?.into(), parts.next()?.into()))
}

fn filter(value: &Variant) -> Option<Filter> {
    let (name, rules) = value.get::<(String, Vec<(u32, String)>)>()?;
    let mut globs: Vec<String> = rules.into_iter().flat_map(|(kind, rule)| if kind == 1 { patterns(&rule) } else { vec![rule] }).collect();
    globs.sort_unstable();
    globs.dedup();
    Some(Filter { name, globs })
}

/// `_Open` is how toolkits mark the letter for Alt.
fn plain_label(text: &str) -> String {
    text.replace("__", "\0").replace('_', "").replace('\0', "_").chars().take(40).collect()
}

/// A path as bytes that end in a zero.
fn byte_path(mut bytes: Vec<u8>) -> Option<PathBuf> {
    bytes.truncate(bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len()));
    Some(PathBuf::from(OsString::from_vec(bytes))).filter(|p| p.is_absolute())
}

struct Question {
    pick: Pick,
    filters: Vec<Variant>,
    folder: Option<PathBuf>,
    parent: String,
    modal: bool,
}

/// Reads a call's arguments: `(o handle, s app, s parent window, s title, a{sv} options)`.
fn question(method: &str, parameters: &Variant) -> Option<Question> {
    let (_, app_id, parent, title, _): (glib::variant::ObjectPath, String, String, String, Variant) = (
        parameters.child_value(0).get()?,
        parameters.child_value(1).get()?,
        parameters.child_value(2).get()?,
        parameters.child_value(3).get()?,
        parameters.child_value(4),
    );
    let options = VariantDict::new(Some(&parameters.child_value(4)));
    fn option<T: FromVariant>(options: &VariantDict, key: &str) -> Option<T> {
        options.lookup(key).ok().flatten()
    }
    let mode = match method {
        "OpenFile" if option(&options, "directory").unwrap_or(false) => Mode::Folder,
        "OpenFile" => Mode::Open,
        "SaveFile" => Mode::Save,
        "SaveFiles" => Mode::SaveFiles,
        _ => return None,
    };

    let mut filters: Vec<Variant> = options.lookup_value("filters", None).map(|f| f.iter().collect()).unwrap_or_default();
    let current = options.lookup_value("current_filter", None);
    let mut at = 0;
    if let Some(current) = current {
        at = filters.iter().position(|f| *f == current).unwrap_or_else(|| {
            filters.insert(0, current);
            0
        });
    }
    let (filters, shown): (Vec<_>, Vec<_>) = filters.into_iter().filter_map(|f| filter(&f).map(|shown| (f, shown))).unzip();

    let mut folder = option(&options, "current_folder").and_then(byte_path);
    // Only the name: what a program suggests must not lead to another folder.
    let last = |name: &OsStr| Path::new(name).file_name().map(OsStr::to_os_string);
    let mut name = option::<String>(&options, "current_name").and_then(|n| last(OsStr::new(&n))).unwrap_or_default();
    if let Some(file) = option(&options, "current_file").and_then(byte_path) {
        folder = file.parent().map(Path::to_path_buf);
        name = file.file_name().map(OsStr::to_os_string).unwrap_or_default();
    }
    let files: Vec<Vec<u8>> = option(&options, "files").unwrap_or_default();
    let names: Vec<OsString> =
        files.iter().filter_map(|f| last(OsStr::from_bytes(f.split(|&b| b == 0).next().unwrap_or_default()))).collect();
    let distinct = names.iter().collect::<HashSet<_>>().len() == files.len();
    if mode == Mode::SaveFiles && (names.is_empty() || !distinct) {
        return None;
    }

    let extras = option::<Vec<(String, String, Vec<(String, String)>, String)>>(&options, "choices")
        .unwrap_or_default()
        .into_iter()
        .map(|(id, label, options, value)| Extra { id, label: plain_label(&label), options, value })
        .collect();
    let app = gio::DesktopAppInfo::new(&format!("{app_id}.desktop")).map(|a| a.display_name().to_string()).unwrap_or_default();
    Some(Question {
        pick: Pick {
            mode,
            title: title.chars().take(200).collect(),
            app,
            accept: option::<String>(&options, "accept_label").map(|l| plain_label(&l)).unwrap_or_default(),
            multiple: matches!(mode, Mode::Open | Mode::Folder) && option(&options, "multiple").unwrap_or(false),
            name: paths::encode(name),
            filters: shown,
            filter: at,
            extras,
            names,
        },
        filters,
        folder: folder.filter(|f| f.is_dir()),
        parent,
        modal: option(&options, "modal").unwrap_or(true),
    })
}

fn reply(response: u32, results: &VariantDict) -> Variant {
    Variant::tuple_from_iter([response.to_variant(), results.end()])
}

fn ask(app: &AppHandle, method: &str, parameters: &Variant, invocation: gio::DBusMethodInvocation) {
    let waiting = WAITING.with_borrow(HashMap::len);
    let Some(question) = question(method, parameters).filter(|_| waiting < MOST_DIALOGS) else {
        return invocation.return_value(Some(&reply(FAILED, &VariantDict::new(None))));
    };
    let n = app.state::<AppState>().windows.fetch_add(1, Ordering::Relaxed);
    let label = format!("p-{n}");
    let handle: String = parameters.child_value(0).str().unwrap_or_default().into();
    let (closing, of) = (app.clone(), label.clone());
    // The program can take its question back.
    let request = serve(&invocation.connection(), &handle, REQUEST, move |_, _, invocation| {
        invocation.return_value(None);
        finish(&of, FAILED, &VariantDict::new(None));
        if let Some(window) = closing.get_webview_window(&of) {
            let _ = window.close();
        }
    });
    let title = question.pick.title.clone();
    WAITING.with_borrow_mut(|w| {
        w.insert(label.clone(), Waiting { invocation, request, pick: question.pick, filters: question.filters });
    });

    let app = app.clone();
    let folder = question.folder.map(|f| Opening { folder: paths::encode(f), ..Default::default() });
    tauri::async_runtime::spawn(async move {
        let built = super::window(&app, &label, folder.into_iter().collect())
            .title(if title.is_empty() { "Simple Files" } else { &title })
            .inner_size(980.0, 640.0)
            // Shown once it is tied to the window it belongs to.
            .visible(false)
            .build();
        let _ = app.run_on_main_thread(move || match built {
            Ok(window) if WAITING.with_borrow(|w| w.contains_key(&label)) => {
                if let Ok(gtk) = window.gtk_window() {
                    attach(&gtk, &question.parent, question.modal);
                }
                let _ = window.show();
                let _ = window.set_focus();
            }
            Ok(window) => drop(window.close()),
            Err(_) => drop(finish(&label, FAILED, &VariantDict::new(None))),
        });
    });
}

/// Keeps the dialog above the window of the program that asks: `wayland:<handle>` or `x11:<hex id>`.
#[allow(unsafe_code)]
fn attach(window: &gtk::ApplicationWindow, parent: &str, modal: bool) {
    window.realize();
    let Some(surface) = window.window() else { return };
    let display = surface.display();
    if let Some(id) = parent.strip_prefix("x11:") {
        let id = u64::from_str_radix(id.trim_start_matches("0x"), 16);
        let (Ok(id), Ok(display)) = (id, display.downcast::<gdkx11::X11Display>()) else { return };
        surface.set_transient_for(gdkx11::X11Window::foreign_new_for_display(&display, id).upcast_ref());
    } else if let Some(handle) = parent.strip_prefix("wayland:").and_then(|h| CString::new(h).ok()) {
        if display.type_().name() != "GdkWaylandDisplay" {
            return;
        }
        // SAFETY: a realised toplevel of the Wayland display, checked above, and a string that
        // outlives the call. GTK has no safe binding for this.
        unsafe { gdk_wayland_sys::gdk_wayland_window_set_transient_for_exported(surface.as_ptr().cast(), handle.as_ptr()) };
    } else {
        return;
    }
    window.set_modal(modal);
}

/// Answers the program, if it still waits. On the interface thread.
fn finish(label: &str, response: u32, results: &VariantDict) -> bool {
    let Some(waiting) = WAITING.with_borrow_mut(|w| w.remove(label)) else { return false };
    let bus = waiting.invocation.connection();
    if let Some(request) = waiting.request {
        let _ = bus.unregister_object(request);
    }
    waiting.invocation.return_value(Some(&reply(response, results)));
    // The app may end with this window.
    let _ = bus.flush_sync(Cancellable::NONE);
    true
}

/// A window is gone. If it was a dialog, nothing was chosen.
pub fn closed(label: &str) {
    finish(label, CANCELLED, &VariantDict::new(None));
}

/// What this window should let the person choose; `None` for an ordinary window.
pub fn asked(label: &str) -> Option<Pick> {
    WAITING.with_borrow(|w| w.get(label).map(|w| w.pick.clone()))
}

#[derive(Deserialize)]
pub struct Answer {
    paths: Vec<String>,
    filter: Option<usize>,
    extras: HashMap<String, String>,
    /// The person agreed to replace the file.
    replace: bool,
}

/// The chosen paths, if they are what the program asked for.
fn chosen(pick: &Pick, answer: &Answer) -> CmdResult<Vec<PathBuf>> {
    let files = paths::decode_all(&answer.paths)?;
    if files.is_empty() || files.len() > 1 && !pick.multiple {
        return Err(CmdError::invalid("Choose one"));
    }
    let gone = || CmdError::invalid("That is no longer there");
    match pick.mode {
        Mode::Open if files.iter().all(|f| f.metadata().is_ok_and(|m| !m.is_dir())) => Ok(files),
        Mode::Folder if files.iter().all(|f| f.is_dir()) => Ok(files),
        Mode::Open | Mode::Folder => Err(gone()),
        Mode::Save => {
            let file = &files[0];
            paths::name(&file.file_name().map(paths::encode).unwrap_or_default())?;
            if !file.parent().is_some_and(Path::is_dir) {
                return Err(gone());
            }
            if file.is_dir() {
                return Err(CmdError::invalid("There is a folder with that name"));
            }
            if file.symlink_metadata().is_ok() && !answer.replace {
                return Err(CmdError::new("exists", "There is a file with that name"));
            }
            Ok(files)
        }
        Mode::SaveFiles if files[0].is_dir() => {
            let free: Vec<PathBuf> = pick.names.iter().map(|n| paths::free_name(&files[0], n, false)).collect();
            // `a` can become `a (2)` when the program also has an `a (2)`.
            if free.iter().collect::<HashSet<_>>().len() < free.len() {
                return Err(CmdError::invalid("These names are taken there. Choose another folder."));
            }
            Ok(free)
        }
        Mode::SaveFiles => Err(gone()),
    }
}

/// `None` if the person cancels.
#[tauri::command]
pub fn pick_answer(window: WebviewWindow, answer: Option<Answer>) -> CmdResult<()> {
    let label = window.label();
    let results = VariantDict::new(None);
    let mut response = CANCELLED;
    if let Some(answer) = answer {
        response = 0;
        WAITING.with_borrow(|waiting| {
            let waiting = waiting.get(label).ok_or_else(|| CmdError::invalid("The program no longer waits for this"))?;
            let files = chosen(&waiting.pick, &answer)?;
            let uris: Vec<String> = files.iter().map(|f| gio::File::for_path(f).uri().into()).collect();
            results.insert_value("uris", &uris.to_variant());
            let extras: Vec<(String, String)> = waiting
                .pick
                .extras
                .iter()
                .map(|e| {
                    let allowed = |v: &&String| {
                        if e.options.is_empty() { *v == "true" || *v == "false" } else { e.options.iter().any(|o| o.0 == **v) }
                    };
                    (e.id.clone(), answer.extras.get(&e.id).filter(allowed).unwrap_or(&e.value).clone())
                })
                .collect();
            results.insert_value("choices", &extras.to_variant());
            if let Some(filter) = answer.filter.and_then(|at| waiting.filters.get(at)) {
                results.insert_value("current_filter", filter);
            }
            if waiting.pick.mode == Mode::Open {
                results.insert_value("writable", &true.to_variant());
            }
            Ok::<_, CmdError>(())
        })?;
    }
    finish(label, response, &results);
    Ok(window.close()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(options: &[(&str, Variant)]) -> Variant {
        let dict = VariantDict::new(None);
        options.iter().for_each(|(k, v)| dict.insert_value(k, v));
        let handle = glib::variant::ObjectPath::try_from("/a/b".to_string()).unwrap();
        Variant::tuple_from_iter([handle.to_variant(), "no.such.app".to_variant(), "".to_variant(), "Title".to_variant(), dict.end()])
    }

    fn answer(files: &[&Path]) -> Answer {
        Answer { paths: files.iter().map(paths::encode).collect(), filter: None, extras: HashMap::new(), replace: false }
    }

    #[test]
    fn questions_are_read_with_their_filters() {
        let images = ("Images".to_string(), vec![(1u32, "image/png".to_string()), (0, "*.[jJ][pP][gG]".to_string())]).to_variant();
        let text = ("Text".to_string(), vec![(0u32, "*.txt".to_string())]).to_variant();
        let filters = Variant::array_from_iter_with_type(images.type_(), [&images, &text]);
        let extras = vec![("enc".to_string(), "_Encoding".to_string(), vec![("u".to_string(), "UTF-8".to_string())], "u".to_string())];
        let q = question(
            "OpenFile",
            &call(&[
                ("filters", filters),
                ("current_filter", text.clone()),
                ("accept_label", "_Add__it".to_variant()),
                ("choices", extras.to_variant()),
                ("current_folder", b"/tmp\0".to_vec().to_variant()),
            ]),
        )
        .unwrap();
        assert!(q.pick.mode == Mode::Open && q.pick.filter == 1 && q.filters == [images, text]);
        assert_eq!((q.pick.accept.as_str(), q.pick.extras[0].label.as_str()), ("Add_it", "Encoding"));
        assert_eq!(q.folder.as_deref(), Some(Path::new("/tmp")));
        assert!(q.pick.filters[0].globs.contains(&"*.[jJ][pP][gG]".to_string()));
        assert_eq!(known_pattern("50:image/png:*.png"), Some(("image/png".into(), "*.png".into())));
        assert_eq!(known_pattern("# comment:x:y"), None);
    }

    #[test]
    fn suggested_names_cannot_lead_elsewhere() {
        let name = |n: &str| question("SaveFile", &call(&[("current_name", n.to_variant())])).unwrap().pick.name;
        assert_eq!(
            (name("a.txt"), name("../../x"), name("/etc/passwd"), name("..")),
            ("a.txt".into(), "x".into(), "passwd".into(), "".into())
        );
        let files = |f: &[&[u8]]| question("SaveFiles", &call(&[("files", f.iter().map(|b| b.to_vec()).collect::<Vec<_>>().to_variant())]));
        assert_eq!(files(&[b"a\0", b"../b\0"]).unwrap().pick.names, ["a", "b"]);
        assert!(files(&[]).is_none() && files(&[b"..\0"]).is_none() && files(&[b"a\0", b"x/a\0"]).is_none());
    }

    #[test]
    fn answers_are_checked_against_the_question() {
        let dir = std::env::temp_dir().join(format!("sf-pick-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let (file, sub, new) = (dir.join("a.txt"), dir.join("sub"), dir.join("new.txt"));
        let open = question("OpenFile", &call(&[])).unwrap().pick;
        assert!(!open.multiple);
        assert!(chosen(&open, &answer(&[&file])).is_ok());
        assert!(chosen(&open, &answer(&[&sub])).is_err() && chosen(&open, &answer(&[&new])).is_err());
        assert!(chosen(&open, &answer(&[])).is_err() && chosen(&open, &answer(&[&file, &file])).is_err());
        assert!(chosen(&open, &answer(&[Path::new("a.txt")])).is_err());
        let folder = question("OpenFile", &call(&[("directory", true.to_variant())])).unwrap().pick;
        assert!(chosen(&folder, &answer(&[&sub])).is_ok() && chosen(&folder, &answer(&[&file])).is_err());
        let save = question("SaveFile", &call(&[])).unwrap().pick;
        assert!(chosen(&save, &answer(&[&new])).is_ok() && chosen(&save, &answer(&[&sub])).is_err());
        assert_eq!(chosen(&save, &answer(&[&file])).unwrap_err().code, "exists");
        assert!(chosen(&save, &Answer { replace: true, ..answer(&[&file]) }).is_ok());
        assert!(chosen(&save, &answer(&[&dir.join("none/x")])).is_err());
        let several = question("SaveFiles", &call(&[("files", vec![b"a.txt\0".to_vec(), b"b\0".to_vec()].to_variant())])).unwrap().pick;
        assert_eq!(chosen(&several, &answer(&[&dir])).unwrap(), [dir.join("a (2).txt"), dir.join("b")]);
        let clash = [("files", vec![b"a.txt\0".to_vec(), b"a (2).txt\0".to_vec()].to_variant())];
        assert!(chosen(&question("SaveFiles", &call(&clash)).unwrap().pick, &answer(&[&dir])).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn items_are_shown_selected_in_their_folder() {
        let dir = std::env::temp_dir().join(format!("sf-show-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(dir.join("a.txt"), "a").unwrap();
        let all = || [dir.join("a.txt"), dir.join("sub"), dir.join("gone")].into_iter();
        let shown = openings(all(), true, true);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].select.len() == 2 && shown[0].properties);
        let opened = openings(all(), false, false);
        assert_eq!(opened.iter().map(|o| o.select.len()).collect::<Vec<_>>(), [1, 0]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
