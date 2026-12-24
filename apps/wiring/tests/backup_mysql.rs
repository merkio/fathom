//! The backup contract against MySQL or MariaDB (`FATHOM_TEST_FLAVOR=mariadb`; needs Docker or
//! Podman), with the dump tool and the client run from the server's own image.
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::any::Any;
use std::sync::Arc;

use application::ports::{BackupEngine, Tools};
use backup_support::{Admin, Harness, in_container, no_containers_left, tools};
use db_mysql::{MySqlBackup, MySqlDriver};
use domain::{ConnectionProfile, DriverKind, TableName};
use test_support::backup_contract::{Scenario, run_backup_contract};
use testcontainers_modules::testcontainers::ImageExt;
use testcontainers_modules::testcontainers::runners::AsyncRunner;

const PASSWORD: &str = "root-secret-9b1c";

fn mariadb() -> bool {
    std::env::var("FATHOM_TEST_FLAVOR").is_ok_and(|f| f == "mariadb")
}

fn tag() -> String {
    std::env::var("FATHOM_TEST_IMAGE_TAG")
        .unwrap_or_else(|_| if mariadb() { "11" } else { "8.4" }.into())
}

fn image_tools() -> Tools {
    let flavor = if mariadb() { "mariadb" } else { "mysql" };
    let image = format!("docker.io/library/{flavor}:{}", tag());
    let tool = |program: &str| in_container(&image, "MYSQL_PWD", &[], program);
    if mariadb() {
        tools(&[
            ("mariadb_dump", tool("mariadb-dump")),
            ("mariadb", tool("mariadb")),
        ])
    } else {
        tools(&[("mysqldump", tool("mysqldump")), ("mysql", tool("mysql"))])
    }
}

async fn server() -> (Box<dyn Any>, ConnectionProfile) {
    let (container, port): (Box<dyn Any>, u16) = if mariadb() {
        let c = testcontainers_modules::mariadb::Mariadb::default()
            .with_tag(tag())
            .with_env_var("MARIADB_ROOT_PASSWORD", PASSWORD)
            .start()
            .await
            .expect("start mariadb");
        let port = c.get_host_port_ipv4(3306).await.expect("port");
        (Box::new(c), port)
    } else {
        let c = testcontainers_modules::mysql::Mysql::default()
            .with_tag(tag())
            .with_env_var("MYSQL_ROOT_PASSWORD", PASSWORD)
            .start()
            .await
            .expect("start mysql");
        let port = c.get_host_port_ipv4(3306).await.expect("port");
        (Box::new(c), port)
    };
    let mut profile = ConnectionProfile::new("my sql", DriverKind::new("mysql"), "127.0.0.1");
    profile.port = Some(port);
    profile.username = "root".into();
    profile.database = Some("test".into());
    (container, profile)
}

async fn harness(profile: ConnectionProfile) -> Harness {
    Harness::new(
        Arc::new(MySqlDriver::new()),
        profile,
        Some(PASSWORD),
        Admin::Server {
            database: "test",
            quote: '`',
            drop: "DROP DATABASE IF EXISTS {name}",
            create: "CREATE DATABASE {name} CHARACTER SET utf8mb4",
        },
        &image_tools(),
        None,
    )
    .await
}

fn scenario() -> Scenario {
    let setup = [
        "CREATE TABLE `--t` (id int AUTO_INCREMENT PRIMARY KEY, `a b\"c` varchar(200), \
         bin varbinary(32), bl blob, d date, ts datetime(6), stamp timestamp NULL, \
         big decimal(60,20), u bigint unsigned, i8 bigint, f double, j json, bits bit(8), \
         e enum('a','b'), gen int GENERATED ALWAYS AS (char_length(e)) STORED, \
         virt int GENERATED ALWAYS AS (length(bin)) VIRTUAL) CHARACTER SET utf8mb4",
        "INSERT INTO `--t` (`a b\"c`, bin, bl, d, ts, stamp, big, u, i8, f, j, bits, e) VALUES \
         ('héllo ✓ 日本 \\\\ \\t\\n\\0 \\\\! ''quote''', x'00ff0a', x'000d0a1a5c21', '2026-12-31', \
          '2026-01-02 03:04:05.123456', '2026-01-02 03:04:05', \
          1234567890123456789012345678901234567890.12345678901234567890, \
          18446744073709551615, 9223372036854775807, 0.1, '{\"k\": [1, null]}', b'10100101', 'b'), \
         (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL), \
         ('', x'', x'', '1000-01-01', '9999-12-31 23:59:59.999999', NULL, \
          -0.00000000000000000001, 0, -9223372036854775808, -1e308, 'null', b'0', 'a')",
        "CREATE TABLE child (id int PRIMARY KEY, parent int, note text, \
         FOREIGN KEY (parent) REFERENCES `--t` (id))",
        "CREATE TABLE `-o` (id int PRIMARY KEY, t text)",
        "INSERT INTO `-o` VALUES (1, 'x'), (2, NULL)",
        "CREATE TABLE `empty` (x int)",
        "CREATE TABLE log (n int)",
        "CREATE INDEX `idx weird` ON `--t` (`a b\"c`)",
        "CREATE VIEW v AS SELECT id, `a b\"c` FROM `--t`",
        "CREATE TRIGGER trg AFTER INSERT ON child FOR EACH ROW INSERT INTO log VALUES (NEW.id)",
        "INSERT INTO child VALUES (1, 1, 'a'), (2, NULL, NULL), (3, 1, 'c')",
        "CREATE PROCEDURE `proc one`() BEGIN SELECT 1; SELECT 'two;'; END",
        "CREATE FUNCTION twice(x int) RETURNS int DETERMINISTIC RETURN x * 2",
        "CREATE EVENT ev ON SCHEDULE EVERY 1 DAY DISABLE DO INSERT INTO log VALUES (0)",
    ];
    let queries = [
        "SELECT * FROM `--t` ORDER BY id",
        "SELECT * FROM child ORDER BY id",
        "SELECT * FROM `-o` ORDER BY id",
        "SELECT * FROM `empty`",
        "SELECT * FROM log ORDER BY n",
        "SELECT * FROM v ORDER BY id",
        "SELECT CAST(TRIGGER_NAME AS CHAR), CAST(ACTION_STATEMENT AS CHAR) \
         FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = DATABASE() ORDER BY 1",
        "SELECT CAST(ROUTINE_NAME AS CHAR), CAST(ROUTINE_DEFINITION AS CHAR) \
         FROM information_schema.ROUTINES WHERE ROUTINE_SCHEMA = DATABASE() ORDER BY 1",
        "SELECT CAST(EVENT_NAME AS CHAR), CAST(EVENT_DEFINITION AS CHAR), CAST(STATUS AS CHAR) \
         FROM information_schema.EVENTS WHERE EVENT_SCHEMA = DATABASE() ORDER BY 1",
        "SELECT CAST(COLUMN_NAME AS CHAR), CAST(GENERATION_EXPRESSION AS CHAR), \
         CAST(EXTRA AS CHAR) FROM information_schema.COLUMNS \
         WHERE TABLE_SCHEMA = DATABASE() AND TABLE_NAME = '--t' ORDER BY ORDINAL_POSITION",
        "SELECT twice(21)",
    ];
    Scenario {
        database: "source a b\"c".into(),
        restored: "--foo".into(),
        third: "third db".into(),
        setup: setup.map(str::to_owned).into(),
        queries: queries.map(str::to_owned).into(),
        tables: ["`--t`", "child", "`-o`", "`empty`", "log"]
            .map(str::to_owned)
            .into(),
        // Triggers cannot be switched off.
        refilled: vec!["log".into()],
        table_reference: |database, table| {
            format!("`{}`.{table}", database.replace('`', "``"))
        },
        chosen: vec![
            TableName::new("source a b\"c", "--t"),
            TableName::new("source a b\"c", "-o"),
        ],
        left_out: Some("log".into()),
        private: ["127.0.0.1", "root", PASSWORD].map(str::to_owned).into(),
        authenticates: true,
        change: "DELETE FROM log".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn mysql_passes_the_backup_contract() {
    let (_container, profile) = server().await;
    let harness = harness(profile).await;
    let capabilities = MySqlBackup::new(
        Arc::new(tool_process::ProcessRunner::new()),
        Tools::default(),
    )
    .capabilities();
    run_backup_contract(&harness, &scenario(), &capabilities).await;
    no_containers_left().await;
}
