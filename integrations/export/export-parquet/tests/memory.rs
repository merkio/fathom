//! A Parquet export of data much larger than the memory it takes: one row group at a time.
//! A binary of its own, because the measuring allocator counts the whole process.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::alloc::System;

use cap::Cap;
use std::sync::Arc;

use application::export::{Encoders, ExportFormat};
use application::usecases::{
    CancelSignal, ExecuteOptions, ExecuteQuery, ExportData, ExportResult, ExportTarget, Exported,
};
use async_trait::async_trait;
use domain::{ConnectionId, Dialect};
use export_parquet::ParquetEncoder;
use ports::{FileReader, FileStorage, FileStorageError, FileWriter, Listing};
use test_support::{FixedClock, GeneratedDriver, InMemoryHistory};

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

const MIB: usize = 1024 * 1024;
const ROWS: u64 = 200_000;
const WIDTH: usize = 1024;
/// A row group (16 MiB of values) and its encoded form.
const BUDGET: usize = 96 * MIB;

/// Takes the bytes and keeps none.
struct Nowhere;

#[async_trait]
impl FileWriter for Nowhere {
    async fn write(&mut self, _: &[u8]) -> Result<(), FileStorageError> {
        Ok(())
    }
    async fn finish(self: Box<Self>) -> Result<String, FileStorageError> {
        Ok("nowhere".into())
    }
    async fn abort(self: Box<Self>) -> Result<(), FileStorageError> {
        Ok(())
    }
}

#[async_trait]
impl FileStorage for Nowhere {
    fn kind(&self) -> &'static str {
        "nowhere"
    }
    fn describe(&self) -> String {
        "nowhere".into()
    }
    async fn test(&self) -> Result<(), FileStorageError> {
        Ok(())
    }
    async fn create(&self, _: &str) -> Result<Box<dyn FileWriter>, FileStorageError> {
        Ok(Box::new(Nowhere))
    }
    async fn open(&self, path: &str) -> Result<Box<dyn FileReader>, FileStorageError> {
        Err(FileStorageError::NotFound(path.into()))
    }
    async fn list(&self, _: &str, _: usize) -> Result<Listing, FileStorageError> {
        Ok(Listing::default())
    }
    async fn delete(&self, _: &str) -> Result<(), FileStorageError> {
        Ok(())
    }
}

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

#[tokio::test]
async fn a_large_parquet_export_stays_within_its_memory_budget() {
    let mut encoders = Encoders::new();
    encoders.register(Arc::new(ParquetEncoder));
    let (done, used) = export(&Nowhere, ExportFormat::Parquet, encoders).await;
    assert_eq!(done.rows, ROWS);
    assert!(ROWS as usize * WIDTH > 2 * BUDGET);
    eprintln!("peak: {} KiB", used / 1024);
    assert!(used > 64 * 1024, "nothing was measured");
    assert!(used < BUDGET, "{} MiB of memory were used", used / MIB);
}
