//! What a user with few rights sees of a server's databases.
#![cfg(feature = "integration")]
#![allow(clippy::expect_used)]

mod common;

use db_clickhouse::ClickHouseDriver;
use domain::QueryRequest;
use ports::{DatabaseDriver, DbSession, IntrospectScope};
use secrecy::SecretString;

async fn run(session: &dyn DbSession, sql: &str) {
    session
        .execute(QueryRequest::sql(sql))
        .await
        .unwrap_or_else(|e| panic!("`{sql}` failed: {e}"));
}

#[tokio::test(flavor = "multi_thread")]
async fn databases_without_rights_are_not_listed() {
    const GRANTED: &str = "fathom_granted";
    const HIDDEN: &str = "fathom_hidden";
    let s = common::server().await;
    let driver = ClickHouseDriver::new();
    let (profile, password) = common::profile_for(&s);
    let admin = driver
        .connect(&profile, Some(password))
        .await
        .expect("admin");
    let teardown = [
        format!("DROP DATABASE IF EXISTS {GRANTED}"),
        format!("DROP DATABASE IF EXISTS {HIDDEN}"),
        "DROP USER IF EXISTS fathom_restricted".to_owned(),
    ];
    for sql in &teardown {
        run(admin.as_ref(), sql).await;
    }
    run(
        admin.as_ref(),
        "CREATE USER fathom_restricted IDENTIFIED WITH plaintext_password BY 'Few-rights-1'",
    )
    .await;
    run(admin.as_ref(), &format!("CREATE DATABASE {GRANTED}")).await;
    run(admin.as_ref(), &format!("CREATE DATABASE {HIDDEN}")).await;
    run(
        admin.as_ref(),
        &format!("GRANT SELECT ON {GRANTED}.* TO fathom_restricted"),
    )
    .await;

    let mut restricted = profile.clone();
    restricted.username = "fathom_restricted".into();
    restricted.database = None;
    let session = driver
        .connect(&restricted, Some(SecretString::from("Few-rights-1")))
        .await
        .expect("connect without naming a database");
    let list = session.list_databases().await.expect("list");
    let find = |name: &str| list.databases.iter().find(|d| d.name == name);
    // Empty, and listed all the same.
    assert!(find(GRANTED).is_some_and(|d| d.accessible && !d.system));
    assert!(find(HIDDEN).is_none(), "{list:?}");
    assert!(
        list.databases
            .iter()
            .filter(|d| !d.system && d.name != "default")
            .all(|d| d.name == GRANTED),
        "{list:?}"
    );
    run(
        admin.as_ref(),
        &format!("CREATE TABLE {GRANTED}.t (id Int32) ENGINE = MergeTree ORDER BY id"),
    )
    .await;
    // Rights on a database are enough to see its tables.
    let tree = session
        .introspect(IntrospectScope::All)
        .await
        .expect("introspect with few rights");
    assert!(tree.tables().any(|(s, t)| s == GRANTED && t.name == "t"));
    session.close().await;

    for sql in &teardown {
        run(admin.as_ref(), sql).await;
    }
    admin.close().await;
}
