//! Linux file names are bytes, the window speaks UTF-8. A path crosses over as text in which each
//! byte that is not valid UTF-8 is written `NUL hex hex`. NUL cannot occur in a file name, so
//! nothing else can be mistaken for it, and every name survives the round trip.
//!
//! A place inside an archive is `<archive>\0/<folder inside>`: `\0/` is not a byte escape.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf};

use crate::{Error, Result};

pub const ARCHIVE: &str = "\0/";

pub fn encode(path: impl AsRef<std::ffi::OsStr>) -> String {
    let mut bytes = path.as_ref().as_bytes();
    let mut out = String::with_capacity(bytes.len());
    loop {
        match std::str::from_utf8(bytes) {
            Ok(s) => {
                out.push_str(s);
                return out;
            }
            Err(e) => {
                let (good, rest) = bytes.split_at(e.valid_up_to());
                out.push_str(&String::from_utf8_lossy(good));
                let bad = e.error_len().unwrap_or(rest.len());
                for b in &rest[..bad] {
                    out.push('\0');
                    out.push_str(&hex::encode([*b]));
                }
                bytes = &rest[bad..];
            }
        }
    }
}

pub fn decode_os(text: &str) -> Result<OsString> {
    let mut parts = text.split('\0');
    let mut out = parts.next().unwrap_or_default().as_bytes().to_vec();
    for part in parts {
        let byte = part.get(..2).and_then(|h| hex::decode(h).ok()).ok_or_else(|| Error::new("That is not a valid path"))?;
        out.extend_from_slice(&byte);
        out.extend_from_slice(&part.as_bytes()[2..]);
    }
    if out.contains(&0) {
        return Err(Error::new("That is not a valid path"));
    }
    Ok(OsString::from_vec(out))
}

/// A real path from the window: absolute, and without `..` (the window always sends resolved ones).
pub fn decode(text: &str) -> Result<PathBuf> {
    let path = PathBuf::from(decode_os(text)?);
    if !path.is_absolute() || path.components().any(|c| c == Component::ParentDir) {
        return Err(Error::new("That is not a valid path"));
    }
    Ok(path)
}

pub fn decode_all(texts: &[String]) -> Result<Vec<PathBuf>> {
    texts.iter().map(|t| decode(t)).collect()
}

/// A single file name from the window (rename, new folder).
pub fn name(text: &str) -> Result<OsString> {
    let name = decode_os(text)?;
    let b = name.as_bytes();
    if b.is_empty() || b == b"." || b == b".." || b.contains(&b'/') {
        return Err(Error::new("A name can't be empty, “.”, “..” or contain “/”"));
    }
    if b.len() > 255 {
        return Err(Error::new("That name is too long"));
    }
    Ok(name)
}

/// `name`, `name (2)`, `name (3)`… keeping the extension, for the first that does not exist in `dir`.
pub fn free_name(dir: &Path, name: &std::ffi::OsStr, is_dir: bool) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let bytes = name.as_bytes();
    // `.tar.gz` and friends stay together; a leading dot is not an extension.
    let split = if is_dir {
        bytes.len()
    } else {
        match bytes.iter().skip(1).rposition(|&b| b == b'.').map(|i| i + 1) {
            Some(dot) if bytes[..dot].ends_with(b".tar") && dot > 4 => dot - 4,
            Some(dot) => dot,
            None => bytes.len(),
        }
    };
    let (stem, ext) = bytes.split_at(split);
    (2u64..)
        .map(|n| {
            let mut candidate = stem.to_vec();
            candidate.extend_from_slice(format!(" ({n})").as_bytes());
            candidate.extend_from_slice(ext);
            dir.join(OsString::from_vec(candidate))
        })
        .find(|p| p.symlink_metadata().is_err())
        .unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_survives_the_round_trip() {
        for bytes in [&b"/a/plain"[..], b"/a/\xff\xfe bad", b"/a/caf\xc3\xa9", b"/trunc\xc3", "/é/中".as_bytes()] {
            let os = OsString::from_vec(bytes.to_vec());
            assert_eq!(decode_os(&encode(&os)).unwrap(), os);
        }
        assert!(decode_os("/a\0zz").is_err());
        assert!(decode_os("/a\x0000").is_err(), "an escaped NUL byte is refused");
        assert!(decode("relative").is_err());
        assert!(decode("/a/../b").is_err());
        assert!(name("a/b").is_err());
        assert!(name("..").is_err());
    }

    #[test]
    fn free_names_keep_extensions() {
        let dir = tempfile::tempdir().unwrap();
        let next = |n: &str| {
            std::fs::write(dir.path().join(n), "").unwrap();
            free_name(dir.path(), n.as_ref(), false).file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!(next("a.txt"), "a (2).txt");
        assert_eq!(next("b.tar.gz"), "b (2).tar.gz");
        assert_eq!(next(".bashrc"), ".bashrc (2)");
        assert_eq!(next("noext"), "noext (2)");
    }
}
