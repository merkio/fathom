//! mysql streams a result much larger than the memory it takes.
//! A binary of its own, because the measuring allocator counts the whole process.
#![cfg(feature = "integration")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::alloc::System;

use cap::Cap;
use db_mysql::MySqlDriver;
use ports::DatabaseDriver;
use test_support::memory::stream_and_discard;

mod common;

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

const MIB: usize = 1024 * 1024;

const ROWS: u64 = 200_000;
const BUDGET: usize = 32 * MIB;

#[tokio::test(flavor = "multi_thread")]
async fn streaming_needs_far_less_memory_than_the_result() {
    let server = common::server().await;
    let (profile, password) = common::profile_for(&server);
    let session = MySqlDriver::new()
        .connect(&profile, Some(password))
        .await
        .expect("connect");
    let sql = "WITH d AS (SELECT 0 AS v UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 \
                          UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 \
                          UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) \
               SELECT a.v + 10 * b.v + 100 * c.v + 1000 * d.v + 10000 * e.v + 100000 * f.v, repeat('x', 1000) \
               FROM d a, d b, d c, d d, d e, d f WHERE f.v < 2";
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
