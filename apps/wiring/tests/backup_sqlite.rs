//! The backup contract against SQLite, through the whole application.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::sync::Arc;

use application::ports::{BackupEngine, Tools};
use backup_support::{Admin, Harness};
use db_sqlite::{SqliteBackup, SqliteDriver};
use domain::{ConnectionProfile, DriverKind};
use test_support::backup_contract::{Scenario, run_backup_contract};

fn scenario(dir: &std::path::Path) -> Scenario {
    let file = |name: &str| dir.join(name).display().to_string();
    let setup = [
        "CREATE TABLE \"--t\" (id INTEGER PRIMARY KEY AUTOINCREMENT, \"a b\"\"c\" TEXT, \
         bin BLOB, d DATE, big INTEGER, f REAL, gen INTEGER GENERATED ALWAYS AS (id * 2) STORED)",
        "INSERT INTO \"--t\" (\"a b\"\"c\", bin, d, big, f) VALUES \
         ('héllo ✓ 日本', x'00ff10', '2026-12-31', 9223372036854775807, 0.1), \
         (NULL, NULL, NULL, -9223372036854775808, NULL), ('', x'', '0001-01-01', 0, -1e308)",
        "CREATE TABLE child (id INTEGER PRIMARY KEY, parent INTEGER REFERENCES \"--t\" (id))",
        "INSERT INTO child VALUES (1, 1), (2, NULL)",
        "CREATE TABLE empty (x INTEGER)",
        "CREATE TABLE log (n INTEGER)",
        "CREATE INDEX \"idx weird\" ON \"--t\" (\"a b\"\"c\")",
        "CREATE VIEW v AS SELECT id, \"a b\"\"c\" FROM \"--t\"",
        "CREATE TRIGGER trg AFTER INSERT ON child BEGIN INSERT INTO log VALUES (new.id); END",
        "INSERT INTO child VALUES (3, 2)",
    ];
    let queries = [
        "SELECT * FROM \"--t\" ORDER BY id",
        "SELECT * FROM child ORDER BY id",
        "SELECT * FROM empty",
        "SELECT * FROM log ORDER BY n",
        "SELECT * FROM v ORDER BY id",
        "SELECT * FROM sqlite_sequence",
        "SELECT type, name, sql FROM sqlite_master ORDER BY type, name",
    ];
    Scenario {
        database: file("source a b\"c.db"),
        restored: file("--foo.db"),
        third: file("third one.db"),
        setup: setup.map(str::to_owned).into(),
        queries: queries.map(str::to_owned).into(),
        tables: ["\"--t\"", "child", "empty", "log"]
            .map(str::to_owned)
            .into(),
        table_reference: |_, table| table.to_owned(),
        refilled: Vec::new(),
        chosen: Vec::new(),
        left_out: None,
        private: Vec::new(),
        authenticates: false,
        change: "DELETE FROM child".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sqlite_passes_the_backup_contract() {
    let dir = tempfile::tempdir().unwrap();
    let scenario = scenario(dir.path());
    let mut profile = ConnectionProfile::new("lite", DriverKind::new("sqlite"), "local");
    profile.database = Some(scenario.database.clone());
    profile.options.insert("create".into(), "true".into());
    let harness = Harness::new(
        Arc::new(SqliteDriver::new()),
        profile,
        None,
        Admin::File,
        &Tools::default(),
        None,
    )
    .await;
    run_backup_contract(&harness, &scenario, &SqliteBackup::new().capabilities()).await;
}
