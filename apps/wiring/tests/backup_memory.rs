//! Backing up and restoring a database much larger than the memory Fathom may use. A binary of
//! its own, because the measuring allocator counts the whole process; one test, so that nothing
//! else is measured with it. PostgreSQL and ClickHouse need Docker or Podman.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::alloc::System;
use std::sync::Arc;

use application::ports::Tools;
use backup_support::{Admin, Harness};
use cap::Cap;
use db_sqlite::SqliteDriver;
use domain::{BackupContent, ConnectionProfile, DriverKind, QueryRequest};
use test_support::backup_contract::BackupHarness;

#[global_allocator]
static ALLOCATOR: Cap<System> = Cap::new(System, usize::MAX);

const MIB: usize = 1024 * 1024;
const BUDGET: usize = 48 * MIB;
/// What the stored data file must at least be, so that keeping it in memory would show.
const LARGE: u64 = 3 * BUDGET as u64;

/// Fills `source` and then backs it up and restores it, measuring each.
async fn measure(name: &str, harness: &Harness, source: &str, target: &str, fill: &[&str]) {
    harness.fresh_database(source).await;
    let session = harness.connect(source).await;
    for sql in fill {
        session.execute(QueryRequest::sql(*sql)).await.expect(sql);
    }
    session.close().await;

    let peak = |from: usize| ALLOCATOR.max_allocated().saturating_sub(from);
    // The maximum never goes down, so an earlier, higher peak would only make this stricter.
    let before = ALLOCATOR.max_allocated();
    let start = ALLOCATOR.allocated();
    let backup = harness
        .backup(source, BackupContent::Full, &[])
        .await
        .expect("backup");
    let backed_up = peak(start);
    let size = harness.manifest(&backup).await.size;
    assert!(
        size >= LARGE,
        "{name}: the backup ({} MiB) must be much larger than the budget",
        size as usize / MIB
    );
    harness
        .restore(&backup, target, true, None)
        .await
        .expect("restore");
    let restored = peak(start);
    eprintln!(
        "{name}: {} MiB stored, peak over the start {} KiB backing up, {} KiB with the restore \
         (earlier peak {} KiB)",
        size as usize / MIB,
        backed_up / 1024,
        restored / 1024,
        before / 1024,
    );
    assert!(
        restored < BUDGET,
        "{name}: took {} MiB of memory",
        restored / MIB
    );
}

async fn sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let file = |name: &str| dir.path().join(name).display().to_string();
    let source = file("big.db");
    let mut profile = ConnectionProfile::new("lite", DriverKind::new("sqlite"), "local");
    profile.database = Some(source.clone());
    let harness = Harness::new(
        Arc::new(SqliteDriver::new()),
        profile,
        None,
        Admin::File,
        &Tools::default(),
        None,
    )
    .await;
    measure(
        "sqlite",
        &harness,
        &source,
        &file("copy.db"),
        &[
            "CREATE TABLE t (b BLOB)",
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 40000) \
             INSERT INTO t SELECT randomblob(4096) FROM n",
        ],
    )
    .await;
}

#[cfg(feature = "containers")]
mod servers {
    use super::backup_support::{in_container, no_containers_left, tools};
    use application::ports::DatabaseDriver;
    use db_clickhouse::ClickHouseDriver;
    use db_postgres::PostgresDriver;
    use testcontainers_modules::clickhouse::ClickHouse;
    use testcontainers_modules::postgres::Postgres;
    use testcontainers_modules::testcontainers::ImageExt;
    use testcontainers_modules::testcontainers::runners::AsyncRunner;

    use super::*;

    pub async fn postgres() {
        let container = Postgres::default()
            .with_tag("18")
            .start()
            .await
            .expect("start postgres");
        let mut profile = ConnectionProfile::new("p", DriverKind::new("postgres"), "127.0.0.1");
        profile.port = Some(container.get_host_port_ipv4(5432).await.expect("port"));
        profile.username = "postgres".into();
        profile.options.insert("sslmode".into(), "disable".into());
        let tool = |program: &str| {
            in_container("docker.io/library/postgres:18", "PGPASSWORD", &[], program)
        };
        let harness = Harness::new(
            Arc::new(PostgresDriver::new()) as Arc<dyn DatabaseDriver>,
            profile,
            Some("postgres"),
            Admin::Server {
                database: "postgres",
                quote: '"',
                drop: "DROP DATABASE IF EXISTS {name}",
                create: "CREATE DATABASE {name}",
            },
            &tools(&[
                ("pg_dump", tool("pg_dump")),
                ("pg_restore", tool("pg_restore")),
            ]),
            None,
        )
        .await;
        measure(
            "postgres",
            &harness,
            "big",
            "copy",
            &[
                "CREATE TABLE t (v text)",
                "INSERT INTO t SELECT string_agg(md5(random()::text), '') \
                 FROM generate_series(1, 9000000) i GROUP BY i % 300000",
            ],
        )
        .await;
        no_containers_left().await;
    }

    pub async fn clickhouse() {
        let container = ClickHouse::default()
            .with_tag("latest")
            .with_env_var("CLICKHOUSE_PASSWORD", "test")
            .start()
            .await
            .expect("start clickhouse");
        let mut profile = ConnectionProfile::new("c", DriverKind::new("clickhouse"), "127.0.0.1");
        profile.port = Some(container.get_host_port_ipv4(8123).await.expect("port"));
        profile.username = "default".into();
        let harness = Harness::new(
            Arc::new(ClickHouseDriver::new()),
            profile,
            Some("test"),
            Admin::Server {
                database: "default",
                quote: '`',
                drop: "DROP DATABASE IF EXISTS {name} SYNC",
                create: "CREATE DATABASE {name}",
            },
            &Tools::default(),
            None,
        )
        .await;
        measure(
            "clickhouse",
            &harness,
            "big",
            "copy",
            &[
                "CREATE TABLE big.t (v String) ENGINE = MergeTree ORDER BY tuple()",
                "INSERT INTO big.t SELECT randomPrintableASCII(1000) FROM numbers(300000)",
            ],
        )
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_backup_and_restore_need_little_memory() {
    sqlite().await;
    #[cfg(feature = "containers")]
    {
        servers::postgres().await;
        servers::clickhouse().await;
    }
}
