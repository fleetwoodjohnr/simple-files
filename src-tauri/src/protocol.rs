//! `sf://localhost/{file,thumb}?t=<token>&p=<path>`: how images and documents reach the window.
//! Video and audio take the same kind of address on a loopback socket (`listen`), because the
//! player (GStreamer) can't read the `sf` protocol on older WebKitGTK, such as Ubuntu 22.04's.
//! Only kinds that can be previewed are served, and only to a caller with this run's token.

use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// The file a query asks for, if it carries the token.
fn requested(query: &str, token: &str) -> Result<PathBuf, StatusCode> {
    let value = |key: &str| query.split('&').find_map(|pair| pair.strip_prefix(key)?.strip_prefix('='));
    if value("t") != Some(token) {
        return Err(StatusCode::FORBIDDEN);
    }
    value("p").and_then(|p| String::from_utf8(percent_decode(p)).ok()).and_then(|p| paths::decode(&p).ok()).ok_or(StatusCode::BAD_REQUEST)
}

/// Far more than one player needs; the rest are turned away.
const MOST_SOCKETS: usize = 32;

/// Serves video and audio on 127.0.0.1 until the app exits; returns the port.
pub fn listen(token: String) -> std::io::Result<u16> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    std::thread::spawn(move || {
        // Every thread holds one until it ends.
        let open = Arc::new(());
        for socket in listener.incoming().flatten() {
            if Arc::strong_count(&open) > MOST_SOCKETS {
                continue;
            }
            let (token, open) = (token.clone(), open.clone());
            std::thread::spawn(move || {
                let _open = open;
                // A player that stops early closes the socket; that is not worth reporting.
                let _ = stream_media(socket, &token);
            });
        }
    });
    Ok(port)
}

/// A video or audio file begins with binary data. One that is text may be a playlist under another
/// name, and the player would fetch the addresses in it.
fn is_playlist(input: &mut std::fs::File) -> std::io::Result<bool> {
    let mut start = Vec::new();
    input.take(1024).read_to_end(&mut start)?;
    input.rewind()?;
    // The end may be cut inside a letter.
    let text = |bytes: &[u8]| std::str::from_utf8(bytes).map_or_else(|e| e.error_len().is_none(), |_| true);
    Ok(!start.contains(&0) && text(&start) || start.starts_with(&[0xff, 0xfe]) || start.starts_with(&[0xfe, 0xff]))
}

/// No limit on writing: a paused player stops reading and goes on later.
fn stream_media(mut socket: TcpStream, token: &str) -> std::io::Result<()> {
    socket.set_read_timeout(Some(Duration::from_secs(10)))?;
    let asked = Instant::now();
    let mut head = Vec::new();
    let mut piece = [0u8; 1024];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = socket.read(&mut piece)?;
        if n == 0 || head.len() > 8 << 10 || asked.elapsed() > Duration::from_secs(10) {
            return Ok(());
        }
        head.extend_from_slice(&piece[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let wanted = lines.filter_map(|l| l.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case("range")).map(|(_, v)| v.trim());

    let found = (|| {
        if method != "GET" && method != "HEAD" {
            return Err(StatusCode::METHOD_NOT_ALLOWED);
        }
        let query = target.strip_prefix("/file?").ok_or(StatusCode::NOT_FOUND)?;
        let path = requested(query, token)?;
        let kind = mime(&path.file_name().unwrap_or_default().to_string_lossy())
            .filter(|k| k.starts_with("video/") || k.starts_with("audio/"))
            .ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
        // Checked before opening: opening a pipe would wait for a writer.
        let meta = path.metadata().ok().filter(std::fs::Metadata::is_file).ok_or(StatusCode::NOT_FOUND)?;
        let mut input = std::fs::File::open(&path).map_err(|_| StatusCode::NOT_FOUND)?;
        if is_playlist(&mut input).unwrap_or(true) {
            return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
        }
        Ok((input, meta.len(), kind))
    })();
    let (mut input, length, kind) = match found {
        Ok(found) => found,
        Err(status) => return write!(socket, "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
    };
    let (status, start, count, extra) = match wanted {
        None => (StatusCode::OK, 0, length, String::new()),
        Some(wanted) => match range(wanted, length) {
            Some((start, end)) => {
                (StatusCode::PARTIAL_CONTENT, start, end - start + 1, format!("Content-Range: bytes {start}-{end}/{length}\r\n"))
            }
            None => (StatusCode::RANGE_NOT_SATISFIABLE, 0, 0, format!("Content-Range: bytes */{length}\r\n")),
        },
    };
    write!(
        socket,
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {count}\r\n{extra}Accept-Ranges: bytes\r\n\
         X-Content-Type-Options: nosniff\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n"
    )?;
    if method == "GET" {
        input.seek(SeekFrom::Start(start))?;
        std::io::copy(&mut input.take(count), &mut socket)?;
    }
    Ok(())
}

pub fn serve(app: &AppHandle, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
    let state = app.state::<AppState>();
    let refuse = |status| answer(status, "text/plain", Vec::new());
    let path = match requested(request.uri().query().unwrap_or_default(), &state.token) {
        Ok(path) => path,
        Err(status) => return refuse(status),
    };
    match request.uri().path() {
        "/thumb" => {
            let uri = gtk::gio::prelude::FileExt::uri(&gtk::gio::File::for_path(&path));
            let cache = state.dirs.cache.join("thumbnails/large");
            let made = state.work().map_err(Into::into).and_then(|work| preview::thumbnail(&path, &uri, &cache, work));
            match made {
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

/// A preview of a file in an archive may unpack this much.
const PREVIEW_LIMIT: u64 = 1 << 30;

/// The file a window path names. A file inside an archive, of at most `most` bytes, is taken out
/// into the scratch folder first.
pub fn real_file(state: &AppState, path: &str, most: u64) -> CmdResult<std::path::PathBuf> {
    let Some((from, inner)) = path.split_once(paths::ARCHIVE) else { return Ok(paths::decode(path)?) };
    let mut hash = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(path, &mut hash);
    let scratch = state.work()?.join(format!("a{:x}", std::hash::Hasher::finish(&hash)));
    let from = paths::decode(from)?;
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch)?;
    let made = archive::extract(&from, &[inner.to_string()], &scratch, most, &ops::Control::default(), &mut |_| {})?;
    made.into_iter().next().ok_or_else(|| CmdError::invalid("It could not be taken out of the archive"))
}

fn build(state: &AppState, path: &str, office_layout: bool) -> CmdResult<Preview> {
    let real = real_file(state, path, PREVIEW_LIMIT)?;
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
        if office_layout && let Ok(pdf) = preview::office_pdf(&real, state.work()?) {
            return Ok(Preview::Media { kind: "pdf", path: paths::encode(pdf) });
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

    #[test]
    fn the_media_socket_wants_the_token_and_serves_only_media() {
        let dir = std::env::temp_dir().join(format!("sf-media-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Longer than one socket buffer, so it really is streamed.
        let data: Vec<u8> = (0..6_000_000u32).map(|i| i as u8).collect();
        std::fs::write(dir.join("a.mp4"), &data).unwrap();
        std::fs::write(dir.join("a.txt"), "secret").unwrap();
        std::fs::write(dir.join("list.mp4"), "#EXTM3U\nhttp://127.0.0.1:1/x.ts\n").unwrap();
        let port = listen("tok".into()).unwrap();
        let ask = |token: &str, name: &str, range: &str| {
            let mut socket = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(socket, "GET /file?t={token}&p={}&v=1 HTTP/1.1\r\n{range}\r\n", dir.join(name).display()).unwrap();
            let mut reply = Vec::new();
            socket.read_to_end(&mut reply).unwrap();
            let split = reply.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            (String::from_utf8(reply[..split].to_vec()).unwrap(), reply[split + 4..].to_vec())
        };
        let (head, body) = ask("tok", "a.mp4", "");
        assert!(head.starts_with("HTTP/1.1 200") && body == data, "{head}");
        let (head, body) = ask("tok", "a.mp4", "range: bytes=5000000-\r\n");
        assert!(head.starts_with("HTTP/1.1 206") && head.contains("Content-Range: bytes 5000000-5999999/6000000"), "{head}");
        assert_eq!(body, data[5_000_000..]);
        assert!(ask("tok", "a.mp4", "Range: bytes=9999999-\r\n").0.starts_with("HTTP/1.1 416"));
        assert!(ask("wrong", "a.mp4", "").0.starts_with("HTTP/1.1 403"));
        assert!(ask("tok", "a.txt", "").0.starts_with("HTTP/1.1 415"));
        assert!(ask("tok", "list.mp4", "").0.starts_with("HTTP/1.1 415"));

        // With every place taken, one more is turned away at once, and served once there is room.
        let mut idle: Vec<_> = (0..MOST_SOCKETS).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        let mut more = TcpStream::connect(("127.0.0.1", port)).unwrap();
        more.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert_eq!(more.read(&mut [0]).unwrap(), 0);
        idle.clear();
        std::thread::sleep(Duration::from_millis(300));
        assert!(ask("tok", "a.mp4", "").0.starts_with("HTTP/1.1 200"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
