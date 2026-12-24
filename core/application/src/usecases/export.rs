//! Exporting to a storage: the statement of a tab, a whole table, or rows already on screen.
//!
//! Rows are streamed from the database through an incremental encoder into the storage, so an
//! export of any size needs a bounded amount of memory. A statement goes through the same
//! read-only guard as any execution. An export that fails or is cancelled leaves no file.
//!
//! Exporting a query runs it again, so only a plain read is run: anything that writes is refused
//! (it would change data twice), and a statement that cannot be understood needs the user's
//! confirmation. See [`rerun_of`].

use std::future::Future;
use std::io;
use std::ops::ControlFlow;
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::task::Poll;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use domain::{ConnectionId, Dialect, QueryRequest, QueryResult, ResultColumn, Value};
use futures::future::{Either, poll_fn, select};
use futures::task::AtomicWaker;

use crate::error::UseCaseError;
use crate::export::{Encoders, ExportFormat, RowEncoder, SqlOptions, encoder};
use crate::llm::SqlSafetyGuard;
use crate::ports::{BATCH_ROWS, DbSession, FileStorage, FileStorageError, FileWriter, RowSink};
use crate::usecases::ExecuteQuery;

/// Encoded bytes are handed to the storage once there are this many.
const WRITE_AT: usize = 256 * 1024;
/// Progress is reported at most this often.
pub const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);

/// Asks a running export to stop. Clones share the request.
#[derive(Debug, Clone, Default)]
pub struct CancelSignal(Arc<Signal>);

#[async_trait::async_trait]
impl crate::ports::Cancellation for CancelSignal {
    fn is_cancelled(&self) -> bool {
        CancelSignal::is_cancelled(self)
    }

    async fn cancelled(&self) {
        CancelSignal::cancelled(self).await;
    }
}

#[derive(Debug, Default)]
struct Signal {
    requests: AtomicU32,
    waker: AtomicWaker,
}

impl CancelSignal {
    /// May be called again if the export does not stop: the database is asked again too.
    pub fn cancel(&self) {
        self.0.requests.fetch_add(1, Ordering::SeqCst);
        self.0.waker.wake();
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.requests.load(Ordering::SeqCst) > 0
    }

    /// Resolves with the number of requests once there are more than `seen`. One waiter only.
    fn requested(&self, seen: u32) -> impl Future<Output = u32> {
        poll_fn(move |cx| {
            self.0.waker.register(cx.waker());
            let now = self.0.requests.load(Ordering::SeqCst);
            if now > seen {
                Poll::Ready(now)
            } else {
                Poll::Pending
            }
        })
    }

    /// Resolves once cancelling was asked for.
    pub async fn cancelled(&self) {
        self.requested(0).await;
    }
}

/// How far an export has come.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExportProgress {
    pub rows: u64,
    /// Bytes of the file written so far.
    pub bytes: u64,
}

/// A finished export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exported {
    /// Where the file ended up, for display.
    pub location: String,
    pub rows: u64,
    pub bytes: u64,
    /// More rows existed than the row cap allowed.
    pub truncated: bool,
}

/// Whether an export may run a statement again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Rerun {
    /// A plain read.
    #[default]
    Allowed,
    /// It does more than read: never. The text says why and what to do instead.
    Refused(String),
    /// It could not be understood: only after the user confirmed that it is executed again.
    NeedsConfirmation(String),
}

/// What an export of this statement's result may do.
pub fn rerun_of(sql: &str, dialect: &Dialect) -> Rerun {
    let report = SqlSafetyGuard.classify(sql, dialect);
    if report.is_read_only() {
        Rerun::Allowed
    } else if report.parse_error.is_some() {
        Rerun::NeedsConfirmation(
            "Fathom cannot tell what this statement does. Exporting it executes it again; \
             confirm that, or export the rows on screen instead."
                .into(),
        )
    } else {
        let kind = report.overall().map_or("empty", |k| k.label());
        Rerun::Refused(format!(
            "This statement does more than read (`{kind}`): exporting it would execute it a \
             second time. Export the rows on screen instead."
        ))
    }
}

/// Where the rows come from.
pub enum ExportData<'a> {
    /// Run this statement and stream its result.
    Statement {
        connection: ConnectionId,
        /// A session of the export's own: it is busy until the export ends.
        session: &'a dyn DbSession,
        sql: &'a str,
        read_only: bool,
        /// The user confirmed that the statement is executed again. Only matters for one that
        /// cannot be understood; a write is refused all the same.
        confirmed: bool,
    },
    /// Every row of a table or view.
    Table {
        connection: ConnectionId,
        /// As for a statement.
        session: &'a dyn DbSession,
        schema: &'a str,
        table: &'a str,
        read_only: bool,
    },
    /// Exactly these rows (on screen, or the user's selection).
    Rows(&'a QueryResult),
}

/// Where the file goes and what it looks like.
pub struct ExportTarget<'a> {
    pub storage: &'a dyn FileStorage,
    /// From [`export_key`].
    pub path: &'a str,
    pub format: ExportFormat,
    /// The table name of the SQL format's `INSERT` statements.
    pub table: &'a str,
    pub dialect: &'a Dialect,
}

/// `SELECT * FROM <table>` with the names quoted for the database.
pub fn table_statement(dialect: &Dialect, schema: &str, table: &str) -> String {
    let table = dialect.quote_identifier(table);
    if schema.is_empty() {
        format!("SELECT * FROM {table}")
    } else {
        format!("SELECT * FROM {}.{table}", dialect.quote_identifier(schema))
    }
}

/// Encodes what a stream delivers and writes it out.
struct Sink<'a> {
    writer: Box<dyn FileWriter>,
    encoder: Option<Box<dyn RowEncoder>>,
    buffer: Vec<u8>,
    done: ExportProgress,
    /// Why the sink broke off.
    error: Option<UseCaseError>,
    format: ExportFormat,
    sql: SqlOptions<'a>,
    encoders: &'a Encoders,
    cancel: &'a CancelSignal,
    report: &'a mut (dyn FnMut(ExportProgress) + Send),
    reported: Option<Instant>,
}

fn io_error(e: io::Error) -> UseCaseError {
    UseCaseError::Io(e.to_string())
}

impl Sink<'_> {
    async fn flush(&mut self, at_least: usize) -> Result<(), UseCaseError> {
        if self.buffer.len() >= at_least.max(1) {
            self.writer.write(&self.buffer).await?;
            self.done.bytes += self.buffer.len() as u64;
            self.buffer.clear();
        }
        Ok(())
    }

    async fn start(&mut self, columns: &[ResultColumn]) -> Result<(), UseCaseError> {
        if columns.is_empty() {
            return Err(UseCaseError::Blocked(
                "This statement returns no rows to export.".into(),
            ));
        }
        self.encoder = Some(
            encoder(
                self.format,
                columns,
                &self.sql,
                self.encoders,
                &mut self.buffer,
            )
            .map_err(io_error)?,
        );
        self.flush(WRITE_AT).await
    }

    async fn append(&mut self, rows: &[Vec<Value>]) -> Result<(), UseCaseError> {
        let Some(encoder) = self.encoder.as_mut() else {
            return Err(UseCaseError::Io("rows arrived without columns".into()));
        };
        encoder.rows(rows, &mut self.buffer).map_err(io_error)?;
        self.done.rows += rows.len() as u64;
        self.flush(WRITE_AT).await?;
        if self
            .reported
            .is_none_or(|at| at.elapsed() >= PROGRESS_INTERVAL)
        {
            self.reported = Some(Instant::now());
            (self.report)(self.done);
        }
        Ok(())
    }

    fn flow(&mut self, result: Result<(), UseCaseError>) -> ControlFlow<()> {
        match result {
            Ok(()) if !self.cancel.is_cancelled() => ControlFlow::Continue(()),
            Ok(()) => ControlFlow::Break(()),
            Err(e) => {
                self.error = Some(e);
                ControlFlow::Break(())
            }
        }
    }

    /// Ends the file and makes it visible.
    async fn complete(mut self, truncated: bool) -> Result<Exported, UseCaseError> {
        let ended = match self.encoder.as_mut() {
            Some(encoder) => encoder.finish(&mut self.buffer).map_err(io_error),
            None => Err(UseCaseError::Blocked(
                "This statement returns no rows to export.".into(),
            )),
        };
        let written = match ended {
            Ok(()) => self.flush(1).await,
            Err(e) => Err(e),
        };
        if let Err(e) = written {
            return Err(self.discard(e).await);
        }
        if self.cancel.is_cancelled() {
            return Err(self.discard(UseCaseError::Cancelled).await);
        }
        let location = self.writer.finish().await?;
        Ok(Exported {
            location,
            rows: self.done.rows,
            bytes: self.done.bytes,
            truncated,
        })
    }

    /// Removes the unfinished file and returns why.
    async fn discard(self, why: UseCaseError) -> UseCaseError {
        match self.writer.abort().await {
            Ok(()) => why,
            Err(e) => UseCaseError::Files(FileStorageError::Other(format!(
                "{why} (and the unfinished file could not be removed: {e})"
            ))),
        }
    }
}

#[async_trait]
impl RowSink for Sink<'_> {
    async fn columns(&mut self, columns: Vec<ResultColumn>) -> ControlFlow<()> {
        let result = self.start(&columns).await;
        self.flow(result)
    }

    async fn rows(&mut self, rows: Vec<Vec<Value>>) -> ControlFlow<()> {
        let result = self.append(&rows).await;
        self.flow(result)
    }
}

pub struct ExportResult<'a> {
    execute: &'a ExecuteQuery,
    encoders: Encoders,
}

impl<'a> ExportResult<'a> {
    pub fn new(execute: &'a ExecuteQuery) -> Self {
        Self {
            execute,
            encoders: Encoders::new(),
        }
    }

    /// The binary encoders `run` may use (Parquet).
    pub fn with_encoders(mut self, encoders: Encoders) -> Self {
        self.encoders = encoders;
        self
    }

    /// Writes the data to a new file. `max_rows` caps a statement's rows (`None`: no cap);
    /// `progress` is called while rows arrive, at most every [`PROGRESS_INTERVAL`].
    pub async fn run(
        &self,
        data: ExportData<'_>,
        target: ExportTarget<'_>,
        max_rows: Option<u32>,
        cancel: &CancelSignal,
        progress: &mut (dyn FnMut(ExportProgress) + Send),
    ) -> Result<Exported, UseCaseError> {
        let dialect = target.dialect;
        let generated;
        let data = match data {
            // Our own `SELECT *`, which needs no confirmation whatever the names look like.
            ExportData::Table {
                connection,
                session,
                schema,
                table,
                read_only,
            } => {
                generated = table_statement(dialect, schema, table);
                ExportData::Statement {
                    connection,
                    session,
                    sql: &generated,
                    read_only,
                    confirmed: true,
                }
            }
            other => other,
        };
        // Refused before anything is created or sent.
        if let ExportData::Statement {
            sql,
            read_only,
            confirmed,
            ..
        } = data
        {
            self.execute.check(sql, dialect, read_only)?;
            match rerun_of(sql, dialect) {
                Rerun::Allowed => {}
                Rerun::NeedsConfirmation(_) if confirmed => {}
                Rerun::Refused(why) | Rerun::NeedsConfirmation(why) => {
                    return Err(UseCaseError::Blocked(why));
                }
            }
        }
        if cancel.is_cancelled() {
            return Err(UseCaseError::Cancelled);
        }
        let mut sink = Sink {
            writer: target.storage.create(target.path).await?,
            encoder: None,
            buffer: Vec::new(),
            done: ExportProgress::default(),
            error: None,
            format: target.format,
            sql: SqlOptions {
                table: target.table,
                dialect,
            },
            encoders: &self.encoders,
            cancel,
            report: progress,
            reported: None,
        };

        let truncated = match data {
            ExportData::Rows(result) => {
                let mut flow = sink.columns(result.columns.clone()).await;
                for rows in result.rows.chunks(BATCH_ROWS) {
                    if flow.is_break() {
                        break;
                    }
                    let appended = sink.append(rows).await;
                    flow = sink.flow(appended);
                }
                Ok(false)
            }
            ExportData::Statement {
                connection,
                session,
                sql,
                ..
            } => {
                let mut req = QueryRequest::sql(sql);
                req.row_limit = max_rows.map(|n| n.max(1));
                let started = Instant::now();
                let outcome = {
                    let mut running = session.stream(req, &mut sink);
                    let mut seen = 0;
                    loop {
                        let asked = pin!(cancel.requested(seen));
                        match select(running.as_mut(), asked).await {
                            Either::Left((outcome, _)) => break outcome,
                            Either::Right((requests, _)) => seen = requests,
                        }
                        // The stream is driven on while the cancel is under way: a driver may
                        // be holding what `cancel` needs (to stop its own statement).
                        let mut cancelling = session.cancel();
                        if let Either::Left((outcome, _)) =
                            select(running.as_mut(), cancelling.as_mut()).await
                        {
                            // Finished first: a cancel left half-sent could hit the next one.
                            let _ = cancelling.await;
                            break outcome;
                        }
                    }
                };
                // A cancelled or refused export is not a statement that succeeded.
                let succeeded = outcome.is_ok() && sink.error.is_none() && !cancel.is_cancelled();
                self.execute
                    .record(connection, sql.to_owned(), started, succeeded)
                    .await;
                outcome.map(|o| o.truncated)
            }
            // Turned into a statement above.
            ExportData::Table { .. } => Err(crate::ports::DbError::Unsupported(
                "a table export without its statement".into(),
            )),
        };

        if cancel.is_cancelled() {
            return Err(sink.discard(UseCaseError::Cancelled).await);
        }
        if let Some(e) = sink.error.take() {
            return Err(sink.discard(e).await);
        }
        match truncated {
            Ok(truncated) => sink.complete(truncated).await,
            Err(e) => Err(sink.discard(e.into()).await),
        }
    }
}

/// Builds the `/`-separated path of an export inside a destination: `folder/name.ext`.
///
/// An empty name means `fathom-export`; a missing extension is added. Folders and names that try
/// to leave the destination (`..`, absolute paths, NUL) are refused here, and again by every
/// destination.
pub fn export_key(
    folder: &str,
    name: &str,
    format: ExportFormat,
) -> Result<String, FileStorageError> {
    let file = |name: &str| {
        if name
            .rsplit_once('.')
            .is_some_and(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        {
            name.to_owned()
        } else {
            format!("{name}.{}", format.extension())
        }
    };
    file_path(folder, name, "fathom-export", file)
}

/// `folder/file(name)`, refusing anything that could leave the destination.
pub(crate) fn file_path(
    folder: &str,
    name: &str,
    unnamed: &str,
    file: impl FnOnce(&str) -> String,
) -> Result<String, FileStorageError> {
    let invalid = |m: &str| Err(FileStorageError::Invalid(m.to_owned()));
    let normalise = |s: &str| s.trim().replace('\\', "/");
    let (folder, name) = (normalise(folder), normalise(name));
    if folder.contains('\0') || name.contains('\0') {
        return invalid("The path contains an invalid character.");
    }
    if name.contains('/') {
        return invalid("Enter a file name only; use the folder field for folders.");
    }
    if name == ".." || name == "." {
        return invalid("Enter a file name.");
    }
    if folder.starts_with('/') {
        return invalid("Use a folder path relative to the destination (no leading `/`).");
    }
    let mut segments = Vec::new();
    for segment in folder.split('/').filter(|s| !s.is_empty() && *s != ".") {
        if segment == ".." {
            return invalid("The folder path cannot contain `..`.");
        }
        segments.push(segment.to_owned());
    }
    segments.push(file(if name.is_empty() { unnamed } else { &name }));
    Ok(segments.join("/"))
}

#[cfg(test)]
mod key_tests {
    use super::*;

    fn key(folder: &str, name: &str) -> Result<String, FileStorageError> {
        export_key(folder, name, ExportFormat::Csv)
    }

    #[test]
    fn folder_and_name_are_joined_with_an_extension() {
        assert_eq!(
            key("exports/2026-11-27/", "customers").unwrap(),
            "exports/2026-11-27/customers.csv"
        );
        assert_eq!(key("", "customers.csv").unwrap(), "customers.csv");
        assert_eq!(key("a//b/./c", "x").unwrap(), "a/b/c/x.csv");
    }

    #[test]
    fn empty_name_gets_a_default_and_dotfiles_still_get_an_extension() {
        assert_eq!(key("", "  ").unwrap(), "fathom-export.csv");
        assert_eq!(key("", ".hidden").unwrap(), ".hidden.csv");
        assert_eq!(export_key("", "d", ExportFormat::Sql).unwrap(), "d.sql");
    }

    #[test]
    fn an_existing_extension_is_kept() {
        assert_eq!(key("", "data.txt").unwrap(), "data.txt");
    }

    #[test]
    fn windows_separators_are_normalised() {
        assert_eq!(key("a\\b", "x").unwrap(), "a/b/x.csv");
    }

    #[test]
    fn paths_that_leave_the_destination_are_refused() {
        for (folder, name) in [
            ("../x", "f"),
            ("a/../../x", "f"),
            ("/etc", "f"),
            ("", "../f"),
            ("", "a/b"),
            ("", ".."),
            ("a\0b", "f"),
            ("", "f\0"),
        ] {
            assert!(key(folder, name).is_err(), "{folder:?} {name:?}");
        }
    }

    #[test]
    fn table_names_are_quoted_for_the_dialect() {
        let mysql = Dialect {
            identifier_quote: '`',
            ..Dialect::ANSI
        };
        assert_eq!(
            table_statement(&mysql, "shop", "od`d; DROP TABLE x"),
            "SELECT * FROM `shop`.`od``d; DROP TABLE x`"
        );
        assert_eq!(
            table_statement(&Dialect::ANSI, "", "Order Items"),
            "SELECT * FROM \"Order Items\""
        );
    }
}
