//! Text for previews and content search, and thumbnails in the desktop's shared cache.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use md5::{Digest, Md5};

use crate::search::extension;
use crate::{Error, Result};

/// A helper program from the system's own folders, never from the user's PATH.
pub fn tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/local/bin", "/app/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.is_file())
}

/// Runs to completion or kills it: a hostile file must not hang the app.
fn run(mut command: Command, limit: Duration) -> Result<()> {
    crate::env::clean(&mut command);
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    let end = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() { Ok(()) } else { Err(Error::new("The preview program could not read this file")) };
        }
        if Instant::now() > end {
            let _ = child.kill();
            let _ = child.wait();
            return Err(Error::new("The preview took too long"));
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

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
        let mut command = Command::new(tool("pdftotext")?);
        crate::env::clean(&mut command);
        let mut child = command.arg("-q").arg(path).arg("-").stdin(Stdio::null()).stdout(Stdio::piped()).spawn().ok()?;
        let mut out = Vec::new();
        let read = child.stdout.take()?.take(limit).read_to_end(&mut out);
        let _ = child.kill();
        let _ = child.wait();
        read.ok()?;
        return Some(String::from_utf8_lossy(&out).into_owned());
    }
    text_head(path, limit)
}

/// LibreOffice's rendering of a document, with its own throwaway profile.
pub fn office_pdf(path: &Path, work: &Path) -> Result<PathBuf> {
    let soffice = tool("soffice").or_else(|| tool("libreoffice")).ok_or_else(|| Error::new("LibreOffice is not installed"))?;
    let profile = work.join("profile");
    let mut command = Command::new(soffice);
    command
        .arg(format!("-env:UserInstallation=file://{}", profile.display()))
        .args(["--headless", "--safe-mode", "--norestore", "--convert-to", "pdf", "--outdir"])
        .arg(work)
        .arg(path);
    run(command, Duration::from_secs(45))?;
    let stem = path.file_stem().ok_or_else(|| Error::new("no name"))?;
    let mut name = stem.to_os_string();
    name.push(".pdf");
    let pdf = work.join(name);
    if pdf.is_file() { Ok(pdf) } else { Err(Error::new("LibreOffice could not convert this file")) }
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

/// Has a program render one frame or page to a PNG.
fn rendered(path: &Path, work: &Path) -> Result<image::DynamicImage> {
    let ext = extension(&path.file_name().unwrap_or_default().to_string_lossy());
    let out = work.join(format!("sf-thumb-{}-{}.png", std::process::id(), hex::encode(Md5::digest(path.as_os_str().as_encoded_bytes()))));
    let result = if ext == "pdf" {
        let mut command = Command::new(tool("pdftoppm").ok_or_else(|| Error::new("no pdftoppm"))?);
        command.args(["-png", "-f", "1", "-l", "1", "-singlefile", "-scale-to", "256"]).arg(path).arg(out.with_extension(""));
        run(command, Duration::from_secs(15))
    } else {
        let ffmpeg = tool("ffmpeg").ok_or_else(|| Error::new("no ffmpeg"))?;
        let frame = |seek: &str| {
            let mut command = Command::new(&ffmpeg);
            // `file` only: a playlist disguised as a video must not reach the network.
            command.args(["-nostdin", "-v", "quiet", "-protocol_whitelist", "file", "-ss", seek, "-i"]).arg(path);
            command.args(["-frames:v", "1", "-vf", "scale=256:256:force_original_aspect_ratio=decrease", "-y"]).arg(&out);
            run(command, Duration::from_secs(15))
        };
        // A few seconds in skips black openings; short clips have nothing there.
        frame("3").and_then(|()| if out.is_file() { Ok(()) } else { frame("0") })
    };
    let image = result.and_then(|()| decode_image(&out));
    let _ = std::fs::remove_file(&out);
    image
}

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
