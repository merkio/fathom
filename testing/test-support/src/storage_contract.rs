//! Reusable contract suite for `FileStorage` adapters: the write rules (never overwrite, nothing
//! visible before the end, nothing left behind), paths, reading, listing and deleting.
//!
//! The suite panics on failure and expects an empty storage (a new folder or prefix).

use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::BoxFuture;
use ports::storage::write_file;
use ports::{FileStorage, FileStorageError};

/// What the server under test cannot do. Each `false` skips the matching check, and the caller
/// has to say so explicitly.
#[derive(Debug, Clone, Copy)]
pub struct StorageCapabilities {
    /// Refuses the second of two writers that finish the same small file at once.
    pub exclusive_small_writes: bool,
    /// The same for a file large enough to be sent in parts.
    pub exclusive_large_writes: bool,
}

impl Default for StorageCapabilities {
    fn default() -> Self {
        Self {
            exclusive_small_writes: true,
            exclusive_large_writes: true,
        }
    }
}

pub struct StorageFixture {
    pub storage: Arc<dyn FileStorage>,
    /// How many unfinished writes exist: temporary files, or incomplete multipart uploads.
    pub leftovers: Box<dyn Fn() -> BoxFuture<'static, usize> + Send + Sync>,
    /// Async sleep supplied by the caller's runtime.
    pub sleep: Box<dyn Fn(Duration) -> BoxFuture<'static, ()> + Send + Sync>,
    pub capabilities: StorageCapabilities,
}

/// Larger than one part of any adapter that uploads in parts.
pub const LARGE: usize = 20 * 1024 * 1024 + 17;
const PIECE: usize = 700 * 1024;

/// Bytes that differ along the file, so a lost or repeated part is noticed.
fn pattern(offset: usize, len: usize, seed: u8) -> Vec<u8> {
    (offset..offset + len)
        .map(|i| (i % 251) as u8 ^ (i >> 16) as u8 ^ seed)
        .collect()
}

fn must<T>(r: Result<T, FileStorageError>, what: &str) -> T {
    r.unwrap_or_else(|e| panic!("storage contract: {what} failed: {e:?}"))
}

async fn read(storage: &dyn FileStorage, path: &str) -> Result<Vec<u8>, FileStorageError> {
    let mut reader = storage.open(path).await?;
    let mut data = Vec::new();
    while let Some(chunk) = reader.next_chunk().await? {
        data.extend(chunk);
    }
    Ok(data)
}

async fn paths(storage: &dyn FileStorage, folder: &str) -> Vec<String> {
    must(storage.list(folder, 1000).await, "list")
        .files
        .into_iter()
        .map(|f| f.path)
        .collect()
}

/// Writes `len` bytes of the pattern in pieces, without finishing.
async fn start(
    storage: &dyn FileStorage,
    path: &str,
    len: usize,
    seed: u8,
) -> Box<dyn ports::FileWriter> {
    let mut writer = must(storage.create(path).await, "create");
    let mut at = 0;
    while at < len {
        let n = PIECE.min(len - at);
        must(writer.write(&pattern(at, n, seed)).await, "write");
        at += n;
    }
    writer
}

async fn nothing_left(f: &StorageFixture, after: &str) {
    // An adapter may clean up in the background after a drop.
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let left = (f.leftovers)().await;
        if left == 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "storage contract: {left} unfinished write(s) left after {after}"
        );
        (f.sleep)(Duration::from_millis(100)).await;
    }
    assert_eq!(
        paths(f.storage.as_ref(), "").await,
        Vec::<String>::new(),
        "storage contract: files left after {after}"
    );
}

pub async fn run_file_storage_contract(f: &StorageFixture) {
    let s = f.storage.as_ref();
    assert!(!s.kind().is_empty() && !s.describe().is_empty());
    must(s.test().await, "test");
    nothing_left(f, "the connection test").await;

    abandoned_writes(f).await;
    path_escapes(s).await;
    write_read_list_delete(s).await;
    never_overwrite(f).await;
    large_files(f).await;
}

async fn abandoned_writes(f: &StorageFixture) {
    let s = f.storage.as_ref();
    for len in [10, LARGE] {
        let writer = start(s, "abandoned/aborted.bin", len, 1).await;
        assert!(
            matches!(
                read(s, "abandoned/aborted.bin").await,
                Err(FileStorageError::NotFound(_))
            ),
            "storage contract: a file is visible before it is finished"
        );
        assert_eq!(paths(s, "").await, Vec::<String>::new());
        must(writer.abort().await, "abort");
        nothing_left(f, "abort").await;

        drop(start(s, "abandoned/dropped.bin", len, 2).await);
        nothing_left(f, "drop").await;
    }
}

async fn path_escapes(s: &dyn FileStorage) {
    for bad in ["", "..", "../x", "/x", "a/../../x", "a\0b"] {
        assert!(
            matches!(
                s.create(bad).await.map(|_| ()),
                Err(FileStorageError::Invalid(_))
            ),
            "storage contract: create {bad:?}"
        );
        assert!(
            matches!(
                s.open(bad).await.map(|_| ()),
                Err(FileStorageError::Invalid(_))
            ),
            "storage contract: open {bad:?}"
        );
        assert!(
            matches!(s.delete(bad).await, Err(FileStorageError::Invalid(_))),
            "storage contract: delete {bad:?}"
        );
        if !bad.is_empty() {
            assert!(
                matches!(s.list(bad, 10).await, Err(FileStorageError::Invalid(_))),
                "storage contract: list {bad:?}"
            );
        }
    }
}

async fn write_read_list_delete(s: &dyn FileStorage) {
    let location = must(
        write_file(s, "exports/today/a.csv", b"id\r\n1\r\n").await,
        "write",
    );
    assert!(location.ends_with("a.csv"), "location: {location}");
    must(write_file(s, "exports/b.csv", b"").await, "write empty");
    must(write_file(s, "exports-old.csv", b"old").await, "write");
    must(
        write_file(s, "with space é.sql", b"select 1").await,
        "write",
    );

    assert_eq!(
        must(read(s, "exports/today/a.csv").await, "read"),
        b"id\r\n1\r\n"
    );
    assert_eq!(must(read(s, "exports/b.csv").await, "read empty"), b"");
    assert_eq!(must(read(s, "with space é.sql").await, "read"), b"select 1");
    assert!(matches!(
        read(s, "exports/missing.csv").await,
        Err(FileStorageError::NotFound(_))
    ));

    let all = must(s.list("", 100).await, "list");
    assert!(!all.truncated);
    assert_eq!(
        all.files
            .iter()
            .map(|f| f.path.as_str())
            .collect::<Vec<_>>(),
        [
            "exports-old.csv",
            "exports/b.csv",
            "exports/today/a.csv",
            "with space é.sql"
        ]
    );
    assert_eq!(all.files[2].size, 7);
    assert!(all.files.iter().all(|f| f.modified.is_some()));
    // A folder, not a name prefix.
    assert_eq!(
        paths(s, "exports").await,
        ["exports/b.csv", "exports/today/a.csv"]
    );
    assert_eq!(paths(s, "exports/today/").await, ["exports/today/a.csv"]);
    assert_eq!(paths(s, "no/such/folder").await, Vec::<String>::new());
    let some = must(s.list("", 2).await, "limited list");
    assert_eq!((some.files.len(), some.truncated), (2, true));
    let exact = must(s.list("", 4).await, "exact list");
    assert_eq!((exact.files.len(), exact.truncated), (4, false));

    for path in all.files.iter().map(|f| f.path.as_str()) {
        must(s.delete(path).await, "delete");
    }
    assert_eq!(paths(s, "").await, Vec::<String>::new());
    assert!(matches!(
        s.delete("exports/b.csv").await,
        Err(FileStorageError::NotFound(_))
    ));
}

async fn never_overwrite(f: &StorageFixture) {
    let s = f.storage.as_ref();
    must(write_file(s, "keep.txt", b"first").await, "write");
    assert!(
        matches!(
            s.create("keep.txt").await.map(|_| ()),
            Err(FileStorageError::AlreadyExists(_))
        ),
        "storage contract: an existing name must be refused before anything is sent"
    );
    assert_eq!(must(read(s, "keep.txt").await, "read"), b"first");
    must(s.delete("keep.txt").await, "delete");

    for (len, exclusive) in [
        (100, f.capabilities.exclusive_small_writes),
        (LARGE, f.capabilities.exclusive_large_writes),
    ] {
        // One after the other: both started before either finished.
        let first = start(s, "race.bin", len, 3).await;
        let second = start(s, "race.bin", len, 4).await;
        must(first.finish().await, "first writer");
        let lost = second.finish().await;
        assert!(
            matches!(lost, Err(FileStorageError::AlreadyExists(_))),
            "storage contract: the later writer got {lost:?}"
        );
        assert!(must(read(s, "race.bin").await, "read") == pattern(0, len, 3));
        must(s.delete("race.bin").await, "delete");
        assert_eq!((f.leftovers)().await, 0, "the loser left something behind");

        // Both finishing at the same moment.
        if exclusive {
            for round in 0..3 {
                let first = start(s, "race.bin", len, 5).await;
                let second = start(s, "race.bin", len, 6).await;
                let (a, b) = futures::join!(first.finish(), second.finish());
                assert_eq!(
                    u8::from(a.is_ok()) + u8::from(b.is_ok()),
                    1,
                    "storage contract: round {round}: {a:?} {b:?}"
                );
                let seed = if a.is_ok() { 5 } else { 6 };
                assert!(must(read(s, "race.bin").await, "read") == pattern(0, len, seed));
                must(s.delete("race.bin").await, "delete");
            }
        }
    }
    nothing_left(f, "racing writers").await;
}

async fn large_files(f: &StorageFixture) {
    let s = f.storage.as_ref();
    let writer = start(s, "big/file.bin", LARGE, 7).await;
    must(writer.finish().await, "finish a large file");
    let listed = must(s.list("big", 10).await, "list");
    assert_eq!(listed.files[0].size, LARGE as u64);
    let mut reader = must(s.open("big/file.bin").await, "open");
    let mut at = 0;
    let mut chunks = 0;
    while let Some(chunk) = must(reader.next_chunk().await, "read chunk") {
        assert!(
            chunk == pattern(at, chunk.len(), 7),
            "storage contract: content differs at {at}"
        );
        at += chunk.len();
        chunks += 1;
    }
    assert_eq!(at, LARGE);
    assert!(
        chunks > 1,
        "storage contract: a large file is read in pieces"
    );
    must(s.delete("big/file.bin").await, "delete");
    nothing_left(f, "a large file").await;
}
