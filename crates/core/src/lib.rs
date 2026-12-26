//! Everything Simple Files does to files. No window, so it is all testable on its own.

pub mod archive;
pub mod env;
pub mod helper;
pub mod index;
pub mod list;
pub mod ops;
pub mod paths;
pub mod preview;
pub mod search;
pub mod update;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error(pub String);

impl Error {
    pub fn new(message: impl Into<String>) -> Self {
        Error(message.into())
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        use std::io::ErrorKind as K;
        Error(match e.kind() {
            K::PermissionDenied => "Permission denied".into(),
            K::NotFound => "It no longer exists".into(),
            K::AlreadyExists => "Something with that name already exists".into(),
            K::StorageFull => "The disk is full".into(),
            K::ReadOnlyFilesystem => "This location is read-only".into(),
            K::DirectoryNotEmpty => "The folder is not empty".into(),
            _ => e.to_string(),
        })
    }
}
