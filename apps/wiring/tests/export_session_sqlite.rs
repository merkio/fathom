//! An export contains what the tab sees, also when the tab's session holds what a new one does
//! not: temporary tables and uncommitted rows (SQLite; see the other files for the servers).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use common::{App, done};
use db_sqlite::SqliteDriver;
use domain::{ConnectionProfile, DriverKind};

#[tokio::test(flavor = "multi_thread")]
async fn temporary_tables_and_uncommitted_rows_are_exported_from_the_tabs_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut profile = ConnectionProfile::new("s", DriverKind::new("sqlite"), "local file");
    profile.database = Some(dir.path().join("s.db").display().to_string());
    profile.options.insert("create".into(), "true".into());
    let mut app = App::connect(Arc::new(SqliteDriver::new()), profile, None, None);

    app.run("CREATE TABLE t (v text)");
    app.run("INSERT INTO t VALUES ('committed')");
    app.run("BEGIN");
    app.run("INSERT INTO t VALUES ('uncommitted')");
    app.run("SELECT v FROM t");
    let export = app.export_query("SELECT v FROM t");
    assert!(done(&export) && export.in_tab_session, "{export:?}");
    assert_eq!(export.rows, ["committed", "uncommitted"]);
    let table = app.export_table("main", "t");
    assert_eq!(table.rows, ["committed", "uncommitted"]);

    app.run("ROLLBACK");
    app.run("CREATE TEMP TABLE t (v text)");
    app.run("INSERT INTO t VALUES ('temporary')");
    app.run("SELECT v FROM t");
    let export = app.export_query("SELECT v FROM t");
    assert_eq!(export.rows, ["temporary"], "{export:?}");
}
