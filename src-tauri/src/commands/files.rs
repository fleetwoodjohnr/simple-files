//! Listing and the quick file operations. Copy, move and delete are jobs (jobs.rs).

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use simple_files_core::ops::{self, Bin, Step};
use simple_files_core::{Error, archive, list, paths};
use tauri::{AppHandle, Manager, State};

use super::{CmdError, CmdResult, blocking};
use crate::state::{AppState, lock};

#[tauri::command]
pub async fn list(path: String) -> CmdResult<Vec<list::Entry>> {
    blocking(move || match path.split_once(paths::ARCHIVE) {
        Some((file, inner)) => Ok(archive::children(&archive::list(&paths::decode(file)?)?, inner)),
        None => Ok(list::list(&paths::decode(&path)?)?),
    })
    .await
}

#[derive(Serialize)]
pub struct Space {
    free: u64,
    total: u64,
}

#[tauri::command]
pub async fn space(path: String) -> CmdResult<Space> {
    blocking(move || {
        let s = rustix::fs::statvfs(&paths::decode(&path)?).map_err(std::io::Error::from)?;
        Ok(Space { free: s.f_bavail * s.f_frsize, total: s.f_blocks * s.f_frsize })
    })
    .await
}

#[derive(Serialize)]
pub struct Properties {
    #[serde(flatten)]
    totals: list::Totals,
    mode: u32,
    uid: u32,
    gid: u32,
    owner: String,
    group: String,
    accessed: i64,
    modified: i64,
    link_to: Option<String>,
    /// Permissions can be changed (the file is yours).
    mine: bool,
}

/// Names from `/etc/passwd` and `/etc/group`; the number when the account is not listed there.
fn name_of(table: &str, id: u32) -> String {
    let text = std::fs::read_to_string(table).unwrap_or_default();
    let found = text.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        (fields.nth(1)?.parse() == Ok(id)).then(|| name.to_string())
    });
    found.unwrap_or_else(|| id.to_string())
}

#[tauri::command]
pub async fn properties(paths_in: Vec<String>) -> CmdResult<Properties> {
    blocking(move || {
        let targets = paths::decode_all(&paths_in)?;
        let first = targets.first().ok_or_else(|| CmdError::invalid("nothing selected"))?;
        let meta = first.symlink_metadata()?;
        // A single folder counts what is in it, not itself.
        let mut totals = list::totals(&targets, &AtomicBool::new(false));
        if targets.len() == 1 && meta.is_dir() {
            totals.folders = totals.folders.saturating_sub(1);
        }
        Ok(Properties {
            totals,
            mode: meta.mode() & 0o7777,
            uid: meta.uid(),
            gid: meta.gid(),
            owner: name_of("/etc/passwd", meta.uid()),
            group: name_of("/etc/group", meta.gid()),
            accessed: meta.atime() * 1000,
            modified: meta.mtime() * 1000,
            link_to: std::fs::read_link(first).ok().map(paths::encode),
            mine: meta.uid() == rustix::process::getuid().as_raw(),
        })
    })
    .await
}

#[tauri::command]
pub async fn set_mode(path: String, mode: u32) -> CmdResult<()> {
    blocking(move || {
        let path = paths::decode(&path)?;
        // Changing a link's mode would change its target's.
        if path.symlink_metadata()?.file_type().is_symlink() {
            return Err(CmdError::invalid("A link has no permissions of its own"));
        }
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode & 0o777))?;
        Ok(())
    })
    .await
}

#[tauri::command]
pub fn create(state: State<AppState>, dir: String, name: String, folder: bool) -> CmdResult<String> {
    let path = ops::create(&paths::decode(&dir)?, &name, folder)?;
    let encoded = paths::encode(&path);
    state.remember(Step::Create { path, folder });
    Ok(encoded)
}

#[tauri::command]
pub fn link(state: State<AppState>, targets: Vec<String>, dir: String) -> CmdResult<()> {
    let dir = paths::decode(&dir)?;
    for target in paths::decode_all(&targets)? {
        let made = ops::link(&target, &dir)?;
        state.remember(Step::Create { path: made, folder: false });
    }
    Ok(())
}

#[tauri::command]
pub async fn rename(app: AppHandle, items: Vec<(String, String)>) -> CmdResult<()> {
    blocking(move || {
        let items = items.into_iter().map(|(p, n)| Ok((paths::decode(&p)?, n))).collect::<CmdResult<Vec<_>>>()?;
        let done = ops::rename(&items)?;
        if !done.is_empty() {
            app.state::<AppState>().remember(Step::Rename(done));
        }
        Ok(())
    })
    .await
}

/// The desktop's trash (freedesktop.org), shared with other file managers.
pub struct SystemBin;

fn trash_error(e: trash::Error) -> Error {
    match e {
        trash::Error::FileSystem { .. } => Error::new("There is no trash here. Use Shift+Delete to delete for good."),
        e => Error::new(format!("The trash could not do that ({e})")),
    }
}

impl Bin for SystemBin {
    fn put(&self, targets: &[PathBuf]) -> simple_files_core::Result<()> {
        trash::delete_all(targets).map_err(trash_error)
    }

    fn restore(&self, originals: &[PathBuf]) -> simple_files_core::Result<()> {
        let mut items = trash::os_limited::list().map_err(trash_error)?;
        // Newest first, so each path brings back the item trashed last.
        items.sort_by_key(|i| std::cmp::Reverse(i.time_deleted));
        let mut chosen = Vec::new();
        for path in originals {
            if let Some(at) = items.iter().position(|i| i.original_path() == *path) {
                chosen.push(items.remove(at));
            }
        }
        if chosen.len() < originals.len() {
            return Err(Error::new("It is no longer in the trash"));
        }
        trash::os_limited::restore_all(chosen).map_err(trash_error)
    }
}

#[tauri::command]
pub async fn undo(app: AppHandle) -> CmdResult<()> {
    blocking(move || {
        let state = app.state::<AppState>();
        let step = lock(&state.undo).pop().ok_or_else(|| CmdError::invalid("There is nothing to undo"))?;
        step.undo(&SystemBin)?;
        lock(&state.redo).push(step);
        Ok(())
    })
    .await
}

#[tauri::command]
pub async fn redo(app: AppHandle) -> CmdResult<()> {
    blocking(move || {
        let state = app.state::<AppState>();
        let step = lock(&state.redo).pop().ok_or_else(|| CmdError::invalid("There is nothing to redo"))?;
        let again = step.redo(&SystemBin)?;
        lock(&state.undo).push(again);
        Ok(())
    })
    .await
}

#[derive(Serialize)]
pub struct Trashed {
    id: String,
    name: String,
    from: String,
    deleted: i64,
    dir: bool,
    size: u64,
}

#[tauri::command]
pub async fn trash_list() -> CmdResult<Vec<Trashed>> {
    blocking(|| {
        let items = trash::os_limited::list().map_err(trash_error)?;
        Ok(items
            .into_iter()
            .map(|item| {
                let (dir, size) = match trash::os_limited::metadata(&item).map(|m| m.size) {
                    Ok(trash::TrashItemSize::Bytes(n)) => (false, n),
                    Ok(trash::TrashItemSize::Entries(n)) => (true, n as u64),
                    Err(_) => (false, 0),
                };
                Trashed {
                    id: paths::encode(&item.id),
                    name: paths::encode(&item.name),
                    from: paths::encode(&item.original_parent),
                    deleted: item.time_deleted * 1000,
                    dir,
                    size,
                }
            })
            .collect())
    })
    .await
}

fn trashed(ids: &[String]) -> CmdResult<Vec<trash::TrashItem>> {
    let wanted = ids.iter().map(|i| paths::decode_os(i)).collect::<Result<std::collections::HashSet<_>, _>>()?;
    let mut items = trash::os_limited::list().map_err(trash_error)?;
    items.retain(|i| wanted.contains(&i.id));
    Ok(items)
}

#[tauri::command]
pub async fn trash_restore(ids: Vec<String>) -> CmdResult<()> {
    blocking(move || Ok(trash::os_limited::restore_all(trashed(&ids)?).map_err(trash_error)?)).await
}

/// `None` empties the trash.
#[tauri::command]
pub async fn trash_purge(ids: Option<Vec<String>>) -> CmdResult<()> {
    blocking(move || {
        let items = match ids {
            Some(ids) => trashed(&ids)?,
            None => trash::os_limited::list().map_err(trash_error)?,
        };
        Ok(trash::os_limited::purge_all(items).map_err(trash_error)?)
    })
    .await
}
