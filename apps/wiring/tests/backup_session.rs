//! Restores through the backend, as a front end asks for them, while a tab has a session in
//! the database: it is closed, the database overwritten, and the session opened again under
//! the same id. SQLite needs nothing; PostgreSQL and MySQL need Docker or Podman.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod backup_support;

use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use application::ports::{DatabaseDriver, Tools};
use application::registry::DestinationRegistry;
use application::usecases::{BackupRequest, RestoreMode, RestoreRequest, StorageConnections};
use backend_local::Backend;
use backup_support::{folder_storage, use_cases};
use client_core::{BackupOutcome, Command, Event, JobId, RestoreOutcome, SessionId, TabId};
use db_sqlite::SqliteDriver;
use domain::{BackupContent, ConnectionProfile, DriverKind, Value};
use test_support::{InMemoryConnections, InMemorySecrets, InMemorySettings};

struct App {
    backend: Backend,
    events: Receiver<Event>,
    profile: ConnectionProfile,
    _folder: tempfile::TempDir,
}

impl App {
    fn new(
        driver: Arc<dyn DatabaseDriver>,
        profile: ConnectionProfile,
        password: Option<&str>,
        tools: &Tools,
    ) -> Self {
        let connections = Arc::new(InMemoryConnections::default());
        let secrets = Arc::new(InMemorySecrets::default());
        let (storage, folder) = folder_storage();
        let mut destinations = DestinationRegistry::new();
        destinations.register("Backups", storage);
        let use_cases = use_cases(driver, tools, connections, secrets.clone()).with_destinations(
            Arc::new(StorageConnections::new(
                Arc::new(InMemorySettings::default()),
                secrets,
                Vec::new(),
                Vec::new(),
                destinations,
            )),
        );
        let (backend, events) = Backend::spawn(Arc::new(use_cases), || {});
        backend.send(Command::SaveConnection {
            profile: profile.clone(),
            password: password.map(secrecy::SecretString::from),
        });
        let app = Self {
            backend,
            events,
            profile,
            _folder: folder,
        };
        assert!(matches!(app.next(), Event::Saved(Ok(_))));
        app
    }

    fn next(&self) -> Event {
        self.events
            .recv_timeout(Duration::from_secs(120))
            .expect("an event")
    }

    fn open(&self, database: &str) -> SessionId {
        self.backend.send(Command::OpenDatabase {
            connection: self.profile.id,
            database: database.into(),
        });
        match self.next() {
            Event::DatabaseOpened {
                result: Ok(session),
                ..
            } => session,
            other => panic!("open: {other:?}"),
        }
    }

    fn run(&self, session: SessionId, sql: &str) -> Result<Vec<Vec<Value>>, String> {
        self.backend.send(Command::Execute {
            tab: TabId(1),
            session,
            connection: self.profile.id,
            text: sql.into(),
        });
        match self.next() {
            Event::QueryFinished { result, .. } => result.map(|r| r.rows),
            other => panic!("`{sql}`: {other:?}"),
        }
    }

    fn backup(&self, database: &str) -> String {
        self.backend.send(Command::StartBackup {
            job: JobId(1),
            request: BackupRequest {
                connection: self.profile.id,
                database: database.into(),
                destination: "Backups".into(),
                folder: String::new(),
                content: BackupContent::Full,
                tables: Vec::new(),
                format: String::new(),
            },
        });
        loop {
            match self.next() {
                Event::JobRunning { .. } | Event::JobProgress { .. } => {}
                Event::BackupFinished {
                    outcome: BackupOutcome::Done(done),
                    ..
                } => return done.path,
                other => panic!("backup: {other:?}"),
            }
        }
    }

    /// Overwrites `database` and returns the sessions that were reopened.
    fn overwrite(&self, backup: &str, database: &str, label: &str) -> Vec<SessionId> {
        self.backend.send(Command::StartRestore {
            job: JobId(2),
            request: RestoreRequest {
                destination: "Backups".into(),
                path: backup.into(),
                connection: self.profile.id,
                database: database.into(),
                mode: RestoreMode::Existing,
                confirmation: Some(label.into()),
                owners: false,
            },
        });
        let mut reopened = Vec::new();
        loop {
            match self.next() {
                Event::JobRunning { .. } | Event::JobProgress { .. } => {}
                Event::SessionsReopened { sessions, .. } => reopened = sessions,
                Event::RestoreFinished {
                    outcome: RestoreOutcome::Done(_),
                    ..
                } => return reopened,
                other => panic!("restore: {other:?}"),
            }
        }
    }
}

/// `database` holds one row; a tab changes it (and keeps a transaction open where the engine
/// has one), then the backup is restored over it.
fn scenario(app: &App, database: &str, label: &str, begin: Option<&str>) {
    let session = app.open(database);
    app.run(session, "CREATE TABLE t (v integer)")
        .expect("create");
    app.run(session, "INSERT INTO t VALUES (1)")
        .expect("insert");
    let backup = app.backup(database);
    app.run(session, "INSERT INTO t VALUES (2)")
        .expect("insert");
    if let Some(begin) = begin {
        // Holds locks on the table until it ends.
        app.run(session, begin).expect("begin");
        app.run(session, "SELECT * FROM t").expect("read");
    }
    assert_eq!(app.overwrite(&backup, database, label), [session]);
    assert_eq!(
        app.run(session, "SELECT v FROM t")
            .expect("the tab goes on"),
        [[Value::Int(1)]]
    );
}

#[test]
fn a_sqlite_session_survives_its_database_being_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("live.db").display().to_string();
    std::fs::write(&database, b"").unwrap();
    let mut profile = ConnectionProfile::new("lite", DriverKind::new("sqlite"), "local");
    profile.database = Some(database.clone());
    let app = App::new(
        Arc::new(SqliteDriver::new()),
        profile,
        None,
        &Tools::default(),
    );
    scenario(&app, &database, "live.db", None);
}

#[cfg(feature = "containers")]
mod servers {
    use db_mysql::MySqlDriver;
    use db_postgres::PostgresDriver;
    use testcontainers_modules::mysql::Mysql;
    use testcontainers_modules::postgres::Postgres;
    use testcontainers_modules::testcontainers::ImageExt;
    use testcontainers_modules::testcontainers::runners::SyncRunner;

    use super::backup_support::{in_container, tools};
    use super::*;

    #[test]
    fn a_postgres_session_in_a_transaction_does_not_stop_an_overwrite() {
        let container = Postgres::default()
            .with_tag("18")
            .start()
            .expect("start postgres");
        let mut profile = ConnectionProfile::new("p", DriverKind::new("postgres"), "127.0.0.1");
        profile.port = Some(container.get_host_port_ipv4(5432).expect("port"));
        profile.username = "postgres".into();
        profile.options.insert("sslmode".into(), "disable".into());
        let tool = |program: &str| {
            in_container("docker.io/library/postgres:18", "PGPASSWORD", &[], program)
        };
        let app = App::new(
            Arc::new(PostgresDriver::new()),
            profile,
            Some("postgres"),
            &tools(&[
                ("pg_dump", tool("pg_dump")),
                ("pg_restore", tool("pg_restore")),
            ]),
        );
        let admin = app.open("postgres");
        app.run(admin, "CREATE DATABASE live").expect("create");
        scenario(&app, "live", "live", Some("BEGIN"));
    }

    #[test]
    fn a_mysql_session_holding_locks_does_not_stop_an_overwrite() {
        let container = Mysql::default()
            .with_tag("8.4")
            .with_env_var("MYSQL_ROOT_PASSWORD", "root-secret")
            .start()
            .expect("start mysql");
        let mut profile = ConnectionProfile::new("m", DriverKind::new("mysql"), "127.0.0.1");
        profile.port = Some(container.get_host_port_ipv4(3306).expect("port"));
        profile.username = "root".into();
        profile.database = Some("test".into());
        let tool =
            |program: &str| in_container("docker.io/library/mysql:8.4", "MYSQL_PWD", &[], program);
        let app = App::new(
            Arc::new(MySqlDriver::new()),
            profile,
            Some("root-secret"),
            &tools(&[("mysqldump", tool("mysqldump")), ("mysql", tool("mysql"))]),
        );
        let admin = app.open("test");
        app.run(admin, "CREATE DATABASE live").expect("create");
        scenario(&app, "live", "live", Some("START TRANSACTION"));
    }
}
