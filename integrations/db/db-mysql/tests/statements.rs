//! Statements the prepared-statement protocol refuses (error 1295) must work in a tab all the
//! same: transaction control, table locks, `USE`, `HANDLER`, routine definitions.
//!
//! Which ones a server refuses differs between MySQL and MariaDB; all of them must work on
//! both. Needs a server, like the contract test.
#![cfg(feature = "integration")]
#![allow(clippy::expect_used)] // test helpers

mod common;

use std::time::Duration;

use db_mysql::MySqlDriver;
use domain::{QueryRequest, QueryResult, RowChange, TableChanges, Value};
use ports::{DatabaseDriver, DbError, DbSession};

async fn exec(s: &dyn DbSession, sql: &str) -> QueryResult {
    s.execute(QueryRequest::sql(sql))
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e:?}"))
}

async fn count(s: &dyn DbSession) -> Value {
    exec(s, "SELECT count(*) FROM fathom_tx").await.rows[0][0].clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn statements_the_prepared_protocol_refuses_work() {
    let server = common::server().await;
    let (profile, password) = common::profile_for(&server);
    let driver = MySqlDriver::new();
    let connect = || async {
        driver
            .connect(&profile, Some(password.clone()))
            .await
            .expect("connect")
    };
    let a = connect().await;
    let b = connect().await;
    let (a, b) = (a.as_ref(), b.as_ref());
    exec(a, "DROP TABLE IF EXISTS fathom_tx").await;
    exec(
        a,
        "CREATE TABLE fathom_tx (id int PRIMARY KEY, price decimal(8,2), at datetime) \
         ENGINE=InnoDB",
    )
    .await;

    // A transaction of the user's own, ended both ways.
    for begin in [
        "BEGIN",
        "START TRANSACTION",
        "start transaction with consistent snapshot",
    ] {
        exec(a, begin).await;
        exec(a, "INSERT INTO fathom_tx VALUES (1, 1.50, NULL)").await;
        assert_eq!(count(b).await, Value::Int(0), "{begin}: not committed");
        exec(a, "ROLLBACK").await;
        assert_eq!(count(a).await, Value::Int(0), "{begin}: rolled back");
    }
    exec(a, "BEGIN").await;
    exec(
        a,
        "INSERT INTO fathom_tx VALUES (1, 1.50, '2026-01-02 03:04:05')",
    )
    .await;
    exec(a, "SAVEPOINT one").await;
    exec(a, "INSERT INTO fathom_tx VALUES (2, 2.50, NULL)").await;
    exec(a, "ROLLBACK TO SAVEPOINT one").await;
    exec(a, "RELEASE SAVEPOINT one").await;
    exec(a, "COMMIT").await;
    assert_eq!(count(b).await, Value::Int(1), "committed");

    // Rows from a refused statement are typed, and the row limit applies to them.
    exec(a, "INSERT INTO fathom_tx VALUES (2, NULL, NULL)").await;
    exec(a, "HANDLER fathom_tx OPEN").await;
    let typed = exec(a, "SELECT id, price, at FROM fathom_tx WHERE id = 1").await;
    let handled = exec(a, "HANDLER fathom_tx READ `PRIMARY` FIRST").await;
    assert_eq!(handled.rows, typed.rows, "the same values either way");
    assert_eq!(handled.rows_affected, None);
    let mut limited = QueryRequest::sql("HANDLER fathom_tx READ `PRIMARY` FIRST LIMIT 2");
    limited.row_limit = Some(1);
    let limited = a.execute(limited).await.expect("limited");
    assert_eq!(limited.rows.len(), 1);
    assert!(limited.truncated);
    exec(a, "HANDLER fathom_tx CLOSE").await;

    // Timeout and cancel, on a statement waiting for another session's lock.
    exec(a, "LOCK TABLES fathom_tx WRITE").await;
    let mut waiting = QueryRequest::sql("LOCK TABLES fathom_tx WRITE");
    waiting.timeout = Some(Duration::from_millis(500));
    assert_eq!(b.execute(waiting).await.err(), Some(DbError::Timeout));
    exec(b, "SELECT 1").await;
    let locking = b.execute(QueryRequest::sql("LOCK TABLES fathom_tx WRITE"));
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        b.cancel().await
    };
    let (locked, cancelled) = tokio::join!(locking, cancel);
    cancelled.expect("cancel");
    assert_eq!(locked.err(), Some(DbError::Cancelled));
    exec(a, "UNLOCK TABLES").await;
    exec(b, "SELECT 1").await;

    exec(a, "DROP PROCEDURE IF EXISTS fathom_proc").await;
    exec(
        a,
        "CREATE PROCEDURE fathom_proc() BEGIN SELECT 1; SELECT 2; END",
    )
    .await;
    exec(a, "DROP PROCEDURE fathom_proc").await;

    exec(a, &format!("USE {}", server.database)).await;

    // Errors of refused statements are reported as usual, and several statements at once stay
    // refused.
    for bad in [
        "HANDLER no_such_table OPEN",
        "BEGIN; DELETE FROM fathom_tx",
    ] {
        let err = a.execute(QueryRequest::sql(bad)).await.err();
        assert!(matches!(err, Some(DbError::Query(_))), "{bad}: {err:?}");
    }
    assert_eq!(count(a).await, Value::Int(2));

    exec(a, "DROP TABLE fathom_tx").await;
}

fn set_price(rows: &[i32], price: &str) -> TableChanges {
    TableChanges {
        schema: None,
        table: "fathom_edit".into(),
        column_types: vec![],
        changes: rows
            .iter()
            .map(|id| RowChange::Update {
                key: vec![("id".into(), Value::Int(i64::from(*id)))],
                set: vec![("price".into(), Value::Text(price.into()))],
            })
            .collect(),
    }
}

/// What `BEGIN` does not cover: a transaction opened by turning `autocommit` off, and one the
/// server ends itself while the edits are applied.
#[tokio::test(flavor = "multi_thread")]
async fn row_edits_without_begin_and_after_a_deadlock() {
    let server = common::server().await;
    let (profile, password) = common::profile_for(&server);
    let driver = MySqlDriver::new();
    let connect = || async {
        driver
            .connect(&profile, Some(password.clone()))
            .await
            .expect("connect")
    };
    let a = connect().await;
    let b = connect().await;
    let (a, b) = (a.as_ref(), b.as_ref());
    exec(a, "DROP TABLE IF EXISTS fathom_edit").await;
    exec(
        a,
        "CREATE TABLE fathom_edit (id int PRIMARY KEY, price int NOT NULL) ENGINE=InnoDB",
    )
    .await;
    let values: Vec<String> = (1..=50).map(|i| format!("({i}, 0)")).collect();
    exec(
        a,
        &format!("INSERT INTO fathom_edit VALUES {}", values.join(",")),
    )
    .await;
    let price = |id: i32| format!("SELECT price FROM fathom_edit WHERE id = {id}");

    exec(a, "SET autocommit = 0").await;
    let outcome = a.apply_changes(set_price(&[1], "7")).await.expect("apply");
    assert!(outcome.in_open_transaction);
    assert_eq!(exec(b, &price(1)).await.rows[0][0], Value::Int(0));
    exec(a, "ROLLBACK").await;
    exec(a, "SET autocommit = 1").await;
    assert_eq!(exec(a, &price(1)).await.rows[0][0], Value::Int(0));

    // `a` holds row 1, `b` holds many others and waits for row 1; the edit then asks for one
    // of `b`'s rows. The server picks the lighter transaction, `a`'s, and ends all of it.
    exec(a, "BEGIN").await;
    exec(a, "UPDATE fathom_edit SET price = 1 WHERE id = 1").await;
    exec(b, "BEGIN").await;
    exec(b, "UPDATE fathom_edit SET price = 2 WHERE id > 1").await;
    let waiting = b.execute(QueryRequest::sql(
        "UPDATE fathom_edit SET price = 2 WHERE id = 1",
    ));
    let applying = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        a.apply_changes(set_price(&[2], "9")).await
    };
    let (waited, applied) = tokio::join!(waiting, applying);
    waited.expect("b gets the row");
    let err = applied.err();
    assert!(
        matches!(&err, Some(DbError::Query(m))
            if m.contains("rolled back your whole open transaction")),
        "{err:?}"
    );
    exec(b, "ROLLBACK").await;
    assert_eq!(exec(a, &price(1)).await.rows[0][0], Value::Int(0));
    exec(a, "DROP TABLE fathom_edit").await;
}
