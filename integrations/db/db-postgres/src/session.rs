use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use domain::{ApplyOutcome, DataType, DatabaseList, QueryLanguage, TableChanges, Value};
use domain::{QueryRequest, QueryResult, ResultColumn, SchemaTree};
use futures::StreamExt;
use ports::{Batcher, DbError, DbSession, IntrospectScope, Push, RowSink, StreamOutcome};
use sql_tools::changes::{self, BuildOptions, ParamStyle, StatementPlan};
use sqlx::postgres::PgConnection;
use sqlx::{AssertSqlSafe, Column, Either, Executor, Row, SqlSafeStr, Statement, TypeInfo};
use tokio::sync::Mutex;

use crate::errors::map_error;
use crate::introspect;
use crate::values::{map_row, type_name};

const RESYNC_TIMEOUT: Duration = Duration::from_secs(5);

/// Whether the user has a transaction block open on the connection.
async fn in_transaction(conn: &mut PgConnection) -> Result<bool, DbError> {
    // In a transaction block the transaction began before this statement did. (`sqlx` does not
    // know about a `BEGIN` the user ran; the simple protocol keeps the two times equal outside
    // a block.)
    sqlx::raw_sql("SELECT now() <> statement_timestamp()")
        .fetch_one(conn)
        .await
        .map_err(map_error)?
        .try_get(0)
        .map_err(map_error)
}

/// Runs the statements of a batch of row edits and counts the rows. The caller decides what
/// makes the batch all or nothing.
async fn run_plans(conn: &mut PgConnection, plans: &[StatementPlan]) -> Result<u64, DbError> {
    let mut affected = 0u64;
    for plan in plans {
        let mut query = sqlx::query(AssertSqlSafe(plan.sql.clone()));
        for value in &plan.params {
            let Value::Text(text) = value else {
                return Err(DbError::Query("internal: expected text parameters".into()));
            };
            query = query.bind(text.clone());
        }
        let done = query.execute(&mut *conn).await.map_err(map_error)?;
        if plan.one_row && done.rows_affected() != 1 {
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
pub(crate) struct PostgresSession {
    conn: Mutex<PgConnection>,
    control: Mutex<PgConnection>,
    backend_pid: i32,
    /// The user asked to cancel; a stream checks it between batches, where the server may have
    /// nothing left to interrupt.
    cancel_requested: AtomicBool,
    /// A stream is setting up or removing its savepoint: a cancel from outside that reached
    /// the server then would abort the transaction the savepoint is there to protect.
    guarding: AtomicBool,
}

impl PostgresSession {
    pub(crate) async fn new(
        mut conn: PgConnection,
        control: PgConnection,
    ) -> Result<Self, DbError> {
        let pid: i32 = sqlx::query("SELECT pg_backend_pid()")
            .fetch_one(&mut conn)
            .await
            .map_err(map_error)?
            .try_get(0)
            .map_err(map_error)?;
        Ok(Self {
            conn: Mutex::new(conn),
            control: Mutex::new(control),
            backend_pid: pid,
            cancel_requested: AtomicBool::new(false),
            guarding: AtomicBool::new(false),
        })
    }

    async fn cancel_backend(&self) -> Result<(), DbError> {
        let mut control = self.control.lock().await;
        Self::send_cancel(&mut control, self.backend_pid).await
    }

    async fn send_cancel(control: &mut PgConnection, backend_pid: i32) -> Result<(), DbError> {
        sqlx::query("SELECT pg_cancel_backend($1)")
            .bind(backend_pid)
            .execute(control)
            .await
            .map_err(map_error)?;
        Ok(())
    }

    /// After a statement was abandoned, `sqlx` reports that statement's cancellation error on the
    /// connection's next use. Absorb it here so callers never see a stale error.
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

    /// Stops outside cancels from reaching the server, after any already on its way.
    async fn guard(&self) {
        self.guarding.store(true, Ordering::SeqCst);
        drop(self.control.lock().await);
    }

    /// Inside a transaction the user opened, an error or a cancel would abort it, losing
    /// uncommitted changes. A stream therefore runs behind a savepoint there. Says whether one
    /// was set.
    async fn protect_transaction(&self) -> Result<bool, DbError> {
        let mut conn = self.conn.lock().await;
        let inside = in_transaction(&mut conn).await?;
        if inside {
            sqlx::raw_sql("SAVEPOINT fathom_stream")
                .execute(&mut *conn)
                .await
                .map_err(map_error)?;
        }
        Ok(inside)
    }

    /// Runs the batch inside the user's open transaction, behind a savepoint: a failure or a
    /// cancel undoes the batch and nothing else, and nothing is committed.
    async fn apply_in_transaction(
        &self,
        conn: &mut PgConnection,
        plans: &[StatementPlan],
    ) -> Result<u64, DbError> {
        self.guard().await;
        let saved = sqlx::raw_sql("SAVEPOINT fathom_apply")
            .execute(&mut *conn)
            .await;
        self.guarding.store(false, Ordering::SeqCst);
        saved.map_err(map_error)?;
        let outcome = run_plans(conn, plans).await;
        self.guard().await;
        let end = if outcome.is_ok() {
            "RELEASE SAVEPOINT fathom_apply"
        } else {
            "ROLLBACK TO SAVEPOINT fathom_apply; RELEASE SAVEPOINT fathom_apply"
        };
        let ended = sqlx::raw_sql(end).execute(&mut *conn).await;
        self.guarding.store(false, Ordering::SeqCst);
        ended.map_err(map_error)?;
        outcome
    }

    async fn end_protection(&self, undo: bool) -> Result<(), DbError> {
        let sql = if undo {
            "ROLLBACK TO SAVEPOINT fathom_stream; RELEASE SAVEPOINT fathom_stream"
        } else {
            "RELEASE SAVEPOINT fathom_stream"
        };
        let mut conn = self.conn.lock().await;
        sqlx::raw_sql(sql)
            .execute(&mut *conn)
            .await
            .map_err(map_error)?;
        Ok(())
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
        if !announced && sink.columns(described).await.is_break() {
            return (Ok(outcome), outcome.truncated);
        }
        let rest = batcher.rest();
        if !rest.is_empty() {
            outcome.rows += rest.len() as u64;
            let _ = sink.rows(rest).await;
        }
        if cancelled() {
            return (Err(DbError::Cancelled), outcome.truncated);
        }
        (Ok(outcome), outcome.truncated)
    }

    async fn run(&self, req: &QueryRequest) -> Result<QueryResult, DbError> {
        let started = Instant::now();
        let mut conn = self.conn.lock().await;
        let mut stream = (&mut *conn).fetch_many(sqlx::query(AssertSqlSafe(req.text.clone())));

        let limit = req.row_limit.map(|l| l as usize);
        let mut columns: Vec<ResultColumn> = Vec::new();
        let mut rows = Vec::new();
        let mut affected: u64 = 0;
        let mut truncated = false;

        while let Some(step) = stream.next().await {
            match step.map_err(map_error)? {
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
        drop(stream);
        Ok(QueryResult {
            rows_affected: columns.is_empty().then_some(affected),
            columns,
            rows,
            elapsed: started.elapsed(),
            truncated,
        })
    }
}

#[async_trait]
impl DbSession for PostgresSession {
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
            return Err(DbError::Unsupported("PostgreSQL only runs SQL".into()));
        }
        match req.timeout {
            None => self.run(&req).await,
            Some(limit) => match tokio::time::timeout(limit, self.run(&req)).await {
                Ok(result) => result,
                Err(_) => {
                    // Stop the statement on the server; the dropped future cannot.
                    let _ = self.cancel_backend().await;
                    self.resync().await;
                    Err(DbError::Timeout)
                }
            },
        }
    }

    async fn stream(
        &self,
        req: QueryRequest,
        sink: &mut dyn RowSink,
    ) -> Result<StreamOutcome, DbError> {
        if req.language != QueryLanguage::Sql {
            return Err(DbError::Unsupported("PostgreSQL only runs SQL".into()));
        }
        self.cancel_requested.store(false, Ordering::SeqCst);
        self.guard().await;
        let protected = self.protect_transaction().await;
        self.guarding.store(false, Ordering::SeqCst);
        let protected = protected?;
        let (outcome, unfinished) = if self.cancel_requested.load(Ordering::SeqCst) {
            (Err(DbError::Cancelled), false)
        } else {
            self.feed(&req, sink).await
        };
        self.guard().await;
        if unfinished {
            // Without this the rest of the result would be read just to be thrown away.
            let _ = self.cancel_backend().await;
            self.resync().await;
        }
        if protected {
            let failed = outcome.is_err() || unfinished;
            if outcome.is_err() && !unfinished {
                self.resync().await;
            }
            let ended = self.end_protection(failed).await;
            self.guarding.store(false, Ordering::SeqCst);
            ended?;
        }
        self.guarding.store(false, Ordering::SeqCst);
        outcome
    }

    async fn apply_changes(&self, edits: TableChanges) -> Result<ApplyOutcome, DbError> {
        // Values travel as text parameters and are converted to each column's type in SQL.
        let plans = changes::build(
            BuildOptions {
                dialect: &crate::dialect::POSTGRES_DIALECT,
                style: ParamStyle::Dollar,
                casts: true,
                mutations: false,
            },
            &edits,
        )?;
        let mut conn = self.conn.lock().await;
        let in_open_transaction = in_transaction(&mut conn).await?;
        let affected = if in_open_transaction {
            self.apply_in_transaction(&mut conn, &plans).await?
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
        self.cancel_requested.store(true, Ordering::SeqCst);
        let mut control = self.control.lock().await;
        // Looked at with the connection held, so that `guard` waits for us.
        if self.guarding.load(Ordering::SeqCst) {
            return Ok(());
        }
        Self::send_cancel(&mut control, self.backend_pid).await
    }

    async fn close(self: Box<Self>) {
        use sqlx::Connection;
        let session = *self;
        let _ = session.conn.into_inner().close().await;
        let _ = session.control.into_inner().close().await;
    }
}
