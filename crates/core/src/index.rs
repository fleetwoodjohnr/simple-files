//! The whole-computer file name index: every name in one list, each pointing at its folder, scanned
//! in memory on several threads. No daemon and no root: it is rebuilt by walking, so changes made
//! elsewhere show up after the next rebuild.

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::search::Matcher;
use crate::{Result, paths};

const ROOT: u32 = u32::MAX;
// ponytail: flat cap; ~5M names is a few hundred MB, raise it if anyone has more.
const LIMIT: usize = 5_000_000;
const MAGIC: &[u8; 4] = b"SFI1";

struct Item {
    parent: u32,
    dir: bool,
    /// Encoded name; for a root, the whole path.
    name: Box<str>,
}

#[derive(Default)]
pub struct Index {
    items: Vec<Item>,
}

impl Index {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn build(roots: &[PathBuf], hidden: bool, stop: &AtomicBool) -> Index {
        let mut items: Vec<Item> = Vec::new();
        let mut pending: Vec<(u32, PathBuf)> = Vec::new();
        for root in roots {
            if root.is_dir() {
                pending.push((items.len() as u32, root.clone()));
                items.push(Item { parent: ROOT, dir: true, name: paths::encode(root).into() });
            }
        }
        while let Some((parent, dir)) = pending.pop() {
            if stop.load(Ordering::Relaxed) || items.len() >= LIMIT {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if !hidden && name.as_encoded_bytes().starts_with(b".") {
                    continue;
                }
                // Links are listed but not entered.
                let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
                if is_dir {
                    pending.push((items.len() as u32, entry.path()));
                }
                items.push(Item { parent, dir: is_dir, name: paths::encode(&name).into() });
            }
        }
        Index { items }
    }

    fn path(&self, mut at: u32) -> String {
        let mut parts = Vec::new();
        while at != ROOT {
            let item = &self.items[at as usize];
            parts.push(&*item.name);
            at = item.parent;
        }
        parts.reverse();
        let mut path = parts.join("/");
        if path.starts_with("//") {
            path.remove(0);
        }
        path
    }

    /// Best matches first: the exact name, then names starting with the first word, then the rest;
    /// shallower and shorter before deeper and longer. Returns at most `limit` encoded paths.
    pub fn search(&self, matcher: &Matcher, kind: &str, limit: usize) -> Vec<String> {
        if matcher.is_empty() && kind.is_empty() {
            return Vec::new();
        }
        let first = matcher.words().first().cloned().unwrap_or_default();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let size = self.items.len().div_ceil(threads).max(1);
        let mut found: Vec<(u8, usize, u32)> = std::thread::scope(|scope| {
            let workers: Vec<_> = self
                .items
                .chunks(size)
                .enumerate()
                .map(|(c, chunk)| {
                    let first = &first;
                    scope.spawn(move || {
                        let mut out = Vec::new();
                        for (i, item) in chunk.iter().enumerate() {
                            if item.parent == ROOT || !matcher.name(&item.name) || !crate::search::is_kind(&item.name, item.dir, kind) {
                                continue;
                            }
                            let lower = item.name.to_lowercase();
                            let rank = if lower == *first {
                                0
                            } else if lower.starts_with(first.as_str()) {
                                1
                            } else {
                                2
                            };
                            out.push((rank, item.name.len(), (c * size + i) as u32));
                        }
                        out
                    })
                })
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap_or_default()).collect()
        });
        found.sort_unstable();
        found.truncate(limit);
        found.into_iter().map(|(_, _, i)| self.path(i)).collect()
    }

    pub fn save(&self, file: &Path) -> Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let temp = file.with_extension("new");
        // It names all your files: readable by you only.
        let mut out = BufWriter::new(std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&temp)?);
        out.write_all(MAGIC)?;
        for item in &self.items {
            out.write_all(&item.parent.to_le_bytes())?;
            out.write_all(&[u8::from(item.dir)])?;
            out.write_all(&(item.name.len() as u16).to_le_bytes())?;
            out.write_all(item.name.as_bytes())?;
        }
        out.flush()?;
        std::fs::rename(temp, file)?;
        Ok(())
    }

    /// A damaged file is an empty or shortened index, never a wrong one: it is rebuilt anyway.
    pub fn load(file: &Path) -> Result<Index> {
        let mut input = BufReader::new(std::fs::File::open(file)?);
        let mut magic = [0; 4];
        input.read_exact(&mut magic)?;
        let mut items: Vec<Item> = Vec::new();
        if &magic != MAGIC {
            return Ok(Index { items });
        }
        let mut read = || -> io::Result<Item> {
            let mut head = [0; 7];
            input.read_exact(&mut head)?;
            let mut name = vec![0; u16::from_le_bytes([head[5], head[6]]).into()];
            input.read_exact(&mut name)?;
            let name = String::from_utf8(name).map_err(io::Error::other)?;
            Ok(Item { parent: u32::from_le_bytes([head[0], head[1], head[2], head[3]]), dir: head[4] != 0, name: name.into() })
        };
        while let Ok(item) = read() {
            // A folder is always listed before what is in it, so paths cannot loop.
            if item.parent != ROOT && item.parent as usize >= items.len() {
                break;
            }
            items.push(item);
        }
        Ok(Index { items })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_searches_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home");
        std::fs::create_dir_all(root.join("docs/deeper")).unwrap();
        std::fs::create_dir_all(root.join(".cache")).unwrap();
        for f in ["docs/deeper/my report.txt", "docs/report", ".cache/report"] {
            std::fs::write(root.join(f), "").unwrap();
        }
        let index = Index::build(std::slice::from_ref(&root), false, &AtomicBool::new(false));
        let hits = index.search(&Matcher::new("report"), "", 10);
        assert_eq!(hits.len(), 2, "hidden folders are left out");
        assert!(hits[0].ends_with("docs/report"), "the exact name comes first");
        assert_eq!(Path::new(&hits[1]), root.join("docs/deeper/my report.txt"));
        let file = dir.path().join("cache/index");
        index.save(&file).unwrap();
        assert_eq!(Index::load(&file).unwrap().search(&Matcher::new("report"), "", 10), hits);
        std::fs::write(&file, b"SFI1\x09\x00\x00\x00\x00\x01\x00a").unwrap();
        assert!(Index::load(&file).unwrap().is_empty());
    }

    /// `cargo test --release -p simple-files-core -- --ignored --nocapture` for the timing.
    #[test]
    #[ignore = "timing on the real home folder"]
    fn timing() {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let start = std::time::Instant::now();
        let index = Index::build(&[home], false, &AtomicBool::new(false));
        println!("built {} names in {:?}", index.len(), start.elapsed());
        let start = std::time::Instant::now();
        let hits = index.search(&Matcher::new("readme"), "", 500);
        println!("{} hits in {:?}", hits.len(), start.elapsed());
    }
}
