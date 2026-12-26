//! Text for previews and content search, and thumbnails in the desktop's shared cache.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, UNIX_EPOCH};

use md5::{Digest, Md5};

use crate::helper::{can_confine, confined, output, tool, wait, within};
use crate::search::extension;
use crate::{Error, Result};

fn head(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    // Only regular files: opening a pipe would block for ever.
    if !path.metadata()?.is_file() {
        return Err(io::Error::other("not a file"));
    }
    let mut out = Vec::new();
    std::fs::File::open(path)?.take(limit).read_to_end(&mut out)?;
    Ok(out)
}

/// The start of a text file; `None` for binary files.
pub fn text_head(path: &Path, limit: u64) -> Option<String> {
    let bytes = head(path, limit).ok()?;
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return None;
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

pub fn is_office(name: &str) -> bool {
    matches!(extension(name).as_str(), "docx" | "xlsx" | "pptx" | "odt" | "ods" | "odp")
}

/// Plain text out of the XML inside an Office or OpenDocument file.
pub fn office_text(path: &Path, limit: u64) -> Result<String> {
    let bad = |e: zip::result::ZipError| Error::new(e.to_string());
    let mut zip = zip::ZipArchive::new(std::fs::File::open(path)?).map_err(bad)?;
    let mut parts: Vec<String> = zip
        .file_names()
        .filter_map(std::result::Result::ok)
        .filter(|n| {
            matches!(n.as_ref(), "word/document.xml" | "xl/sharedStrings.xml" | "content.xml")
                || (n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
        })
        .map(std::borrow::Cow::into_owned)
        .collect();
    // slide2 before slide10.
    parts.sort_by_key(|n| (n.len(), n.clone()));
    let mut out = String::new();
    for part in parts {
        let room = limit.saturating_sub(out.len() as u64);
        if room == 0 {
            break;
        }
        let mut xml = Vec::new();
        zip.by_name(&part).map_err(bad)?.take(room.saturating_mul(4)).read_to_end(&mut xml)?;
        strip_tags(&String::from_utf8_lossy(&xml), &mut out);
    }
    Ok(out)
}

fn strip_tags(xml: &str, out: &mut String) {
    let mut rest = xml;
    while let Some(open) = rest.find('<') {
        unescape(&rest[..open], out);
        let Some(close) = rest[open..].find('>') else { return };
        let tag = &rest[open + 1..open + close];
        // Paragraphs, rows, strings and line breaks end a line.
        if matches!(tag, "/w:p" | "/a:p" | "/text:p" | "/text:h" | "/si" | "w:br/" | "text:line-break/") {
            out.push('\n');
        } else if matches!(tag, "w:tab/" | "text:tab/" | "/table:table-cell") {
            out.push('\t');
        }
        rest = &rest[open + close + 1..];
    }
    unescape(rest, out);
}

fn unescape(text: &str, out: &mut String) {
    if !text.contains('&') {
        out.push_str(text);
        return;
    }
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = [("&amp;", '&'), ("&lt;", '<'), ("&gt;", '>'), ("&quot;", '"'), ("&apos;", '\'')];
        match known.iter().find(|(e, _)| rest.starts_with(e)) {
            Some((e, c)) => {
                out.push(*c);
                rest = &rest[e.len()..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
}

/// Text of any file that has some: plain, Office, or PDF when `pdftotext` is installed.
pub fn any_text(path: &Path, limit: u64) -> Option<String> {
    let name = path.file_name()?.to_string_lossy();
    if is_office(&name) {
        return office_text(path, limit).ok();
    }
    if extension(&name) == "pdf" {
        let mut command = confined(&tool("pdftotext")?, path, None);
        command.arg("-q").arg(path).arg("-");
        return Some(String::from_utf8_lossy(&output(command, limit, Duration::from_secs(20)).ok()?.0).into_owned());
    }
    text_head(path, limit)
}

/// LibreOffice's rendering of a document, made in the folder `work`. Only shut in: it reads dozens
/// of old formats, and a document can name addresses for it to fetch.
pub fn office_pdf(path: &Path, work: &Path) -> Result<PathBuf> {
    let soffice = tool("soffice").or_else(|| tool("libreoffice")).ok_or_else(|| Error::new("LibreOffice is not installed"))?;
    if !can_confine() {
        return Err(Error::new("LibreOffice needs bubblewrap to be used for previews"));
    }
    let mut command = confined(&soffice, path, Some(work));
    // `/tmp` is its own, and gone afterwards.
    command.args(["-env:UserInstallation=file:///tmp/profile", "--headless", "--norestore", "--convert-to", "pdf", "--outdir"]);
    command.arg(work).arg(path);
    let ended_well = wait(command, within(Duration::from_secs(45)))?;
    let mut name = path.file_stem().ok_or_else(|| Error::new("no name"))?.to_os_string();
    name.push(".pdf");
    let pdf = work.join(name);
    if ended_well && pdf.symlink_metadata().is_ok_and(|m| m.is_file()) {
        Ok(pdf)
    } else {
        Err(Error::new("LibreOffice could not convert this file"))
    }
}

pub const THUMB_SIZE: u32 = 256;

fn mtime_secs(path: &Path) -> Result<u64> {
    Ok(path.metadata()?.modified()?.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

fn cached(file: &Path, mtime: u64) -> Option<Vec<u8>> {
    let bytes = std::fs::read(file).ok()?;
    let reader = png::Decoder::new(io::Cursor::new(&bytes)).read_info().ok()?;
    let ours = reader.info().uncompressed_latin1_text.iter().any(|t| t.keyword == "Thumb::MTime" && t.text == mtime.to_string());
    ours.then_some(bytes)
}

fn decode_image(path: &Path) -> Result<image::DynamicImage> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    reader.decode().map_err(|e| Error::new(e.to_string()))
}

/// Has a program render one frame or page to a PNG, in a folder of its own inside `work`.
fn rendered(path: &Path, work: &Path) -> Result<image::DynamicImage> {
    let ext = extension(&path.file_name().unwrap_or_default().to_string_lossy());
    let own = crate::archive::temp_in(work)?;
    let out = own.0.join("page.png");
    let limit = Duration::from_secs(15);
    let result = if ext == "pdf" {
        tool("pdftoppm").ok_or_else(|| Error::new("no pdftoppm")).and_then(|program| {
            let mut command = confined(&program, path, Some(&own.0));
            command.args(["-png", "-f", "1", "-l", "1", "-singlefile", "-scale-to", "256"]).arg(path).arg(out.with_extension(""));
            wait(command, within(limit))
        })
    } else {
        tool("ffmpeg").ok_or_else(|| Error::new("no ffmpeg")).and_then(|program| {
            let frame = |seek: &str| {
                let mut command = confined(&program, path, Some(&own.0));
                // `file` only: a playlist disguised as a video must not reach the network.
                command.args(["-nostdin", "-v", "quiet", "-protocol_whitelist", "file", "-ss", seek, "-i"]).arg(path);
                command.args(["-frames:v", "1", "-vf", "scale=256:256:force_original_aspect_ratio=decrease", "-y"]).arg(&out);
                wait(command, within(limit))
            };
            // A few seconds in skips black openings; short clips have nothing there.
            frame("3").and_then(|_| if out.is_file() { Ok(true) } else { frame("0") })
        })
    };
    result.and_then(|_| match out.symlink_metadata() {
        Ok(m) if m.is_file() => decode_image(&out),
        _ => Err(Error::new("The preview program could not read this file")),
    })
}

/// Lets a few through at a time: each picture may need hundreds of megabytes while it is decoded,
/// and a folder can hold thousands.
struct Turns(Mutex<usize>, Condvar);
struct Turn<'a>(&'a Turns);

impl Turns {
    fn take(&self) -> Turn<'_> {
        let left = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let mut left = self.1.wait_while(left, |left| *left == 0).unwrap_or_else(|e| e.into_inner());
        *left -= 1;
        Turn(self)
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.0.1.notify_one();
    }
}

static DECODING: Turns = Turns(Mutex::new(4), Condvar::new());

/// A PNG thumbnail for `path`, from `cache` (`~/.cache/thumbnails/large`) if it is current there.
/// `uri` is the file's `file://` address, which names the cache entry for every desktop app.
pub fn thumbnail(path: &Path, uri: &str, cache: &Path, work: &Path) -> Result<Vec<u8>> {
    if !path.metadata()?.is_file() {
        return Err(Error::new("not a file"));
    }
    let mtime = mtime_secs(path)?;
    let file = cache.join(format!("{}.png", hex::encode(Md5::digest(uri.as_bytes()))));
    if let Some(bytes) = cached(&file, mtime) {
        return Ok(bytes);
    }
    let _turn = DECODING.take();
    let ext = extension(&path.file_name().unwrap_or_default().to_string_lossy());
    let image = match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "tif" | "tiff" | "ico" => decode_image(path)?,
        _ => rendered(path, work)?,
    };
    let small = image.thumbnail(THUMB_SIZE, THUMB_SIZE).to_rgba8();
    let failed = |e: png::EncodingError| Error::new(e.to_string());
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, small.width(), small.height());
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.add_text_chunk("Thumb::URI".into(), uri.into()).map_err(failed)?;
        encoder.add_text_chunk("Thumb::MTime".into(), mtime.to_string()).map_err(failed)?;
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&small).map_err(failed)?;
    }
    // A cache that cannot be written only costs time.
    let _ = std::fs::create_dir_all(cache).and_then(|()| {
        use std::os::unix::fs::OpenOptionsExt;
        let temp = file.with_extension(format!("part{}", std::process::id()));
        let mut out = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?;
        io::Write::write_all(&mut out, &bytes)?;
        std::fs::rename(temp, &file)
    });
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_files_give_their_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.docx");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        zip.start_file("word/document.xml", zip::write::SimpleFileOptions::default()).unwrap();
        io::Write::write_all(&mut zip, b"<w:p><w:t>Fish &amp; chips</w:t></w:p><w:p><w:t>two</w:t></w:p>").unwrap();
        zip.finish().unwrap();
        assert_eq!(office_text(&path, 1000).unwrap(), "Fish & chips\ntwo\n");
    }

    #[test]
    fn thumbnails_are_cached_until_the_file_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.png");
        image::RgbImage::from_pixel(600, 300, image::Rgb([200, 0, 0])).save(&path).unwrap();
        let cache = dir.path().join("cache");
        let first = thumbnail(&path, "file:///big.png", &cache, dir.path()).unwrap();
        let shown = image::load_from_memory(&first).unwrap();
        assert_eq!((shown.width(), shown.height()), (256, 128));
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 1);
        assert_eq!(thumbnail(&path, "file:///big.png", &cache, dir.path()).unwrap(), first);
        std::fs::File::open(&path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(1)).unwrap();
        assert_ne!(thumbnail(&path, "file:///big.png", &cache, dir.path()).unwrap(), first, "the new time is written");
    }
}
