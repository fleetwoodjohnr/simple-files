//! Folder listing.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use serde::Serialize;

use crate::{Result, paths};

pub const DIR: u8 = 1;
pub const LINK: u8 = 2;
pub const EXEC: u8 = 4;
/// A link whose target is missing.
pub const BROKEN: u8 = 8;

/// Sent as a compact array: a big folder is many thousands of these.
#[derive(Debug, Clone, Serialize)]
pub struct Entry(
    /// Name, encoded (see `paths`).
    pub String,
    pub u8,
    pub u64,
    /// Modified, unix milliseconds.
    pub i64,
);

/// A link is described by what it points to (so a link to a folder opens), and marked as a link.
pub fn entry(path: &Path, name: &std::ffi::OsStr) -> Option<Entry> {
    let mut meta = path.symlink_metadata().ok()?;
    let mut flags = 0;
    if meta.file_type().is_symlink() {
        flags |= LINK;
        match path.metadata() {
            Ok(target) => meta = target,
            Err(_) => flags |= BROKEN,
        }
    }
    if meta.is_dir() {
        flags |= DIR;
    } else if meta.is_file() && meta.permissions().mode() & 0o111 != 0 {
        flags |= EXEC;
    }
    let size = if meta.is_dir() { 0 } else { meta.size() };
    Some(Entry(paths::encode(name), flags, size, meta.mtime() * 1000 + meta.mtime_nsec() / 1_000_000))
}

pub fn list(dir: &Path) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        if let Some(e) = entry(&item.path(), &item.file_name()) {
            out.push(e);
        }
    }
    Ok(out)
}

#[derive(Serialize)]
pub struct Totals {
    pub size: u64,
    pub files: u64,
    pub folders: u64,
}

/// Everything below the given paths, not following links.
pub fn totals(roots: &[std::path::PathBuf], stop: &std::sync::atomic::AtomicBool) -> Totals {
    let mut t = Totals { size: 0, files: 0, folders: 0 };
    let mut pending: Vec<_> = roots.to_vec();
    while let Some(path) = pending.pop() {
        if stop.load(std::sync::atomic::Ordering::Relaxed) {
            break;
        }
        let Ok(meta) = path.symlink_metadata() else { continue };
        if meta.is_dir() {
            t.folders += 1;
            if let Ok(items) = std::fs::read_dir(&path) {
                pending.extend(items.flatten().map(|i| i.path()));
            }
        } else {
            t.files += 1;
            t.size += meta.size();
        }
    }
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_described_by_their_targets() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("folder")).unwrap();
        std::fs::write(dir.path().join("folder/f"), "12345").unwrap();
        std::os::unix::fs::symlink("folder", dir.path().join("to-folder")).unwrap();
        std::os::unix::fs::symlink("gone", dir.path().join("broken")).unwrap();
        let mut got = list(dir.path()).unwrap();
        got.sort_by(|a, b| a.0.cmp(&b.0));
        let flags: Vec<_> = got.iter().map(|e| (e.0.as_str(), e.1)).collect();
        assert_eq!(flags, [("broken", LINK | BROKEN), ("folder", DIR), ("to-folder", DIR | LINK)]);
        // Links are not followed when adding up sizes.
        let t = totals(&[dir.path().to_path_buf()], &Default::default());
        assert_eq!((t.files, t.folders), (3, 2));
    }
}
