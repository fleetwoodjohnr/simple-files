//! Name matching and searching below a folder.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::{WalkBuilder, WalkState};
use serde::{Deserialize, Serialize};

use crate::{list, paths, preview};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Query {
    /// Words that must all occur in the name; `*` and `?` are wildcards; `ext:pdf` restricts the type.
    pub text: String,
    /// `folder`, `image`, `video`, `audio`, `document`, `archive` or empty.
    pub kind: String,
    pub min_size: u64,
    /// Modified at or after, unix milliseconds.
    pub after: i64,
    /// Look for the words inside files instead of in names.
    pub content: bool,
    pub hidden: bool,
}

pub const KINDS: [(&str, &str); 5] = [
    ("image", "png jpg jpeg gif webp bmp tif tiff svg avif heic ico raw cr2 nef arw dng"),
    ("video", "mp4 mkv webm mov avi m4v wmv flv mpg mpeg ts ogv 3gp"),
    ("audio", "mp3 flac wav ogg oga opus m4a aac wma aiff mid"),
    ("document", "pdf doc docx odt rtf txt md xls xlsx ods csv ppt pptx odp epub"),
    ("archive", "zip tar gz tgz bz2 tbz2 xz txz zst 7z rar"),
];

pub fn extension(name: &str) -> String {
    name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()).map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

pub fn is_kind(name: &str, dir: bool, kind: &str) -> bool {
    match kind {
        "" => true,
        "folder" => dir,
        _ => !dir && KINDS.iter().any(|(k, list)| *k == kind && list.split(' ').any(|e| e == extension(name))),
    }
}

/// `*` any run, `?` one character, over the whole name.
fn wildcard(pattern: &[char], name: &[char]) -> bool {
    let (mut p, mut n, mut star, mut mark) = (0, 0, None, 0);
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            (p, n) = (p + 1, n + 1);
        } else if p < pattern.len() && pattern[p] == '*' {
            (star, mark, p) = (Some(p), n, p + 1);
        } else if let Some(s) = star {
            mark += 1;
            (p, n) = (s + 1, mark);
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|&c| c == '*')
}

#[derive(Debug, Clone)]
pub struct Matcher {
    words: Vec<String>,
    globs: Vec<Vec<char>>,
    exts: Vec<String>,
}

/// Case-insensitive `contains`; `needle` is already lower case.
pub fn contains_fold(hay: &str, needle: &str) -> bool {
    if needle.is_ascii() {
        let (h, n) = (hay.as_bytes(), needle.as_bytes());
        n.is_empty() || h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
    } else {
        hay.to_lowercase().contains(needle)
    }
}

impl Matcher {
    pub fn new(text: &str) -> Self {
        let mut m = Matcher { words: vec![], globs: vec![], exts: vec![] };
        for term in text.to_lowercase().split_whitespace() {
            if let Some(ext) = term.strip_prefix("ext:") {
                m.exts.extend(ext.split(';').map(str::to_string));
            } else if term.contains(['*', '?']) {
                m.globs.push(term.chars().collect());
            } else {
                m.words.push(term.to_string());
            }
        }
        m
    }

    pub fn is_empty(&self) -> bool {
        self.words.is_empty() && self.globs.is_empty() && self.exts.is_empty()
    }

    pub fn words(&self) -> &[String] {
        &self.words
    }

    pub fn ext_ok(&self, name: &str) -> bool {
        self.exts.is_empty() || self.exts.contains(&extension(name))
    }

    pub fn name(&self, name: &str) -> bool {
        self.ext_ok(name)
            && self.words.iter().all(|w| contains_fold(name, w))
            && (self.globs.is_empty() || {
                let chars: Vec<char> = name.to_lowercase().chars().collect();
                self.globs.iter().all(|g| wildcard(g, &chars))
            })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub path: String,
    pub flags: u8,
    pub size: u64,
    pub mtime: i64,
    /// The line that matched, for searches inside files.
    pub line: Option<String>,
}

pub fn hit(path: &Path) -> Option<Hit> {
    let list::Entry(_, flags, size, mtime) = list::entry(path, path.file_name()?)?;
    Some(Hit { path: paths::encode(path), flags, size, mtime, line: None })
}

const CONTENT_LIMIT: u64 = 8 << 20;

/// The first line of the file's text holding every word.
fn line_with(path: &Path, size: u64, words: &[String]) -> Option<String> {
    if size > CONTENT_LIMIT || words.is_empty() {
        return None;
    }
    let text = preview::any_text(path, CONTENT_LIMIT)?;
    let lower = text.to_lowercase();
    if !words.iter().all(|w| lower.contains(w)) {
        return None;
    }
    let line = text.lines().find(|l| contains_fold(l, &words[0])).unwrap_or_default();
    Some(line.trim().chars().take(160).collect())
}

/// Walks below `root` on several threads, calling `found` for each match until `stop`.
pub fn search(root: &Path, query: &Query, stop: &AtomicBool, found: &(dyn Fn(Hit) + Sync)) {
    let matcher = Matcher::new(&query.text);
    let walker = WalkBuilder::new(root).standard_filters(false).hidden(!query.hidden).follow_links(false).build_parallel();
    walker.run(|| {
        let matcher = matcher.clone();
        Box::new(move |item| {
            if stop.load(Ordering::Relaxed) {
                return WalkState::Quit;
            }
            let Ok(item) = item else { return WalkState::Continue };
            if item.depth() == 0 {
                return WalkState::Continue;
            }
            let name = item.file_name().to_string_lossy();
            let is_dir = item.file_type().is_some_and(|t| t.is_dir());
            let named = if query.content { !is_dir && matcher.ext_ok(&name) } else { matcher.name(&name) };
            if !named || !is_kind(&name, is_dir, &query.kind) {
                return WalkState::Continue;
            }
            let Some(mut h) = hit(item.path()) else { return WalkState::Continue };
            if h.size < query.min_size || h.mtime < query.after {
                return WalkState::Continue;
            }
            if query.content {
                // Never open pipes or devices.
                if !item.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                h.line = line_with(item.path(), h.size, matcher.words());
                if h.line.is_none() {
                    return WalkState::Continue;
                }
            }
            found(h);
            WalkState::Continue
        })
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching() {
        let m = Matcher::new("Report ext:pdf");
        assert!(m.name("annual report.PDF"));
        assert!(!m.name("report.txt"));
        assert!(Matcher::new("ph*o?.png").name("Photo1.png"));
        assert!(!Matcher::new("ph*o?.png").name("photo.png"));
        assert!(Matcher::new("éTÉ").name("Été 2026"));
        assert!(is_kind("a.JPG", false, "image") && !is_kind("a.jpg", true, "image"));
    }

    #[test]
    fn finds_names_and_contents() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/notes.txt"), "one\nthe Secret word\n").unwrap();
        std::fs::write(dir.path().join(".hidden-notes"), "secret").unwrap();
        let run = |q: Query| {
            let hits = std::sync::Mutex::new(Vec::new());
            search(dir.path(), &q, &AtomicBool::new(false), &|h| hits.lock().unwrap().push(h));
            hits.into_inner().unwrap()
        };
        assert_eq!(run(Query { text: "notes".into(), ..Default::default() }).len(), 1);
        assert_eq!(run(Query { text: "notes".into(), hidden: true, ..Default::default() }).len(), 2);
        let inside = run(Query { text: "secret".into(), content: true, ..Default::default() });
        assert_eq!(inside[0].line.as_deref(), Some("the Secret word"));
    }
}
