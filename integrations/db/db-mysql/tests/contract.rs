//! Runs the shared `DatabaseDriver` contract against a real MySQL or MariaDB.
//!
//! Enable with `--features integration` and point at a server through environment variables
//! (see `common/mod.rs`), or use `--features containers` to start one through Docker.
#![cfg(feature = "integration")]

mod common;

use std::sync::Arc;
use std::time::Duration;

use db_mysql::MySqlDriver;
use secrecy::SecretString;
use test_support::driver_contract::{
    Capabilities, DriverFixture, Sleeper, run_database_driver_contract,
};

#[tokio::test(flavor = "multi_thread")]
async fn mysql_passes_the_driver_contract() {
    let s = common::server().await;
    let (profile, password) = common::profile_for(&s);
    // Nothing listens on port 1.
    let mut unreachable = profile.clone();
    unreachable.port = Some(1);

    let fixture = DriverFixture {
        profile,
        password: Some(password),
        wrong_password: Some(SecretString::from("definitely-not-the-password")),
        unreachable,
        setup: vec![
            "CREATE TABLE contract_parent (id int PRIMARY KEY, name varchar(100) NOT NULL, note varchar(100)) ENGINE=InnoDB".into(),
            "CREATE TABLE contract_child (id int PRIMARY KEY, parent_id int, label varchar(100), \
             CONSTRAINT contract_child_fk FOREIGN KEY (parent_id) REFERENCES contract_parent(id)) ENGINE=InnoDB"
                .into(),
            "CREATE INDEX contract_child_parent_idx ON contract_child (parent_id)".into(),
            // 6000 rows for the streaming checks (recursive queries stop at 1000 by default).
            "CREATE TABLE contract_numbers (n int PRIMARY KEY) ENGINE=InnoDB".into(),
            "INSERT INTO contract_numbers \
             WITH d AS (SELECT 0 AS v UNION ALL SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3 \
                        UNION ALL SELECT 4 UNION ALL SELECT 5 UNION ALL SELECT 6 \
                        UNION ALL SELECT 7 UNION ALL SELECT 8 UNION ALL SELECT 9) \
             SELECT a.v + 10 * b.v + 100 * c.v + 1000 * e.v + 1 FROM d a, d b, d c, d e \
             WHERE e.v < 6"
                .into(),
        ],
        teardown: vec![
            "DROP TABLE IF EXISTS contract_child".into(),
            "DROP TABLE IF EXISTS contract_parent".into(),
            "DROP TABLE IF EXISTS contract_numbers".into(),
        ],
        sleep_statement: "SELECT SLEEP(30)".into(),
        many_rows_statement: "SELECT n, concat('row ', n) AS label FROM contract_numbers \
                              WHERE n <= 3500 ORDER BY n"
            .into(),
        huge_statement: "SELECT a.n FROM contract_numbers a CROSS JOIN contract_numbers b".into(),
        // The subquery is only found to return two rows when row 5000 needs it.
        failing_statement: "SELECT if(n = 5000, (SELECT 1 UNION SELECT 2), n) AS n \
                            FROM contract_numbers"
            .into(),
        capabilities: Capabilities::default(),
    };
    let sleep: Sleeper = Arc::new(|d: Duration| Box::pin(tokio::time::sleep(d)));
    run_database_driver_contract(&MySqlDriver::new(), &fixture, sleep).await;
}
