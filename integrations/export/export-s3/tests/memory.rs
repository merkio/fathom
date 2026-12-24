//! An export job to SeaweedFS that is much larger than the memory it takes: multipart upload,
//! one part at a time. A binary of its own, because the measuring allocator counts the whole
//! process. Needs Docker.
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::alloc::System;

use cap::Cap;
use std::sync::Arc;

use application::export::{Encoders, ExportFormat};
use application::usecases::{
    CancelSignal, ExecuteOptions, ExecuteQuery, ExportData, ExportResult, ExportTarget, Exported,
};
use domain::{ConnectionId, Dialect};
use ports::FileStorage;
use test_support::{FixedClock, GeneratedDriver, InMemoryHistory};

mod common;

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

const MIB: usize = 1024 * 1024;
const ROWS: u64 = 400_000;
const WIDTH: usize = 1024;
/// One part of 8 MiB, a batch of rows, and what the SDK needs to send them.
const BUDGET: usize = 48 * MIB;

/// A generated result of `ROWS` rows of about a kilobyte, exported as a job would.
async fn export(
    storage: &dyn FileStorage,
    format: ExportFormat,
    encoders: Encoders,
) -> (Exported, usize) {
    let execute = ExecuteQuery::new(
        Arc::new(InMemoryHistory::default()),
        Arc::new(FixedClock(std::time::UNIX_EPOCH)),
        ExecuteOptions::default(),
    );
    let session = GeneratedDriver::new(ROWS, WIDTH).session();
    let path = format!("big.{}", format.extension());
    let before = ALLOCATOR.allocated();
    let done = ExportResult::new(&execute)
        .with_encoders(encoders)
        .run(
            ExportData::Statement {
                connection: ConnectionId::new(),
                session: &session,
                sql: "select 1",
                read_only: true,
                confirmed: false,
            },
            ExportTarget {
                storage,
                path: &path,
                format,
                table: "big",
                dialect: &Dialect::ANSI,
            },
            None,
            &CancelSignal::default(),
            &mut |_| {},
        )
        .await
        .expect("export");
    // The peak is that of the whole process so far, so it only ever grows.
    (done, ALLOCATOR.max_allocated().saturating_sub(before))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_export_job_to_s3_stays_within_its_memory_budget() {
    let server = common::seaweedfs().await;
    let prefix = common::unique_prefix();
    let storage = common::storage(&server, &server.bucket, &prefix, &[]);
    let (done, used) = export(storage.as_ref(), ExportFormat::Csv, Encoders::new()).await;
    assert_eq!(done.rows, ROWS);
    assert!(done.bytes as usize > 6 * BUDGET);
    eprintln!("peak: {} KiB", used / 1024);
    assert!(used > 64 * 1024, "nothing was measured");
    assert!(
        used < BUDGET,
        "{} MiB were exported with {} MiB of memory",
        done.bytes as usize / MIB,
        used / MIB
    );
    let listed = storage.list("", 10).await.expect("list");
    assert_eq!(listed.files.len(), 1);
    assert_eq!(listed.files[0].size, done.bytes);
    let client = common::client(&server).await;
    assert_eq!(
        common::incomplete_uploads(&client, &server.bucket, &prefix).await,
        0
    );
}
