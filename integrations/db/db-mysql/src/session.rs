use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use domain::{
    ApplyOutcome, DataType, DatabaseList, QueryLanguage, QueryRequest, QueryResult, ResultColumn,
    SchemaTree, TableChanges, Value,
};
use futures::{Stream, StreamExt};
use ports::{Batcher, DbError, DbSession, IntrospectScope, Push, RowSink, StreamOutcome};
use sql_tools::changes::{self, BuildOptions, ParamStyle, StatementPlan};
use sqlx::mysql::{MySqlConnection, MySqlQueryResult, MySqlRow};
use sqlx::{AssertSqlSafe, Column, Either, Executor, Row, SqlSafeStr, Statement, TypeInfo};
use tokio::sync::Mutex;

use crate::errors::{is_missing_savepoint, is_unpreparable, map_error};
use crate::introspect;
use crate::values::{map_row, type_name};

const RESYNC_TIMEOUT: Duration = Duration::from_secs(5);
/// How long the server may wait for a stream's reader.
const SLOW_READER_SECONDS: u64 = 600;

async fn set_net_write_timeout(conn: &mut MySqlConnection, seconds: u64) {
    // A number, so formatting it in is safe. Failing only means the server's limit stays.
    let _ = sqlx::query(AssertSqlSafe(format!(
        "SET SESSION net_write_timeout = {seconds}"
    )))
    .execute(conn)
    .await;
}

async fn text_statement(conn: &mut MySqlConnection, sql: &'static str) -> Result<(), sqlx::Error> {
    // Savepoint statements cannot be prepared on every server.
    sqlx::raw_sql(sql).execute(conn).await.map(|_| ())
}

/// Whether the user has a transaction open: after `BEGIN`, or with `autocommit` off.
async fn in_transaction(conn: &mut MySqlConnection) -> Result<bool, DbError> {
    // Only inside a transaction does a savepoint outlive the statement that set it.
    text_statement(conn, "SAVEPOINT fathom_probe")
        .await
        .map_err(map_error)?;
    match text_statement(conn, "RELEASE SAVEPOINT fathom_probe").await {
        Ok(()) => Ok(true),
        Err(e) if is_missing_savepoint(&e) => Ok(false),
        Err(e) => Err(map_error(e)),
    }
}

/// Runs the batch inside the user's open transaction, behind a savepoint: a failure undoes the
/// batch and nothing else, and nothing is committed.
async fn apply_in_transaction(
    conn: &mut MySqlConnection,
    plans: &[StatementPlan],
) -> Result<u64, DbError> {
    text_statement(conn, "SAVEPOINT fathom_apply")
        .await
        .map_err(map_error)?;
    match run_plans(conn, plans).await {
        Ok(affected) => {
            text_statement(conn, "RELEASE SAVEPOINT fathom_apply")
                .await
                .map_err(map_error)?;
            Ok(affected)
        }
        Err(why) => match text_statement(conn, "ROLLBACK TO SAVEPOINT fathom_apply").await {
            Ok(()) => {
                text_statement(conn, "RELEASE SAVEPOINT fathom_apply")
                    .await
                    .map_err(map_error)?;
                Err(why)
            }
            // A deadlock, for one, makes the server end the whole transaction itself.
            Err(e) if is_missing_savepoint(&e) => Err(DbError::Query(format!(
                "{why}. The database rolled back your whole open transaction, including what \
                 you did before applying"
            ))),
            Err(e) => Err(DbError::Query(format!(
                "{why}. The changes could not be undone ({}), so roll back your transaction",
                map_error(e)
            ))),
        },
    }
}

/// Runs the statements of a batch of row edits and counts the rows. The caller decides what
/// makes the batch all or nothing.
async fn run_plans(conn: &mut MySqlConnection, plans: &[StatementPlan]) -> Result<u64, DbError> {
    let mut affected = 0u64;
    for plan in plans {
        let mut query = sqlx::query(AssertSqlSafe(plan.sql.clone()));
        for value in &plan.params {
            query = match value {
                Value::Int(i) => query.bind(*i),
                Value::Float(f) => query.bind(*f),
                Value::Bool(b) => query.bind(*b),
                Value::Text(t) | Value::Decimal(t) | Value::Temporal(t) | Value::Json(t) => {
                    query.bind(t.clone())
                }
                Value::Bytes(_) | Value::Null => {
                    return Err(DbError::Query("internal: unsupported parameter".into()));
                }
            };
        }
        let done = query.execute(&mut *conn).await.map_err(map_error)?;
        // The connection asks for matched (not changed) rows, so setting a column to its
        // current value still counts as one. Anything else means the row is gone or the key
        // was not unique.
        if done.rows_affected() != 1 {
            return Err(DbError::Query(format!(
                "a change touched {} rows instead of 1 (the data changed?); nothing was applied",
                done.rows_affected()
            )));
        }
        affected += done.rows_affected();
    }
    Ok(affected)
}

/// One query connection plus one control connection used only to cancel running statements.
///
/// `execute` and `introspect` share the query connection, so they run one at a time.
pub(crate) struct MySqlSession {
    conn: Mutex<MySqlConnection>,
    control: Mutex<MySqlConnection>,
    connection_id: u64,
    /// A statement is running on `conn`.
    running: AtomicBool,
    /// The user asked to cancel the running statement.
    cancel_requested: AtomicBool,
}

impl MySqlSession {
    pub(crate) async fn new(
        mut conn: MySqlConnection,
        control: MySqlConnection,
    ) -> Result<Self, DbError> {
        let id: u64 = sqlx::query("SELECT CONNECTION_ID()")
            .fetch_one(&mut conn)
            .await
            .map_err(map_error)?
            .try_get(0)
            .map_err(map_error)?;
        Ok(Self {
            conn: Mutex::new(conn),
            control: Mutex::new(control),
            connection_id: id,
            running: AtomicBool::new(false),
            cancel_requested: AtomicBool::new(false),
        })
    }

    /// `KILL QUERY` stops the statement but keeps the connection.
    async fn kill_query(&self) -> Result<(), DbError> {
        let mut control = self.control.lock().await;
        Self::send_kill(&mut control, self.connection_id).await
    }

    async fn send_kill(control: &mut MySqlConnection, connection_id: u64) -> Result<(), DbError> {
        // The id is an integer from the server, so formatting it in is safe.
        sqlx::query(AssertSqlSafe(format!("KILL QUERY {connection_id}")))
            .execute(control)
            .await
            .map_err(map_error)?;
        Ok(())
    }

    /// After a statement was abandoned, `sqlx` may report that statement's error on the
    /// connection's next use. Absorb it so callers never see a stale error.
    async fn resync(&self) {
        let mut conn = self.conn.lock().await;
        for _ in 0..2 {
            let probe = sqlx::query("SELECT 1").execute(&mut *conn);
            match tokio::time::timeout(RESYNC_TIMEOUT, probe).await {
                Ok(Ok(_)) | Err(_) => break,
                Ok(Err(_)) => continue,
            }
        }
    }

    /// A slow destination must not make the server give up on us (it waits 60 s by default).
    /// Returns the value to put back: the session may be one the user works in.
    async fn allow_slow_reader(&self) -> Option<u64> {
        let mut conn = self.conn.lock().await;
        let before: u64 = sqlx::query("SELECT CAST(@@session.net_write_timeout AS UNSIGNED)")
            .fetch_one(&mut *conn)
            .await
            .ok()?
            .try_get(0)
            .ok()?;
        if before >= SLOW_READER_SECONDS {
            return None;
        }
        set_net_write_timeout(&mut conn, SLOW_READER_SECONDS).await;
        Some(before)
    }

    /// Feeds the sink. The flag says the statement was left unfinished, so it still has to be
    /// stopped on the server.
    async fn feed(
        &self,
        req: &QueryRequest,
        sink: &mut dyn RowSink,
    ) -> (Result<StreamOutcome, DbError>, bool) {
        let mut conn = self.conn.lock().await;
        // Preparing does not run the statement and tells its columns, also when it has no rows.
        let statement = match (&mut *conn)
            .prepare(AssertSqlSafe(req.text.clone()).into_sql_str())
            .await
        {
            Ok(s) => s,
            Err(e) => return (Err(map_error(e)), false),
        };
        let described: Vec<ResultColumn> = statement
            .columns()
            .iter()
            .map(|c| ResultColumn {
                name: c.name().to_owned(),
                data_type: DataType::new(c.type_info().name().to_lowercase()),
            })
            .collect();
        let mut announced = false;
        if described.is_empty() {
            announced = true;
            if sink.columns(Vec::new()).await.is_break() {
                return (Ok(StreamOutcome::default()), false);
            }
        }

        let mut stream = (&mut *conn).fetch_many(sqlx::query(AssertSqlSafe(req.text.clone())));
        let mut batcher = Batcher::new(req.row_limit);
        let mut outcome = StreamOutcome::default();
        let cancelled = || self.cancel_requested.load(Ordering::SeqCst);
        while let Some(step) = stream.next().await {
            let row = match step {
                Ok(Either::Left(_)) => continue,
                Ok(Either::Right(row)) => row,
                Err(e) => return (Err(map_error(e)), false),
            };
            if !announced {
                announced = true;
                let columns = row
                    .columns()
                    .iter()
                    .enumerate()
                    .map(|(i, c)| ResultColumn {
                        name: c.name().to_owned(),
                        data_type: DataType::new(type_name(&row, i)),
                    })
                    .collect();
                if sink.columns(columns).await.is_break() {
                    return (Ok(outcome), true);
                }
            }
            match batcher.push(map_row(&row)) {
                Push::More => {}
                Push::Full(rows) => {
                    outcome.rows += rows.len() as u64;
                    let flow = sink.rows(rows).await;
                    if cancelled() {
                        return (Err(DbError::Cancelled), true);
                    }
                    if flow.is_break() {
                        return (Ok(outcome), true);
                    }
                }
                Push::Over => {
                    outcome.truncated = true;
                    break;
                }
            }
        }
        drop(stream);
        if cancelled() {
            return (Err(DbError::Cancelled), outcome.truncated);
        }
        if !announced && sink.columns(described).await.is_break() {
            return (Ok(outcome), outcome.truncated);
        }
        let rest = batcher.rest();
        if !rest.is_empty() {
            outcome.rows += rest.len() as u64;
            let _ = sink.rows(rest).await;
        }
        (Ok(outcome), outcome.truncated)
    }

    async fn run(&self, req: &QueryRequest) -> Result<QueryResult, DbError> {
        let started = Instant::now();
        let mut conn = self.conn.lock().await;
        // Prepared statements first: their values arrive typed and in binary.
        let prepared = collect(
            (&mut *conn).fetch_many(sqlx::query(AssertSqlSafe(req.text.clone()))),
            req.row_limit,
            started,
        )
        .await;
        let result = match prepared {
            // `BEGIN`, `LOCK TABLES`, `HANDLER`, ... are refused while being prepared, so
            // nothing has run yet: send the statement as plain text. The server still
            // refuses several statements in one, which fail to prepare with a syntax error.
            Err(e) if is_unpreparable(&e) => {
                collect(
                    (&mut *conn).fetch_many(sqlx::raw_sql(AssertSqlSafe(req.text.clone()))),
                    req.row_limit,
                    started,
                )
                .await
            }
            other => other,
        };
        result.map_err(map_error)
    }
}

/// Gathers what a statement returns, up to the row limit.
async fn collect(
    mut stream: impl Stream<Item = Result<Either<MySqlQueryResult, MySqlRow>, sqlx::Error>> + Unpin,
    row_limit: Option<u32>,
    started: Instant,
) -> Result<QueryResult, sqlx::Error> {
    let limit = row_limit.map(|l| l as usize);
    let mut columns: Vec<ResultColumn> = Vec::new();
    let mut rows = Vec::new();
    let mut affected: u64 = 0;
    let mut truncated = false;

    while let Some(step) = stream.next().await {
        match step? {
            Either::Left(done) => affected += done.rows_affected(),
            Either::Right(row) => {
                if limit.is_some_and(|l| rows.len() >= l) {
                    truncated = true;
                    break;
                }
                if columns.is_empty() {
                    columns = row
                        .columns()
                        .iter()
                        .enumerate()
                        .map(|(i, c)| ResultColumn {
                            name: c.name().to_owned(),
                            data_type: DataType::new(type_name(&row, i)),
                        })
                        .collect();
                }
                rows.push(map_row(&row));
            }
        }
    }
    Ok(QueryResult {
        rows_affected: columns.is_empty().then_some(affected),
        columns,
        rows,
        elapsed: started.elapsed(),
        truncated,
    })
}

#[async_trait]
impl DbSession for MySqlSession {
    async fn list_databases(&self) -> Result<DatabaseList, DbError> {
        let mut conn = self.conn.lock().await;
        introspect::databases(&mut conn).await
    }

    async fn introspect(&self, scope: IntrospectScope) -> Result<SchemaTree, DbError> {
        let mut conn = self.conn.lock().await;
        introspect::load(&mut conn, &scope).await
    }

    async fn execute(&self, req: QueryRequest) -> Result<QueryResult, DbError> {
        if req.language != QueryLanguage::Sql {
            return Err(DbError::Unsupported("MySQL only runs SQL".into()));
        }
        self.cancel_requested.store(false, Ordering::SeqCst);
        self.running.store(true, Ordering::SeqCst);

        let outcome = match req.timeout {
            None => self.run(&req).await,
            Some(limit) => match tokio::time::timeout(limit, self.run(&req)).await {
                Ok(result) => result,
                Err(_) => {
                    // Stop the statement on the server; the dropped future cannot.
                    let _ = self.kill_query().await;
                    self.resync().await;
                    self.running.store(false, Ordering::SeqCst);
                    return Err(DbError::Timeout);
                }
            },
        };
        self.running.store(false, Ordering::SeqCst);

        // A killed `SELECT SLEEP()` finishes normally (it returns 1) instead of failing, so a
        // requested cancel is honoured here whatever the server reported.
        if self.cancel_requested.swap(false, Ordering::SeqCst) {
            return Err(DbError::Cancelled);
        }
        outcome
    }

    async fn stream(
        &self,
        req: QueryRequest,
        sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        if req.language != QueryLanguage::Sql {
            return Err(DbError::Unsupported("MySQL only runs SQL".into()));
        }
        self.cancel_requested.store(false, Ordering::SeqCst);
        let restore = self.allow_slow_reader().await;
        self.running.store(true, Ordering::SeqCst);
        let (outcome, unfinished) = if self.cancel_requested.load(Ordering::SeqCst) {
            (Err(DbError::Cancelled), false)
        } else {
            self.feed(&req, sink).await
        };
        // From here on an outside cancel does nothing: it must not hit what follows. Taking
        // the control connection waits for one already on its way.
        self.running.store(false, Ordering::SeqCst);
        drop(self.control.lock().await);
        if unfinished {
            let _ = self.kill_query().await;
            self.resync().await;
        }
        if let Some(seconds) = restore {
            if outcome.is_err() && !unfinished {
                self.resync().await;
            }
            set_net_write_timeout(&mut *self.conn.lock().await, seconds).await;
        }
        if self.cancel_requested.swap(false, Ordering::SeqCst) {
            return Err(DbError::Cancelled);
        }
        outcome
    }

    async fn apply_changes(&self, edits: TableChanges) -> Result<ApplyOutcome, DbError> {
        // MySQL converts a bound value to the column's type itself, so values bind natively.
        let plans = changes::build(
            BuildOptions {
                dialect: &crate::dialect::MYSQL_DIALECT,
                style: ParamStyle::Question,
                casts: false,
                mutations: false,
            },
            &edits,
        )?;
        let mut conn = self.conn.lock().await;
        let in_open_transaction = in_transaction(&mut conn).await?;
        let affected = if in_open_transaction {
            apply_in_transaction(&mut conn, &plans).await?
        } else {
            let mut tx = sqlx::Connection::begin(&mut *conn)
                .await
                .map_err(map_error)?;
            // Dropping the transaction on an error rolls everything back.
            let affected = run_plans(&mut tx, &plans).await?;
            tx.commit().await.map_err(map_error)?;
            affected
        };
        Ok(ApplyOutcome {
            applied: plans.len(),
            rows_affected: Some(affected),
            atomic: true,
            in_open_transaction,
        })
    }

    async fn cancel(&self) -> Result<(), DbError> {
        let mut control = self.control.lock().await;
        // Looked at with the connection held, so that a stream that is cleaning up waits.
        if self.running.load(Ordering::SeqCst) {
            self.cancel_requested.store(true, Ordering::SeqCst);
            Self::send_kill(&mut control, self.connection_id).await?;
        }
        Ok(())
    }

    async fn close(self: Box<Self>) {
        use sqlx::Connection;
        let session = *self;
        let _ = session.conn.into_inner().close().await;
        let _ = session.control.into_inner().close().await;
    }
}
