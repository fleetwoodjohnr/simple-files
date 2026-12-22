//! `sf://localhost/{file,thumb}?t=<token>&p=<path>`: how images, documents and media reach the
//! window. Only kinds that can be previewed are served, and only to a caller with this run's token.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use serde::Serialize;
use simple_files_core::preview;
use simple_files_core::search::extension;
use simple_files_core::{archive, ops, paths};
use tauri::http::{Request, Response, StatusCode, header};
use tauri::{AppHandle, Manager};

use crate::commands::{CmdError, CmdResult, blocking};
use crate::state::AppState;

const PIECE: u64 = 4 << 20;
const WHOLE_LIMIT: u64 = 256 << 20;

pub fn mime(name: &str) -> Option<&'static str> {
    Some(match extension(name).as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "mp4" | "m4v" | "mov" => "video/mp4",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "ogv" => "video/ogg",
        "avi" => "video/x-msvideo",
        "mp3" => "audio/mpeg",
        "m4a" | "aac" => "audio/mp4",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "ogg" | "oga" | "opus" => "audio/ogg",
        _ => return None,
    })
}

pub fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        match escaped {
            Some(b) => {
                out.push(b);
                i += 3;
            }
            None => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    out
}

fn answer(status: StatusCode, kind: &str, body: Vec<u8>) -> Response<Vec<u8>> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_TYPE, kind),
        // The page is another origin (tauri://localhost) and pdf.js fetches from here.
        (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*"),
        // Nothing served from here may run, even if it is opened as a page.
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; sandbox"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CACHE_CONTROL, "no-store"),
    ] {
        if let Ok(value) = value.parse() {
            headers.insert(name, value);
        }
    }
    response
}

/// `bytes=a-b` as (first, last wanted).
pub fn range(value: &str, length: u64) -> Option<(u64, u64)> {
    let (from, to) = value.strip_prefix("bytes=")?.split_once('-')?;
    let last = length.checked_sub(1)?;
    let (start, end) = match (from.parse::<u64>().ok(), to.parse::<u64>().ok()) {
        (Some(a), Some(b)) => (a, b.min(last)),
        (Some(a), None) => (a, last),
        (None, Some(n)) => (length.saturating_sub(n), last),
        (None, None) => return None,
    };
    (start <= end).then_some((start, end))
}

fn file(path: &Path, kind: &'static str, wanted: Option<&str>) -> std::io::Result<Response<Vec<u8>>> {
    let meta = path.metadata()?;
    if !meta.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let length = meta.len();
    let mut input = std::fs::File::open(path)?;
    if let Some((start, end)) = wanted.and_then(|w| range(w, length)) {
        let end = end.min(start + PIECE - 1);
        input.seek(SeekFrom::Start(start))?;
        let mut body = Vec::new();
        input.take(end - start + 1).read_to_end(&mut body)?;
        let mut response = answer(StatusCode::PARTIAL_CONTENT, kind, body);
        if let Ok(value) = format!("bytes {start}-{end}/{length}").parse() {
            response.headers_mut().insert(header::CONTENT_RANGE, value);
        }
        return Ok(response);
    }
    if length > WHOLE_LIMIT {
        return Err(std::io::ErrorKind::FileTooLarge.into());
    }
    let mut body = Vec::new();
    input.take(WHOLE_LIMIT).read_to_end(&mut body)?;
    let mut response = answer(StatusCode::OK, kind, body);
    response.headers_mut().insert(header::ACCEPT_RANGES, header::HeaderValue::from_static("bytes"));
    Ok(response)
}

pub fn serve(app: &AppHandle, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let state = app.state::<AppState>();
    let refuse = |status| answer(status, "text/plain", Vec::new());
    let query = request.uri().query().unwrap_or_default();
    let value = |key: &str| query.split('&').find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='));
    if value("t") != Some(state.token.as_str()) {
        return refuse(StatusCode::FORBIDDEN);
    }
    let Some(path) = value("p").and_then(|p| String::from_utf8(percent_decode(p)).ok()).and_then(|p| paths::decode(&p).ok()) else {
        return refuse(StatusCode::BAD_REQUEST);
    };
    match request.uri().path() {
        "/thumb" => {
            let uri = gtk::gio::prelude::FileExt::uri(&gtk::gio::File::for_path(&path));
            let cache = state.dirs.cache.join("thumbnails/large");
            let _ = std::fs::create_dir_all(&state.dirs.work);
            match preview::thumbnail(&path, &uri, &cache, &state.dirs.work) {
                Ok(png) => answer(StatusCode::OK, "image/png", png),
                Err(_) => refuse(StatusCode::NOT_FOUND),
            }
        }
        "/file" => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let Some(kind) = mime(&name) else { return refuse(StatusCode::UNSUPPORTED_MEDIA_TYPE) };
            let wanted = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok());
            file(&path, kind, wanted).unwrap_or_else(|_| refuse(StatusCode::NOT_FOUND))
        }
        _ => refuse(StatusCode::NOT_FOUND),
    }
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum Preview {
    /// Shown from `path` through the `sf` protocol: `image`, `video`, `audio` or `pdf`.
    Media {
        kind: &'static str,
        path: String,
    },
    Text {
        text: String,
        language: String,
        cut: bool,
    },
    /// Nothing to show.
    None {
        reason: String,
    },
}

const TEXT_LIMIT: u64 = 256 << 10;

/// The file a window path names. A file inside an archive is taken out into the scratch folder first.
pub fn real_file(state: &AppState, path: &str) -> CmdResult<std::path::PathBuf> {
    let Some((from, inner)) = path.split_once(paths::ARCHIVE) else { return Ok(paths::decode(path)?) };
    let mut hash = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(path, &mut hash);
    let scratch = state.dirs.work.join(format!("a{:x}", std::hash::Hasher::finish(&hash)));
    let from = paths::decode(from)?;
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch)?;
    let made = archive::extract(&from, &[inner.to_string()], &scratch, &ops::Control::default(), &mut |_| {})?;
    made.into_iter().next().ok_or_else(|| CmdError::invalid("It could not be taken out of the archive"))
}

fn build(state: &AppState, path: &str, office_layout: bool) -> CmdResult<Preview> {
    let real = real_file(state, path)?;
    let meta = real.metadata()?;
    if !meta.is_file() {
        return Ok(Preview::None { reason: "No preview for this".into() });
    }
    let name = real.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if let Some(kind) = mime(&name) {
        let kind = match kind.split('/').next() {
            _ if kind == "application/pdf" => "pdf",
            Some("image") => "image",
            Some("video") => "video",
            _ => "audio",
        };
        return Ok(Preview::Media { kind, path: paths::encode(&real) });
    }
    if preview::is_office(&name) || matches!(extension(&name).as_str(), "doc" | "xls" | "ppt" | "rtf") {
        if office_layout {
            std::fs::create_dir_all(&state.dirs.work)?;
            if let Ok(pdf) = preview::office_pdf(&real, &state.dirs.work) {
                return Ok(Preview::Media { kind: "pdf", path: paths::encode(pdf) });
            }
        }
        if preview::is_office(&name) {
            let text = preview::office_text(&real, TEXT_LIMIT)?;
            return Ok(Preview::Text { text, language: String::new(), cut: false });
        }
    }
    match preview::text_head(&real, TEXT_LIMIT) {
        Some(text) => Ok(Preview::Text { text, language: extension(&name), cut: meta.len() > TEXT_LIMIT }),
        None => Ok(Preview::None { reason: "No preview for this kind of file".into() }),
    }
}

/// `full` renders Office documents with LibreOffice; the side pane shows their text, which is instant.
#[tauri::command]
pub async fn preview(app: AppHandle, path: String, full: bool) -> CmdResult<Preview> {
    blocking(move || build(&app.state::<AppState>(), &path, full)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_and_escapes() {
        assert_eq!(range("bytes=0-", 10), Some((0, 9)));
        assert_eq!(range("bytes=2-4", 10), Some((2, 4)));
        assert_eq!(range("bytes=-3", 10), Some((7, 9)));
        assert_eq!(range("bytes=10-", 10), None);
        assert_eq!(range("bytes=0-", 0), None);
        assert_eq!(percent_decode("a%20b%00ff%zz%"), b"a b\0ff%zz%");
    }
}
