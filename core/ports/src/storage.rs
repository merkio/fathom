//! Where files go and come from: exports, saved scripts and (later) backups. One adapter per
//! kind of place (a folder, an S3 bucket, a mounted network share); which ones exist is decided
//! by the user's configuration, not by the code.
//!
//! Paths are relative to the storage's root and `/`-separated. Rules every adapter keeps:
//!
//! - A path that would leave the root is refused, also through symlinks.
//! - An existing file is never overwritten, also when two writers race for the same name. A name
//!   that already exists is reported by [`FileStorage::create`], before any data is sent.
//! - A file appears under its name only once [`FileWriter::finish`] succeeded.
//! - A write that failed, was aborted or was dropped leaves nothing behind.
//! - Nothing is deleted except by [`FileStorage::delete`].

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::SystemTime;

use async_trait::async_trait;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FileStorageError {
    #[error("`{0}` already exists. Choose another name; existing files are never overwritten.")]
    AlreadyExists(String),
    #[error("`{0}` does not exist.")]
    NotFound(String),
    /// The path or the configuration is not acceptable (the message says why).
    #[error("{0}")]
    Invalid(String),
    #[error("access denied: {0}")]
    Denied(String),
    #[error("could not reach the destination: {0}")]
    Unreachable(String),
    #[error("{0}")]
    Other(String),
}

/// One configured storage, with environment variables and files already resolved.
#[derive(Clone, Default)]
pub struct FileStorageConfig {
    /// The name shown to the user ("Analytics archive").
    pub name: String,
    /// The adapter kind ("local", "s3", ...).
    pub kind: String,
    /// Non-secret settings (bucket, region, folder, ...).
    pub settings: BTreeMap<String, String>,
    /// Secret settings (keys, passwords). Never logged or displayed.
    pub secrets: BTreeMap<String, SecretString>,
}

// Manual `Debug`: secrets must never reach logs.
impl fmt::Debug for FileStorageConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileStorageConfig")
            .field("name", &self.name)
            .field("kind", &self.kind)
            .field("settings", &self.settings)
            .field("secrets", &self.secrets.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// A file found by [`FileStorage::list`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredFile {
    /// Relative to the storage's root (not to the listed folder).
    pub path: String,
    #[serde(with = "domain::wire::text")]
    pub size: u64,
    #[serde(serialize_with = "since_epoch_only")]
    pub modified: Option<SystemTime>,
}

/// A time before 1970 cannot be written; it is left out rather than failing the whole message.
fn since_epoch_only<S: serde::Serializer>(
    time: &Option<SystemTime>,
    s: S,
) -> Result<S::Ok, S::Error> {
    time.filter(|t| *t >= SystemTime::UNIX_EPOCH).serialize(s)
}

/// The files under a folder.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// Ordered by path.
    pub files: Vec<StoredFile>,
    /// There were more than the limit asked for.
    pub truncated: bool,
}

/// A file being written. Dropping it without [`FileWriter::finish`] discards it.
#[async_trait]
pub trait FileWriter: Send {
    /// Appends data. Memory use does not grow with the size of the file.
    async fn write(&mut self, data: &[u8]) -> Result<(), FileStorageError>;
    /// Makes the file visible and returns where it is, for display.
    async fn finish(self: Box<Self>) -> Result<String, FileStorageError>;
    /// Discards everything written.
    async fn abort(self: Box<Self>) -> Result<(), FileStorageError>;
}

/// A file being read.
#[async_trait]
pub trait FileReader: Send {
    /// The next piece, or `None` at the end.
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, FileStorageError>;
}

#[async_trait]
pub trait FileStorage: Send + Sync {
    fn kind(&self) -> &'static str;

    /// Where files land, for display ("s3://bucket/exports/", "/mnt/share/reports").
    fn describe(&self) -> String;

    /// Checks that the storage can be reached and written to, without leaving anything behind.
    async fn test(&self) -> Result<(), FileStorageError>;

    /// Starts a new file. Fails with `AlreadyExists` when the name is taken.
    async fn create(&self, path: &str) -> Result<Box<dyn FileWriter>, FileStorageError>;

    async fn open(&self, path: &str) -> Result<Box<dyn FileReader>, FileStorageError>;

    /// The files in `folder` and below (`""`: everything), at most `limit` of them. A folder
    /// that does not exist is empty.
    async fn list(&self, folder: &str, limit: usize) -> Result<Listing, FileStorageError>;

    /// Deletes one file. Only ever called on the user's explicit request.
    async fn delete(&self, path: &str) -> Result<(), FileStorageError>;
}

/// Builds storages of one kind from configuration. One implementation per adapter crate.
pub trait FileStorageFactory: Send + Sync {
    fn kind(&self) -> &'static str;
    fn create(&self, config: &FileStorageConfig) -> Result<Arc<dyn FileStorage>, FileStorageError>;
}

/// The segments of a folder path (`""` is the root). Empty and `.` segments are dropped;
/// anything that could leave the root is refused.
pub fn folder_segments(path: &str) -> Result<Vec<&str>, FileStorageError> {
    let bad = || {
        FileStorageError::Invalid(format!(
            "`{path}` is not a valid path inside the destination."
        ))
    };
    if path.starts_with('/') || path.contains('\0') {
        return Err(bad());
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => return Err(bad()),
            s => segments.push(s),
        }
    }
    Ok(segments)
}

/// Like [`folder_segments`], for a file: there must be a name.
pub fn file_segments(path: &str) -> Result<Vec<&str>, FileStorageError> {
    let segments = folder_segments(path)?;
    if segments.is_empty() || path.ends_with('/') {
        return Err(FileStorageError::Invalid(format!(
            "`{path}` is not a valid path inside the destination."
        )));
    }
    Ok(segments)
}

/// Writes a whole new file that is already in memory. Returns where it is.
pub async fn write_file(
    storage: &dyn FileStorage,
    path: &str,
    data: &[u8],
) -> Result<String, FileStorageError> {
    let mut writer = storage.create(path).await?;
    match writer.write(data).await {
        Ok(()) => writer.finish().await,
        Err(e) => {
            let _ = writer.abort().await;
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_that_could_leave_the_root_are_refused() {
        for bad in ["/a", "..", "../a", "a/../b", "a/..", "a\0b"] {
            assert!(folder_segments(bad).is_err(), "{bad:?}");
            assert!(file_segments(bad).is_err(), "{bad:?}");
        }
        for bad in ["", ".", "a/", "./"] {
            assert!(file_segments(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn empty_and_dot_segments_are_dropped() {
        assert_eq!(file_segments("a//./b.csv").ok(), Some(vec!["a", "b.csv"]));
        assert_eq!(folder_segments("").ok(), Some(vec![]));
        assert_eq!(folder_segments("a/").ok(), Some(vec!["a"]));
    }
}
