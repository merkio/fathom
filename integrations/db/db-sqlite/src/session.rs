use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use async_trait::async_trait;
use domain::{
    ApplyOutcome, DataType, DatabaseInfo, DatabaseList, QueryLanguage, QueryRequest, QueryResult,
    ResultColumn, SchemaTree, TableChanges, Value,
};
use ports::{Batcher, DbError, DbSession, IntrospectScope, Push, RowSink, StreamOutcome};
use rusqlite::{Connection, InterruptHandle};
use sql_tools::changes::{self, BuildOptions, ParamStyle, StatementPlan};
use tokio::sync::{mpsc, oneshot};

use crate::introspect;
use crate::values::map_value;

/// One connection. SQLite calls are blocking, so they run on the blocking thread pool; the
/// interrupt handle lets `cancel` and timeouts stop a statement from another thread.
pub(crate) struct SqliteSession {
    conn: Arc<Mutex<Connection>>,
    interrupt: InterruptHandle,
    /// The user asked to cancel; a stream checks it between batches.
    cancel_requested: Arc<AtomicBool>,
}

fn lock(conn: &Mutex<Connection>) -> MutexGuard<'_, Connection> {
    conn.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Maps a SQLite error; an interrupt means the statement was cancelled.
fn map_error(e: rusqlite::Error) -> DbError {
    if let rusqlite::Error::SqliteFailure(failure, _) = &e
        && failure.code == rusqlite::ErrorCode::OperationInterrupted
    {
        return DbError::Cancelled;
    }
    DbError::Query(e.to_string())
}

impl SqliteSession {
    pub(crate) fn new(conn: Connection) -> Self {
        let interrupt = conn.get_interrupt_handle();
        Self {
            conn: Arc::new(Mutex::new(conn)),
            interrupt,
            cancel_requested: Arc::default(),
        }
    }
}

fn run(conn: &Connection, text: &str, limit: Option<usize>) -> Result<QueryResult, DbError> {
    let started = Instant::now();
    let mut stmt = conn.prepare(text).map_err(map_error)?;
    let columns: Vec<ResultColumn> = stmt
        .columns()
        .map(|c| ResultColumn {
            name: c.name().to_owned(),
            data_type: DataType::new(c.decl_type().map_or("any".to_owned(), str::to_lowercase)),
        })
        .collect();

    if columns.is_empty() {
        let affected = stmt.execute([]).map_err(map_error)?;
        return Ok(QueryResult {
            rows_affected: Some(affected as u64),
            elapsed: started.elapsed(),
            ..QueryResult::empty()
        });
    }

    let width = columns.len();
    let mut rows_iter = stmt.query([]).map_err(map_error)?;
    let mut rows: Vec<Vec<Value>> = Vec::new();
    let mut truncated = false;
    while let Some(row) = rows_iter.next().map_err(map_error)? {
        if limit.is_some_and(|l| rows.len() >= l) {
            truncated = true;
            break;
        }
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            cells.push(map_value(row.get_ref(i).map_err(map_error)?));
        }
        rows.push(cells);
    }
    Ok(QueryResult {
        columns,
        rows,
        rows_affected: None,
        elapsed: started.elapsed(),
        truncated,
    })
}

/// Runs the batch inside the user's open transaction, behind a savepoint: a failure undoes the
/// batch and nothing else, and nothing is committed.
fn apply_in_transaction(conn: &Connection, plans: &[StatementPlan]) -> Result<u64, DbError> {
    conn.execute_batch("SAVEPOINT fathom_apply")
        .map_err(map_error)?;
    let outcome = run_plans(conn, plans);
    match outcome {
        Ok(affected) => {
            conn.execute_batch("RELEASE fathom_apply")
                .map_err(map_error)?;
            Ok(affected)
        }
        // Some failures (a trigger's `RAISE(ROLLBACK)`, a full disk, an interrupt) make
        // SQLite end the whole transaction itself.
        Err(why) if conn.is_autocommit() => Err(DbError::Query(format!(
            "{why}. The database rolled back your whole open transaction, including what you \
             did before applying"
        ))),
        Err(why) => {
            conn.execute_batch("ROLLBACK TO fathom_apply; RELEASE fathom_apply")
                .map_err(|e| {
                    DbError::Query(format!(
                        "{why}. The changes could not be undone ({e}), so roll back your \
                         transaction"
                    ))
                })?;
            Err(why)
        }
    }
}

/// Runs the statements of a batch of row edits and counts the rows. The caller decides what
/// makes the batch all or nothing.
fn run_plans(conn: &Connection, plans: &[StatementPlan]) -> Result<u64, DbError> {
    let mut affected = 0u64;
    for plan in plans {
        let params: Vec<rusqlite::types::Value> = plan
            .params
            .iter()
            .map(|v| match v {
                Value::Int(i) => Ok(rusqlite::types::Value::Integer(*i)),
                Value::Float(f) => Ok(rusqlite::types::Value::Real(*f)),
                Value::Bool(b) => Ok(rusqlite::types::Value::Integer(i64::from(*b))),
                Value::Text(t) | Value::Decimal(t) | Value::Temporal(t) | Value::Json(t) => {
                    Ok(rusqlite::types::Value::Text(t.clone()))
                }
                Value::Bytes(_) | Value::Null => {
                    Err(DbError::Query("internal: unsupported parameter".into()))
                }
            })
            .collect::<Result<_, _>>()?;
        let n = conn
            .execute(&plan.sql, rusqlite::params_from_iter(params))
            .map_err(map_error)?;
        if plan.one_row && n != 1 {
            return Err(DbError::Query(format!(
                "a change touched {n} rows instead of 1 (the data changed?); nothing was applied"
            )));
        }
        affected += n as u64;
    }
    Ok(affected)
}

/// What the blocking thread sends while streaming.
enum Step {
    Columns(Vec<ResultColumn>),
    /// The statement returns no result set; it runs only if the answer is `true`.
    NoResultSet(oneshot::Sender<bool>),
    Rows(Vec<Vec<Value>>),
}

/// Reads the statement's rows and sends them in batches. The channel is bounded, so SQLite is
/// only stepped as fast as the sink takes the rows.
fn produce(
    conn: &Connection,
    text: &str,
    limit: Option<u32>,
    cancelled: &AtomicBool,
    out: &mpsc::Sender<Step>,
) -> Result<bool, DbError> {
    let mut stmt = conn.prepare(text).map_err(map_error)?;
    let columns: Vec<ResultColumn> = stmt
        .columns()
        .map(|c| ResultColumn {
            name: c.name().to_owned(),
            data_type: DataType::new(c.decl_type().map_or("any".to_owned(), str::to_lowercase)),
        })
        .collect();
    if columns.is_empty() {
        let (answer, run_it) = oneshot::channel();
        if out.blocking_send(Step::NoResultSet(answer)).is_ok()
            && run_it.blocking_recv() == Ok(true)
        {
            stmt.execute([]).map_err(map_error)?;
        }
        return Ok(false);
    }
    let width = columns.len();
    if out.blocking_send(Step::Columns(columns)).is_err() {
        return Ok(false);
    }
    let mut batcher = Batcher::new(limit);
    let mut truncated = false;
    let mut rows = stmt.query([]).map_err(map_error)?;
    while let Some(row) = rows.next().map_err(map_error)? {
        let mut cells = Vec::with_capacity(width);
        for i in 0..width {
            cells.push(map_value(row.get_ref(i).map_err(map_error)?));
        }
        match batcher.push(cells) {
            Push::More => {}
            Push::Full(batch) => {
                if cancelled.load(Ordering::SeqCst) {
                    return Err(DbError::Cancelled);
                }
                if out.blocking_send(Step::Rows(batch)).is_err() {
                    return Ok(false);
                }
            }
            Push::Over => {
                truncated = true;
                break;
            }
        }
    }
    let rest = batcher.rest();
    if !rest.is_empty() {
        let _ = out.blocking_send(Step::Rows(rest));
    }
    Ok(truncated)
}

#[async_trait]
impl DbSession for SqliteSession {
    async fn list_databases(&self) -> Result<DatabaseList, DbError> {
        // The file is the database; SQLite calls it `main`.
        Ok(DatabaseList {
            current: Some("main".into()),
            databases: vec![DatabaseInfo {
                name: "main".into(),
                accessible: true,
                system: false,
            }],
        })
    }

    async fn introspect(&self, scope: IntrospectScope) -> Result<SchemaTree, DbError> {
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || introspect::load(&lock(&conn), &scope))
            .await
            .map_err(|e| DbError::Query(e.to_string()))?
    }

    async fn execute(&self, req: QueryRequest) -> Result<QueryResult, DbError> {
        if req.language != QueryLanguage::Sql {
            return Err(DbError::Unsupported("SQLite only runs SQL".into()));
        }
        let conn = Arc::clone(&self.conn);
        let limit = req.row_limit.map(|l| l as usize);
        let text = req.text;
        let work = tokio::task::spawn_blocking(move || run(&lock(&conn), &text, limit));

        let outcome = match req.timeout {
            None => work.await,
            Some(after) => match tokio::time::timeout(after, work).await {
                Ok(joined) => joined,
                Err(_) => {
                    // Stop the statement; the blocked thread then finishes on its own.
                    self.interrupt.interrupt();
                    return Err(DbError::Timeout);
                }
            },
        };
        outcome.map_err(|e| DbError::Query(e.to_string()))?
    }

    async fn stream(
        &self,
        req: QueryRequest,
        sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        if req.language != QueryLanguage::Sql {
            return Err(DbError::Unsupported("SQLite only runs SQL".into()));
        }
        self.cancel_requested.store(false, Ordering::SeqCst);
        let conn = Arc::clone(&self.conn);
        let cancelled = Arc::clone(&self.cancel_requested);
        let (out, mut steps) = mpsc::channel(1);
        let limit = req.row_limit;
        let text = req.text;
        let work = tokio::task::spawn_blocking(move || {
            produce(&lock(&conn), &text, limit, &cancelled, &out)
        });

        let mut delivered = 0u64;
        let mut broke = false;
        while let Some(step) = steps.recv().await {
            let flow = match step {
                Step::Columns(columns) => sink.columns(columns).await,
                Step::NoResultSet(answer) => {
                    let flow = sink.columns(Vec::new()).await;
                    let _ = answer.send(flow.is_continue());
                    flow
                }
                Step::Rows(rows) => {
                    delivered += rows.len() as u64;
                    sink.rows(rows).await
                }
            };
            if flow.is_break() || self.cancel_requested.load(Ordering::SeqCst) {
                broke = true;
                break;
            }
        }
        // Unblocks the thread if it is waiting to send, and stops it if it is still reading.
        drop(steps);
        if broke {
            self.interrupt.interrupt();
        }
        let produced = work.await.map_err(|e| DbError::Query(e.to_string()))?;
        if self.cancel_requested.load(Ordering::SeqCst) {
            return Err(DbError::Cancelled);
        }
        let truncated = match produced {
            Ok(truncated) => truncated,
            // The interrupt that stopped the thread is our own.
            Err(DbError::Cancelled) if broke => false,
            Err(e) => return Err(e),
        };
        Ok(StreamOutcome {
            rows: delivered,
            truncated,
        })
    }

    async fn apply_changes(&self, edits: TableChanges) -> Result<ApplyOutcome, DbError> {
        // SQLite converts bound values by column affinity, so values bind natively.
        let plans = changes::build(
            BuildOptions {
                dialect: &crate::driver::SQLITE_DIALECT,
                style: ParamStyle::Question,
                casts: false,
                mutations: false,
            },
            &edits,
        )?;
        let conn = Arc::clone(&self.conn);
        tokio::task::spawn_blocking(move || {
            let mut guard = lock(&conn);
            let in_open_transaction = !guard.is_autocommit();
            let affected = if in_open_transaction {
                apply_in_transaction(&guard, &plans)?
            } else {
                let tx = guard.transaction().map_err(map_error)?;
                // Dropping the transaction on an error rolls everything back.
                let affected = run_plans(&tx, &plans)?;
                tx.commit().map_err(map_error)?;
                affected
            };
            Ok(ApplyOutcome {
                applied: plans.len(),
                rows_affected: Some(affected),
                atomic: true,
                in_open_transaction,
            })
        })
        .await
        .map_err(|e| DbError::Query(e.to_string()))?
    }

    async fn cancel(&self) -> Result<(), DbError> {
        self.cancel_requested.store(true, Ordering::SeqCst);
        self.interrupt.interrupt();
        Ok(())
    }

    async fn close(self: Box<Self>) {
        // Dropping the connection closes the file. Wait for any running statement to end first.
        let conn = Arc::clone(&self.conn);
        let _ = tokio::task::spawn_blocking(move || drop(lock(&conn))).await;
    }
}
