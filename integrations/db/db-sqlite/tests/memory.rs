//! SQLite streams a result much larger than the memory it takes.
//! A binary of its own, because the measuring allocator counts the whole process.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::alloc::System;

use cap::Cap;
use db_sqlite::SqliteDriver;
use domain::{ConnectionProfile, DriverKind};
use ports::DatabaseDriver;
use test_support::memory::stream_and_discard;

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

const MIB: usize = 1024 * 1024;

const ROWS: u64 = 200_000;
const BUDGET: usize = 32 * MIB;

#[tokio::test(flavor = "multi_thread")]
async fn streaming_needs_far_less_memory_than_the_result() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut profile = ConnectionProfile::new("m", DriverKind::new("sqlite"), "local file");
    profile.database = Some(dir.path().join("m.db").display().to_string());
    profile.options.insert("create".into(), "true".into());
    let session = SqliteDriver::new()
        .connect(&profile, None)
        .await
        .expect("connect");
    let sql = "WITH RECURSIVE c(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM c WHERE n < 200000) \
               SELECT n, printf('%.1000c', 'x') FROM c";
    let before = ALLOCATOR.allocated();
    let (rows, bytes) = stream_and_discard(session.as_ref(), sql).await;
    let used = ALLOCATOR.max_allocated().saturating_sub(before);
    assert_eq!(rows, ROWS);
    assert!(
        bytes as usize > 5 * BUDGET,
        "the result ({} MiB) must be much larger than the budget",
        bytes as usize / MIB
    );
    eprintln!("peak: {} KiB", used / 1024);
    assert!(used > 64 * 1024, "nothing was measured");
    assert!(
        used < BUDGET,
        "streaming {} MiB took {} MiB of memory",
        bytes as usize / MIB,
        used / MIB
    );
}
