//! Reading, extracting and creating archives. Archives are untrusted: a name may not leave the
//! folder being extracted into, links that point outside what was extracted are dropped, and no
//! more is written than the disk has room for.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::ops::{Control, rename_new};
use crate::{Error, Result, helper, list, paths};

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

/// Memory a decoder may use. The strongest usual settings need far less.
const DECODER_MEMORY: u64 = 1 << 30;

/// The tar crate reads a long name whole, however long it claims to be, and a small compressed
/// file can hold one of many gigabytes.
struct NameLimit(Box<dyn Read>);

impl Read for NameLimit {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        // Only headers are read as exactly one block.
        if buffer.len() != 512 {
            return self.0.read(buffer);
        }
        let mut filled = 0;
        while filled < buffer.len() {
            match self.0.read(&mut buffer[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        let header = tar::Header::from_byte_slice(buffer);
        if filled == 512 && matches!(buffer[156], b'L' | b'K' | b'x' | b'g') && header.entry_size().is_ok_and(|size| size > 1 << 20) {
            return Err(io::Error::other("a name in it is too long"));
        }
        Ok(filled)
    }
}

fn tar_reader(archive: &Path, format: Format) -> Result<NameLimit> {
    let file = io::BufReader::new(File::open(archive)?);
    Ok(NameLimit(match format {
        Format::Tar => Box::new(file),
        Format::TarGz => Box::new(flate2::bufread::MultiGzDecoder::new(file)),
        Format::TarBz2 => Box::new(bzip2::bufread::MultiBzDecoder::new(file)),
        Format::TarXz => {
            let stream = liblzma::stream::Stream::new_stream_decoder(DECODER_MEMORY, liblzma::stream::CONCATENATED).map_err(bad)?;
            Box::new(liblzma::bufread::XzDecoder::new_stream(file, stream))
        }
        Format::TarZst => Box::new(zstd::stream::read::Decoder::with_buffer(file)?),
        _ => return Err(bad("not a tar file")),
    }))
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
            let mut reader = sevenz_rust2::ArchiveReader::new_with_memory_limit(
                File::open(archive)?,
                sevenz_rust2::Password::empty(),
                (DECODER_MEMORY >> 10) as usize,
            )
            .map_err(bad)?;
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

fn bsdtar(archive: &Path, work: Option<&Path>) -> Result<std::process::Command> {
    let program =
        helper::tool("bsdtar").ok_or_else(|| Error::new("Opening RAR files needs “bsdtar” (package libarchive-tools or bsdtar)"))?;
    Ok(helper::confined(&program, archive, work))
}

/// The names in an archive are kept in memory: about two million ordinary ones fit.
const LISTING_MEMORY: usize = 256 << 20;
const TOO_MANY: &str = "The archive holds too many files";

pub fn list(archive: &Path) -> Result<Vec<Item>> {
    let (format, _) = format(archive).ok_or_else(|| bad("unknown type"))?;
    let mut out = Vec::new();
    let mut memory = LISTING_MEMORY;
    let mut push = |name: &[u8], dir: bool, size: u64, mtime: i64| {
        memory = memory.checked_sub(name.len() + size_of::<Item>()).ok_or_else(|| Error::new(TOO_MANY))?;
        if let Some(path) = inside(name) {
            out.push(Item { path: paths::encode(path), dir, size, mtime });
        }
        Ok(())
    };
    if format == Format::Rar {
        let mut command = bsdtar(archive, None)?;
        command.arg("-tf").arg(archive);
        let (names, ended_well) = helper::output(command, LISTING_MEMORY as u64, Duration::from_secs(60))?;
        if !ended_well {
            return Err(bad("bsdtar could not read it"));
        }
        for line in names.split(|&b| b == b'\n') {
            push(line, line.ends_with(b"/"), 0, 0)?;
        }
    } else {
        members(archive, format, &mut |m| push(&m.name, matches!(m.content, Content::Dir), m.size, m.mtime))?;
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
    /// How often the archive may be read again for what a link in it stands for.
    rereads: u8,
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
            self.bytes = self.bytes.checked_sub(n as u64).ok_or_else(|| Error::new(TOO_BIG))?;
            to.write_all(&buffer[..n])?;
            progress(n as u64);
        }
    }

    fn duplicate(&mut self, from: &Path, to: &Path, progress: &mut dyn FnMut(u64)) -> Result<()> {
        let (mut input, mut output) = (File::open(from)?, File::create(to)?);
        self.copy(&mut input, &mut output, progress)?;
        Ok(output.set_permissions(input.metadata()?.permissions())?)
    }
}

const TOO_BIG: &str = "There is not enough free space to extract this";
/// Kept free on the disk.
const SPARE: u64 = 64 << 20;

fn free_space(dir: &Path) -> u64 {
    rustix::fs::statvfs(dir).map_or(u64::MAX, |s| s.f_bavail * s.f_frsize)
}

/// bsdtar writes by itself, so it is watched instead: it stops when cancelled or out of space.
fn unpack_rar(archive: &Path, only: &[PathBuf], root: &Path, budget: &Budget) -> Result<Vec<PathBuf>> {
    let mut command = bsdtar(archive, Some(root))?;
    command.arg("-xf").arg(archive).arg("-C").arg(root).arg("--");
    for wanted in only {
        // bsdtar reads these as patterns.
        let escaped = wanted.as_os_str().as_bytes().iter().flat_map(|&b| {
            let special = b"*?[]\\^$".contains(&b);
            special.then_some(b'\\').into_iter().chain([b])
        });
        command.arg(OsString::from_vec(escaped.collect()));
    }
    let before = free_space(root);
    let ended_well = helper::wait(command, || {
        let free = free_space(root);
        if budget.control.cancelled() {
            Err(Error::new("Cancelled"))
        } else if free < SPARE || before.saturating_sub(free) > budget.bytes {
            Err(Error::new(TOO_BIG))
        } else {
            Ok(())
        }
    })?;
    if !ended_well {
        return Err(bad("bsdtar could not extract it"));
    }
    let mut links = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        // A folder the archive made read-only would keep the links in it from being removed.
        fs::set_permissions(&dir, Permissions::from_mode(dir.metadata()?.mode() & 0o777 | 0o700))?;
        for item in fs::read_dir(dir)? {
            let item = item?;
            let kind = item.file_type()?;
            if kind.is_dir() {
                pending.push(item.path());
            } else if kind.is_symlink() {
                links.push(item.path());
            }
        }
    }
    Ok(links)
}

/// Where a link leads, both as paths inside the same folder; `None` if it leaves that folder.
fn link_target(link: &Path, target: &[u8]) -> Option<PathBuf> {
    if target.starts_with(b"/") {
        return None;
    }
    let mut out = link.parent()?.to_path_buf();
    for part in Path::new(std::ffi::OsStr::from_bytes(target)).components() {
        match part {
            std::path::Component::Normal(name) => out.push(name),
            std::path::Component::ParentDir if !out.pop() => return None,
            _ => {}
        }
    }
    Some(out)
}

/// Extracts what is in or at the paths `only` (everything, if empty) into the empty folder `root`.
/// Returns the links it made, which may point anywhere: see `drop_links_out_of`.
fn unpack(
    archive: &Path,
    format: Format,
    only: &[PathBuf],
    root: &Path,
    budget: &mut Budget,
    progress: &mut dyn FnMut(u64),
) -> Result<Vec<PathBuf>> {
    if format == Format::Rar {
        return unpack_rar(archive, only, root, budget);
    }
    let mut links: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    // Files that are only a link to something not extracted: they get its contents instead.
    let mut elsewhere: Vec<(PathBuf, PathBuf)> = Vec::new();
    members(archive, format, &mut |m| {
        let Some(path) = inside(&m.name) else {
            return Err(Error::new("The archive tries to write outside its folder, so it was not extracted"));
        };
        budget.items = budget.items.checked_sub(1).ok_or_else(|| Error::new(TOO_MANY))?;
        if budget.control.cancelled() {
            return Err(Error::new("Cancelled"));
        }
        if !only.is_empty() && !only.iter().any(|wanted| path.starts_with(wanted)) {
            return Ok(());
        }
        let to = root.join(&path);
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
                    let time = std::time::UNIX_EPOCH + Duration::from_millis(m.mtime as u64);
                    let _ = file.set_modified(time);
                }
            }
            Content::Link(target) => match link_target(&path, &target) {
                Some(target) if only.contains(&path) => elsewhere.push((to, target)),
                _ => links.push((to, target)),
            },
            // No links exist yet, so the earlier file is where its name says.
            Content::Hard(target) => {
                if let Some(target) = inside(&target) {
                    let from = root.join(&target);
                    if from.is_file() {
                        budget.duplicate(&from, &to, progress)?;
                    } else if !only.is_empty() {
                        elsewhere.push((to, target));
                    }
                }
            }
        }
        Ok(())
    })?;
    if !elsewhere.is_empty() && budget.rereads > 0 {
        budget.rereads -= 1;
        let second = temp_in(root)?;
        let targets: Vec<PathBuf> = elsewhere.iter().map(|e| e.1.clone()).collect();
        unpack(archive, format, &targets, &second.0, budget, progress)?;
        for (to, target) in &elsewhere {
            let from = second.0.join(target);
            if from.symlink_metadata().is_ok_and(|m| m.is_file()) {
                budget.duplicate(&from, to, progress)?;
            }
        }
    }
    // Links last, so no file is ever written through one.
    let real_root = fs::canonicalize(root)?;
    let mut made = Vec::new();
    for (at, target) in links {
        let parent_inside = at.parent().and_then(|p| fs::canonicalize(p).ok()).is_some_and(|p| p.starts_with(&real_root));
        if parent_inside && std::os::unix::fs::symlink(OsString::from_vec(target), &at).is_ok() {
            made.push(at);
        }
    }
    Ok(made)
}

/// Removes the links in `item` that lead out of it. `item` is moved to its place afterwards, so a
/// link to something beside it would come to point at something else there.
fn drop_links_out_of(item: &Path, links: &[PathBuf]) -> Result<()> {
    let real = fs::canonicalize(item)?;
    let stays = |link: &Path| {
        let target = fs::read_link(link).ok()?;
        link_target(link.strip_prefix(item).ok()?, target.as_os_str().as_bytes())?;
        fs::canonicalize(link).ok().filter(|to| to.starts_with(&real))
    };
    let mut left: Vec<&PathBuf> = links.iter().filter(|l| l.starts_with(item)).collect();
    // Removing one link can leave another dangling: repeat until all that remain stay inside.
    loop {
        let (stay, go): (Vec<_>, Vec<_>) = left.iter().partition(|l| stays(l).is_some());
        if go.is_empty() {
            return Ok(());
        }
        for link in go {
            fs::remove_file(link)?;
        }
        left = stay;
    }
}

/// Removed with what is in it when dropped.
pub(crate) struct TempDir(pub PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn temp_in(dir: &Path) -> Result<TempDir> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(format!(".sf-extract-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&path)?;
    Ok(TempDir(path))
}

/// With no `only`, extracts the whole archive into `dest`: a single top-level item as it is,
/// anything else inside a folder named after the archive. With `only`, extracts those items (encoded
/// paths inside) into `dest`, and nothing else is unpacked. Writes at most `most` bytes. Never
/// overwrites. Returns what was created.
pub fn extract(
    archive: &Path,
    only: &[String],
    dest: &Path,
    most: u64,
    control: &Control,
    progress: &mut dyn FnMut(u64),
) -> Result<Vec<PathBuf>> {
    let (format, stem) = format(archive).ok_or_else(|| bad("unknown type"))?;
    let only: Vec<PathBuf> =
        only.iter().map(|w| inside(paths::decode_os(w)?.as_bytes()).ok_or_else(|| bad("bad name"))).collect::<Result<_>>()?;
    let temp = temp_in(dest)?;
    let mut budget = Budget { bytes: free_space(&temp.0).saturating_sub(SPARE).min(most), items: 2_000_000, rereads: 8, control };
    let links = unpack(archive, format, &only, &temp.0, &mut budget, progress)?;
    let place = |from: &Path, name: &std::ffi::OsStr| -> Result<Option<PathBuf>> {
        // What is itself a link has nothing in it to extract.
        let Ok(meta) = from.symlink_metadata() else { return Ok(None) };
        if meta.is_symlink() {
            return Ok(None);
        }
        drop_links_out_of(from, &links)?;
        let to = paths::free_name(dest, name, meta.is_dir());
        rename_new(from, &to)?;
        Ok(Some(to))
    };
    let mut created = Vec::new();
    if only.is_empty() {
        let top: Vec<_> = fs::read_dir(&temp.0)?.flatten().collect();
        created.extend(match top.as_slice() {
            [one] => place(&one.path(), &one.file_name())?,
            _ => place(&temp.0, &stem)?,
        });
    } else {
        for relative in &only {
            let from = temp.0.join(relative);
            let Some(name) = from.file_name().map(OsString::from) else { continue };
            // Refuses anything reached through a link.
            if from
                .parent()
                .and_then(|p| fs::canonicalize(p).ok())
                .is_some_and(|p| p.starts_with(fs::canonicalize(&temp.0).unwrap_or_default()))
            {
                created.extend(place(&from, &name)?);
            }
        }
    }
    if created.is_empty() {
        return Err(Error::new("There is nothing in it that can be extracted"));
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
        extract(archive, &[], dest, u64::MAX, &Control::default(), &mut |_| {})
    }

    fn some(archive: &Path, only: &[&str], dest: &Path, most: u64) -> Result<Vec<PathBuf>> {
        let only: Vec<String> = only.iter().map(|s| s.to_string()).collect();
        extract(archive, &only, dest, most, &Control::default(), &mut |_| {})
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
        // `abs` had to be a folder for what is in it, and is empty; `up` would lead to what is
        // beside `p`.
        assert_eq!(left, ["abs", "file", "fine"]);
        assert!(out.join("p/abs").symlink_metadata().unwrap().is_dir());
        assert_eq!(fs::read_dir(out.join("p/abs")).unwrap().count(), 0);
        assert!(!Path::new("/etc/inner").exists());
    }

    #[test]
    fn a_link_taken_out_alone_becomes_the_file_it_stands_for() {
        use tar::EntryType as T;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("a/b/out");
        fs::create_dir_all(&out).unwrap();
        // Where the first link would point from `out`, if it were extracted as a link.
        fs::write(dir.path().join("a/yours"), "yours").unwrap();
        let archive = tar_with(
            dir.path(),
            &[
                ("x/y/soft", T::Symlink, "../../yours"),
                ("yours", T::Regular, "theirs"),
                ("x/hard", T::Link, "yours"),
                ("x/twice", T::Symlink, "y/soft"),
                ("x/loop", T::Symlink, "loop"),
                ("x/away", T::Symlink, "/etc/passwd"),
            ],
        );
        let made = some(&archive, &["x/y/soft", "x/hard", "x/twice"], &out, u64::MAX).unwrap();
        assert_eq!(made, [out.join("soft"), out.join("hard"), out.join("twice")]);
        for file in &made {
            assert!(file.symlink_metadata().unwrap().is_file());
            assert_eq!(fs::read_to_string(file).unwrap(), "theirs");
        }
        assert!(some(&archive, &["x/loop"], &out, u64::MAX).is_err());
        assert!(some(&archive, &["x/away"], &out, u64::MAX).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 3, "nothing else is left");
    }

    #[test]
    fn only_what_was_asked_for_is_unpacked_and_no_more_than_allowed() {
        use tar::EntryType as T;
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let big = "x".repeat(5000);
        let archive = tar_with(dir.path(), &[("big", T::Regular, &big), ("small", T::Regular, "s")]);
        assert_eq!(some(&archive, &["small"], &out, 100).unwrap(), [out.join("small")]);
        assert!(some(&archive, &["big"], &out, 100).is_err());
        assert!(some(&archive, &[], &out, 100).is_err());
        assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    }

    /// bsdtar goes by the contents, so a tar file named `.rar` takes the same way as a real one.
    #[test]
    fn rar_files_are_unpacked_by_bsdtar_within_the_same_limits() {
        use tar::EntryType as T;
        if helper::tool("bsdtar").is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out");
        fs::create_dir(&out).unwrap();
        let big = "x".repeat(40 << 20);
        let made = tar_with(
            dir.path(),
            &[
                ("p/a[1]*.txt", T::Regular, "one"),
                ("p/a1x.txt", T::Regular, "two"),
                ("p/away", T::Symlink, "/etc/passwd"),
                ("p/fine", T::Symlink, "a1x.txt"),
                ("big", T::Regular, &big),
            ],
        );
        let archive = dir.path().join("x.rar");
        fs::rename(made, &archive).unwrap();
        assert_eq!(list(&archive).unwrap().len(), 5);
        let one = some(&archive, &["p/a[1]*.txt"], &out, u64::MAX).unwrap();
        assert_eq!(one, [out.join("a[1]*.txt")]);
        assert_eq!(fs::read_to_string(&one[0]).unwrap(), "one");
        let folder = some(&archive, &["p"], &out, u64::MAX).unwrap();
        assert_eq!(fs::read_link(folder[0].join("fine")).unwrap(), Path::new("a1x.txt"));
        assert!(folder[0].join("away").symlink_metadata().is_err());
        let stopped = Control::default();
        stopped.cancel();
        assert_eq!(extract(&archive, &[], &out, u64::MAX, &stopped, &mut |_| {}).unwrap_err().0, "Cancelled");
        assert_eq!(fs::read_dir(&out).unwrap().count(), 2);
    }

    /// 40 MB of zeros as the name of a file, in a few kB: stands for one that fills the memory.
    #[test]
    fn a_name_of_many_megabytes_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("long.tar.gz");
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(File::create(&archive).unwrap(), flate2::Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::GNULongName);
        header.set_size(40 << 20);
        header.set_cksum();
        tar.append(&header, io::repeat(b'a').take(40 << 20)).unwrap();
        tar.into_inner().unwrap().finish().unwrap();
        assert!(list(&archive).unwrap_err().0.contains("too long"));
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
            let one = some(&archive, &["src/sub/a.txt"], dir.path(), u64::MAX).unwrap();
            assert_eq!(one, [dir.path().join("a.txt")]);
            fs::remove_dir_all(&made[0]).unwrap();
            fs::remove_file(&one[0]).unwrap();
            assert!(create(&[dir.path().join("src")], &archive, &Control::default(), &mut |_| {}).is_err());
        }
    }
}
