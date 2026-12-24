//! An export to a folder that is much larger than the memory it takes.
//! A binary of its own, because the measuring allocator counts the whole process.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::alloc::System;

use cap::Cap;
use std::sync::Arc;

use application::export::{Encoders, ExportFormat};
use application::usecases::{
    CancelSignal, ExecuteOptions, ExecuteQuery, ExportData, ExportResult, ExportTarget, Exported,
};
use domain::{ConnectionId, Dialect};
use export_local::FolderStorage;
use ports::FileStorage;
use test_support::{FixedClock, GeneratedDriver, InMemoryHistory};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

const MIB: usize = 1024 * 1024;
const ROWS: u64 = 200_000;
const WIDTH: usize = 1024;
const BUDGET: usize = 24 * MIB;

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
async fn a_large_export_to_a_folder_stays_within_its_memory_budget() {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = FolderStorage::new("local", dir.path().to_path_buf(), false);
    for format in [ExportFormat::Csv, ExportFormat::Json, ExportFormat::Sql] {
        let (done, used) = export(&storage, format, Encoders::new()).await;
        assert_eq!(done.rows, ROWS);
        let file = dir.path().join(format!("big.{}", format.extension()));
        assert_eq!(std::fs::metadata(&file).expect("file").len(), done.bytes);
        assert!(done.bytes as usize > 8 * BUDGET);
        eprintln!("peak: {} KiB", used / 1024);
        assert!(used > 64 * 1024, "nothing was measured");
        assert!(
            used < BUDGET,
            "{format:?}: {} MiB were exported with {} MiB of memory",
            done.bytes as usize / MIB,
            used / MIB
        );
        std::fs::remove_file(file).expect("remove");
    }
}
