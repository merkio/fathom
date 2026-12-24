#![allow(clippy::expect_used)] // test helpers

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, UNIX_EPOCH};

use application::error::UseCaseError;
use application::export::{Encoders, ExportFormat};
use application::ports::{
    DatabaseDriver, DbError, DbSession, FileReader, FileStorage, FileStorageError, FileWriter,
    IntrospectScope, Listing, QueryHistoryRepository, RowSink, StoredFile, StreamOutcome,
};
use application::usecases::{
    CancelSignal, ExecuteOptions, ExecuteQuery, ExportData, ExportProgress, ExportResult,
    ExportTarget, Exported, MAX_SCRIPT_BYTES, Scripts,
};
use async_trait::async_trait;
use domain::{
    ConnectionId, ConnectionProfile, DataType, Dialect, DriverKind, QueryResult, ResultColumn,
    Value,
};
use futures::executor::block_on;
use futures::future::poll_fn;
use test_support::{FakeDriver, FixedClock, InMemoryHistory};

/// A storage in memory that, like every real one, never overwrites, and can fail on writes.
#[derive(Clone, Default)]
struct Memory {
    files: Arc<Mutex<BTreeMap<String, Vec<u8>>>>,
    /// Unfinished files that were neither finished nor discarded.
    open: Arc<Mutex<usize>>,
    disk_full: bool,
    /// Cancels this when the first bytes arrive.
    cancel_on_write: Option<CancelSignal>,
}

struct MemoryWriter {
    storage: Memory,
    path: String,
    data: Vec<u8>,
}

impl Drop for MemoryWriter {
    fn drop(&mut self) {
        *self.storage.open.lock().expect("lock") -= 1;
    }
}

#[async_trait]
impl FileWriter for MemoryWriter {
    async fn write(&mut self, data: &[u8]) -> Result<(), FileStorageError> {
        if self.storage.disk_full {
            return Err(FileStorageError::Other("no space left on device".into()));
        }
        if let Some(cancel) = &self.storage.cancel_on_write {
            cancel.cancel();
        }
        self.data.extend_from_slice(data);
        Ok(())
    }
    async fn finish(mut self: Box<Self>) -> Result<String, FileStorageError> {
        let data = std::mem::take(&mut self.data);
        self.storage
            .files
            .lock()
            .expect("lock")
            .insert(self.path.clone(), data);
        Ok(format!("memory://{}", self.path))
    }
    async fn abort(self: Box<Self>) -> Result<(), FileStorageError> {
        Ok(())
    }
}

struct Chunks(std::vec::IntoIter<Vec<u8>>);

#[async_trait]
impl FileReader for Chunks {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, FileStorageError> {
        Ok(self.0.next())
    }
}

#[async_trait]
impl FileStorage for Memory {
    fn kind(&self) -> &'static str {
        "memory"
    }
    fn describe(&self) -> String {
        "memory://".into()
    }
    async fn test(&self) -> Result<(), FileStorageError> {
        Ok(())
    }
    async fn create(&self, path: &str) -> Result<Box<dyn FileWriter>, FileStorageError> {
        if self.files.lock().expect("lock").contains_key(path) {
            return Err(FileStorageError::AlreadyExists(path.into()));
        }
        *self.open.lock().expect("lock") += 1;
        Ok(Box::new(MemoryWriter {
            storage: self.clone(),
            path: path.into(),
            data: Vec::new(),
        }))
    }
    async fn open(&self, path: &str) -> Result<Box<dyn FileReader>, FileStorageError> {
        let data = self.files.lock().expect("lock").get(path).cloned();
        let data = data.ok_or_else(|| FileStorageError::NotFound(path.into()))?;
        let chunks: Vec<Vec<u8>> = data.chunks(3).map(<[u8]>::to_vec).collect();
        Ok(Box::new(Chunks(chunks.into_iter())))
    }
    async fn list(&self, _: &str, _: usize) -> Result<Listing, FileStorageError> {
        Ok(Listing {
            files: self
                .files
                .lock()
                .expect("lock")
                .iter()
                .map(|(path, data)| StoredFile {
                    path: path.clone(),
                    size: data.len() as u64,
                    modified: None,
                })
                .collect(),
            truncated: false,
        })
    }
    async fn delete(&self, path: &str) -> Result<(), FileStorageError> {
        self.files
            .lock()
            .expect("lock")
            .remove(path)
            .map(|_| ())
            .ok_or_else(|| FileStorageError::NotFound(path.into()))
    }
}

impl Memory {
    fn text(&self, path: &str) -> Option<String> {
        self.files
            .lock()
            .expect("lock")
            .get(path)
            .map(|b| String::from_utf8_lossy(b).into_owned())
    }

    fn is_untouched(&self) -> bool {
        self.files.lock().expect("lock").is_empty() && *self.open.lock().expect("lock") == 0
    }
}

fn rows(n: i64) -> QueryResult {
    QueryResult {
        columns: vec![
            ResultColumn {
                name: "id".into(),
                data_type: DataType::new("int"),
            },
            ResultColumn {
                name: "name".into(),
                data_type: DataType::new("text"),
            },
        ],
        rows: (1..=n)
            .map(|i| vec![Value::Int(i), Value::Text(format!("n{i}"))])
            .collect(),
        elapsed: Duration::ZERO,
        ..QueryResult::empty()
    }
}

struct Env {
    driver: FakeDriver,
    session: Box<dyn application::ports::DbSession>,
    execute: ExecuteQuery,
    history: Arc<InMemoryHistory>,
    connection: ConnectionId,
}

fn env(result: QueryResult) -> Env {
    let driver = FakeDriver::new("fake").with_result(result);
    let profile = ConnectionProfile::new("p", DriverKind::new("fake"), "h");
    let session = block_on(driver.connect(&profile, None)).expect("connect");
    let history = Arc::new(InMemoryHistory::default());
    let execute = ExecuteQuery::new(
        history.clone(),
        Arc::new(FixedClock(UNIX_EPOCH)),
        ExecuteOptions::default(),
    );
    Env {
        driver,
        session,
        execute,
        history,
        connection: ConnectionId::new(),
    }
}

const DIALECT: Dialect = Dialect {
    name: "postgres",
    ..Dialect::ANSI
};

#[allow(clippy::too_many_arguments)]
fn export_with(
    e: &Env,
    storage: &Memory,
    sql: &str,
    read_only: bool,
    format: ExportFormat,
    max_rows: Option<u32>,
    cancel: &CancelSignal,
    progress: &mut (dyn FnMut(ExportProgress) + Send),
) -> Result<Exported, UseCaseError> {
    block_on(ExportResult::new(&e.execute).run(
        ExportData::Statement {
            connection: e.connection,
            session: e.session.as_ref(),
            sql,
            read_only,
            confirmed: false,
        },
        ExportTarget {
            storage,
            path: "out",
            format,
            table: "exported_data",
            dialect: &DIALECT,
        },
        max_rows,
        cancel,
        progress,
    ))
}

fn export(
    e: &Env,
    storage: &Memory,
    sql: &str,
    read_only: bool,
    format: ExportFormat,
    max_rows: Option<u32>,
) -> Result<Exported, UseCaseError> {
    export_with(
        e,
        storage,
        sql,
        read_only,
        format,
        max_rows,
        &CancelSignal::default(),
        &mut |_| {},
    )
}

#[test]
fn exports_the_full_result_as_csv_and_json() {
    let e = env(rows(3));
    let csv = Memory::default();
    let done = export(&e, &csv, "select * from t", false, ExportFormat::Csv, None).expect("export");
    assert_eq!((done.rows, done.truncated), (3, false));
    assert_eq!(done.location, "memory://out");
    let text = csv.text("out").expect("file");
    assert_eq!(text, "id,name\r\n1,n1\r\n2,n2\r\n3,n3\r\n");
    assert_eq!(done.bytes, text.len() as u64);

    let json = Memory::default();
    export(
        &e,
        &json,
        "select * from t",
        false,
        ExportFormat::Json,
        None,
    )
    .expect("export");
    assert!(
        json.text("out")
            .expect("file")
            .contains("{\"id\": 2, \"name\": \"n2\"}")
    );
    let history = block_on(e.history.recent(e.connection, 10)).expect("history");
    assert_eq!(history.len(), 2, "an export is a statement that ran");
    assert!(history.iter().all(|h| h.succeeded));
}

#[test]
fn there_is_no_cap_unless_one_is_configured() {
    let e = env(rows(150_000));
    let storage = Memory::default();
    let done = export(&e, &storage, "select 1", false, ExportFormat::Csv, None).expect("export");
    assert_eq!((done.rows, done.truncated), (150_000, false));
    assert_eq!(storage.text("out").expect("file").lines().count(), 150_001);
}

#[test]
fn the_row_cap_is_enforced_and_reported_as_truncation() {
    let e = env(rows(10));
    let out = Memory::default();
    let done = export(
        &e,
        &out,
        "select * from t",
        false,
        ExportFormat::Csv,
        Some(4),
    )
    .expect("export");
    assert_eq!((done.rows, done.truncated), (4, true));
    assert_eq!(
        out.text("out").expect("file").lines().count(),
        5,
        "header plus four rows"
    );
}

#[test]
fn a_cap_of_zero_still_exports_at_least_one_row() {
    let e = env(rows(5));
    let out = Memory::default();
    let done = export(&e, &out, "select 1", false, ExportFormat::Csv, Some(0)).expect("export");
    assert_eq!(done.rows, 1);
}

#[test]
fn exports_respect_read_only_mode() {
    let e = env(rows(2));
    let out = Memory::default();
    let err = export(
        &e,
        &out,
        "DELETE FROM t RETURNING *",
        true,
        ExportFormat::Csv,
        None,
    )
    .err();
    assert!(matches!(err, Some(UseCaseError::Blocked(_))), "{err:?}");
    assert!(
        e.driver.executed().is_empty(),
        "nothing reached the database"
    );
    assert!(out.is_untouched(), "nothing was written");
    // A plain read still exports in read-only mode.
    export(&e, &out, "select * from t", true, ExportFormat::Csv, None).expect("read is fine");
}

#[test]
fn statements_without_a_result_set_have_nothing_to_export() {
    let e = env(QueryResult {
        rows_affected: Some(3),
        ..QueryResult::empty()
    });
    let out = Memory::default();
    let err = export(&e, &out, "select 1", false, ExportFormat::Csv, None).err();
    assert!(matches!(&err, Some(UseCaseError::Blocked(m)) if m.contains("no rows")));
    assert!(out.is_untouched());
}

#[test]
fn an_empty_result_is_a_file_with_the_columns() {
    let e = env(rows(0));
    let out = Memory::default();
    let done = export(&e, &out, "select 1", false, ExportFormat::Csv, None).expect("export");
    assert_eq!(done.rows, 0);
    assert_eq!(out.text("out").expect("file"), "id,name\r\n");
}

#[test]
fn write_failures_are_reported_and_leave_no_file() {
    let e = env(rows(2));
    let out = Memory {
        disk_full: true,
        ..Memory::default()
    };
    let err = export(&e, &out, "select 1", false, ExportFormat::Csv, None).err();
    assert!(
        matches!(&err, Some(UseCaseError::Files(f)) if f.to_string().contains("no space left")),
        "{err:?}"
    );
    assert!(out.is_untouched());
}

#[test]
fn an_existing_file_is_refused_before_the_statement_runs() {
    let e = env(rows(2));
    let out = Memory::default();
    out.files
        .lock()
        .expect("lock")
        .insert("out".into(), b"keep".to_vec());
    let err = export(&e, &out, "select 1", false, ExportFormat::Csv, None).err();
    assert!(matches!(
        err,
        Some(UseCaseError::Files(FileStorageError::AlreadyExists(_)))
    ));
    assert!(e.driver.executed().is_empty());
    assert_eq!(out.text("out").as_deref(), Some("keep"));
}

#[test]
fn a_cancelled_export_leaves_no_file() {
    let e = env(rows(100_000));
    let cancel = CancelSignal::default();
    let out = Memory {
        cancel_on_write: Some(cancel.clone()),
        ..Memory::default()
    };
    let mut reports = Vec::new();
    let err = export_with(
        &e,
        &out,
        "select 1",
        false,
        ExportFormat::Csv,
        None,
        &cancel,
        &mut |p| reports.push(p),
    )
    .err();
    assert_eq!(err, Some(UseCaseError::Cancelled));
    assert!(out.is_untouched());
    assert!(reports.len() <= 1, "{reports:?}");
    let history = block_on(e.history.recent(e.connection, 10)).expect("history");
    assert!(history.iter().all(|h| !h.succeeded), "it did not succeed");

    // Cancelled before it starts: nothing runs.
    let before = e.driver.executed().len();
    let out = Memory::default();
    let err = export_with(
        &e,
        &out,
        "select 1",
        false,
        ExportFormat::Csv,
        None,
        &cancel,
        &mut |_| {},
    )
    .err();
    assert_eq!(err, Some(UseCaseError::Cancelled));
    assert_eq!(e.driver.executed().len(), before);
}

#[test]
fn progress_is_reported_while_rows_arrive_but_not_for_every_batch() {
    let e = env(rows(50_000));
    let out = Memory::default();
    let mut reports = Vec::new();
    export_with(
        &e,
        &out,
        "select 1",
        false,
        ExportFormat::Csv,
        None,
        &CancelSignal::default(),
        &mut |p| reports.push(p),
    )
    .expect("export");
    assert_eq!(reports.first().map(|p| p.rows), Some(1000));
    assert!(reports.len() < 10, "throttled: {}", reports.len());
}

#[test]
fn chosen_rows_are_written_without_a_database() {
    let e = env(rows(0));
    let out = Memory::default();
    let chosen = rows(2);
    let done = block_on(
        ExportResult::new(&e.execute)
            .with_encoders(Encoders::new())
            .run(
                ExportData::Rows(&chosen),
                ExportTarget {
                    storage: &out,
                    path: "out",
                    format: ExportFormat::Sql,
                    table: "people",
                    dialect: &DIALECT,
                },
                Some(1),
                &CancelSignal::default(),
                &mut |_| {},
            ),
    )
    .expect("export");
    assert_eq!(done.rows, 2, "the cap is for statements");
    assert!(
        out.text("out")
            .expect("file")
            .starts_with("INSERT INTO \"people\"")
    );
    assert!(e.driver.executed().is_empty());
}

#[test]
fn scripts_are_saved_listed_opened_and_deleted() {
    let storage = Memory::default();
    let at = block_on(Scripts.save(&storage, "reports", "daily", "select 1;\n")).expect("save");
    assert_eq!(at, "memory://reports/daily.sql");
    assert!(matches!(
        block_on(Scripts.save(&storage, "reports", "daily", "select 2")),
        Err(UseCaseError::Files(FileStorageError::AlreadyExists(_)))
    ));
    assert!(matches!(
        block_on(Scripts.save(&storage, "", "empty", "  \n")),
        Err(UseCaseError::Blocked(_))
    ));
    storage
        .files
        .lock()
        .expect("lock")
        .insert("data.csv".into(), b"x".to_vec());

    let listed = block_on(Scripts.list(&storage)).expect("list");
    let paths: Vec<_> = listed.files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, ["reports/daily.sql"]);

    let text = block_on(Scripts.open(&storage, "reports/daily.sql")).expect("open");
    assert_eq!(text, "select 1;\n");
    assert!(block_on(Scripts.open(&storage, "data.csv")).is_err());
    assert!(block_on(Scripts.delete(&storage, "data.csv")).is_err());
    block_on(Scripts.delete(&storage, "reports/daily.sql")).expect("delete");
    assert!(storage.text("reports/daily.sql").is_none());
    assert!(storage.text("data.csv").is_some());
}

#[test]
fn a_script_that_is_too_large_or_not_text_is_refused_with_the_reason() {
    let storage = Memory::default();
    {
        let mut files = storage.files.lock().expect("lock");
        files.insert("huge.sql".into(), vec![b'-'; MAX_SCRIPT_BYTES + 1]);
        files.insert("full.sql".into(), vec![b'-'; MAX_SCRIPT_BYTES]);
        files.insert("binary.sql".into(), vec![0xff, 0xfe, 0x00]);
        files.insert("bom.sql".into(), "\u{feff}select 1".as_bytes().to_vec());
    }
    let open = |p: &str| block_on(Scripts.open(&storage, p));
    assert!(matches!(open("huge.sql"), Err(UseCaseError::Blocked(m)) if m.contains("1024 KiB")));
    assert_eq!(open("full.sql").expect("open").len(), MAX_SCRIPT_BYTES);
    assert!(matches!(open("binary.sql"), Err(UseCaseError::Blocked(m)) if m.contains("UTF-8")));
    assert_eq!(open("bom.sql").expect("open"), "select 1");
    let long = "x".repeat(MAX_SCRIPT_BYTES + 1);
    assert!(block_on(Scripts.save(&storage, "", "long", &long)).is_err());
}

/// Exporting runs the statement again, so one that writes would change data twice.
#[test]
fn a_statement_that_writes_is_never_run_again_even_on_a_writable_connection() {
    let e = env(rows(2));
    let out = Memory::default();
    for sql in [
        "DELETE FROM t RETURNING *",
        "INSERT INTO t (a) VALUES (1) RETURNING *",
        "UPDATE t SET a = a + 1 RETURNING a",
        "WITH gone AS (DELETE FROM t RETURNING *) SELECT * FROM gone",
        "SELECT * INTO copy FROM t",
        "EXPLAIN ANALYZE DELETE FROM t",
        "SELECT 1; DELETE FROM t",
        "DROP TABLE t",
    ] {
        for confirmed in [false, true] {
            let err = export_confirmed(&e, &out, sql, confirmed).err();
            assert!(
                matches!(&err, Some(UseCaseError::Blocked(m)) if m.contains("rows on screen")),
                "{sql}: {err:?}"
            );
        }
    }
    assert!(e.driver.executed().is_empty(), "nothing was executed");
    assert!(out.is_untouched());
}

#[test]
fn a_statement_that_cannot_be_understood_runs_again_only_when_confirmed() {
    let e = env(rows(2));
    let out = Memory::default();
    let sql = "SELECT * FROM t SOMETHING UNHEARD OF (";
    let err = export_confirmed(&e, &out, sql, false).err();
    assert!(
        matches!(&err, Some(UseCaseError::Blocked(m)) if m.contains("executes it again")),
        "{err:?}"
    );
    assert!(e.driver.executed().is_empty());
    assert!(out.is_untouched());

    export_confirmed(&e, &out, sql, true).expect("confirmed");
    assert_eq!(e.driver.executed(), [sql]);
}

#[test]
fn a_table_export_needs_no_confirmation_whatever_the_names_look_like() {
    let e = env(rows(2));
    let out = Memory::default();
    block_on(ExportResult::new(&e.execute).run(
        ExportData::Table {
            connection: e.connection,
            session: e.session.as_ref(),
            schema: "we\"ird",
            table: "DELETE FROM x; --",
            read_only: true,
        },
        ExportTarget {
            storage: &out,
            path: "out",
            format: ExportFormat::Csv,
            table: "t",
            dialect: &DIALECT,
        },
        None,
        &CancelSignal::default(),
        &mut |_| {},
    ))
    .expect("export");
    assert_eq!(
        e.driver.executed(),
        ["SELECT * FROM \"we\"\"ird\".\"DELETE FROM x; --\""]
    );
}

fn export_confirmed(
    e: &Env,
    storage: &Memory,
    sql: &str,
    confirmed: bool,
) -> Result<Exported, UseCaseError> {
    block_on(ExportResult::new(&e.execute).run(
        ExportData::Statement {
            connection: e.connection,
            session: e.session.as_ref(),
            sql,
            read_only: false,
            confirmed,
        },
        ExportTarget {
            storage,
            path: "out",
            format: ExportFormat::Csv,
            table: "t",
            dialect: &DIALECT,
        },
        None,
        &CancelSignal::default(),
        &mut |_| {},
    ))
}

/// Like PostgreSQL and MySQL: cancelling takes the control connection, which a stream also
/// takes (to stop its own statement) once its sink breaks off.
#[derive(Default)]
struct SharedControl(futures::lock::Mutex<()>);

#[async_trait]
impl DbSession for SharedControl {
    async fn list_databases(&self) -> Result<domain::DatabaseList, DbError> {
        Ok(domain::DatabaseList::default())
    }
    async fn introspect(&self, _: IntrospectScope) -> Result<domain::SchemaTree, DbError> {
        Ok(domain::SchemaTree::default())
    }
    async fn execute(&self, _: domain::QueryRequest) -> Result<QueryResult, DbError> {
        Ok(QueryResult::empty())
    }
    async fn stream(
        &self,
        _: domain::QueryRequest,
        sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        let data = rows(1);
        if sink.columns(data.columns).await.is_continue() {
            let _ = sink.rows(data.rows).await;
        }
        let _control = self.0.lock().await;
        // The statement that stops the server takes a moment.
        let mut waited = false;
        poll_fn(|cx| {
            if std::mem::replace(&mut waited, true) {
                Poll::Ready(())
            } else {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        })
        .await;
        Ok(StreamOutcome::default())
    }
    async fn cancel(&self) -> Result<(), DbError> {
        let _control = self.0.lock().await;
        Ok(())
    }
    async fn close(self: Box<Self>) {}
}

#[test]
fn cancelling_does_not_deadlock_with_a_stream_that_is_stopping_its_own_statement() {
    let e = env(rows(0));
    let cancel = CancelSignal::default();
    // The sink breaks off because of the cancel before the cancel has been passed on.
    let out = Memory::default();
    let session = SharedControl::default();
    let export = ExportResult::new(&e.execute);
    let mut progress = |_| cancel.cancel();
    let mut running = pin!(export.run(
        ExportData::Statement {
            connection: e.connection,
            session: &session,
            sql: "select 1",
            read_only: true,
            confirmed: false,
        },
        ExportTarget {
            storage: &out,
            path: "out",
            format: ExportFormat::Csv,
            table: "t",
            dialect: &DIALECT,
        },
        None,
        &cancel,
        &mut progress,
    ));
    let mut cx = Context::from_waker(futures::task::noop_waker_ref());
    let ended = (0..1000).find_map(|_| match running.as_mut().poll(&mut cx) {
        Poll::Ready(result) => Some(result),
        Poll::Pending => None,
    });
    assert_eq!(
        ended.expect("the export is stuck").err(),
        Some(UseCaseError::Cancelled)
    );
}
