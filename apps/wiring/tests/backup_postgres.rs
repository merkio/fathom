//! The backup contract against PostgreSQL (needs Docker or Podman), with `pg_dump`,
//! `pg_restore` and `psql` run from the server's own image (`FATHOM_TEST_IMAGE_TAG`).
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::sync::Arc;

use application::ports::{BackupEngine, Tools};
use backup_support::{Admin, Harness, in_container, no_containers_left, tools};
use db_postgres::{PostgresBackup, PostgresDriver};
use domain::{ConnectionProfile, DriverKind, TableName};
use test_support::backup_contract::{Scenario, run_backup_contract};
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, ImageExt};

const PASSWORD: &str = "postgres";

fn tag() -> String {
    std::env::var("FATHOM_TEST_IMAGE_TAG").unwrap_or_else(|_| "18".into())
}

fn image_tools() -> Tools {
    let image = format!("docker.io/library/postgres:{}", tag());
    let tool = |program: &str| in_container(&image, "PGPASSWORD", &[], program);
    tools(&[
        ("pg_dump", tool("pg_dump")),
        ("pg_restore", tool("pg_restore")),
        ("psql", tool("psql")),
    ])
}

async fn server() -> (ContainerAsync<Postgres>, ConnectionProfile) {
    let container = Postgres::default()
        .with_tag(tag())
        .start()
        .await
        .expect("start postgres");
    let mut profile = ConnectionProfile::new("p g/1", DriverKind::new("postgres"), "127.0.0.1");
    profile.port = Some(container.get_host_port_ipv4(5432).await.expect("port"));
    profile.username = "postgres".into();
    profile.database = Some("postgres".into());
    profile.options.insert("sslmode".into(), "disable".into());
    (container, profile)
}

async fn harness(profile: ConnectionProfile) -> Harness {
    Harness::new(
        Arc::new(PostgresDriver::new()),
        profile,
        Some(PASSWORD),
        Admin::Server {
            database: "postgres",
            quote: '"',
            drop: "DROP DATABASE IF EXISTS {name} WITH (FORCE)",
            create: "CREATE DATABASE {name}",
        },
        &image_tools(),
        None,
    )
    .await
}

fn scenario() -> Scenario {
    let setup = [
        "CREATE TYPE mood AS ENUM ('sad', 'happy')",
        "CREATE SCHEMA \"Other Schema\"",
        "CREATE SEQUENCE seq_custom START 100 INCREMENT 5",
        "SELECT nextval('seq_custom'), nextval('seq_custom')",
        "CREATE TABLE \"--t\" (id serial PRIMARY KEY, \"a b\"\"c\" text, bin bytea, d date, \
         ts timestamptz, big numeric(60,20), i8 bigint, f float8, b boolean, j jsonb, m mood, \
         arr int[], u uuid, gen int GENERATED ALWAYS AS (id * 2) STORED)",
        "INSERT INTO \"--t\" (\"a b\"\"c\", bin, d, ts, big, i8, f, b, j, m, arr, u) VALUES \
         (E'héllo ✓ 日本 \\\\ \\t\\n \\\\. ''quote''', '\\x00ff0a', '2026-12-31', \
          '2026-01-02 03:04:05.123456+02', 1234567890123456789012345678901234567890.12345678901234567890, \
          9223372036854775807, 0.1, true, '{\"k\": [1, null]}', 'happy', '{1,NULL,3}', \
          '6f1b8a0e-0f6e-4c9b-9b7e-8c9f1d2e3a4b'), \
         (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL), \
         ('', '', '0001-01-01', '1969-12-31 23:59:59+00', -0.00000000000000000001, \
          -9223372036854775808, -1e308, false, 'null', 'sad', '{}', NULL)",
        "CREATE TABLE \"Other Schema\".child (id int PRIMARY KEY, parent int REFERENCES \"--t\" (id), \
         note text CHECK (note <> 'no'))",
        "INSERT INTO \"Other Schema\".child VALUES (1, 1, 'a'), (2, NULL, NULL)",
        "CREATE TABLE \"Other Schema\".\"-o\" (id serial PRIMARY KEY, t text)",
        "INSERT INTO \"Other Schema\".\"-o\" (t) VALUES ('x'), (NULL)",
        "CREATE TABLE empty (x int)",
        "CREATE TABLE log (n int)",
        "CREATE INDEX \"idx weird\" ON \"--t\" (\"a b\"\"c\")",
        "CREATE UNIQUE INDEX uniq_u ON \"--t\" (u) WHERE u IS NOT NULL",
        "CREATE FUNCTION note_child() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO public.log VALUES (NEW.id); RETURN NEW; END $$",
        "CREATE TRIGGER trg AFTER INSERT ON \"Other Schema\".child FOR EACH ROW \
         EXECUTE FUNCTION note_child()",
        "INSERT INTO \"Other Schema\".child VALUES (3, 1, 'c')",
        "CREATE VIEW v AS SELECT id, \"a b\"\"c\" FROM \"--t\"",
        "CREATE MATERIALIZED VIEW mv AS SELECT count(*) AS n FROM \"--t\"",
        "CREATE TABLE parted (k int, v text) PARTITION BY RANGE (k)",
        "CREATE TABLE parted_low PARTITION OF parted FOR VALUES FROM (0) TO (100)",
        "INSERT INTO parted VALUES (1, 'one'), (2, 'two')",
    ];
    let queries = [
        "SELECT * FROM \"--t\" ORDER BY id",
        "SELECT * FROM \"Other Schema\".child ORDER BY id",
        "SELECT * FROM \"Other Schema\".\"-o\" ORDER BY id",
        "SELECT * FROM empty",
        "SELECT * FROM log ORDER BY n",
        "SELECT * FROM v ORDER BY id",
        "SELECT * FROM mv",
        "SELECT * FROM parted ORDER BY k",
        "SELECT last_value, is_called FROM seq_custom",
        "SELECT last_value, is_called FROM \"--t_id_seq\"",
        "SELECT tgname::text, pg_get_triggerdef(oid) FROM pg_trigger WHERE NOT tgisinternal ORDER BY 1",
        "SELECT proname::text, prosrc FROM pg_proc WHERE pronamespace = 'public'::regnamespace ORDER BY 1",
        "SELECT schemaname::text, indexname::text, indexdef FROM pg_indexes \
         WHERE schemaname NOT IN ('pg_catalog') ORDER BY 1, 2",
        "SELECT conname::text, pg_get_constraintdef(oid) FROM pg_constraint \
         WHERE connamespace NOT IN ('pg_catalog'::regnamespace, 'information_schema'::regnamespace) \
         ORDER BY 1, 2",
        "SELECT pg_get_viewdef('v'::regclass), pg_get_viewdef('mv'::regclass)",
        "SELECT column_name::text, generation_expression::text FROM information_schema.columns \
         WHERE table_name = '--t' AND is_generated = 'ALWAYS'",
        "SELECT enumlabel::text FROM pg_enum ORDER BY enumsortorder",
    ];
    Scenario {
        database: "source a b\"c".into(),
        restored: "--foo".into(),
        third: "third db".into(),
        setup: setup.map(str::to_owned).into(),
        queries: queries.map(str::to_owned).into(),
        tables: [
            "\"--t\"",
            "\"Other Schema\".child",
            "empty",
            "log",
            "parted",
        ]
        .map(str::to_owned)
        .into(),
        table_reference: |_, table| table.to_owned(),
        refilled: Vec::new(),
        chosen: vec![
            TableName::new("Other Schema", "-o"),
            TableName::new("public", "parted"),
        ],
        left_out: Some("log".into()),
        private: ["127.0.0.1", "password", "user"].map(str::to_owned).into(),
        authenticates: true,
        change: "DELETE FROM log".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn postgres_passes_the_backup_contract() {
    let (_container, profile) = server().await;
    let harness = harness(profile).await;
    let capabilities = PostgresBackup::new(
        Arc::new(tool_process::ProcessRunner::new()),
        Tools::default(),
    )
    .capabilities();
    run_backup_contract(&harness, &scenario(), &capabilities).await;
    no_containers_left().await;
}
