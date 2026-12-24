//! What a user with few rights sees of a server's databases.
#![cfg(feature = "integration")]
#![allow(clippy::expect_used)]

mod common;

use db_postgres::PostgresDriver;
use domain::QueryRequest;
use ports::{DatabaseDriver, DbSession};
use secrecy::SecretString;

async fn run(session: &dyn DbSession, sql: &str) {
    session
        .execute(QueryRequest::sql(sql))
        .await
        .unwrap_or_else(|e| panic!("`{sql}` failed: {e}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_database_without_connect_is_listed_as_not_accessible() {
    const ROLE: &str = "fathom_restricted";
    const HIDDEN: &str = "fathom_no_connect";
    let s = common::server().await;
    let driver = PostgresDriver::new();
    let (profile, password) = common::profile_for(&s);
    let admin = driver
        .connect(&profile, Some(password))
        .await
        .expect("admin");
    let teardown = [
        format!("DROP DATABASE IF EXISTS {HIDDEN}"),
        format!("DROP ROLE IF EXISTS {ROLE}"),
    ];
    for sql in &teardown {
        run(admin.as_ref(), sql).await;
    }
    run(
        admin.as_ref(),
        &format!("CREATE ROLE {ROLE} LOGIN PASSWORD 'few-rights'"),
    )
    .await;
    run(admin.as_ref(), &format!("CREATE DATABASE {HIDDEN}")).await;
    run(
        admin.as_ref(),
        &format!("REVOKE CONNECT ON DATABASE {HIDDEN} FROM PUBLIC"),
    )
    .await;

    let mut restricted = profile.clone();
    restricted.username = ROLE.into();
    let secret = || Some(SecretString::from("few-rights"));
    // No database is named after the role: the driver falls back to `postgres`.
    restricted.database = None;
    let session = driver
        .connect(&restricted, secret())
        .await
        .expect("connect without naming a database");
    let list = session.list_databases().await.expect("list");
    assert_eq!(list.current.as_deref(), Some("postgres"));
    let find = |name: &str| list.databases.iter().find(|d| d.name == name);
    assert!(find(HIDDEN).is_some_and(|d| !d.accessible && !d.system));
    assert!(find("postgres").is_some_and(|d| d.accessible));
    assert!(find("template1").is_some_and(|d| d.system));
    assert!(find("template0").is_some_and(|d| d.system && !d.accessible));
    session.close().await;

    restricted.database = Some(HIDDEN.into());
    assert!(driver.connect(&restricted, secret()).await.is_err());

    for sql in &teardown {
        run(admin.as_ref(), sql).await;
    }
    admin.close().await;
}
