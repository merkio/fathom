//! The backup contract against ClickHouse (needs Docker or Podman).
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::sync::Arc;

use application::ports::{BackupEngine, Tools};
use backup_support::{Admin, Harness};
use db_clickhouse::{ClickHouseBackup, ClickHouseDriver};
use domain::{ConnectionProfile, DriverKind, TableName};
use test_support::backup_contract::{Scenario, run_backup_contract};
use testcontainers_modules::clickhouse::ClickHouse;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, ImageExt};

const PASSWORD: &str = "click-secret-4e2a";

async fn server() -> (ContainerAsync<ClickHouse>, ConnectionProfile) {
    let tag = std::env::var("FATHOM_TEST_IMAGE_TAG").unwrap_or_else(|_| "latest".into());
    let container = ClickHouse::default()
        .with_tag(tag)
        .with_env_var("CLICKHOUSE_PASSWORD", PASSWORD)
        .with_env_var("CLICKHOUSE_DEFAULT_ACCESS_MANAGEMENT", "1")
        .start()
        .await
        .expect("start clickhouse");
    let mut profile =
        ConnectionProfile::new("click", DriverKind::new("clickhouse"), "127.0.0.1");
    profile.port = Some(container.get_host_port_ipv4(8123).await.expect("port"));
    profile.username = "default".into();
    profile.database = Some("default".into());
    (container, profile)
}

fn scenario() -> Scenario {
    let setup = [
        "CREATE TABLE `{db}`.`--t` (id UInt64, `a b\"c` Nullable(String), bin String, d Date32, \
         ts DateTime64(6, 'UTC'), big Decimal(76, 20), i Int256, f Float64, \
         arr Array(Nullable(Int32)), lc LowCardinality(String), m Map(String, UInt32), \
         e Enum8('a' = 1, 'b' = 2), tup Tuple(x Int8, y String), \
         mat UInt64 MATERIALIZED id * 2, stamp DateTime MATERIALIZED now(), \
         al UInt64 ALIAS id + 1, eph String EPHEMERAL, up String DEFAULT upper(eph)) \
         ENGINE = MergeTree PARTITION BY toYYYYMM(d) ORDER BY id",
        "CREATE MATERIALIZED VIEW `{db}`.own_mv ENGINE = SummingMergeTree ORDER BY k AS \
         SELECT id % 2 AS k, count() AS n FROM `{db}`.`--t` GROUP BY k",
        "CREATE TABLE `{db}`.tgt (id UInt64) ENGINE = MergeTree ORDER BY id",
        "CREATE MATERIALIZED VIEW `{db}`.to_mv TO `{db}`.tgt AS SELECT id FROM `{db}`.`--t`",
        "INSERT INTO `{db}`.`--t` (id, `a b\"c`, bin, d, ts, big, i, f, arr, lc, m, e, tup, eph) \
         VALUES (1, 'héllo ✓ 日本 \\\\ \\t\\n\\0 \\'quote\\'', unhex('00ff0a'), '2149-06-06', \
         '2026-01-02 03:04:05.123456', '1234567890123456789012345678901234567890.12345678901234567890', \
         '-57896044618658097711785492504343953926634992332820282019728792003956564819968', 0.1, \
         [1, NULL, 3], 'x', map('k', 1), 'b', (1, 'y'), 'eph'), \
         (2, NULL, '', '1900-01-01', '1970-01-01 00:00:00', 0, 0, -1e308, [], '', map(), 'a', \
         (0, ''), '')",
        "INSERT INTO `{db}`.`--t` (id) SELECT number + 10 FROM numbers(100000)",
        "CREATE TABLE `{db}`.`-o` (id UInt64, t String) ENGINE = Log",
        "INSERT INTO `{db}`.`-o` VALUES (1, 'x'), (2, '')",
        "CREATE TABLE `{db}`.mem (x UInt8) ENGINE = TinyLog",
        "INSERT INTO `{db}`.mem VALUES (1)",
        "CREATE TABLE `{db}`.empty (x Int32) ENGINE = MergeTree ORDER BY x",
        "CREATE VIEW `{db}`.z_view AS SELECT id, `a b\"c` FROM `{db}`.`--t`",
        "CREATE VIEW `{db}`.a_view AS SELECT * FROM `{db}`.z_view",
        "CREATE TABLE `{db}`.dist ENGINE = Distributed(default, currentDatabase(), 'tgt') \
         AS `{db}`.tgt",
        "CREATE DICTIONARY `{db}`.dic (id UInt64, t String) PRIMARY KEY id \
         SOURCE(CLICKHOUSE(TABLE '-o' DB '{db}' USER 'default' PASSWORD 'click-secret-4e2a')) \
         LAYOUT(FLAT()) LIFETIME(0)",
        "CREATE TABLE `{db}`.uses_dict (id UInt64, t String DEFAULT dictGet('{db}.dic', 't', id)) \
         ENGINE = MergeTree ORDER BY id",
        "INSERT INTO `{db}`.uses_dict (id, t) VALUES (1, 'set')",
    ];
    let queries = [
        "SELECT *, mat, stamp, al FROM `{db}`.`--t` ORDER BY id LIMIT 20",
        "SELECT count(), sum(cityHash64(*)), sum(mat) FROM `{db}`.`--t`",
        "SELECT * FROM `{db}`.`-o` ORDER BY id",
        "SELECT * FROM `{db}`.mem",
        "SELECT * FROM `{db}`.uses_dict",
        "SELECT k, sum(n) FROM `{db}`.own_mv GROUP BY k ORDER BY k",
        "SELECT count(), sum(id) FROM `{db}`.tgt",
        "SELECT count(), sum(id) FROM `{db}`.a_view",
        "SELECT name, engine FROM system.tables WHERE database = '{db}' \
         AND name NOT LIKE '.inner%' ORDER BY name",
    ];
    Scenario {
        database: "source a b\"c".into(),
        restored: "--foo".into(),
        third: "third db".into(),
        setup: setup.map(str::to_owned).into(),
        queries: queries.map(str::to_owned).into(),
        tables: ["`--t`", "`-o`", "mem", "empty", "tgt", "uses_dict"]
            .map(str::to_owned)
            .into(),
        // The view that writes into it cannot be switched off.
        refilled: vec!["tgt".into()],
        table_reference: |database, table| {
            format!("`{}`.{table}", database.replace('`', "\\`"))
        },
        chosen: vec![
            TableName::new("source a b\"c", "--t"),
            TableName::new("source a b\"c", "-o"),
        ],
        left_out: Some("empty".into()),
        private: ["127.0.0.1", "\"default\"", PASSWORD].map(str::to_owned).into(),
        authenticates: true,
        change: "TRUNCATE TABLE `{db}`.mem".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn clickhouse_passes_the_backup_contract() {
    let (_container, profile) = server().await;
    let harness = Harness::new(
        Arc::new(ClickHouseDriver::new()),
        profile,
        Some(PASSWORD),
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
    run_backup_contract(
        &harness,
        &scenario(),
        &ClickHouseBackup::new().capabilities(),
    )
    .await;
}
