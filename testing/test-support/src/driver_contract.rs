//! Reusable contract suite for `DatabaseDriver` adapters. Every `db-*` crate runs it against a
//! real server, so new adapters are verified by the same checks.
//!
//! The suite panics on failure (it is meant to be called from a test). It is runtime-agnostic:
//! the caller supplies a `sleep` function for the cancel scenario.

use sql_tools::{CompletionRequest, Engine, Options};
use std::fmt::Debug;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use domain::{
    ConnectionProfile, DatabaseModel, QueryRequest, ResultColumn, RowChange, SchemaTree, Table,
    TableChanges, Value,
};
use futures::channel::oneshot;
use futures::future::BoxFuture;
use ports::{
    BATCH_ROWS, DatabaseDriver, DbError, DbSession, IntrospectScope, RowSink, StreamOutcome,
};
use secrecy::SecretString;

/// Async sleep supplied by the caller's runtime.
pub type Sleeper = Arc<dyn Fn(Duration) -> BoxFuture<'static, ()> + Send + Sync>;

/// What the database under test cannot do. Each `false` skips the matching check; the default is
/// a full relational database.
#[derive(Debug, Clone, Copy)]
pub struct Capabilities {
    /// Enforces and reports foreign keys.
    pub foreign_keys: bool,
    /// `UPDATE` runs synchronously and reports how many rows it changed (analytical stores that
    /// apply updates as background mutations do not).
    pub update_row_counts: bool,
    /// A failing batch of row edits leaves nothing applied (no transactions: false).
    pub atomic_changes: bool,
    /// An edit whose row no longer exists is an error rather than a silent no-op.
    pub detects_missing_rows: bool,
    /// Can tell the columns of a statement without running it, so a sink that refuses an empty
    /// result set stops it from running.
    pub describes_statements: bool,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            foreign_keys: true,
            update_row_counts: true,
            atomic_changes: true,
            detects_missing_rows: true,
            describes_statements: true,
        }
    }
}

/// Everything dialect-specific the suite needs.
pub struct DriverFixture {
    pub profile: ConnectionProfile,
    pub password: Option<SecretString>,
    /// A password the server must reject. `None` for databases without authentication (for
    /// example a local file), which skip that check.
    pub wrong_password: Option<SecretString>,
    /// A profile that cannot be reached (nothing listens there, or the file does not exist).
    /// Connecting must fail with `DbError::Connection`.
    pub unreachable: ConnectionProfile,
    /// Creates `contract_parent(id PK, name NOT NULL, note NULL)` and
    /// `contract_child(id PK, parent_id FK -> contract_parent(id), label)` with a plain
    /// (non-unique) index on `contract_child(parent_id)`.
    pub setup: Vec<String>,
    /// Removes everything `setup` created. Must be safe to run when nothing exists.
    pub teardown: Vec<String>,
    /// A statement that runs for at least 20 seconds unless cancelled.
    pub sleep_statement: String,
    /// Returns a column `n` with the integers 1 to [`STREAM_ROWS`] in order (other columns may
    /// follow).
    pub many_rows_statement: String,
    /// Returns millions of rows, so it is certainly still running after the first batch.
    pub huge_statement: String,
    /// Starts returning rows and fails after more than one batch of them.
    pub failing_statement: String,
    pub capabilities: Capabilities,
}

fn must<T, E: Debug>(r: Result<T, E>, what: &str) -> T {
    match r {
        Ok(v) => v,
        Err(e) => panic!("contract: {what} failed: {e:?}"),
    }
}

fn table<'a>(tree: &'a SchemaTree, name: &str) -> &'a Table {
    match tree.find_table(name) {
        Some((_, t)) => t,
        None => panic!("contract: introspection did not return table `{name}`"),
    }
}

async fn connect(driver: &dyn DatabaseDriver, f: &DriverFixture) -> Box<dyn DbSession> {
    must(
        driver.connect(&f.profile, f.password.clone()).await,
        "connect",
    )
}

async fn run(session: &dyn DbSession, sql: &str) -> domain::QueryResult {
    must(session.execute(QueryRequest::sql(sql)).await, sql)
}

pub async fn run_database_driver_contract(
    driver: &dyn DatabaseDriver,
    f: &DriverFixture,
    sleep: Sleeper,
) {
    metadata(driver);
    connection_errors(driver, f).await;

    let session = connect(driver, f).await;
    for sql in &f.teardown {
        run(session.as_ref(), sql).await;
    }
    for sql in &f.setup {
        run(session.as_ref(), sql).await;
    }

    values(session.as_ref()).await;
    errors(session.as_ref()).await;
    introspection(session.as_ref(), f).await;
    completion(driver, session.as_ref()).await;
    databases(driver, session.as_ref(), f).await;
    writes_and_limits(session.as_ref(), f).await;
    row_changes(session.as_ref(), f).await;
    if f.capabilities.atomic_changes {
        row_changes_in_a_transaction(driver, session.as_ref(), f).await;
    }
    timeout_and_cancel(session.as_ref(), f, &sleep).await;
    streaming(session.as_ref(), f, &sleep).await;

    for sql in &f.teardown {
        run(session.as_ref(), sql).await;
    }
    session.close().await;
}

fn metadata(driver: &dyn DatabaseDriver) {
    assert!(
        !driver.kind().as_str().is_empty(),
        "contract: empty driver kind"
    );
    let d = driver.dialect();
    assert!(
        !d.keywords.is_empty() && !d.functions.is_empty(),
        "contract: dialect lists empty"
    );
    assert_eq!(
        d.quote_identifier("a"),
        format!("{0}a{0}", d.identifier_quote)
    );
}

async fn connection_errors(driver: &dyn DatabaseDriver, f: &DriverFixture) {
    if let Some(wrong) = &f.wrong_password {
        let bad = driver.connect(&f.profile, Some(wrong.clone())).await.err();
        assert_eq!(
            bad,
            Some(DbError::Authentication),
            "contract: wrong password"
        );
    }

    match driver
        .connect(&f.unreachable, f.password.clone())
        .await
        .err()
    {
        Some(DbError::Connection(_)) => {}
        other => panic!("contract: unreachable target gave {other:?}"),
    }
}

async fn values(session: &dyn DbSession) {
    let r = run(session, "SELECT 1 AS n, 'x' AS t, NULL AS missing").await;
    assert_eq!(
        r.columns
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["n", "t", "missing"]
    );
    assert_eq!(
        r.rows,
        vec![vec![Value::Int(1), Value::Text("x".into()), Value::Null]]
    );
    assert!(!r.truncated);
    assert_eq!(
        r.rows_affected, None,
        "contract: SELECT reports rows_affected"
    );
}

async fn errors(session: &dyn DbSession) {
    match session
        .execute(QueryRequest::sql("SELEKT nonsense"))
        .await
        .err()
    {
        Some(DbError::Query(_)) => {}
        other => panic!("contract: syntax error gave {other:?}"),
    }
    // The session survives a failed statement.
    run(session, "SELECT 1").await;
}

/// What the adapter introspects is enough for completion and diagnostics.
async fn completion(driver: &dyn DatabaseDriver, session: &dyn DbSession) {
    let tree = must(session.introspect(IntrospectScope::All).await, "introspect");
    let home = tree.tables().find(|(_, t)| t.name == "contract_parent");
    assert!(
        home.is_some_and(|(schema, _)| tree.search_path.iter().any(|s| s == schema)),
        "contract: the search path {:?} misses the session's own schema",
        tree.search_path
    );

    let engine = Engine::new(Some(&tree), driver.dialect());
    let ask = |sql: &str| CompletionRequest {
        sql: sql.to_owned(),
        cursor: sql.len(),
        options: Options::default(),
    };
    let offered = engine
        .complete(&ask("SELECT * FROM contract_par"))
        .suggestions;
    assert_eq!(
        offered.first().map(|s| s.text.as_str()),
        Some("contract_parent"),
        "contract: the table needs no qualification"
    );
    let marks = |sql: &str| {
        let mut request = ask(&format!("{sql}\n"));
        request.cursor = sql.len() + 1;
        engine.diagnose(&request).len()
    };
    assert_eq!(marks("SELECT id, name FROM contract_parent"), 0);
    assert_eq!(marks("SELECT nme FROM contract_parent"), 1);
    assert_eq!(marks("SELECT * FROM contract_nothing"), 1);
}

async fn introspection(session: &dyn DbSession, f: &DriverFixture) {
    let tree = must(session.introspect(IntrospectScope::All).await, "introspect");

    let parent = table(&tree, "contract_parent");
    assert_eq!(parent.primary_key, ["id"]);
    let names: Vec<_> = parent.columns.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["id", "name", "note"], "contract: column order");
    assert!(
        parent.column("name").is_some_and(|c| !c.nullable),
        "contract: NOT NULL lost"
    );
    assert!(
        parent.column("note").is_some_and(|c| c.nullable),
        "contract: nullable lost"
    );

    let child = table(&tree, "contract_child");
    assert_eq!(child.primary_key, ["id"]);
    if f.capabilities.foreign_keys {
        assert_eq!(child.foreign_keys.len(), 1, "contract: foreign keys");
        let fk = &child.foreign_keys[0];
        assert_eq!(fk.columns, ["parent_id"]);
        assert!(fk.referenced_table.eq_ignore_ascii_case("contract_parent"));
        assert_eq!(fk.referenced_columns, ["id"]);
    } else {
        assert!(
            child.foreign_keys.is_empty(),
            "contract: foreign keys reported by a database without them"
        );
    }
    assert!(
        child
            .indexes
            .iter()
            .any(|i| i.columns == ["parent_id"] && !i.unique),
        "contract: index on parent_id missing from {:?}",
        child.indexes
    );

    let none = must(
        session
            .introspect(IntrospectScope::Schema("no_such_schema_xyz".into()))
            .await,
        "introspect missing schema",
    );
    assert_eq!(
        none.tables().count(),
        0,
        "contract: unknown schema returned tables"
    );
}

/// Listing databases, connecting to a chosen one, and connecting without naming one.
async fn databases(driver: &dyn DatabaseDriver, session: &dyn DbSession, f: &DriverFixture) {
    const EMPTY: &str = "fathom_contract_empty";
    let list = must(session.list_databases().await, "list databases");
    let current = match &list.current {
        Some(c) => c.clone(),
        None => panic!("contract: the session's database is not reported"),
    };
    assert!(
        list.databases
            .iter()
            .any(|d| d.name == current && d.accessible && !d.system),
        "contract: the current database is missing from {list:?}"
    );
    if driver.dialect().databases == DatabaseModel::Single {
        assert_eq!(list.databases.len(), 1);
        return;
    }
    assert_eq!(Some(&current), f.profile.database.as_ref());
    assert!(
        list.databases.iter().any(|d| d.system),
        "contract: system databases are listed and marked"
    );

    run(session, &format!("DROP DATABASE IF EXISTS {EMPTY}")).await;
    run(session, &format!("CREATE DATABASE {EMPTY}")).await;
    let list = must(session.list_databases().await, "list databases again");
    assert!(
        list.databases
            .iter()
            .any(|d| d.name == EMPTY && d.accessible && !d.system),
        "contract: an empty database must be listed"
    );

    let mut profile = f.profile.clone();
    profile.database = Some(EMPTY.into());
    let other = must(
        driver.connect(&profile, f.password.clone()).await,
        "connect to another database",
    );
    let list = must(other.list_databases().await, "list from another database");
    assert_eq!(list.current.as_deref(), Some(EMPTY));
    if driver.dialect().databases == DatabaseModel::Isolated {
        let tree = must(other.introspect(IntrospectScope::All).await, "introspect");
        assert!(tree.find_table("contract_parent").is_none());
    }
    other.close().await;
    run(session, &format!("DROP DATABASE {EMPTY}")).await;

    profile.database = None;
    let unnamed = must(
        driver.connect(&profile, f.password.clone()).await,
        "connect without a database",
    );
    let list = must(unnamed.list_databases().await, "list without a database");
    assert!(
        list.databases.iter().any(|d| d.name == current),
        "contract: databases must be listed without naming one"
    );
    unnamed.close().await;
}

async fn writes_and_limits(session: &dyn DbSession, f: &DriverFixture) {
    let r = run(session, "INSERT INTO contract_parent (id, name) VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd'), (5, 'e')").await;
    assert_eq!(r.rows_affected, Some(5));
    assert!(r.rows.is_empty());

    let mut req = QueryRequest::sql("SELECT id, note FROM contract_parent ORDER BY id");
    req.row_limit = Some(3);
    let limited = must(session.execute(req).await, "limited select");
    assert_eq!(limited.rows.len(), 3);
    assert!(limited.truncated, "contract: truncated flag");
    assert_eq!(limited.rows[0], vec![Value::Int(1), Value::Null]);

    let mut req = QueryRequest::sql("SELECT id FROM contract_parent");
    req.row_limit = Some(5);
    let exact = must(session.execute(req).await, "exact limit");
    assert!(
        !exact.truncated,
        "contract: limit equal to row count must not truncate"
    );

    if f.capabilities.update_row_counts {
        let r = run(
            session,
            "UPDATE contract_parent SET note = 'x' WHERE id <= 2",
        )
        .await;
        assert_eq!(r.rows_affected, Some(2));
    }

    let r = run(session, "SELECT id FROM contract_parent WHERE id < 0").await;
    assert!(r.rows.is_empty() && !r.truncated);
}

async fn timeout_and_cancel(session: &dyn DbSession, f: &DriverFixture, sleep: &Sleeper) {
    let started = Instant::now();
    let mut req = QueryRequest::sql(f.sleep_statement.clone());
    req.timeout = Some(Duration::from_millis(300));
    assert_eq!(session.execute(req).await.err(), Some(DbError::Timeout));
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "contract: timeout did not stop the wait"
    );
    run(session, "SELECT 1").await; // still usable

    let started = Instant::now();
    let running = session.execute(QueryRequest::sql(f.sleep_statement.clone()));
    let canceller = async {
        sleep(Duration::from_millis(400)).await;
        session.cancel().await
    };
    let (result, cancelled) = futures::join!(running, canceller);
    must(cancelled, "cancel");
    assert_eq!(
        result.err(),
        Some(DbError::Cancelled),
        "contract: cancelled statement"
    );
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "contract: cancel did not interrupt"
    );
    run(session, "SELECT 1").await; // still usable
}

fn parent_changes(tree: &SchemaTree, changes: Vec<RowChange>) -> TableChanges {
    let (schema, parent) = tree
        .find_table("contract_parent")
        .unwrap_or_else(|| panic!("contract: contract_parent missing"));
    TableChanges {
        schema: Some(schema.to_owned()),
        table: parent.name.clone(),
        column_types: parent
            .columns
            .iter()
            .map(|c| (c.name.clone(), c.data_type.0.clone()))
            .collect(),
        changes,
    }
}

fn id(n: i64) -> Vec<(String, Value)> {
    vec![("id".into(), Value::Int(n))]
}

/// Edits keyed by primary key: update, set NULL, delete, atomic rollback, missing rows.
async fn row_changes(session: &dyn DbSession, f: &DriverFixture) {
    let tree = must(session.introspect(IntrospectScope::All).await, "introspect");

    // Rows 1..=5 exist from the previous step.
    let batch = parent_changes(
        &tree,
        vec![
            RowChange::Update {
                key: id(3),
                set: vec![
                    ("name".into(), Value::Text("renamed".into())),
                    ("note".into(), Value::Text("it's \"quoted\"; --".into())),
                ],
            },
            RowChange::Update {
                key: id(4),
                set: vec![("note".into(), Value::Null)],
            },
            RowChange::Delete { key: id(5) },
        ],
    );
    let outcome = must(session.apply_changes(batch).await, "apply changes");
    assert_eq!(outcome.applied, 3, "contract: applied count");
    assert_eq!(
        outcome.atomic, f.capabilities.atomic_changes,
        "contract: atomic flag"
    );

    let r = run(
        session,
        "SELECT id, name, note FROM contract_parent WHERE id >= 3 ORDER BY id",
    )
    .await;
    assert_eq!(
        r.rows,
        vec![
            vec![
                Value::Int(3),
                Value::Text("renamed".into()),
                Value::Text("it's \"quoted\"; --".into())
            ],
            vec![Value::Int(4), Value::Text("d".into()), Value::Null],
        ],
        "contract: edits (and the deleted row) are visible"
    );
    let untouched = run(session, "SELECT name FROM contract_parent WHERE id = 1").await;
    assert_eq!(
        untouched.rows,
        vec![vec![Value::Text("a".into())]],
        "contract: other rows untouched"
    );

    // A batch with a bad change must not leave the good one behind.
    if f.capabilities.atomic_changes {
        let bad = parent_changes(
            &tree,
            vec![
                RowChange::Update {
                    key: id(1),
                    set: vec![("name".into(), Value::Text("must-roll-back".into()))],
                },
                RowChange::Update {
                    key: id(2),
                    set: vec![("no_such_column".into(), Value::Text("x".into()))],
                },
            ],
        );
        // The unknown column is rejected before anything runs when the builder needs its type,
        // or by the database; either way nothing may be applied.
        assert!(
            session.apply_changes(bad).await.is_err(),
            "contract: a failing batch must fail"
        );
        let r = run(session, "SELECT name FROM contract_parent WHERE id = 1").await;
        assert_eq!(
            r.rows,
            vec![vec![Value::Text("a".into())]],
            "contract: rollback"
        );
    }

    if f.capabilities.detects_missing_rows {
        let missing = parent_changes(
            &tree,
            vec![RowChange::Update {
                key: id(999),
                set: vec![("name".into(), Value::Text("ghost".into()))],
            }],
        );
        assert!(
            session.apply_changes(missing).await.is_err(),
            "contract: an edit of a missing row must fail"
        );
    }
}

/// The `name` of rows 1, 2 and 3 of `contract_parent`, as the session sees them.
async fn names(session: &dyn DbSession) -> Vec<String> {
    run(
        session,
        "SELECT name FROM contract_parent WHERE id <= 3 ORDER BY id",
    )
    .await
    .rows
    .iter()
    .map(|r| r[0].display())
    .collect()
}

fn rename(tree: &SchemaTree, changes: &[(i64, Value)]) -> TableChanges {
    let changes = changes
        .iter()
        .map(|(n, name)| RowChange::Update {
            key: id(*n),
            set: vec![("name".into(), name.clone())],
        })
        .collect();
    parent_changes(tree, changes)
}

/// Edits while the user has a transaction of their own open: they become part of it, and only
/// the user ends it.
async fn row_changes_in_a_transaction(
    driver: &dyn DatabaseDriver,
    session: &dyn DbSession,
    f: &DriverFixture,
) {
    let tree = must(session.introspect(IntrospectScope::All).await, "introspect");
    let other = connect(driver, f).await;
    let other = other.as_ref();
    let text = |s: &str| Value::Text(s.into());
    let committed = names(other).await;
    assert_eq!(committed, ["a", "b", "renamed"]);

    // Right after `BEGIN`, before the user did anything else.
    run(session, "BEGIN").await;
    let outcome = must(
        session
            .apply_changes(rename(&tree, &[(2, text("edited"))]))
            .await,
        "apply in a transaction",
    );
    assert!(
        outcome.in_open_transaction,
        "contract: the outcome must say the changes are not committed"
    );
    assert_eq!(
        names(other).await,
        committed,
        "contract: applying must not commit the user's transaction"
    );
    run(
        session,
        "UPDATE contract_parent SET name = 'mine' WHERE id = 1",
    )
    .await;
    let mine = ["mine", "edited", "renamed"];
    assert_eq!(names(session).await, mine);

    // A batch fails as a whole (a missing row, then a refusal by the database) and leaves the
    // transaction as it was, still usable.
    for bad in [
        [(3, text("must-roll-back")), (999, text("ghost"))],
        [(3, text("must-roll-back")), (2, Value::Null)],
    ] {
        assert!(
            session.apply_changes(rename(&tree, &bad)).await.is_err(),
            "contract: a failing batch must fail"
        );
        assert_eq!(
            names(session).await,
            mine,
            "contract: only the batch is undone"
        );
        assert_eq!(names(other).await, committed, "contract: still open");
    }
    run(session, "ROLLBACK").await;
    assert_eq!(
        names(session).await,
        committed,
        "contract: the user's rollback takes the applied changes with it"
    );

    run(session, "BEGIN").await;
    must(
        session
            .apply_changes(rename(&tree, &[(2, text("kept"))]))
            .await,
        "apply in a second transaction",
    );
    run(session, "COMMIT").await;
    assert_eq!(names(other).await, ["a", "kept", "renamed"]);

    // With no transaction open the changes are committed at once, as before.
    let outcome = must(
        session
            .apply_changes(rename(&tree, &[(2, text("b"))]))
            .await,
        "apply after the transaction",
    );
    assert!(!outcome.in_open_transaction, "contract: committed at once");
    assert_eq!(names(other).await, committed);
}

/// Rows of `many_rows_statement`: several batches and a partial one.
pub const STREAM_ROWS: i64 = 3500;

/// Records what a stream delivers, and can stop or pause it after the first batch.
#[derive(Default)]
struct Collect {
    columns: Vec<Vec<ResultColumn>>,
    rows: u64,
    batches: Vec<usize>,
    /// The first value of every row (not kept past `STREAM_ROWS`).
    first: Vec<Value>,
    refuse_columns: bool,
    break_after_first: bool,
    /// Announced after the first batch, which then waits for the answer.
    pause: Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>,
}

#[async_trait]
impl RowSink for Collect {
    async fn columns(&mut self, columns: Vec<ResultColumn>) -> ControlFlow<()> {
        self.columns.push(columns);
        if self.refuse_columns {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }

    async fn rows(&mut self, rows: Vec<Vec<Value>>) -> ControlFlow<()> {
        assert_eq!(
            self.columns.len(),
            1,
            "contract: columns are announced once, before the rows"
        );
        assert!(
            !rows.is_empty() && rows.len() <= BATCH_ROWS,
            "contract: batch of {} rows",
            rows.len()
        );
        self.rows += rows.len() as u64;
        self.batches.push(rows.len());
        for row in rows {
            if self.first.len() < STREAM_ROWS as usize {
                self.first.push(row[0].clone());
            }
        }
        if let Some((reached, resume)) = self.pause.take() {
            let _ = reached.send(());
            let _ = resume.await;
        }
        if self.break_after_first {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    }
}

async fn stream(
    session: &dyn DbSession,
    sql: &str,
    limit: Option<u32>,
    sink: &mut Collect,
) -> Result<StreamOutcome, DbError> {
    let mut req = QueryRequest::sql(sql);
    req.row_limit = limit;
    session.stream(req, sink).await
}

/// The session must answer correctly, not with leftovers of the abandoned statement.
async fn assert_usable(session: &dyn DbSession, after: &str) {
    match session
        .execute(QueryRequest::sql("SELECT 41 + 1 AS answer"))
        .await
    {
        Ok(r) => assert_eq!(
            r.rows,
            vec![vec![Value::Int(42)]],
            "contract: stale result after {after}"
        ),
        Err(e) => panic!("contract: session unusable after {after}: {e:?}"),
    }
}

async fn streaming(session: &dyn DbSession, f: &DriverFixture, sleep: &Sleeper) {
    let mut all = Collect::default();
    let outcome = must(
        stream(session, &f.many_rows_statement, None, &mut all).await,
        "stream",
    );
    assert_eq!(
        outcome,
        StreamOutcome {
            rows: STREAM_ROWS as u64,
            truncated: false
        }
    );
    assert_eq!(all.columns.len(), 1);
    assert_eq!(all.columns[0][0].name, "n", "contract: column names");
    assert!(
        !all.columns[0][0].data_type.0.is_empty(),
        "contract: column types"
    );
    assert!(all.batches.len() >= 4, "contract: {:?}", all.batches);
    assert_eq!(
        all.first,
        (1..=STREAM_ROWS).map(Value::Int).collect::<Vec<_>>(),
        "contract: every row, in order"
    );

    for (limit, rows, truncated) in [
        (1500, 1500, true),
        (STREAM_ROWS as u32, STREAM_ROWS as u64, false),
    ] {
        let mut some = Collect::default();
        let outcome = must(
            stream(session, &f.many_rows_statement, Some(limit), &mut some).await,
            "limited stream",
        );
        assert_eq!(outcome, StreamOutcome { rows, truncated }, "limit {limit}");
        assert_eq!(some.rows, rows);
        assert_usable(session, "a limited stream").await;
    }

    let mut empty = Collect::default();
    let outcome = must(
        stream(
            session,
            "SELECT id, name FROM contract_parent WHERE id < 0",
            None,
            &mut empty,
        )
        .await,
        "empty stream",
    );
    assert_eq!((outcome.rows, empty.rows), (0, 0));
    let names: Vec<_> = empty.columns[0].iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        ["id", "name"],
        "contract: columns of an empty result"
    );

    // The sink stops early.
    let started = Instant::now();
    let mut stopped = Collect {
        break_after_first: true,
        ..Collect::default()
    };
    let outcome = must(
        stream(session, &f.huge_statement, None, &mut stopped).await,
        "stream stopped by its sink",
    );
    assert_eq!(outcome.rows, stopped.rows);
    assert_eq!(stopped.batches.len(), 1);
    assert_usable(session, "a sink that broke off").await;
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "contract: the rest of the result was not abandoned"
    );

    // Cancel midway.
    let started = Instant::now();
    let (reached_tx, reached) = oneshot::channel();
    let (resume, resume_rx) = oneshot::channel();
    let mut paused = Collect {
        pause: Some((reached_tx, resume_rx)),
        ..Collect::default()
    };
    let running = stream(session, &f.huge_statement, None, &mut paused);
    let canceller = async {
        must(reached.await, "first batch");
        must(session.cancel().await, "cancel a stream");
        let _ = resume.send(());
    };
    let (result, ()) = futures::join!(running, canceller);
    assert_eq!(result.err(), Some(DbError::Cancelled), "contract: cancel");
    assert_usable(session, "a cancelled stream").await;
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "contract: cancel did not stop the stream"
    );

    // Cancel while nothing has arrived yet.
    let started = Instant::now();
    let mut waiting = Collect::default();
    let running = stream(session, &f.sleep_statement, None, &mut waiting);
    let canceller = async {
        sleep(Duration::from_millis(600)).await;
        session.cancel().await
    };
    let (result, cancelled) = futures::join!(running, canceller);
    must(cancelled, "cancel");
    assert_eq!(result.err(), Some(DbError::Cancelled), "contract: cancel");
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_usable(session, "a cancel before the first row").await;

    // An error after rows have started.
    let mut failing = Collect::default();
    match stream(session, &f.failing_statement, None, &mut failing).await {
        Err(DbError::Query(_)) => {}
        other => panic!(
            "contract: a failing stream gave {other:?} after {} rows",
            failing.rows
        ),
    }
    assert!(
        failing.rows >= BATCH_ROWS as u64,
        "contract: the failing statement must fail midway, got {} rows",
        failing.rows
    );
    assert_usable(session, "an error midway").await;

    match stream(session, "SELEKT nonsense", None, &mut Collect::default()).await {
        Err(DbError::Query(_)) => {}
        other => panic!("contract: syntax error gave {other:?}"),
    }
    assert_usable(session, "a stream that never started").await;

    // A statement without a result set.
    let count = "SELECT count(*) FROM contract_parent";
    let before = run(session, count).await.rows;
    let insert = "INSERT INTO contract_parent (id, name) VALUES (100, 'streamed')";
    if f.capabilities.describes_statements {
        let mut refusing = Collect {
            refuse_columns: true,
            ..Collect::default()
        };
        must(
            stream(session, insert, None, &mut refusing).await,
            "refused statement",
        );
        assert_eq!(refusing.columns, vec![Vec::new()]);
        assert_eq!(
            run(session, count).await.rows,
            before,
            "contract: a refused statement must not run"
        );
    }
    let mut accepting = Collect::default();
    must(
        stream(session, insert, None, &mut accepting).await,
        "statement without rows",
    );
    assert_eq!(accepting.columns, vec![Vec::new()]);
    assert_ne!(run(session, count).await.rows, before);
}
