//! Runs the shared `DatabaseDriver` contract against a real PostgreSQL.
//!
//! Enable with `--features integration` and point at a server through environment variables:
//! `FATHOM_TEST_PG_HOST`, `_PORT`, `_USER`, `_PASSWORD`, `_DB` (host and password required).
//! With `--features containers` a server is started through Docker instead.
#![cfg(feature = "integration")]

mod common;

use std::sync::Arc;
use std::time::Duration;

use db_postgres::PostgresDriver;
use secrecy::SecretString;
use test_support::driver_contract::{
    Capabilities, DriverFixture, Sleeper, run_database_driver_contract,
};

#[tokio::test(flavor = "multi_thread")]
async fn postgres_passes_the_driver_contract() {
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
            "CREATE TABLE contract_parent (id integer PRIMARY KEY, name text NOT NULL, note text)"
                .into(),
            "CREATE TABLE contract_child (id integer PRIMARY KEY, \
             parent_id integer REFERENCES contract_parent(id), label text)"
                .into(),
            "CREATE INDEX contract_child_parent_idx ON contract_child (parent_id)".into(),
        ],
        teardown: vec![
            "DROP TABLE IF EXISTS contract_child".into(),
            "DROP TABLE IF EXISTS contract_parent".into(),
        ],
        sleep_statement: "SELECT pg_sleep(30)".into(),
        many_rows_statement: "SELECT g AS n, 'row ' || g AS label FROM generate_series(1, 3500) g"
            .into(),
        huge_statement: "SELECT g AS n FROM generate_series(1, 3000000) g".into(),
        failing_statement: "SELECT g + 0 * (1 / (g - 5000)) AS n FROM generate_series(1, 6000) g"
            .into(),
        capabilities: Capabilities::default(),
    };
    let sleep: Sleeper = Arc::new(|d: Duration| Box::pin(tokio::time::sleep(d)));
    run_database_driver_contract(&PostgresDriver::new(), &fixture, sleep).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn foreign_tables_and_the_search_path_are_introspected() {
    use ports::{DatabaseDriver, IntrospectScope};

    let s = common::server().await;
    let (profile, password) = common::profile_for(&s);
    let session = PostgresDriver::new()
        .connect(&profile, Some(password))
        .await
        .expect("connect");
    let schema = format!("path_{}", uuid::Uuid::new_v4().simple());
    let run = async |sql: String| {
        session
            .execute(domain::QueryRequest::sql(sql.clone()))
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    };
    run(format!("CREATE SCHEMA {schema}")).await;
    run("CREATE EXTENSION IF NOT EXISTS postgres_fdw".into()).await;
    run(format!(
        "CREATE SERVER {schema} FOREIGN DATA WRAPPER postgres_fdw"
    ))
    .await;
    run(format!(
        "CREATE FOREIGN TABLE {schema}.far (id int) SERVER {schema}"
    ))
    .await;
    run(format!("SET search_path TO {schema}, public")).await;

    let tree = session
        .introspect(IntrospectScope::All)
        .await
        .expect("introspect");
    let found = tree.tables().any(|(s, t)| s == schema && t.name == "far");

    run(format!("DROP SERVER {schema} CASCADE")).await;
    run(format!("DROP SCHEMA {schema} CASCADE")).await;
    session.close().await;
    assert!(found, "foreign table missing");
    assert_eq!(tree.search_path, [schema.as_str(), "public"]);
}
