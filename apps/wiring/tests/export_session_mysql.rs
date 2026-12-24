//! An export contains what the tab sees, also when the tab's session holds what a new one does
//! not. Against a real MySQL or MariaDB (`FATHOM_TEST_FLAVOR=mariadb`; needs Docker).
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::sync::Arc;

use client_core::{ExportOutcome, ExportSource};
use common::{App, done};
use db_mysql::MySqlDriver;
use domain::{ConnectionProfile, DriverKind, Value};
use testcontainers_modules::testcontainers::ImageExt;
use testcontainers_modules::testcontainers::runners::AsyncRunner;

async fn server() -> (Box<dyn std::any::Any>, ConnectionProfile) {
    let mariadb = std::env::var("FATHOM_TEST_FLAVOR").is_ok_and(|f| f == "mariadb");
    let tag = std::env::var("FATHOM_TEST_IMAGE_TAG")
        .unwrap_or_else(|_| if mariadb { "11" } else { "8.4" }.into());
    let (container, port): (Box<dyn std::any::Any>, u16) = if mariadb {
        let c = testcontainers_modules::mariadb::Mariadb::default()
            .with_tag(tag)
            .start()
            .await
            .expect("start mariadb");
        let port = c.get_host_port_ipv4(3306).await.expect("port");
        (Box::new(c), port)
    } else {
        let c = testcontainers_modules::mysql::Mysql::default()
            .with_tag(tag)
            .start()
            .await
            .expect("start mysql");
        let port = c.get_host_port_ipv4(3306).await.expect("port");
        (Box::new(c), port)
    };
    let mut profile = ConnectionProfile::new("m", DriverKind::new("mysql"), "127.0.0.1");
    profile.port = Some(port);
    profile.username = "root".into();
    profile.database = Some("test".into());
    (container, profile)
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_see_the_tabs_temporary_table() {
    let (_container, profile) = server().await;
    let mut app = App::connect(Arc::new(MySqlDriver::new()), profile, None, None);
    app.run("CREATE TABLE t (v varchar(20))");
    app.run("INSERT INTO t VALUES ('permanent')");
    // A temporary table hides the permanent one of the same name, for this session only.
    app.run("CREATE TEMPORARY TABLE t (v varchar(20))");
    app.run("INSERT INTO t VALUES ('temporary')");
    let waited = "SELECT @@session.net_write_timeout";
    let before = app.values(waited);

    app.run("SELECT v FROM t");
    let export = app.export_query("SELECT v FROM t");
    assert!(done(&export) && export.in_tab_session, "{export:?}");
    assert_eq!(export.rows, ["temporary"]);
    let export = app.export_table("test", "t");
    assert_eq!(export.rows, ["temporary"], "{export:?}");
    assert_eq!(app.values(waited), before, "the session is as it was");

    // Cancelling midway keeps the temporary table and the open transaction.
    // (`START TRANSACTION` cannot be sent: the driver prepares every statement.)
    app.run("SET autocommit = 0");
    app.run("INSERT INTO t VALUES ('uncommitted')");
    let big = "WITH d AS (SELECT 0 AS n UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL \
               SELECT 3 UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 UNION ALL \
               SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) \
               SELECT t.v FROM t, d a, d b, d c, d e, d f";
    app.run(big);
    let job = app.start(ExportSource::Query(big.into()));
    let cancelled = app.finish(job, true);
    assert_eq!(cancelled.outcome, ExportOutcome::Cancelled, "{cancelled:?}");
    app.assert_no_partial_files();
    assert_eq!(app.values("SELECT count(*) FROM t"), [Value::Int(2)]);
    assert_eq!(app.values(waited), before);
    app.run("ROLLBACK");
    assert_eq!(app.values("SELECT count(*) FROM t"), [Value::Int(1)]);
}
