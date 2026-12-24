//! An export contains what the tab sees, also when the tab's session holds what a new one does
//! not. Against a real PostgreSQL (needs Docker).
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use client_core::{ExportOutcome, ExportSource};
use common::{App, done};
use db_postgres::PostgresDriver;
use domain::{ConnectionProfile, DriverKind, Value};
use secrecy::SecretString;
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, ImageExt};

async fn server() -> (ContainerAsync<Postgres>, ConnectionProfile) {
    let tag = std::env::var("FATHOM_TEST_IMAGE_TAG").unwrap_or_else(|_| "18".into());
    let container = Postgres::default()
        .with_tag(tag)
        .start()
        .await
        .expect("start postgres");
    let mut profile = ConnectionProfile::new("p", DriverKind::new("postgres"), "127.0.0.1");
    profile.port = Some(container.get_host_port_ipv4(5432).await.expect("port"));
    profile.username = "postgres".into();
    profile.database = Some("postgres".into());
    profile.options.insert("sslmode".into(), "disable".into());
    (container, profile)
}

fn app(profile: ConnectionProfile, max_rows: Option<u32>) -> App {
    App::connect(
        Arc::new(PostgresDriver::new()),
        profile,
        Some(SecretString::from("postgres")),
        max_rows,
    )
}

fn text(v: &str) -> Value {
    Value::Text(v.into())
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_see_the_tabs_search_path_and_uncommitted_rows() {
    let (_container, profile) = server().await;
    let mut app = app(profile, None);
    app.run("CREATE TABLE public.t (v text)");
    app.run("INSERT INTO public.t VALUES ('from public')");
    app.run("CREATE SCHEMA other");
    app.run("CREATE TABLE other.t (v text)");
    app.run("INSERT INTO other.t VALUES ('from other')");

    // The same table name in two schemas: the changed search_path decides.
    app.run("SET search_path = other");
    assert_eq!(app.values("SELECT v FROM t"), [text("from other")]);
    let export = app.export_query("SELECT v FROM t");
    assert!(done(&export) && export.in_tab_session, "{export:?}");
    assert_eq!(export.rows, ["from other"]);

    // Uncommitted rows, for the query and for the whole table.
    app.run("BEGIN");
    app.run("INSERT INTO t VALUES ('uncommitted')");
    app.run("SELECT v FROM t ORDER BY v");
    let export = app.export_query("SELECT v FROM t ORDER BY v");
    assert_eq!(export.rows, ["from other", "uncommitted"], "{export:?}");
    let export = app.export_table("other", "t");
    assert!(export.in_tab_session);
    assert_eq!(export.rows, ["from other", "uncommitted"], "{export:?}");

    // Cancelling an export midway must not abort the transaction.
    let big = "SELECT v FROM t, generate_series(1, 1000000)";
    app.run(big);
    let job = app.start(ExportSource::Query(big.into()));
    let cancelled = app.finish(job, true);
    assert_eq!(cancelled.outcome, ExportOutcome::Cancelled);
    assert!(cancelled.rows.is_empty());
    app.assert_no_partial_files();
    assert_eq!(
        app.values("SELECT count(*) FROM t"),
        [Value::Int(2)],
        "the transaction is alive and keeps its row"
    );

    // Nor must one that fails: it ran fine, then another tab added the row it cannot take.
    app.run("CREATE TABLE d (n int)");
    app.run("INSERT INTO d VALUES (1)");
    app.run("SELECT 1 / n FROM d");
    app.run_in(2, "INSERT INTO d VALUES (0)");
    let failed = app.export_query("SELECT 1 / n FROM d");
    assert!(
        matches!(&failed.outcome, ExportOutcome::Failed(m) if m.contains("division")),
        "{failed:?}"
    );
    assert_eq!(app.values("SELECT count(*) FROM t"), [Value::Int(2)]);

    app.run("ROLLBACK");
    assert_eq!(app.values("SELECT count(*) FROM t"), [Value::Int(1)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_truncated_export_keeps_the_open_transaction_too() {
    let (_container, profile) = server().await;
    let mut app = app(profile, Some(10));
    app.run("CREATE TABLE t (v int)");
    app.run("BEGIN");
    app.run("INSERT INTO t SELECT g FROM generate_series(1, 5000) g");
    app.run("SELECT v FROM t");
    let export = app.export_query("SELECT v FROM t");
    assert!(
        matches!(&export.outcome, ExportOutcome::Done(d) if d.truncated),
        "{export:?}"
    );
    assert_eq!(app.values("SELECT count(*) FROM t"), [Value::Int(5000)]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_is_not_executed_a_second_time() {
    let (_container, profile) = server().await;
    let mut app = app(profile, None);
    app.run("CREATE TABLE t (v int)");
    app.run("INSERT INTO t VALUES (1), (2)");
    let delete = "DELETE FROM t RETURNING v";
    assert_eq!(app.run(delete).rows.len(), 2);
    app.run("INSERT INTO t VALUES (3)");
    // The tab shows the deleted rows; asking to export the statement must not delete again.
    app.run(delete);
    app.run("INSERT INTO t VALUES (4)");
    app.run(delete);
    let export = app.export_query(delete);
    assert!(
        matches!(&export.outcome, ExportOutcome::Failed(m) if m.contains("rows on screen")),
        "{export:?}"
    );
    app.run("INSERT INTO t VALUES (5)");
    assert_eq!(app.values("SELECT count(*) FROM t"), [Value::Int(1)]);
}
