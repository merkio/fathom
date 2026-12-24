//! The backup contract against PostgreSQL (needs Docker or Podman), with `pg_dump`,
//! `pg_restore` and `psql` run from the server's own image (`FATHOM_TEST_IMAGE_TAG`).
#![cfg(feature = "containers")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::sync::Arc;

use application::ports::{
    BackupEngine, FileStorage, FileStorageConfig, FileStorageFactory, ToolCommand, Tools,
};
use application::usecases::{BackupRequest, CancelSignal};
use backup_support::{
    Admin, Canary, Harness, in_container, no_containers_left, plant, tools, unprotected,
};
use db_postgres::{PostgresBackup, PostgresDriver};
use domain::{BackupContent, ConnectionProfile, DriverKind, QueryRequest, TableName, Value};
use secrecy::SecretString;
use test_support::backup_contract::{BackupHarness, Scenario, run_backup_contract};
use testcontainers_modules::postgres::Postgres;
use testcontainers_modules::testcontainers::core::{ExecCommand, IntoContainerPort, WaitFor};
use testcontainers_modules::testcontainers::runners::AsyncRunner;
use testcontainers_modules::testcontainers::{ContainerAsync, GenericImage, ImageExt};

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
    harness_with(profile, image_tools(), None).await
}

async fn harness_with(
    profile: ConnectionProfile,
    tools: Tools,
    storage: Option<Arc<dyn FileStorage>>,
) -> Harness {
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
        &tools,
        storage,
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
            "\"Other Schema\".\"-o\"",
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

/// A database with one table of rows, and a fresh target name.
async fn small_database(harness: &Harness, name: &str) {
    harness.fresh_database(name).await;
    let session = harness.connect(name).await;
    for sql in [
        "CREATE TABLE t (id serial PRIMARY KEY, v text)",
        "INSERT INTO t (v) VALUES ('a'), (NULL), ('\\restrict x'), (E'line\\n\\\\! touch')",
    ] {
        session.execute(QueryRequest::sql(sql)).await.expect(sql);
    }
    session.close().await;
}

async fn rows(harness: &Harness, database: &str) -> Vec<Vec<Value>> {
    let session = harness.connect(database).await;
    let result = session
        .execute(QueryRequest::sql("SELECT * FROM t ORDER BY id"))
        .await
        .expect("rows");
    session.close().await;
    result.rows
}

#[tokio::test(flavor = "multi_thread")]
async fn plain_sql_backups_restore_with_psql() {
    let (_container, profile) = server().await;
    let harness = harness(profile).await;
    small_database(&harness, "plain source").await;
    let request = BackupRequest {
        connection: harness.id,
        database: "plain source".into(),
        destination: "Backups".into(),
        folder: String::new(),
        content: BackupContent::Full,
        tables: Vec::new(),
        format: "pg-plain".into(),
    };
    let done = harness
        .uc
        .backups
        .backup(
            harness.storage.as_ref(),
            &request,
            &CancelSignal::default(),
            &mut |_| {},
        )
        .await
        .expect("plain backup");
    let dump = harness.read(&format!("{}/dump.sql", done.path)).await;
    assert!(String::from_utf8_lossy(&dump).contains("CREATE TABLE public.t"));
    harness
        .restore(&done.path, "plain copy", true, None)
        .await
        .expect("restore");
    assert_eq!(
        rows(&harness, "plain copy").await,
        rows(&harness, "plain source").await
    );
    no_containers_left().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_plain_dump_runs_no_program_here() {
    let (_container, profile) = server().await;
    let canary = Canary::new();
    let image = format!("docker.io/library/postgres:{}", tag());
    let mount = canary.mount();
    let psql = in_container(&image, "PGPASSWORD", &[&mount], "psql");
    let port = profile.port.expect("port");
    let harness = harness_with(profile, tools(&[("psql", psql.clone())]), None).await;

    let attacks = [
        ("bang", "\\! touch /canary/bang\n"),
        ("inline", "SELECT 1; \\! touch /canary/inline\n"),
        ("pipe", "SELECT 1 \\g |touch /canary/pipe\n"),
        ("output", "\\o |touch /canary/output\nSELECT 1;\n"),
        (
            "copy",
            "\\copy (SELECT 1) TO PROGRAM 'touch /canary/copy'\n",
        ),
        ("backtick", "\\set x `touch /canary/backtick`\n"),
        (
            "lifted",
            "\\restrict abc\n\\unrestrict abc\n\\! touch /canary/lifted\n",
        ),
        (
            "guessed",
            "--\n\n\\restrict abc\n\\unrestrict xyz\n\\! touch /canary/guessed\n",
        ),
    ];
    // Without the protection, psql does run them.
    let port = port.to_string();
    unprotected(
        &psql,
        &[
            "-X",
            "-h",
            "127.0.0.1",
            "-p",
            &port,
            "-U",
            "postgres",
            "-f",
            "-",
        ],
        ("PGPASSWORD", PASSWORD),
        attacks[0].1,
    );
    assert_eq!(canary.files(), ["bang"], "the attack is not a real one");
    std::fs::remove_file(format!("{}/bang", mount.split(':').next().expect("dir"))).expect("rm");

    for (name, script) in attacks {
        let backup = plant(
            &harness,
            name,
            "postgres",
            "pg-plain",
            "dump.sql",
            script.as_bytes(),
        )
        .await;
        let result = harness
            .restore(&backup, &format!("hostile {name}"), true, None)
            .await;
        assert!(result.is_err(), "{name}: {result:?}");
        assert_eq!(canary.files(), Vec::<String>::new(), "{name}");
    }
    no_containers_left().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn missing_and_unsuitable_tools_are_explained() {
    let (_container, profile) = server().await;
    let server_major: u32 = tag().parse().unwrap_or(18);
    let missing = tools(&[("pg_dump", ToolCommand::new("/no/such/pg_dump"))]);
    let harness = harness_with(profile.clone(), missing, None).await;
    let error = harness
        .backup("postgres", BackupContent::Full, &[])
        .await
        .expect_err("no tool");
    assert!(
        error.contains("/no/such/pg_dump") && error.contains("[backup.tools]"),
        "{error}"
    );
    if server_major > 16 {
        let old = tools(&[(
            "pg_dump",
            in_container(
                "docker.io/library/postgres:16",
                "PGPASSWORD",
                &[],
                "pg_dump",
            ),
        )]);
        let harness = harness_with(profile, old, None).await;
        let error = harness
            .backup("postgres", BackupContent::Full, &[])
            .await
            .expect_err("old tool");
        assert!(error.contains("older than the server"), "{error}");
        assert_eq!(harness.files().await, Vec::<String>::new());
    }
    no_containers_left().await;
}

/// SeaweedFS with its S3 gateway, and the adapter the application uses for it.
async fn seaweedfs() -> (ContainerAsync<GenericImage>, Arc<dyn FileStorage>) {
    let container = GenericImage::new("chrislusf/seaweedfs", "latest")
        .with_exposed_port(8333.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Start Seaweed S3 API Server"))
        .with_cmd(["server", "-s3", "-dir=/data"])
        .with_env_var("AWS_ACCESS_KEY_ID", "test")
        .with_env_var("AWS_SECRET_ACCESS_KEY", "test")
        .start()
        .await
        .expect("start seaweedfs");
    let port = container.get_host_port_ipv4(8333).await.expect("port");
    let config = FileStorageConfig {
        name: "Backups".into(),
        kind: "s3".into(),
        settings: [
            ("bucket", "fathom-test".to_owned()),
            ("endpoint", format!("http://127.0.0.1:{port}")),
            ("region", "us-east-1".to_owned()),
        ]
        .map(|(k, v)| (k.to_owned(), v))
        .into(),
        secrets: ["access_key_id", "secret_access_key"]
            .map(|k| (k.to_owned(), SecretString::from("test")))
            .into(),
    };
    let storage = export_s3::S3Factory.create(&config).expect("storage");
    for attempt in 0.. {
        let mut shell = container
            .exec(ExecCommand::new([
                "sh",
                "-c",
                "echo 's3.bucket.create -name fathom-test' | weed shell",
            ]))
            .await
            .expect("weed shell");
        let _ = shell.stdout_to_vec().await;
        match storage.test().await {
            Ok(()) => break,
            Err(e) if attempt == 60 => panic!("seaweedfs never became ready: {e}"),
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
        }
    }
    (container, storage)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_goes_to_s3_and_comes_back() {
    let (_container, profile) = server().await;
    let (_s3, storage) = seaweedfs().await;
    let harness = harness_with(profile, image_tools(), Some(storage)).await;
    let source = "to s3";
    harness.fresh_database(source).await;
    let session = harness.connect(source).await;
    // Past one part of a multipart upload, and not compressible.
    for sql in [
        "CREATE TABLE t (id serial PRIMARY KEY, v text)",
        "INSERT INTO t (v) SELECT md5(i::text) || md5((i * 7)::text) || md5((i * 13)::text) \
         FROM generate_series(1, 200000) i",
    ] {
        session.execute(QueryRequest::sql(sql)).await.expect(sql);
    }
    session.close().await;
    let backup = harness
        .backup(source, BackupContent::Full, &[])
        .await
        .expect("backup to S3");
    assert!(harness.manifest(&backup).await.size > 8 * 1024 * 1024);
    assert_eq!(harness.listed().await, std::slice::from_ref(&backup));
    harness
        .restore(&backup, "from s3", true, None)
        .await
        .expect("restore from S3");
    assert_eq!(
        rows(&harness, "from s3").await,
        rows(&harness, source).await
    );
    harness
        .uc
        .backups
        .delete(harness.storage.as_ref(), "Backups", &backup)
        .await
        .expect("delete");
    assert_eq!(harness.files().await, Vec::<String>::new());
    no_containers_left().await;
}
