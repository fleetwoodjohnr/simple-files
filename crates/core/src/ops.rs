//! Copy, move, delete, rename and create, with undo.
//!
//! The rules that keep data safe: a file is written under a temporary name and only then renamed
//! into place; nothing is overwritten unless the person chose Replace, and then the old file goes
//! only once the new one is complete; a moved file's source is removed only after it has arrived;
//! links are copied as links and never followed; a folder is never copied into itself.

use std::ffi::OsString;
use std::fs::{self, FileTimes, Metadata, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rustix::fs::{AtFlags, CWD, Dir, Mode, OFlags, RenameFlags, openat, renameat_with, unlinkat};
use rustix::io::Errno;
use serde::{Deserialize, Serialize};

use crate::{Error, Result, list, paths};

#[derive(Default)]
pub struct Control {
    cancel: AtomicBool,
    pause: AtomicBool,
}

impl Control {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn pause(&self, on: bool) {
        self.pause.store(on, Ordering::Relaxed);
    }
    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// Waits while paused; false once cancelled.
    fn go(&self) -> bool {
        while self.pause.load(Ordering::Relaxed) && !self.cancelled() {
            std::thread::sleep(Duration::from_millis(100));
        }
        !self.cancelled()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Choice {
    Replace,
    KeepBoth,
    Skip,
}

pub struct Conflict<'a> {
    pub from: &'a Path,
    pub to: &'a Path,
    /// Both are folders: replacing means merging.
    pub merge: bool,
    /// A file and a folder: neither can replace the other.
    pub mismatch: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub done_items: u64,
    pub total_items: u64,
    pub current: String,
}

pub trait Host {
    fn progress(&mut self, _p: &Progress) {}
    /// `None` cancels the whole operation.
    fn conflict(&mut self, c: &Conflict) -> Option<Choice>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Copy,
    Move,
}

#[derive(Debug, Default)]
pub struct Outcome {
    /// New paths that did not exist before; their contents are not listed again.
    pub created: Vec<PathBuf>,
    /// What moved, from and to.
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// Folders made while moving, removed again by undo if left empty.
    pub made: Vec<PathBuf>,
    pub errors: Vec<(String, String)>,
    pub skipped: u64,
    pub cancelled: bool,
}

struct Run<'a> {
    kind: Kind,
    host: &'a mut dyn Host,
    control: &'a Control,
    progress: Progress,
    out: Outcome,
}

/// Renames without ever replacing something that is already there.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        Ok(()) => Ok(()),
        // Filesystems without the flag (some network and FUSE ones): check, then rename.
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {
            if to.symlink_metadata().is_ok() {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            fs::rename(from, to)
        }
        Err(e) => Err(e.into()),
    }
}

/// Folders are emptied through an open handle, not through their path. Where others can write, a
/// folder could be swapped for a link half way, and by path this would then remove what the link
/// points to. `held` is the open folder that `path` is in; `None` for what the person picked.
fn open_folder(held: Option<BorrowedFd>, path: &Path) -> rustix::io::Result<OwnedFd> {
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    match (held, path.file_name()) {
        (Some(folder), Some(name)) => openat(folder, name, flags, Mode::empty()),
        _ => openat(CWD, path, flags, Mode::empty()),
    }
}

fn names(folder: &OwnedFd) -> io::Result<Vec<OsString>> {
    let mut out = Vec::new();
    for item in Dir::read_from(folder)? {
        let name = item?.file_name().to_bytes().to_vec();
        if name != b"." && name != b".." {
            out.push(OsString::from_vec(name));
        }
    }
    Ok(out)
}

fn remove(held: Option<BorrowedFd>, path: &Path, flags: AtFlags) -> io::Result<()> {
    Ok(match (held, path.file_name()) {
        (Some(folder), Some(name)) => unlinkat(folder, name, flags),
        _ => unlinkat(CWD, path, flags),
    }?)
}

fn temp_beside(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!(".sf-part-{}-{n}", std::process::id()))
}

fn put(temp: &Path, to: &Path, replace: bool) -> io::Result<()> {
    if replace { fs::rename(temp, to) } else { rename_new(temp, to) }
}

impl Run<'_> {
    fn report(&mut self, current: &Path) {
        self.progress.current = current.file_name().map(paths::encode).unwrap_or_default();
        self.host.progress(&self.progress);
    }

    fn fail(&mut self, path: &Path, e: impl Into<Error>) {
        self.out.errors.push((paths::encode(path), e.into().0));
    }

    fn copy_file(&mut self, from: &Path, to: &Path, replace: bool) -> io::Result<()> {
        let mut input = OpenOptions::new().read(true).custom_flags(OFlags::NOFOLLOW.bits() as i32).open(from)?;
        let meta = input.metadata()?;
        let temp = temp_beside(to);
        let written = (|| {
            let mut output = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temp)?;
            loop {
                if !self.control.go() {
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
                }
                // In pieces, so that progress and cancel stay live; the kernel still does the copy
                // (and shares blocks on filesystems that can).
                let n = io::copy(&mut (&mut input).take(8 << 20), &mut output)?;
                if n == 0 {
                    break;
                }
                self.progress.done_bytes += n;
                self.report(from);
            }
            // Filesystems such as FAT refuse some of this; the data is what matters.
            if let (Ok(modified), Ok(accessed)) = (meta.modified(), meta.accessed()) {
                let _ = output.set_times(FileTimes::new().set_modified(modified).set_accessed(accessed));
            }
            // Never carry setuid or setgid onto a copy.
            let _ = output.set_permissions(Permissions::from_mode(meta.permissions().mode() & 0o1777));
            drop(output);
            put(&temp, to, replace)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written
    }

    /// Puts `from` at `to`. `fresh` says the folder it goes into was made by this operation.
    fn place(&mut self, held: Option<BorrowedFd>, from: &Path, to: PathBuf, fresh: bool) {
        if !self.control.go() {
            self.out.cancelled = true;
            return;
        }
        let meta = match from.symlink_metadata() {
            Ok(m) => m,
            Err(e) => return self.fail(from, e),
        };
        let mut to = to;
        let (mut merge, mut replace) = (false, false);
        if let Ok(there) = to.symlink_metadata() {
            let conflict = Conflict { from, to: &to, merge: meta.is_dir() && there.is_dir(), mismatch: meta.is_dir() != there.is_dir() };
            let (both_dirs, mismatch) = (conflict.merge, conflict.mismatch);
            match self.host.conflict(&conflict) {
                None => {
                    self.control.cancel();
                    self.out.cancelled = true;
                    return;
                }
                Some(Choice::Skip) => {
                    self.out.skipped += 1;
                    return;
                }
                Some(Choice::KeepBoth) => to = keep_both(&to, meta.is_dir()),
                Some(Choice::Replace) if mismatch => return self.fail(from, Error::new("A file and a folder cannot replace each other")),
                Some(Choice::Replace) => (merge, replace) = (both_dirs, !both_dirs),
            }
        }
        // The same file reached twice (a hard link, or two names for one folder) must not be
        // "replaced" with itself.
        if replace && same_file(&meta, &to) {
            self.out.skipped += 1;
            return;
        }
        if self.kind == Kind::Move && !merge {
            let renamed = if replace { fs::rename(from, &to) } else { rename_new(from, &to) };
            match renamed {
                Ok(()) => {
                    self.progress.done_items += 1;
                    self.report(from);
                    self.out.moved.push((from.into(), to));
                    return;
                }
                Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
                Err(e) => return self.fail(from, e),
            }
        }
        if meta.is_dir() {
            self.place_folder(held, from, &to, &meta, merge, fresh);
        } else if let Err(e) = self.place_leaf(from, &to, &meta, replace) {
            if e.kind() == io::ErrorKind::Interrupted && self.control.cancelled() {
                self.out.cancelled = true;
            } else {
                self.fail(from, e);
            }
        } else {
            self.progress.done_items += 1;
            self.report(from);
            match self.kind {
                Kind::Copy if !replace && !fresh => self.out.created.push(to),
                Kind::Copy => {}
                Kind::Move => match remove(held, from, AtFlags::empty()) {
                    Ok(()) => self.out.moved.push((from.into(), to)),
                    Err(e) => self.fail(from, e),
                },
            }
        }
    }

    fn place_leaf(&mut self, from: &Path, to: &Path, meta: &Metadata, replace: bool) -> io::Result<()> {
        if meta.file_type().is_symlink() {
            let target = fs::read_link(from)?;
            let temp = temp_beside(to);
            std::os::unix::fs::symlink(target, &temp)?;
            return put(&temp, to, replace).inspect_err(|_| {
                let _ = fs::remove_file(&temp);
            });
        }
        if !meta.is_file() {
            return Err(io::Error::other("Sockets, pipes and device files are not copied"));
        }
        self.copy_file(from, to, replace)
    }

    fn place_folder(&mut self, held: Option<BorrowedFd>, from: &Path, to: &Path, meta: &Metadata, merge: bool, fresh: bool) {
        let opened = open_folder(held, from).map_err(io::Error::from).and_then(|f| Ok((names(&f)?, f)));
        let (items, folder) = match opened {
            Ok(opened) => opened,
            Err(e) => return self.fail(from, e),
        };
        if !merge {
            // Writable until it is filled; the source's mode is applied afterwards.
            if let Err(e) = fs::create_dir(to) {
                return self.fail(from, e);
            }
            match self.kind {
                Kind::Copy if !fresh => self.out.created.push(to.into()),
                Kind::Copy => {}
                Kind::Move => self.out.made.push(to.into()),
            }
        }
        for item in items {
            self.place(Some(folder.as_fd()), &from.join(&item), to.join(&item), !merge);
            if self.out.cancelled {
                return;
            }
        }
        if !merge {
            if let (Ok(modified), Ok(folder)) = (meta.modified(), fs::File::open(to)) {
                let _ = folder.set_times(FileTimes::new().set_modified(modified));
            }
            let _ = fs::set_permissions(to, Permissions::from_mode(meta.permissions().mode() & 0o1777));
        }
        self.progress.done_items += 1;
        if self.kind == Kind::Move {
            // Stays if anything in it was skipped or failed.
            match remove(held, from, AtFlags::REMOVEDIR) {
                Err(e) if e.kind() != io::ErrorKind::DirectoryNotEmpty => self.fail(from, e),
                _ => {}
            }
        }
    }
}

fn same_file(meta: &Metadata, other: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    other.symlink_metadata().is_ok_and(|o| o.dev() == meta.dev() && o.ino() == meta.ino())
}

fn keep_both(to: &Path, is_dir: bool) -> PathBuf {
    match (to.parent(), to.file_name()) {
        (Some(dir), Some(name)) => paths::free_name(dir, name, is_dir),
        _ => to.into(),
    }
}

/// Copies or moves `sources` into the folder `dest`.
pub fn transfer(kind: Kind, sources: &[PathBuf], dest: &Path, host: &mut dyn Host, control: &Control) -> Result<Outcome> {
    let dest_real = fs::canonicalize(dest)?;
    if !dest_real.is_dir() {
        return Err(Error::new("The destination is not a folder"));
    }
    let mut work = Vec::new();
    for source in sources {
        let meta = source.symlink_metadata()?;
        let name = source.file_name().ok_or_else(|| Error::new("The top of a drive cannot be copied or moved as one item"))?;
        if meta.is_dir() && dest_real.starts_with(fs::canonicalize(source)?) {
            return Err(Error::new("A folder cannot be put inside itself"));
        }
        let here = source.parent().and_then(|p| fs::canonicalize(p).ok()).is_some_and(|p| p == dest_real);
        match (here, kind) {
            // Pasting where it came from makes a second copy; moving there is nothing to do.
            (true, Kind::Copy) => work.push((source.clone(), keep_both(&dest.join(name), meta.is_dir()))),
            (true, Kind::Move) => {}
            (false, _) => work.push((source.clone(), dest.join(name))),
        }
    }
    let mut run = Run { kind, host, control, progress: Progress::default(), out: Outcome::default() };
    // A move on the same disk is a rename: nothing to add up.
    let renames = kind == Kind::Move && work.iter().all(|(s, _)| same_device(s, &dest_real));
    if renames {
        run.progress.total_items = work.len() as u64;
    } else {
        let all: Vec<PathBuf> = work.iter().map(|(s, _)| s.clone()).collect();
        let totals = list::totals(&all, &control.cancel);
        run.progress.total_bytes = totals.size;
        run.progress.total_items = totals.files + totals.folders;
    }
    for (from, to) in work {
        run.place(None, &from, to, false);
        if run.out.cancelled {
            break;
        }
    }
    Ok(run.out)
}

fn same_device(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    matches!((a.symlink_metadata(), b.metadata()), (Ok(a), Ok(b)) if a.dev() == b.dev())
}

/// Permanent delete. Links are removed, not what they point to.
pub fn delete(targets: &[PathBuf], host: &mut dyn Host, control: &Control) -> Outcome {
    fn walk(held: Option<BorrowedFd>, path: &Path, host: &mut dyn Host, control: &Control, progress: &mut Progress, out: &mut Outcome) {
        if !control.go() {
            out.cancelled = true;
            return;
        }
        let result = match open_folder(held, path) {
            // A file or a link.
            Err(Errno::NOTDIR | Errno::LOOP) => remove(held, path, AtFlags::empty()),
            Err(e) => Err(e.into()),
            Ok(folder) => names(&folder).and_then(|items| {
                for item in items {
                    walk(Some(folder.as_fd()), &path.join(item), host, control, progress, out);
                }
                if out.cancelled { Ok(()) } else { remove(held, path, AtFlags::REMOVEDIR) }
            }),
        };
        match result {
            Ok(()) => {
                progress.done_items += 1;
                progress.current = path.file_name().map(paths::encode).unwrap_or_default();
                host.progress(progress);
            }
            Err(e) => out.errors.push((paths::encode(path), Error::from(e).0)),
        }
    }
    let totals = list::totals(targets, &control.cancel);
    let mut progress = Progress { total_items: totals.files + totals.folders, ..Default::default() };
    let mut out = Outcome::default();
    for target in targets {
        walk(None, target, host, control, &mut progress, &mut out);
    }
    out
}

pub fn create(dir: &Path, name: &str, folder: bool) -> Result<PathBuf> {
    let path = dir.join(paths::name(name)?);
    if folder {
        fs::create_dir(&path)?;
    } else {
        OpenOptions::new().write(true).create_new(true).open(&path)?;
    }
    Ok(path)
}

pub fn link(target: &Path, dir: &Path) -> Result<PathBuf> {
    let name = target.file_name().ok_or_else(|| Error::new("Cannot link to the top of a drive"))?;
    let path = paths::free_name(dir, name, false);
    std::os::unix::fs::symlink(target, &path)?;
    Ok(path)
}

/// Renames each path to a new name in the same folder. Goes through temporary names so that
/// swapping names and shifting a numbered series work. All or nothing.
pub fn rename(items: &[(PathBuf, String)]) -> Result<Vec<(PathBuf, PathBuf)>> {
    let mut plan = Vec::new();
    for (from, new_name) in items {
        let to = from.with_file_name(paths::name(new_name)?);
        if *from != to {
            plan.push((from.clone(), temp_beside(from), to));
        }
    }
    let mut targets: Vec<&PathBuf> = plan.iter().map(|p| &p.2).collect();
    targets.sort();
    if targets.windows(2).any(|w| w[0] == w[1]) {
        return Err(Error::new("Two items would get the same name"));
    }
    let undo = |done: &[(PathBuf, PathBuf)]| {
        for (now, was) in done.iter().rev() {
            let _ = rename_new(now, was);
        }
    };
    let mut done = Vec::new();
    for (from, temp, _) in &plan {
        if let Err(e) = rename_new(from, temp) {
            undo(&done);
            return Err(e.into());
        }
        done.push((temp.clone(), from.clone()));
    }
    for (_, temp, to) in &plan {
        if let Err(e) = rename_new(temp, to) {
            undo(&done);
            return Err(Error::new(format!("{}: {}", to.file_name().unwrap_or_default().to_string_lossy(), Error::from(e))));
        }
        done.push((to.clone(), temp.clone()));
    }
    Ok(plan.into_iter().map(|(from, _, to)| (from, to)).collect())
}

/// Where deleted things go. The app uses the desktop's trash; tests use a folder.
pub trait Bin {
    fn put(&self, paths: &[PathBuf]) -> Result<()>;
    /// Brings back the most recently trashed item for each original path.
    fn restore(&self, paths: &[PathBuf]) -> Result<()>;
}

/// Something that was done and can be taken back.
#[derive(Debug, Clone)]
pub enum Step {
    Copy { sources: Vec<PathBuf>, dest: PathBuf, created: Vec<PathBuf> },
    Move { sources: Vec<PathBuf>, dest: PathBuf, moved: Vec<(PathBuf, PathBuf)>, made: Vec<PathBuf> },
    Rename(Vec<(PathBuf, PathBuf)>),
    Create { path: PathBuf, folder: bool },
    Trash(Vec<PathBuf>),
}

struct Quiet;
impl Host for Quiet {
    fn conflict(&mut self, _: &Conflict) -> Option<Choice> {
        // Undo and redo never overwrite.
        Some(Choice::Skip)
    }
}

fn failures(out: &Outcome) -> Result<()> {
    match out.errors.first() {
        Some((path, why)) => Err(Error::new(format!("{}: {why}", path.rsplit('/').next().unwrap_or(path)))),
        None if out.skipped > 0 => Err(Error::new("Something is in the way, so not everything could be put back")),
        None => Ok(()),
    }
}

impl Step {
    pub fn undo(&self, bin: &dyn Bin) -> Result<()> {
        match self {
            Step::Copy { created, .. } => bin.put(&existing(created)),
            Step::Move { moved, made, .. } => {
                let mut failed = None;
                for (from, to) in moved.iter().rev() {
                    if let Err(e) = move_back(to, from) {
                        failed = Some(e);
                    }
                }
                for folder in made.iter().rev() {
                    let _ = fs::remove_dir(folder);
                }
                failed.map_or(Ok(()), Err)
            }
            Step::Rename(pairs) => {
                let back: Vec<_> =
                    pairs.iter().map(|(from, to)| (to.clone(), from.file_name().map(paths::encode).unwrap_or_default())).collect();
                rename(&back).map(|_| ())
            }
            Step::Create { path, .. } => bin.put(&existing(std::slice::from_ref(path))),
            Step::Trash(originals) => bin.restore(originals),
        }
    }

    /// Does it again, giving the step that would undo that.
    pub fn redo(&self, bin: &dyn Bin) -> Result<Step> {
        let control = Control::default();
        match self {
            Step::Copy { sources, dest, .. } => {
                let out = transfer(Kind::Copy, sources, dest, &mut Quiet, &control)?;
                failures(&out)?;
                Ok(Step::Copy { sources: sources.clone(), dest: dest.clone(), created: out.created })
            }
            Step::Move { sources, dest, .. } => {
                let out = transfer(Kind::Move, sources, dest, &mut Quiet, &control)?;
                failures(&out)?;
                Ok(Step::Move { sources: sources.clone(), dest: dest.clone(), moved: out.moved, made: out.made })
            }
            Step::Rename(pairs) => {
                let again: Vec<_> =
                    pairs.iter().map(|(from, to)| (from.clone(), to.file_name().map(paths::encode).unwrap_or_default())).collect();
                Ok(Step::Rename(rename(&again)?))
            }
            Step::Create { path, folder } => {
                let (dir, name) = (path.parent(), path.file_name());
                let (Some(dir), Some(name)) = (dir, name) else { return Err(Error::new("Nothing to redo")) };
                create(dir, &paths::encode(name), *folder)?;
                Ok(self.clone())
            }
            Step::Trash(originals) => {
                bin.put(originals)?;
                Ok(self.clone())
            }
        }
    }
}

fn existing(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().filter(|p| p.symlink_metadata().is_ok()).cloned().collect()
}

fn move_back(now: &Path, was: &Path) -> Result<()> {
    if let Some(parent) = was.parent() {
        fs::create_dir_all(parent)?;
    }
    match rename_new(now, was) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            let parent = was.parent().ok_or_else(|| Error::new("Nothing to undo"))?;
            if was.symlink_metadata().is_ok() {
                return Err(Error::new("Something is in the way, so it could not be put back"));
            }
            let mut quiet = Quiet;
            let control = Control::default();
            let mut run =
                Run { kind: Kind::Move, host: &mut quiet, control: &control, progress: Progress::default(), out: Outcome::default() };
            let name = was.file_name().ok_or_else(|| Error::new("Nothing to undo"))?;
            run.place(None, now, parent.join(name), false);
            failures(&run.out)
        }
        other => Ok(other?),
    }
}

#[cfg(test)]
mod tests;
