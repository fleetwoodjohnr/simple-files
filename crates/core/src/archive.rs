//! Reading, extracting and creating archives. Archives are untrusted: a name may not leave the
//! folder being extracted into, links that point outside it are dropped, and no more is written
//! than the disk has room for.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::ops::{Control, rename_new};
use crate::{Error, Result, list, paths};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Zip,
    Tar,
    TarGz,
    TarBz2,
    TarXz,
    TarZst,
    SevenZ,
    /// Read through `bsdtar`, when it is installed.
    Rar,
}

const SUFFIXES: [(&str, Format); 13] = [
    (".zip", Format::Zip),
    (".jar", Format::Zip),
    (".tar.gz", Format::TarGz),
    (".tgz", Format::TarGz),
    (".tar.bz2", Format::TarBz2),
    (".tbz2", Format::TarBz2),
    (".tar.xz", Format::TarXz),
    (".txz", Format::TarXz),
    (".tar.zst", Format::TarZst),
    (".tzst", Format::TarZst),
    (".tar", Format::Tar),
    (".7z", Format::SevenZ),
    (".rar", Format::Rar),
];

pub fn format(path: &Path) -> Option<(Format, OsString)> {
    let name = path.file_name()?.as_bytes();
    let lower = name.to_ascii_lowercase();
    let (suffix, format) = SUFFIXES.iter().find(|(s, _)| lower.len() > s.len() && lower.ends_with(s.as_bytes()))?;
    Some((*format, OsString::from_vec(name[..name.len() - suffix.len()].to_vec())))
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    /// Encoded path inside, `/`-separated.
    pub path: String,
    pub dir: bool,
    pub size: u64,
    pub mtime: i64,
}

/// The name as components inside the archive; `None` if it tries to leave it.
fn inside(name: &[u8]) -> Option<PathBuf> {
    if name.starts_with(b"/") || name.contains(&0) {
        return None;
    }
    let mut out = PathBuf::new();
    for part in name.split(|&b| b == b'/') {
        match part {
            b"" | b"." => {}
            b".." => return None,
            p if p.len() > 255 => return None,
            p => out.push(std::ffi::OsStr::from_bytes(p)),
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

enum Content<'a> {
    Dir,
    File(&'a mut dyn Read),
    Link(Vec<u8>),
    /// A second name for a file that came earlier.
    Hard(Vec<u8>),
}

struct Member<'a> {
    name: Vec<u8>,
    size: u64,
    mode: u32,
    mtime: i64,
    content: Content<'a>,
}

fn bad(e: impl std::fmt::Display) -> Error {
    Error::new(format!("The archive is damaged or not supported ({e})"))
}

fn tar_reader(archive: &Path, format: Format) -> Result<Box<dyn Read>> {
    let file = io::BufReader::new(File::open(archive)?);
    Ok(match format {
        Format::Tar => Box::new(file),
        Format::TarGz => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        Format::TarBz2 => Box::new(bzip2::bufread::MultiBzDecoder::new(file)),
        Format::TarXz => Box::new(liblzma::bufread::XzDecoder::new_multi_decoder(file)),
        Format::TarZst => Box::new(zstd::stream::read::Decoder::with_buffer(file)?),
        _ => return Err(bad("not a tar file")),
    })
}

/// Calls `each` for every member of a zip, tar or 7z archive; contents are read only if `each` does.
fn members(archive: &Path, format: Format, each: &mut dyn FnMut(Member) -> Result<()>) -> Result<()> {
    match format {
        Format::Zip => {
            let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(bad)?;
            for i in 0..zip.len() {
                let mut file = zip.by_index(i).map_err(|e| match e {
                    zip::result::ZipError::UnsupportedArchive(why) if why.contains("Password") => {
                        Error::new("Password-protected archives are not supported")
                    }
                    e => bad(e),
                })?;
                let name = file.name_raw().to_vec();
                let mode = file.unix_mode().unwrap_or(0);
                let size = file.size();
                let mtime = file.last_modified().map_or(0, zip_time);
                let content = if file.is_dir() {
                    Content::Dir
                } else if mode & 0o170000 == 0o120000 {
                    let mut target = Vec::new();
                    (&mut file).take(4096).read_to_end(&mut target)?;
                    Content::Link(target)
                } else {
                    Content::File(&mut file)
                };
                each(Member { name, size, mode, mtime, content })?;
            }
        }
        Format::SevenZ => {
            let mut reader = sevenz_rust2::ArchiveReader::open(archive, sevenz_rust2::Password::empty()).map_err(bad)?;
            let mut failed = None;
            reader
                .for_each_entries(|entry, data| {
                    let mtime = if entry.has_last_modified_date {
                        (u64::from(entry.last_modified_date) / 10_000) as i64 - 11_644_473_600_000
                    } else {
                        0
                    };
                    // p7zip keeps the Unix mode in the high half of the Windows attributes.
                    let mode = if entry.windows_attributes & 0x8000 != 0 { entry.windows_attributes >> 16 } else { 0 };
                    let name = entry.name.clone().into_bytes();
                    let content = if entry.is_directory { Content::Dir } else { Content::File(&mut *data) };
                    let done = each(Member { name, size: entry.size, mode, mtime, content });
                    // The stream must be read to its end before the next entry.
                    let drained = io::copy(data, &mut io::sink());
                    match done.and_then(|()| drained.map(|_| ()).map_err(bad)) {
                        Ok(()) => Ok(true),
                        Err(e) => {
                            failed = Some(e);
                            Ok(false)
                        }
                    }
                })
                .map_err(bad)?;
            if let Some(e) = failed {
                return Err(e);
            }
        }
        Format::Rar => return Err(bad("RAR is read by bsdtar")),
        _ => {
            let mut tar = tar::Archive::new(tar_reader(archive, format)?);
            for entry in tar.entries().map_err(bad)? {
                let mut entry = entry.map_err(bad)?;
                let name = entry.path_bytes().into_owned();
                let link = entry.link_name_bytes().map(|l| l.into_owned()).unwrap_or_default();
                let header = entry.header();
                let (kind, mode) = (header.entry_type(), header.mode().unwrap_or(0));
                let mtime = header.mtime().unwrap_or(0) as i64 * 1000;
                let size = entry.size();
                let content = if kind.is_dir() {
                    Content::Dir
                } else if kind.is_symlink() {
                    Content::Link(link)
                } else if kind.is_hard_link() {
                    Content::Hard(link)
                } else if kind.is_file() || kind.is_contiguous() || kind.is_gnu_sparse() {
                    Content::File(&mut entry)
                } else {
                    continue; // devices, pipes, extended headers
                };
                each(Member { name, size, mode, mtime, content })?;
            }
        }
    }
    Ok(())
}

/// Zip stores local time without a zone; treated as UTC.
fn zip_time(t: zip::DateTime) -> i64 {
    let (y, m, d) = (i64::from(t.year()), i64::from(t.month().max(1)), i64::from(t.day().max(1)));
    // Days since 1970-01-01 from a civil date.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    (days * 86_400 + i64::from(t.hour()) * 3600 + i64::from(t.minute()) * 60 + i64::from(t.second())) * 1000
}

fn bsdtar() -> Result<std::process::Command> {
    let program = crate::preview::tool("bsdtar")
        .ok_or_else(|| Error::new("Opening RAR files needs “bsdtar” (package libarchive-tools or bsdtar)"))?;
    let mut command = std::process::Command::new(program);
    crate::env::clean(&mut command);
    Ok(command)
}

pub fn list(archive: &Path) -> Result<Vec<Item>> {
    let (format, _) = format(archive).ok_or_else(|| bad("unknown type"))?;
    let mut out = Vec::new();
    let mut push = |name: &[u8], dir: bool, size: u64, mtime: i64| {
        if let Some(path) = inside(name) {
            out.push(Item { path: paths::encode(path), dir, size, mtime });
        }
    };
    if format == Format::Rar {
        let run = bsdtar()?.arg("-tf").arg(archive).output()?;
        if !run.status.success() {
            return Err(bad(String::from_utf8_lossy(&run.stderr).trim()));
        }
        for line in run.stdout.split(|&b| b == b'\n') {
            push(line, line.ends_with(b"/"), 0, 0);
        }
    } else {
        members(archive, format, &mut |m| {
            push(&m.name, matches!(m.content, Content::Dir), m.size, m.mtime);
            Ok(())
        })?;
    }
    Ok(out)
}

/// What is directly in the folder `inner` (empty for the top), including folders that are only
/// implied by the paths below them.
pub fn children(items: &[Item], inner: &str) -> Vec<list::Entry> {
    let prefix = if inner.is_empty() { String::new() } else { format!("{inner}/") };
    let mut found: BTreeMap<&str, list::Entry> = BTreeMap::new();
    for item in items {
        let Some(rest) = item.path.strip_prefix(&prefix).filter(|r| !r.is_empty()) else { continue };
        let (name, deeper) = match rest.split_once('/') {
            Some((name, _)) => (name, true),
            None => (rest, false),
        };
        let dir = deeper || item.dir;
        let entry = list::Entry(name.into(), if dir { list::DIR } else { 0 }, if dir { 0 } else { item.size }, item.mtime);
        if deeper {
            found.entry(name).or_insert(entry);
        } else {
            found.insert(name, entry);
        }
    }
    found.into_values().collect()
}

struct Budget<'a> {
    bytes: u64,
    items: u64,
    control: &'a Control,
}

impl Budget<'_> {
    fn copy(&mut self, from: &mut dyn Read, to: &mut File, progress: &mut dyn FnMut(u64)) -> Result<()> {
        let mut buffer = vec![0; 1 << 16];
        loop {
            if self.control.cancelled() {
                return Err(Error::new("Cancelled"));
            }
            let n = from.read(&mut buffer).map_err(bad)?;
            if n == 0 {
                return Ok(());
            }
            self.bytes = self.bytes.checked_sub(n as u64).ok_or_else(|| Error::new("There is not enough free space to extract this"))?;
            to.write_all(&buffer[..n])?;
            progress(n as u64);
        }
    }
}

/// Extracts everything into the empty folder `root`.
fn unpack(archive: &Path, format: Format, root: &Path, control: &Control, progress: &mut dyn FnMut(u64)) -> Result<()> {
    let free = rustix::fs::statvfs(root).map(|s| s.f_bavail * s.f_frsize).unwrap_or(u64::MAX);
    let mut budget = Budget { bytes: free.saturating_sub(64 << 20), items: 2_000_000, control };
    let mut links: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    if format == Format::Rar {
        // bsdtar refuses `..` and absolute names itself; links are checked below.
        let status = bsdtar()?.arg("-xf").arg(archive).arg("-C").arg(root).status()?;
        if !status.success() {
            return Err(bad("bsdtar could not extract it"));
        }
    } else {
        members(archive, format, &mut |m| {
            let Some(path) = inside(&m.name) else {
                return Err(Error::new("The archive tries to write outside its folder, so it was not extracted"));
            };
            budget.items = budget.items.checked_sub(1).ok_or_else(|| Error::new("The archive holds too many files"))?;
            let to = root.join(path);
            if matches!(m.content, Content::Dir) {
                fs::create_dir_all(&to)?;
                return Ok(());
            }
            if let Some(parent) = to.parent() {
                fs::create_dir_all(parent)?;
            }
            match m.content {
                Content::Dir => {}
                Content::File(data) => {
                    let mut file = File::create(&to)?;
                    budget.copy(data, &mut file, progress)?;
                    if m.mode != 0 {
                        file.set_permissions(Permissions::from_mode((m.mode & 0o755) | 0o600))?;
                    }
                    if m.mtime > 0 {
                        let time = std::time::UNIX_EPOCH + std::time::Duration::from_millis(m.mtime as u64);
                        let _ = file.set_modified(time);
                    }
                }
                Content::Link(target) => links.push((to, target)),
                // No links exist yet, so the earlier file is where its name says.
                Content::Hard(target) => {
                    if let Some(from) = inside(&target).map(|t| root.join(t)).filter(|f| f.is_file()) {
                        fs::copy(from, &to)?;
                    }
                }
            }
            Ok(())
        })?;
    }
    // Links last, so no file is ever written through one.
    let real_root = fs::canonicalize(root)?;
    let within = |p: &Path| fs::canonicalize(p).is_ok_and(|r| r.starts_with(&real_root));
    let mut made = Vec::new();
    for (at, target) in links {
        if at.parent().is_some_and(within) && std::os::unix::fs::symlink(OsString::from_vec(target), &at).is_ok() {
            made.push(at);
        }
    }
    if format == Format::Rar {
        let mut pending = vec![root.to_path_buf()];
        while let Some(dir) = pending.pop() {
            for item in fs::read_dir(dir)?.flatten() {
                match item.file_type() {
                    Ok(t) if t.is_dir() => pending.push(item.path()),
                    Ok(t) if t.is_symlink() => made.push(item.path()),
                    _ => {}
                }
            }
        }
    }
    // Removing one link can leave another dangling: repeat until all that remain stay inside.
    loop {
        let before = made.len();
        made.retain(|link| within(link) || fs::remove_file(link).is_err());
        if made.len() == before {
            return Ok(());
        }
    }
}

struct TempDir(PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_in(dir: &Path) -> Result<TempDir> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!(".sf-extract-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&path)?;
    Ok(TempDir(path))
}

/// With no `only`, extracts the whole archive into `dest`: a single top-level item as it is,
/// anything else inside a folder named after the archive. With `only`, extracts those items (encoded
/// paths inside) into `dest`. Never overwrites. Returns what was created.
pub fn extract(archive: &Path, only: &[String], dest: &Path, control: &Control, progress: &mut dyn FnMut(u64)) -> Result<Vec<PathBuf>> {
    let (format, stem) = format(archive).ok_or_else(|| bad("unknown type"))?;
    let temp = temp_in(dest)?;
    unpack(archive, format, &temp.0, control, progress)?;
    let place = |from: &Path, name: &std::ffi::OsStr| -> Result<PathBuf> {
        let is_dir = from.symlink_metadata()?.is_dir();
        let to = paths::free_name(dest, name, is_dir);
        rename_new(from, &to)?;
        Ok(to)
    };
    let mut created = Vec::new();
    if only.is_empty() {
        let top: Vec<_> = fs::read_dir(&temp.0)?.flatten().collect();
        match top.as_slice() {
            [one] => created.push(place(&one.path(), &one.file_name())?),
            _ => created.push(place(&temp.0, &stem)?),
        }
    } else {
        for wanted in only {
            let relative = inside(paths::decode_os(wanted)?.as_bytes()).ok_or_else(|| bad("bad name"))?;
            let from = temp.0.join(&relative);
            let Some(name) = from.file_name().map(OsString::from) else { continue };
            // Refuses anything reached through a link.
            if from
                .parent()
                .and_then(|p| fs::canonicalize(p).ok())
                .is_some_and(|p| p.starts_with(fs::canonicalize(&temp.0).unwrap_or_default()))
            {
                created.push(place(&from, &name)?);
            }
        }
    }
    Ok(created)
}

/// Packs `sources` into the new file `to`; links are stored as links.
pub fn create(sources: &[PathBuf], to: &Path, control: &Control, progress: &mut dyn FnMut(u64)) -> Result<()> {
    let (format, _) = format(to).ok_or_else(|| Error::new("Use a name ending in .zip, .tar.gz or .tar.zst"))?;
    if to.symlink_metadata().is_ok() {
        return Err(Error::new("Something with that name already exists"));
    }
    let mut items: Vec<(PathBuf, PathBuf)> = Vec::new();
    for source in sources {
        let base = source.parent().unwrap_or(Path::new("/")).to_path_buf();
        let mut pending = vec![source.clone()];
        while let Some(path) = pending.pop() {
            let meta = path.symlink_metadata()?;
            if meta.is_dir() {
                for item in fs::read_dir(&path)? {
                    pending.push(item?.path());
                }
            } else if !meta.is_file() && !meta.is_symlink() {
                continue;
            }
            let relative = path.strip_prefix(&base).unwrap_or(&path).to_path_buf();
            items.push((path, relative));
        }
    }
    items.sort();

    let temp = temp_in(to.parent().ok_or_else(|| bad("no folder"))?)?;
    let part = temp.0.join("archive");
    let out = File::create(&part)?;
    let mut counted = |path: &Path| -> Result<File> {
        if control.cancelled() {
            return Err(Error::new("Cancelled"));
        }
        progress(path.symlink_metadata()?.size());
        Ok(File::open(path)?)
    };
    match format {
        Format::Zip => {
            let mut zip = zip::ZipWriter::new(out);
            for (path, name) in &items {
                let meta = path.symlink_metadata()?;
                let name = name.to_str().ok_or_else(|| Error::new("Zip can't hold names that are not UTF-8; use .tar.gz"))?;
                let options = zip::write::SimpleFileOptions::default()
                    .compression_method(zip::CompressionMethod::Deflated)
                    .unix_permissions(meta.mode() & 0o777)
                    .large_file(meta.size() >= u64::from(u32::MAX));
                if meta.is_dir() {
                    zip.add_directory(name, options).map_err(bad)?;
                } else if meta.is_symlink() {
                    let target = fs::read_link(path)?;
                    zip.add_symlink(name, target.to_string_lossy(), options).map_err(bad)?;
                } else {
                    zip.start_file(name, options).map_err(bad)?;
                    io::copy(&mut counted(path)?, &mut zip)?;
                }
            }
            zip.finish().map_err(bad)?;
        }
        Format::Tar | Format::TarGz | Format::TarZst => {
            let writer: Box<dyn Write> = match format {
                Format::TarGz => Box::new(flate2::write::GzEncoder::new(out, flate2::Compression::default())),
                Format::TarZst => Box::new(zstd::stream::write::Encoder::new(out, 3)?.auto_finish()),
                _ => Box::new(out),
            };
            let mut tar = tar::Builder::new(writer);
            tar.follow_symlinks(false);
            for (path, name) in &items {
                if path.symlink_metadata()?.is_file() {
                    tar.append_file(name, &mut counted(path)?)?;
                } else {
                    tar.append_path_with_name(path, name)?;
                }
            }
            tar.into_inner()?.flush()?;
        }
        _ => return Err(Error::new("Use a name ending in .zip, .tar.gz or .tar.zst")),
    }
    rename_new(&part, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tar_with(dir: &Path, entries: &[(&str, tar::EntryType, &str)]) -> PathBuf {
        let path = dir.join("evil.tar");
        let mut builder = tar::Builder::new(File::create(&path).unwrap());
        for (name, kind, data) in entries {
            let mut header = tar::Header::new_gnu();
            // Written straight into the header: `set_path` itself refuses the hostile names.
            header.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            header.set_entry_type(*kind);
            header.set_mode(0o644);
            let body = if kind.is_file() { data.as_bytes() } else { b"" };
            if !kind.is_file() && !kind.is_dir() {
                header.set_link_name_literal(data).unwrap();
            }
            header.set_size(body.len() as u64);
            header.set_cksum();
            builder.append(&header, body).unwrap();
        }
        builder.finish().unwrap();
        path
    }

    fn unzip(archive: &Path, dest: &Path) -> Result<Vec<PathBuf>> {
        extract(archive, &[], dest, &Control::default(), &mut |_| {})
    }

    #[test]
    fn names_that_leave_the_folder_are_refused_and_nothing_stays() {
        use tar::EntryType as T;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        for name in ["../escape", "/tmp/sf-absolute", "a/../../escape"] {
            let archive = tar_with(dir.path(), &[("ok", T::Regular, "x"), (name, T::Regular, "bad")]);
            assert!(unzip(&archive, &out).is_err(), "{name}");
        }
        assert_eq!(fs::read_dir(&out).unwrap().count(), 0);
        assert!(!dir.path().join("escape").exists());
    }

    #[test]
    fn links_pointing_outside_are_dropped() {
        use tar::EntryType as T;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let archive = tar_with(
            dir.path(),
            &[
                ("p/file", T::Regular, "x"),
                ("p/fine", T::Symlink, "file"),
                ("p/abs", T::Symlink, "/etc"),
                ("p/up", T::Symlink, ".."),
                ("p/chain", T::Symlink, "up/.."),
                ("p/abs/inner", T::Symlink, "file"),
            ],
        );
        let created = unzip(&archive, &out).unwrap();
        assert_eq!(created, [out.join("p")]);
        let mut left: Vec<_> = fs::read_dir(out.join("p")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        left.sort();
        // `p/abs` came first as a link out, so it is gone; `up` points at the extraction root.
        assert!(!left.contains(&"chain".to_string()), "{left:?}");
        assert!(left.contains(&"fine".to_string()) && left.contains(&"file".to_string()), "{left:?}");
        assert!(!Path::new("/etc/inner").exists());
        for name in &left {
            let target = fs::canonicalize(out.join("p").join(name)).unwrap();
            assert!(target.starts_with(fs::canonicalize(&out).unwrap()), "{name} -> {target:?}");
        }
    }

    /// We only read 7z, so this one was made with p7zip: `top/a.txt` and `top/sub/b.txt`.
    #[test]
    fn seven_zip_is_listed_and_extracted() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("sample.7z");
        fs::write(&archive, include_bytes!("../tests/fixtures/archive/sample.7z")).unwrap();
        assert!(list(&archive).unwrap().iter().any(|i| i.path == "top/sub/b.txt" && i.size == 5));
        let made = unzip(&archive, dir.path()).unwrap();
        assert_eq!(made, [dir.path().join("top")]);
        assert_eq!(fs::read_to_string(made[0].join("a.txt")).unwrap(), "alpha\n");
        assert_eq!(fs::read_to_string(made[0].join("sub/b.txt")).unwrap(), "beta\n");
    }

    #[test]
    fn every_format_round_trips_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src/sub")).unwrap();
        fs::write(dir.path().join("src/sub/a.txt"), "hello").unwrap();
        fs::set_permissions(dir.path().join("src/sub/a.txt"), Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink("sub/a.txt", dir.path().join("src/link")).unwrap();
        for name in ["x.zip", "x.tar.gz", "x.tar.zst"] {
            let archive = dir.path().join(name);
            create(&[dir.path().join("src")], &archive, &Control::default(), &mut |_| {}).unwrap();
            let items = list(&archive).unwrap();
            assert!(items.iter().any(|i| i.path == "src/sub/a.txt" && i.size == 5), "{name}: {items:?}");
            assert_eq!(children(&items, "src").iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), ["link", "sub"]);
            // `src` already exists beside the archive, so it gets a second name.
            let made = unzip(&archive, dir.path()).unwrap();
            assert_eq!(made, [dir.path().join("src (2)")], "{name}");
            assert_eq!(fs::read_to_string(made[0].join("link")).unwrap(), "hello");
            assert_eq!(made[0].join("sub/a.txt").metadata().unwrap().permissions().mode() & 0o777, 0o755);
            let one = extract(&archive, &["src/sub/a.txt".into()], dir.path(), &Control::default(), &mut |_| {}).unwrap();
            assert_eq!(one, [dir.path().join("a.txt")]);
            fs::remove_dir_all(&made[0]).unwrap();
            fs::remove_file(&one[0]).unwrap();
            assert!(create(&[dir.path().join("src")], &archive, &Control::default(), &mut |_| {}).is_err());
        }
    }
}
